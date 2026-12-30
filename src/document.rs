//! Read-only previews. A single worker skips superseded requests during navigation.
use crate::Result;
use image::RgbaImage;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{LazyLock, mpsc},
};

const LIMIT: usize = 512 * 1024;
const ENTRIES: usize = 5000;

#[derive(Default)]
pub struct Content {
    pub label: String,
    pub text: String,
    pub pages: usize,
    pub pixels: Option<RgbaImage>,
}

type Job = (PathBuf, usize, usize, mpsc::Sender<Content>);
static WORKER: LazyLock<mpsc::Sender<Job>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let (path, page, pages, reply) = rx.try_iter().last().unwrap_or(first);
            let result = read(&path, page, pages).unwrap_or_else(|e| Content {
                label: "Сведения".into(),
                text: format!("{}\n\n{}", details(&path), e),
                ..Default::default()
            });
            let _ = reply.send(result);
        }
    });
    tx
});

pub struct Document {
    path: PathBuf,
    pending: Option<mpsc::Receiver<Content>>,
    pub content: Content,
    pub page: usize,
    pub scroll: usize,
    pub lines: Vec<(Option<usize>, String)>,
    columns: usize,
}
impl Document {
    pub fn new(path: &Path) -> Self {
        let mut doc = Self {
            path: path.into(),
            pending: None,
            content: Content::default(),
            page: 1,
            scroll: 0,
            lines: Vec::new(),
            columns: 0,
        };
        doc.request();
        doc
    }
    fn request(&mut self) {
        let (tx, rx) = mpsc::channel();
        let _ = WORKER.send((self.path.clone(), self.page, self.content.pages, tx));
        self.pending = Some(rx);
    }
    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }
    pub fn poll(&mut self) -> Option<Content> {
        let result = match self.pending.as_ref()?.try_recv() {
            Ok(c) => c,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(_) => Content {
                label: "Ошибка".into(),
                text: "Не удалось прочитать файл".into(),
                ..Default::default()
            },
        };
        self.pending = None;
        self.columns = 0;
        Some(result)
    }
    pub fn rows(h: u32) -> usize {
        (h.saturating_sub(74) / 22).max(1) as usize
    }
    pub fn layout(&mut self, w: u32, h: u32) {
        let cols = (w.saturating_sub(88) / 9).max(8) as usize;
        if cols != self.columns {
            self.columns = cols;
            self.lines.clear();
            for (index, line) in self.content.text.lines().enumerate() {
                let mut number = Some(index + 1);
                let mut row = String::new();
                for (i, ch) in line.chars().enumerate() {
                    if i > 0 && i % cols == 0 {
                        self.lines.push((number.take(), std::mem::take(&mut row)));
                    }
                    row.push(ch);
                }
                self.lines.push((number, row));
            }
        }
        self.scroll = self
            .scroll
            .min(self.lines.len().saturating_sub(Self::rows(h)));
    }
    pub fn navigate(&mut self, delta: isize, h: u32) {
        if self.content.pages > 0 {
            let page = self
                .page
                .saturating_add_signed(delta)
                .clamp(1, self.content.pages);
            if page != self.page {
                self.page = page;
                self.request();
            }
        } else {
            self.scroll = self
                .scroll
                .saturating_add_signed(delta)
                .min(self.lines.len().saturating_sub(Self::rows(h)));
        }
    }
}

fn details(path: &Path) -> String {
    let (mime, _) = gio::content_type_guess(Some(path), None);
    let mut lines = vec![
        format!("Тип    {}", gio::content_type_get_description(&mime)),
        format!("MIME   {mime}"),
    ];
    if let Ok(meta) = path.metadata() {
        lines.push(format!("Размер    {} Б", meta.len()));
        if let Some(date) = meta.modified().ok().and_then(crate::picture::date) {
            lines.push(format!("Изменён   {date}"));
        }
    }
    lines.push(path.display().to_string());
    lines.join("\n")
}

// No shell, no archive extraction. Bound the amount and lifetime of helper output.
fn output(tool: &str, args: &[&str], path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut child = Command::new("timeout")
        .args(["-k", "1", "6", tool])
        .args(args)
        .arg(path)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut data = Vec::new();
    let result = child
        .stdout
        .take()
        .unwrap()
        .take(limit as u64 + 1)
        .read_to_end(&mut data);
    let status = child.wait()?;
    result?;
    if matches!(status.code(), Some(126 | 127)) {
        return Err(format!("Не найдена программа {tool}").into());
    }
    if data.len() <= limit && !status.success() {
        return Err(format!("Не удалось открыть файл через {tool}").into());
    }
    Ok(data)
}

fn read(path: &Path, page: usize, pages: usize) -> Result<Content> {
    let path = path.canonicalize()?;
    let path = path.as_path();
    let meta = path.metadata()?;
    if meta.is_dir() {
        let mut items = fs::read_dir(path)?
            .take(ENTRIES + 1)
            .filter_map(|e| e.ok())
            .map(|e| {
                let dir = e.file_type().is_ok_and(|t| t.is_dir());
                let name = e.file_name().to_string_lossy().replace(['\n', '\r'], " ");
                (!dir, if dir { format!("{name}/") } else { name })
            })
            .collect::<Vec<_>>();
        let more = items.len() > ENTRIES;
        items.truncate(ENTRIES);
        items.sort_unstable();
        let label = format!("Папка · {}{}", items.len(), if more { "+" } else { "" });
        let text = if items.is_empty() {
            "Папка пуста".into()
        } else {
            items
                .into_iter()
                .map(|(_, n)| n)
                .collect::<Vec<_>>()
                .join("\n")
        };
        return Ok(Content {
            label,
            text,
            ..Default::default()
        });
    }
    if !meta.is_file() {
        return Err("Специальный файл".into());
    }
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if ext == "pdf" {
        let pages = if pages == 0 {
            let info = output("pdfinfo", &[], path, 65536)?;
            String::from_utf8_lossy(&info)
                .lines()
                .find_map(|s| s.strip_prefix("Pages:")?.trim().parse::<usize>().ok())
                .filter(|n| *n > 0)
                .ok_or("Не удалось определить число страниц")?
        } else {
            pages
        };
        let n = page.to_string();
        let png = output(
            "pdftoppm",
            &[
                "-f",
                &n,
                "-l",
                &n,
                "-singlefile",
                "-scale-to",
                "1600",
                "-png",
            ],
            path,
            16 * 1024 * 1024,
        )?;
        let pixels =
            image::load_from_memory_with_format(&png, image::ImageFormat::Png)?.into_rgba8();
        return Ok(Content {
            label: format!("PDF · {page} / {pages}"),
            pages,
            pixels: Some(pixels),
            ..Default::default()
        });
    }
    let archive = matches!(
        ext.as_str(),
        "zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "bz2" | "tgz" | "zst" | "jar" | "cbz"
    );
    let mut data = if archive {
        output("bsdtar", &["-tf"], path, LIMIT)?
    } else {
        let mut data = Vec::new();
        fs::File::open(path)?
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut data)?;
        data
    };
    let truncated = data.len() > LIMIT;
    data.truncate(LIMIT);
    if truncated
        && let Err(e) = std::str::from_utf8(&data)
        && e.error_len().is_none()
    {
        data.truncate(e.valid_up_to());
    }
    let mut text = match std::str::from_utf8(&data) {
        Ok(s) if !s.contains('\0') => s.trim_start_matches('\u{feff}').replace('\t', "    "),
        _ => {
            return Ok(Content {
                label: "Сведения".into(),
                text: details(path),
                ..Default::default()
            });
        }
    };
    if text.is_empty() {
        text = if archive {
            "Архив пуст"
        } else {
            "Пустой файл"
        }
        .into();
    }
    if truncated {
        text.push_str("\n… показаны первые 512 КиБ");
    }
    let label = if archive {
        "Архив".into()
    } else if ext.is_empty() {
        "Текст".into()
    } else {
        ext.to_uppercase()
    };
    Ok(Content {
        label,
        text,
        ..Default::default()
    })
}

#[test]
fn files_and_folders() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("пример.rs");
    fs::write(&path, "fn main() {\n\t// Привет\n}")?;
    let src = read(&path, 1, 0)?;
    assert_eq!(src.text, "fn main() {\n    // Привет\n}");
    assert_eq!(read(dir.path(), 1, 0)?.text, "пример.rs");
    let bin = dir.path().join("unknown.bin");
    fs::write(&bin, [0, 1, 2, 255])?;
    assert_eq!(read(&bin, 1, 0)?.label, "Сведения");
    let big = dir.path().join("long.txt");
    fs::write(&big, "я".repeat(LIMIT))?;
    assert!(read(&big, 1, 0)?.text.contains("512 КиБ"));
    Ok(())
}

#[test]
#[ignore = "requires Poppler, bsdtar and RUNE_TEST_PDF with at least two pages"]
fn helpers() -> Result<()> {
    let pdf = PathBuf::from(std::env::var("RUNE_TEST_PDF")?);
    let first = read(&pdf, 1, 0)?;
    assert!(first.pages >= 2 && first.pixels.is_some());
    let second = read(&pdf, 2, first.pages)?;
    assert!(second.label.contains("2 /") && second.pixels != first.pixels);
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("тест.txt"), "пример")?;
    let archive = dir.path().join("a file.zip");
    assert!(
        Command::new("bsdtar")
            .current_dir(dir.path())
            .args(["--format", "zip", "-cf", "a file.zip", "тест.txt"])
            .status()?
            .success()
    );
    assert_eq!(read(&archive, 1, 0)?.text.trim(), "тест.txt");
    Ok(())
}

#[test]
fn html_source() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let source = "<html><script>document.title='test'</script></html>";
    for ext in ["html", "htm", "xhtml"] {
        let path = dir.path().join(format!("test.{ext}"));
        fs::write(&path, source)?;
        let content = read(&path, 1, 0)?;
        assert_eq!(content.text, source);
        assert!(content.pixels.is_none());
    }
    Ok(())
}

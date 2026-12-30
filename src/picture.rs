//! Still images are decoded off the SDL thread. A change of selection drops
//! the old receiver, so stale results never replace the current picture.
use crate::Result;
use image::{ImageDecoder, ImageReader, RgbaImage};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{LazyLock, mpsc},
    time::SystemTime,
};

pub fn supported(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "jpg" | "jpeg" | "jpe" | "png" | "webp" | "bmp" | "gif" | "tif" | "tiff" | "ico"
            )
        })
}

pub struct Details {
    pub size: (u32, u32),
    pub rows: Vec<(&'static str, String)>,
}

type Decoded = std::result::Result<(Details, RgbaImage), String>;
type Job = (PathBuf, mpsc::Sender<Decoded>);
static WORKER: LazyLock<mpsc::Sender<Job>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let (path, reply) = rx.try_iter().last().unwrap_or(first);
            let _ = reply.send(decode(&path).map_err(|e| e.to_string()));
        }
    });
    tx
});

pub struct Picture {
    pending: Option<mpsc::Receiver<Decoded>>,
    pub details: Option<Details>,
    pub info: bool,
    pub zoom: f32,
    pub offset: (f32, f32),
    pub dragging: bool,
    pub scroll: f32,
}

impl Picture {
    pub fn new(path: &Path) -> Self {
        let (tx, rx) = mpsc::channel();
        let _ = WORKER.send((path.into(), tx));
        Self {
            pending: Some(rx),
            details: None,
            info: false,
            zoom: 1.,
            offset: (0., 0.),
            dragging: false,
            scroll: 0.,
        }
    }
    pub fn poll(&mut self) -> Result<Option<RgbaImage>> {
        let Some(rx) = &self.pending else {
            return Ok(None);
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return Ok(None),
            Err(_) => Err("Image decoder unavailable".into()),
        };
        self.pending = None;
        let (details, pixels) = result?;
        self.details = Some(details);
        Ok(Some(pixels))
    }
    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }
    pub fn reset(&mut self) {
        self.zoom = 1.;
        self.offset = (0., 0.);
        self.dragging = false;
    }
}

pub fn date(t: SystemTime) -> Option<String> {
    let seconds = t.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    gio::glib::DateTime::from_unix_local(seconds as i64)
        .ok()?
        .format("%d.%m.%Y %H:%M:%S")
        .ok()
        .map(|s| s.to_string())
}

fn density(path: &Path) -> Option<String> {
    // JFIF density or PNG pHYs, when the unit is specified.
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(65536)
        .read_to_end(&mut bytes)
        .ok()?;
    let (x, y, scale) = if bytes.get(6..11) == Some(b"JFIF\0") {
        let scale = match bytes.get(13)? {
            1 => 1.,
            2 => 2.54,
            _ => return None,
        };
        (
            u16::from_be_bytes(bytes.get(14..16)?.try_into().ok()?) as f64,
            u16::from_be_bytes(bytes.get(16..18)?.try_into().ok()?) as f64,
            scale,
        )
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut rest = bytes.get(8..)?;
        loop {
            let n = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?) as usize;
            match rest.get(4..8)? {
                b"pHYs" if n == 9 && rest.get(16) == Some(&1) => {
                    break (
                        u32::from_be_bytes(rest.get(8..12)?.try_into().ok()?) as f64,
                        u32::from_be_bytes(rest.get(12..16)?.try_into().ok()?) as f64,
                        0.0254,
                    );
                }
                b"IDAT" => return None,
                _ => rest = rest.get(n.checked_add(12)?..)?,
            }
        }
    } else {
        return None;
    };
    if x == 0. || y == 0. {
        return None;
    }
    Some(if x == y {
        format!("{:.0} DPI", x * scale)
    } else {
        format!("{:.0} × {:.0} DPI", x * scale, y * scale)
    })
}

fn decode(path: &Path) -> Result<(Details, RgbaImage)> {
    let file = path.metadata()?;
    if !file.is_file() {
        return Err("Expected an image file".into());
    }
    let reader = ImageReader::open(path)?.with_guessed_format()?;
    let format = reader.format().ok_or("Unknown image format")?;
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || u64::from(w) * u64::from(h) > 64_000_000
        || decoder.total_bytes() > 256_000_000
    {
        return Err("Image exceeds the preview limit".into());
    }
    let orientation = decoder.orientation()?;
    let mut pixels = image::DynamicImage::from_decoder(decoder)?;
    pixels.apply_orientation(orientation);
    let size = (pixels.width(), pixels.height());
    if size.0.max(size.1) > 8192 {
        pixels = pixels.thumbnail(8192, 8192);
    }
    let pixels = pixels.into_rgba8();
    let alpha = if pixels.pixels().any(|p| p[3] != 255) {
        ", прозрачность"
    } else {
        ""
    };
    let mut rows = vec![
        (
            "Имя файла",
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        ),
        (
            "Папка",
            path.canonicalize()?
                .parent()
                .and_then(|p| p.file_name())
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        ),
        ("Размеры", format!("{} × {} px", size.0, size.1)),
    ];
    if let Some(dpi) = density(path) {
        rows.push(("Разрешение", dpi));
    }
    rows.push((
        "Формат",
        format!("{}{alpha}", format.extensions_str()[0].to_uppercase()),
    ));
    let bytes = file.len();
    let length = if bytes >= 1_000_000 {
        format!("{:.1} МБ", bytes as f64 / 1e6)
    } else if bytes >= 1000 {
        format!("{:.1} КБ", bytes as f64 / 1e3)
    } else {
        format!("{bytes} Б")
    };
    rows.push(("Размер файла", length));
    for (label, t) in [("Создан", file.created()), ("Изменён", file.modified())] {
        if let Some(s) = t.ok().and_then(date) {
            rows.push((label, s));
        }
    }
    Ok((Details { size, rows }, pixels))
}

impl Picture {
    pub fn max_scroll(&self, h: f32) -> f32 {
        let n = self.details.as_ref().map_or(0, |d| d.rows.len());
        (n as f32 * 54. + 84. - h).max(0.)
    }
}

#[test]
fn file_details() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("прозрачный.png");
    image::RgbaImage::new(25, 12).save(&path)?;
    let (info, rgba) = decode(&path)?;
    assert_eq!(info.size, (25, 12));
    assert_eq!(rgba.dimensions(), info.size);
    assert!(info.rows.iter().any(|(_, v)| v == "PNG, прозрачность"));
    std::fs::write(&path, b"broken")?;
    assert!(decode(&path).is_err());
    Ok(())
}

//! Images are decoded off the SDL thread. A change of selection drops
//! the old receiver, so stale results never replace the current picture.
use crate::Result;
use image::{
    AnimationDecoder, ImageDecoder, ImageReader, RgbaImage, codecs::gif::GifDecoder,
    metadata::LoopCount,
};
use std::{
    io::{BufReader, Read, Seek},
    path::{Path, PathBuf},
    sync::{LazyLock, mpsc},
    time::{Duration, Instant, SystemTime},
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

struct DisplayFrame {
    details: Option<Details>,
    pixels: RgbaImage,
    delay: Option<Duration>,
}
type Decoded = std::result::Result<DisplayFrame, String>;
type Job = (PathBuf, mpsc::Sender<Decoded>);
static WORKER: LazyLock<mpsc::Sender<Job>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel::<Job>();
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let (path, reply) = rx.try_iter().last().unwrap_or(first);
            let _ = reply.send(
                decode(&path)
                    .map(|(details, pixels)| DisplayFrame {
                        details: Some(details),
                        pixels,
                        delay: None,
                    })
                    .map_err(|e| e.to_string()),
            );
        }
    });
    tx
});

pub struct Picture {
    pending: Option<mpsc::Receiver<Decoded>>,
    next: Option<Instant>,
    pub details: Option<Details>,
    pub info: bool,
    pub zoom: f32,
    pub offset: (f32, f32),
    pub dragging: bool,
    pub scroll: f32,
}

impl Picture {
    pub fn new(path: &Path) -> Self {
        let rx = if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
        {
            let (tx, rx) = mpsc::sync_channel(1);
            let path = path.to_owned();
            std::thread::spawn(move || {
                if let Err(e) = stream_gif(&path, &tx) {
                    let _ = tx.send(Err(e.to_string()));
                }
            });
            rx
        } else {
            let (tx, rx) = mpsc::channel();
            let _ = WORKER.send((path.into(), tx));
            rx
        };
        Self {
            pending: Some(rx),
            next: None,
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
        let now = Instant::now();
        if self.next.is_some_and(|due| due > now) {
            return Ok(None);
        }
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return Ok(None),
            Err(_) if self.details.is_some() => {
                self.pending = None;
                self.next = None;
                return Ok(None);
            }
            Err(_) => Err("Image decoder unavailable".into()),
        };
        let frame = result.inspect_err(|_| {
            self.pending = None;
            self.next = None;
        })?;
        if let Some(details) = frame.details {
            self.details = Some(details);
        }
        if let Some(delay) = frame.delay {
            // Stay on the GIF clock, but don't rush through frames after a stall.
            let due = self.next.unwrap_or(now) + delay;
            self.next = Some(if due <= now { now + delay } else { due });
        } else {
            self.pending = None;
        }
        Ok(Some(frame.pixels))
    }
    pub fn loading(&self) -> bool {
        self.pending.is_some() && self.details.is_none()
    }
    pub fn wait_ms(&self) -> Option<u32> {
        self.next.map(|due| {
            due.saturating_duration_since(Instant::now())
                .as_millis()
                .max(1) as u32
        })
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
    let info = details(path, &file, format, size, &pixels)?;
    Ok((info, pixels))
}

fn stream_gif(path: &Path, tx: &mpsc::SyncSender<Decoded>) -> Result<()> {
    let file = path.metadata()?;
    if !file.is_file() {
        return Err("Expected an image file".into());
    }
    let mut reader = BufReader::new(std::fs::File::open(path)?);
    let mut pass = 0u64;
    loop {
        let decoder = GifDecoder::new(&mut reader)?;
        let size = decoder.dimensions();
        if size.0 == 0 || size.1 == 0 || u64::from(size.0) * u64::from(size.1) > 64_000_000 {
            return Err("Image exceeds the preview limit".into());
        }
        let loops = decoder.loop_count();
        let mut count = 0;
        // The image decoder composites partial frames and applies GIF disposal.
        for frame in decoder.into_frames() {
            let frame = frame?;
            let delay = Duration::from(frame.delay());
            let delay = if delay < Duration::from_millis(20) {
                Duration::from_millis(100)
            } else {
                delay
            };
            let mut pixels = frame.into_buffer();
            if size.0.max(size.1) > 8192 {
                pixels = image::DynamicImage::ImageRgba8(pixels)
                    .thumbnail(8192, 8192)
                    .into_rgba8();
            }
            let details = if pass == 0 && count == 0 {
                Some(details(
                    path,
                    &file,
                    image::ImageFormat::Gif,
                    size,
                    &pixels,
                )?)
            } else {
                None
            };
            if tx
                .send(Ok(DisplayFrame {
                    details,
                    pixels,
                    delay: Some(delay),
                }))
                .is_err()
            {
                return Ok(());
            }
            count += 1;
        }
        if count == 0 {
            return Err("GIF has no frames".into());
        }
        pass += 1;
        if count == 1 || matches!(loops,LoopCount::Finite(n) if pass>u64::from(n.get())) {
            return Ok(());
        }
        reader.rewind()?;
    }
}

fn details(
    path: &Path,
    file: &std::fs::Metadata,
    format: image::ImageFormat,
    size: (u32, u32),
    pixels: &RgbaImage,
) -> Result<Details> {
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
    Ok(Details { size, rows })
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

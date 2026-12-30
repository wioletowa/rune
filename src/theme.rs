use sdl3::pixels::Color;
use std::{
    env, fs,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq)]
pub struct Palette {
    pub background: Color,
    pub panel: Color,
    pub ink: Color,
    pub dim: Color,
    pub line: Color,
    pub accent: Color,
    pub fill: Color,
}

fn hex(value: &str) -> Option<Color> {
    let digits = value.strip_prefix('#')?;
    if digits.len() != 6 {
        return None;
    }
    let rgb = u32::from_str_radix(digits, 16).ok()?;
    Some(Color::RGB((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8))
}

impl Palette {
    fn parse(css: &str) -> Self {
        let mut p = Self {
            background: Color::RGB(15, 14, 20),
            panel: Color::RGB(29, 28, 36),
            ink: Color::RGB(225, 223, 236),
            dim: Color::RGB(151, 147, 168),
            line: Color::RGB(56, 53, 69),
            accent: Color::RGB(184, 143, 255),
            fill: Color::RGB(139, 91, 246),
        };
        for line in css.lines() {
            let Some(rule) = line.trim().strip_prefix("@define-color ") else {
                continue;
            };
            let Some((name, value)) = rule.split_once(char::is_whitespace) else {
                continue;
            };
            let Some(color) = hex(value.split(';').next().unwrap_or_default().trim()) else {
                continue;
            };
            match name {
                "view_bg_color" => p.background = color,
                "window_bg_color" => p.panel = color,
                "window_fg_color" => p.ink = color,
                "accent_color" => p.accent = color,
                "accent_bg_color" => p.fill = color,
                "borders" => p.line = color,
                _ => continue,
            }
        }
        let mix = |a: u8, b: u8| ((2 * a as u16 + b as u16) / 3) as u8;
        p.dim = Color::RGB(
            mix(p.ink.r, p.panel.r),
            mix(p.ink.g, p.panel.g),
            mix(p.ink.b, p.panel.b),
        );
        p
    }
}

pub struct Theme {
    pub colors: Palette,
    path: Option<PathBuf>,
    // Compared by content: Nix store files all share one mtime.
    css: String,
    next: Instant,
}

impl Theme {
    pub fn new() -> Self {
        let path = env::var_os("RUNE_COLORS").map(PathBuf::from).or_else(|| {
            // Flatpak points XDG_CONFIG_HOME at a private directory.
            let config = env::var_os(if crate::sandboxed() {
                "HOST_XDG_CONFIG_HOME"
            } else {
                "XDG_CONFIG_HOME"
            })
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
            Some(config.join("rune/colors.css"))
        });
        Self {
            colors: Palette::parse(""),
            path,
            css: String::new(),
            next: Instant::now(),
        }
    }
    pub fn refresh(&mut self) -> bool {
        if Instant::now() < self.next {
            return false;
        }
        self.next = Instant::now() + Duration::from_secs(1);
        let Some(path) = &self.path else { return false };
        let Ok(css) = fs::read_to_string(path) else {
            return false;
        };
        if css.trim().is_empty() || css == self.css {
            return false;
        }
        let colors = Palette::parse(&css);
        let changed = colors != self.colors;
        self.css = css;
        self.colors = colors;
        changed
    }
}

#[test]
fn css_palette() {
    let p = Palette::parse(
        "@define-color accent_color #e7ad58;\n@define-color view_bg_color #0e0b09;\n@define-color borders #oops;",
    );
    assert_eq!(p.accent, Color::RGB(231, 173, 88));
    assert_eq!(p.background, Color::RGB(14, 11, 9));
    assert_eq!(p.line, Palette::parse("").line);
}

#[test]
fn reloads_on_new_content() {
    let path = env::temp_dir().join(format!("rune-colors-{}.css", std::process::id()));
    let mut theme = Theme::new();
    theme.path = Some(path.clone());
    let mut load = |color: &str| {
        fs::write(&path, format!("@define-color accent_color {color};")).unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(std::time::UNIX_EPOCH).unwrap();
        theme.next = Instant::now();
        theme.refresh()
    };
    assert!(load("#010203"));
    assert!(!load("#010203"));
    assert!(load("#040506"));
    fs::remove_file(path).unwrap();
}

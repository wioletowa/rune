use crate::{Action, Player, Result, media::Frame};
use sdl3::{
    pixels::{Color, PixelFormat},
    render::FRect,
    render::{BlendMode, Texture, TextureCreator, WindowCanvas},
    video::WindowContext,
};
use std::collections::HashMap;

const BAR: f32 = 108.;
struct Glyph<'a> {
    texture: Texture<'a>,
    metrics: fontdue::Metrics,
}
pub struct Ui<'a> {
    pub theme: crate::theme::Theme,
    font: fontdue::Font,
    creator: &'a TextureCreator<WindowContext>,
    glyphs: HashMap<(char, u32), Glyph<'a>>,
    hits: Vec<(FRect, Action)>,
    pub max_scroll: usize,
    pub mouse: (f32, f32),
    drawn: (Option<usize>, bool),
}
fn time(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}
fn rect(c: &mut WindowCanvas, r: FRect, color: Color) -> Result<()> {
    c.set_draw_color(color);
    c.fill_rect(r)?;
    Ok(())
}
fn contains(r: FRect, (x, y): (f32, f32)) -> bool {
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}
fn step(size: u32) -> f32 {
    (size as f32 * 0.6).round()
}
impl<'a> Ui<'a> {
    pub fn new(creator: &'a TextureCreator<WindowContext>) -> Result<Self> {
        let path = std::env::var("RUNE_FONT")
            .ok()
            .or_else(|| {
                [
                    "/usr/share/fonts/TTF/JetBrainsMono-Medium.ttf",
                    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
                    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
                ]
                .into_iter()
                .find(|p| std::path::Path::new(p).exists())
                .map(String::from)
            })
            .or_else(|| {
                std::process::Command::new("fc-match")
                    .args(["-f", "%{file}", "monospace"])
                    .output()
                    .ok()
                    .and_then(|o| String::from_utf8(o.stdout).ok())
            })
            .ok_or("Set RUNE_FONT to a monospace TTF file")?;
        let font = fontdue::Font::from_bytes(std::fs::read(path)?, Default::default())?;
        Ok(Self {
            theme: crate::theme::Theme::new(),
            font,
            creator,
            glyphs: HashMap::new(),
            hits: vec![],
            max_scroll: 0,
            mouse: (-1., -1.),
            drawn: (None, false),
        })
    }
    fn text(
        &mut self,
        c: &mut WindowCanvas,
        (mut x, y): (f32, f32),
        s: &str,
        size: u32,
        color: Color,
    ) -> Result<()> {
        let baseline = (y + size as f32 * 0.36).round();
        for ch in s.chars() {
            if !ch.is_whitespace() {
                if let std::collections::hash_map::Entry::Vacant(e) = self.glyphs.entry((ch, size))
                {
                    let (metrics, alpha) = self.font.rasterize(ch, size as f32);
                    if !alpha.is_empty() {
                        let mut texture = self.creator.create_texture_static(
                            PixelFormat::RGBA32,
                            metrics.width as u32,
                            metrics.height as u32,
                        )?;
                        let pixels: Vec<_> =
                            alpha.into_iter().flat_map(|a| [255, 255, 255, a]).collect();
                        texture.update(None, &pixels, metrics.width * 4)?;
                        texture.set_blend_mode(BlendMode::Blend);
                        e.insert(Glyph { texture, metrics });
                    }
                }
                if let Some(g) = self.glyphs.get_mut(&(ch, size)) {
                    let m = g.metrics;
                    g.texture.set_color_mod(color.r, color.g, color.b);
                    c.copy(
                        &g.texture,
                        None,
                        FRect::new(
                            x.round() + m.xmin as f32,
                            baseline - m.ymin as f32 - m.height as f32,
                            m.width as f32,
                            m.height as f32,
                        ),
                    )?;
                }
            }
            x += step(size);
        }
        Ok(())
    }
    fn center(
        &mut self,
        c: &mut WindowCanvas,
        (x, y): (f32, f32),
        s: &str,
        size: u32,
        color: Color,
    ) -> Result<()> {
        self.text(
            c,
            (x - s.chars().count() as f32 * step(size) / 2., y),
            s,
            size,
            color,
        )
    }
    fn button(
        &mut self,
        c: &mut WindowCanvas,
        pos: (f32, f32),
        label: &str,
        action: Action,
        active: bool,
    ) -> Result<FRect> {
        let (x, y) = pos;
        let width = step(17) * label.len() as f32 + 14.;
        let r = FRect::new(x - width / 2., y - 17., width, 34.);
        self.hits.push((r, action));
        let hover = contains(r, self.mouse);
        if hover {
            rect(c, r, self.theme.colors.line)?;
        }
        self.center(
            c,
            pos,
            label,
            17,
            if hover || active {
                self.theme.colors.accent
            } else {
                self.theme.colors.ink
            },
        )?;
        Ok(r)
    }
    pub fn bar_visible(&self, height: u32, drag: bool) -> bool {
        drag || self.mouse.1 >= height as f32 - BAR
    }
    fn hovered(&self) -> Option<usize> {
        self.hits
            .iter()
            .rposition(|(r, _)| contains(*r, self.mouse))
    }
    pub fn hit(&self) -> Option<Action> {
        self.hovered().map(|i| self.hits[i].1)
    }
    /// Whether the pointer moved to another control, or onto or off the bar,
    /// since the last draw. Other pointer motion does not change the picture.
    pub fn stale(&self, height: u32, drag: bool) -> bool {
        self.drawn != (self.hovered(), self.bar_visible(height, drag))
    }
    fn present(&mut self, c: &mut WindowCanvas, height: f32, drag: bool) {
        self.drawn = (self.hovered(), self.bar_visible(height as u32, drag));
        c.present();
    }
    pub fn draw(&mut self, c: &mut WindowCanvas, p: &Player, frame: Option<&Frame>) -> Result<()> {
        let (w, h) = c.output_size()?;
        let (w, h) = (w as f32, h as f32);
        let full = p.full && p.media.is_some();
        let show_bar = p.menu.is_some() || !full || self.bar_visible(h as u32, p.drag);
        let bottom = if full { h } else { h - BAR };
        self.hits.clear();
        c.set_draw_color(self.theme.colors.background);
        c.clear();
        if p.hover {
            let accent = self.theme.colors.accent;
            c.set_draw_color(accent);
            c.draw_rect(FRect::new(10., 10., w - 20., h - 20.))?;
            let arrow = [
                r"  ___  ", r" |   | ", r"_|   |_", r"\     /", r" \   / ", r"  \_/  ", r"|_____|",
            ];
            for (i, line) in arrow.iter().enumerate() {
                self.center(
                    c,
                    (w / 2., h / 2. - 103. + i as f32 * 24.),
                    line,
                    24,
                    accent,
                )?;
            }
            self.center(
                c,
                (w / 2., h / 2. + 94.),
                "Отпусти, чтобы открыть",
                18,
                self.theme.colors.ink,
            )?;
            self.present(c, h, p.drag);
            return Ok(());
        }
        if p.media.is_some() {
            self.hits.push((
                FRect::new(0., 0., w, if show_bar { h - BAR } else { h }),
                Action::Screen,
            ));
        }
        if let Some(f) = frame {
            let inset = if p.media.as_ref().is_some_and(|m| !m.has_video) {
                36.
            } else {
                0.
            };
            let ratio = ((w - inset) / f.w as f32).min((bottom - inset) / f.h as f32);
            let (dw, dh) = (ratio * f.w as f32, ratio * f.h as f32);
            c.copy(
                &f.texture,
                FRect::new(0., 0., f.w as f32, f.h as f32),
                FRect::new((w - dw) / 2., (bottom - dh) / 2., dw, dh),
            )?;
        } else {
            let mid = (w / 2., bottom / 2.);
            let logo = [
                r" ____  _   _ _   _ _____ ",
                r"|  _ \| | | | \ | | ____|",
                r"| |_) | | | |  \| |  _|  ",
                r"|  _ <| |_| | |\  | |___ ",
                r"|_| \_\\___/|_| \_|_____|",
            ];
            let size = if w < 600. || bottom < 250. { 17 } else { 24 };
            for (i, line) in logo.iter().enumerate() {
                self.center(
                    c,
                    (mid.0, mid.1 - 20. + (i as f32 - 2.) * size as f32),
                    line,
                    size,
                    if i < 3 {
                        self.theme.colors.accent
                    } else {
                        self.theme.colors.fill
                    },
                )?;
            }
            let hint = if !p.error.is_empty() {
                &p.error
            } else if p.media.is_some() {
                "[ audio ]"
            } else {
                "drop files here"
            };
            let y = mid.1 + size as f32 * 3.;
            self.center(
                c,
                (mid.0, y),
                &clip(hint, w - 36., 15),
                15,
                self.theme.colors.dim,
            )?;
            if p.media.is_none() {
                let r = self.button(c, (mid.0, y + 32.), "[o] open", Action::Open, true)?;
                c.set_draw_color(if contains(r, self.mouse) {
                    self.theme.colors.accent
                } else {
                    self.theme.colors.fill
                });
                c.draw_rect(r)?;
            }
        }
        if show_bar {
            let y = h - BAR;
            rect(c, FRect::new(0., y, w, 108.), self.theme.colors.panel)?;
            rect(c, FRect::new(0., y, w, 1.), self.theme.colors.line)?;
            let (mut pos, dur, paused) = p
                .media
                .as_ref()
                .map(|m| (m.position, m.duration, m.paused))
                .unwrap_or((0, 0, true));
            if p.drag {
                pos = (fraction(self.mouse.0, w) * dur as f64) as u64;
            }
            self.text(c, (18., y + 24.), &time(pos), 22, self.theme.colors.accent)?;
            let offset = if pos >= 3600000 { 134. } else { 96. };
            let name = p.name();
            let end = w - if dur >= 3600000 { 106. } else { 77. };
            if let Some(m) = &p.media {
                let label = rate_label(m.rate);
                self.button(
                    c,
                    (end - 102., y + 24.),
                    &label,
                    Action::Menu(crate::Menu::Rate),
                    m.rate != 1.,
                )?;
                self.button(
                    c,
                    (end - 28., y + 24.),
                    "[CC]",
                    Action::Menu(crate::Menu::Tracks),
                    m.tracks
                        .iter()
                        .any(|t| t.selected && t.kind == gst::StreamType::TEXT),
                )?;
            }
            self.text(
                c,
                (offset, y + 24.),
                &clip(
                    &name,
                    end - offset - if p.media.is_some() { 162. } else { 8. },
                    15,
                ),
                15,
                self.theme.colors.ink,
            )?;
            let total = time(dur);
            self.text(
                c,
                (w - 18. - total.len() as f32 * 9., y + 24.),
                &total,
                15,
                self.theme.colors.dim,
            )?;
            let track = FRect::new(18., y + 49., w - 36., 4.);
            rect(c, track, self.theme.colors.line)?;
            self.hits
                .push((FRect::new(18., y + 40., w - 36., 22.), Action::Seek));
            let amount = if p.drag {
                fraction(self.mouse.0, w)
            } else {
                pos as f64 / dur.max(1) as f64
            };
            let played = amount.clamp(0., 1.) as f32 * track.w;
            if played > 0. {
                rect(
                    c,
                    FRect::new(18., y + 49., played, 4.),
                    self.theme.colors.fill,
                )?;
            }
            rect(
                c,
                FRect::new(16. + played, y + 46., 5., 10.),
                self.theme.colors.accent,
            )?;
            let row = y + 81.;
            self.button(c, (45., row), "[+]", Action::Open, false)?;
            let cx = w / 2. - 26.;
            self.button(c, (cx - 66., row), "|<<", Action::Prev, false)?;
            self.button(
                c,
                (cx, row),
                if paused { "[ > ]" } else { "[||]" },
                Action::Play,
                true,
            )?;
            self.button(c, (cx + 66., row), ">>|", Action::Next, false)?;
            self.button(
                c,
                (w - 122., row),
                if p.mute { "[x]" } else { "vol" },
                Action::Mute,
                p.mute,
            )?;
            self.text(
                c,
                (w - 98., row),
                &format!("{:3}%", (p.volume * 100.).round()),
                15,
                self.theme.colors.dim,
            )?;
            self.button(c, (w - 32., row), "[ ]", Action::Full, false)?;
        }
        if let (Some(menu), Some(m)) = (p.menu, &p.media) {
            let mut rows = Vec::new();
            match menu {
                crate::Menu::Rate => {
                    for rate in [0.5, 0.75, 1., 1.25, 1.5, 1.75, 2.] {
                        rows.push((rate_label(rate), Action::Rate(rate), rate == m.rate));
                    }
                }
                crate::Menu::Tracks => {
                    use gst::StreamType as S;
                    for kind in [S::AUDIO, S::TEXT] {
                        let text = kind == S::TEXT;
                        if text {
                            let enabled = m.tracks.iter().any(|t| t.kind == kind && t.selected);
                            rows.push(("Субтитры   выкл".into(), Action::Track(None), !enabled));
                        }
                        let mut n = 0;
                        for (i, t) in m.tracks.iter().enumerate().filter(|(_, t)| t.kind == kind) {
                            n += 1;
                            let prefix = if text { "Субтитры" } else { "Звук" };
                            rows.push((
                                format!("{prefix} {n}   {}", t.label),
                                Action::Track(Some(i)),
                                t.selected,
                            ));
                        }
                        if n == 0 {
                            rows.push((
                                if text {
                                    "Нет субтитров"
                                } else {
                                    "Нет звука"
                                }
                                .into(),
                                Action::Close,
                                false,
                            ));
                        }
                    }
                }
            }
            let width = if menu == crate::Menu::Rate {
                142.
            } else {
                338.
            };
            let x = w - width - 18.;
            let count = rows.len().min(((h - BAR - 18.) / 27.).max(1.) as usize);
            self.max_scroll = rows.len() - count;
            let y = h - BAR - 10. - count as f32 * 27.;
            self.hits.push((FRect::new(0., 0., w, h), Action::Close));
            rect(
                c,
                FRect::new(x - 1., y - 1., width + 2., count as f32 * 27. + 2.),
                self.theme.colors.line,
            )?;
            let scroll = p.scroll.min(self.max_scroll);
            for (i, (label, a, active)) in rows.into_iter().skip(scroll).take(count).enumerate() {
                let top = y + i as f32 * 27.;
                let r = FRect::new(x, top, width, 27.);
                let hover = contains(r, self.mouse);
                self.hits.push((r, a));
                rect(
                    c,
                    r,
                    if hover {
                        self.theme.colors.line
                    } else {
                        self.theme.colors.panel
                    },
                )?;
                let color = if active || hover {
                    self.theme.colors.accent
                } else {
                    self.theme.colors.ink
                };
                self.text(
                    c,
                    (x + 10., top + 13.),
                    if active { ">" } else { " " },
                    15,
                    color,
                )?;
                self.text(
                    c,
                    (x + 30., top + 13.),
                    &clip(&label, width - 40., 15),
                    15,
                    color,
                )?;
            }
            if self.max_scroll > 0 {
                let step = count as f32 * 27. / (self.max_scroll + count) as f32;
                rect(
                    c,
                    FRect::new(
                        x + width - 3.,
                        y + scroll as f32 * step,
                        3.,
                        step * count as f32,
                    ),
                    self.theme.colors.accent,
                )?;
            }
        }
        self.present(c, h, p.drag);
        Ok(())
    }
}
fn rate_label(rate: f64) -> String {
    let s = format!("{rate:.2}");
    format!("[{}x]", s.strip_suffix('0').unwrap_or(&s))
}
pub fn fraction(x: f32, w: f32) -> f64 {
    ((x - 18.) / (w - 36.).max(1.)).clamp(0., 1.) as f64
}
fn clip(s: &str, width: f32, size: u32) -> String {
    let n = (width / step(size)) as usize;
    if s.chars().count() <= n {
        s.into()
    } else {
        s.chars()
            .take(n.saturating_sub(3))
            .chain("...".chars())
            .collect()
    }
}
#[test]
fn timeline() {
    assert_eq!(time(3661000), "1:01:01");
    assert_eq!(fraction(300., 600.), 0.5);
    assert_eq!(fraction(-4., 600.), 0.);
    assert_eq!(clip("привет", 45., 15), "пр...");
}

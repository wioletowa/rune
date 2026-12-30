mod viewer;
use crate::{Action, Player, Result, media::Frame};
use sdl3::{
    pixels::{Color, PixelFormat},
    render::FRect,
    render::{BlendMode, Texture, TextureCreator, WindowCanvas},
    video::WindowContext,
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const BAR: f32 = 108.;
// Distance from the total time to the centers of the menu buttons.
const RATE: f32 = 102.;
const TRACKS: f32 = 28.;
/// Fading popup: `shown` runs from 0 (hidden) to 1. `level` follows the volume,
/// the skip popup keeps it at 0.
struct Popup {
    shown: f32,
    level: f32,
    tick: Instant,
}
impl Popup {
    fn new(level: f32) -> Self {
        Self {
            shown: 0.,
            level,
            tick: Instant::now(),
        }
    }
    /// Advance to the current time and return the eased opacity.
    fn step(&mut self, open: bool, level: f32) -> f32 {
        // The cap keeps the first step small after a pause between frames.
        let dt = self.tick.elapsed().as_secs_f32().min(0.032);
        self.tick = Instant::now();
        self.advance(open, level, dt);
        1. - (1. - self.shown).powi(3)
    }
    fn moving(&self, open: bool, level: f32) -> bool {
        self.shown != open as u8 as f32 || (open && self.level != level)
    }
    fn advance(&mut self, open: bool, level: f32, dt: f32) {
        self.shown = if open {
            (self.shown + dt / 0.16).min(1.)
        } else {
            (self.shown - dt / 0.24).max(0.)
        };
        self.level += (level - self.level) * (1. - (-dt * 18.).exp());
        if (level - self.level).abs() < 0.004 {
            self.level = level;
        }
    }
}
/// Reversing a slide continues from its current position.
#[derive(Default)]
struct Slide {
    phase: f32,
    open: bool,
}
impl Slide {
    fn step(&mut self, open: bool, dt: f32, duration: f32) {
        self.open = open;
        self.phase = (self.phase + if open { dt } else { -dt } / duration).clamp(0., 1.);
    }
    fn value(&self) -> f32 {
        self.phase * self.phase * (3. - 2. * self.phase)
    }
    fn moving(&self) -> bool {
        self.phase != self.open as u8 as f32
    }
}
struct Glyph<'a> {
    texture: Texture<'a>,
    metrics: fontdue::Metrics,
}
pub struct Ui<'a> {
    pub picture: Option<Texture<'a>>,
    audio_left: Option<f32>,
    pub theme: crate::theme::Theme,
    font: fontdue::Font,
    creator: &'a TextureCreator<WindowContext>,
    glyphs: HashMap<(char, u32), Glyph<'a>>,
    hits: Vec<(FRect, Action)>,
    pub max_scroll: usize,
    pub mouse: (f32, f32),
    drawn: (Option<usize>, bool),
    tick: Instant,
    sidebar: Slide,
    controls: Slide,
    menu: Option<crate::Menu>,
    menu_slide: Slide,
    serial: u64,
    popup: Popup,
    skip: Popup,
    queue_button: f32,
    /// Screen pixels per layout unit. Text is rasterized at screen size.
    scale: f32,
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
                    "/run/host/fonts/TTF/JetBrainsMono-Medium.ttf",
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
            picture: None,
            audio_left: None,
            theme: crate::theme::Theme::new(),
            font,
            creator,
            glyphs: HashMap::new(),
            hits: vec![],
            max_scroll: 0,
            mouse: (-1., -1.),
            drawn: (None, false),
            queue_button: 0.,
            scale: 1.,
            tick: Instant::now(),
            sidebar: Slide::default(),
            controls: Slide::default(),
            menu: None,
            menu_slide: Slide::default(),
            serial: 0,
            popup: Popup::new(0.8),
            skip: Popup::new(0.),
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
        let scale = self.scale;
        let pixels = (size as f32 * scale).round() as u32;
        let baseline = ((y + size as f32 * 0.36) * scale).round();
        for ch in s.chars() {
            if !ch.is_whitespace() {
                if let std::collections::hash_map::Entry::Vacant(e) =
                    self.glyphs.entry((ch, pixels))
                {
                    let (metrics, alpha) = self.font.rasterize(ch, pixels as f32);
                    if !alpha.is_empty() {
                        let mut texture = self.creator.create_texture_static(
                            PixelFormat::RGBA32,
                            metrics.width as u32,
                            metrics.height as u32,
                        )?;
                        let rgba: Vec<_> =
                            alpha.into_iter().flat_map(|a| [255, 255, 255, a]).collect();
                        texture.update(None, &rgba, metrics.width * 4)?;
                        texture.set_blend_mode(BlendMode::Blend);
                        e.insert(Glyph { texture, metrics });
                    }
                }
                if let Some(g) = self.glyphs.get_mut(&(ch, pixels)) {
                    let m = g.metrics;
                    g.texture.set_color_mod(color.r, color.g, color.b);
                    g.texture.set_alpha_mod(color.a);
                    c.copy(
                        &g.texture,
                        None,
                        FRect::new(
                            ((x * scale).round() + m.xmin as f32) / scale,
                            (baseline - m.ymin as f32 - m.height as f32) / scale,
                            m.width as f32 / scale,
                            m.height as f32 / scale,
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
    pub fn animating(&self, p: &Player) -> bool {
        if p.hover || p.document.is_some() {
            return false;
        }
        if p.picture.is_some() {
            return self.sidebar.moving();
        }
        self.controls.moving()
            || self.menu_slide.moving()
            || self.popup.moving(p.volume_open(), p.gain() as f32)
            || (!p.preview && self.skip.moving(p.skip_open(), 0.))
    }
    pub fn frame_due(&self, p: &Player) -> bool {
        self.animating(p) && self.tick.elapsed() >= Duration::from_millis(12)
    }
    pub fn panel_width(&self, w: f32) -> f32 {
        (w.min(296.) * self.sidebar.value()).round()
    }
    fn transitions(&mut self, p: &Player, h: u32) {
        let dt = self.tick.elapsed().as_secs_f32().min(0.032);
        self.tick = Instant::now();
        if self.serial != p.serial {
            self.serial = p.serial;
            self.sidebar = Slide::default();
            self.controls = Slide::default();
        }
        if let Some(pic) = &p.picture {
            self.sidebar.step(!p.preview && pic.info, dt, 0.22);
            return;
        }
        let visible = self.bar_visible(h, p.drag);
        if p.preview {
            let open = p
                .media
                .as_ref()
                .is_some_and(|m| !m.loading() && (!m.has_video || m.paused || visible));
            self.controls.step(open, dt, 0.16);
        } else if p.full && p.media.is_some() {
            self.controls.step(visible || p.menu.is_some(), dt, 0.16);
        } else {
            self.controls = Slide {
                phase: 1.,
                open: true,
            };
        }
        if p.menu != self.menu {
            self.menu = p.menu;
            self.menu_slide = Slide::default();
        }
        self.menu_slide.step(p.menu.is_some(), dt, 0.14);
    }
    #[cfg(test)]
    pub fn settle(&mut self, p: &Player, height: u32) {
        for _ in 0..8 {
            self.tick -= Duration::from_millis(32);
            self.transitions(p, height);
        }
    }
    fn volume_popup(&mut self, c: &mut WindowCanvas, p: &Player, w: f32, mid: f32) -> Result<()> {
        let ease = self.popup.step(p.volume_open(), p.gain() as f32);
        if ease == 0. {
            return Ok(());
        }
        let fade = |color, alpha| fade(color, alpha * ease);
        let colors = self.theme.colors;
        let r = FRect::new((w - 38. + (1. - ease) * 16.).round(), mid - 44., 24., 88.);
        c.set_blend_mode(BlendMode::Blend);
        rect(c, r, fade(colors.panel, 225.))?;
        c.set_draw_color(fade(colors.line, 255.));
        c.draw_rect(r)?;
        let track = FRect::new(r.x + 10., r.y + 10., 4., 68.);
        rect(c, track, fade(colors.line, 255.))?;
        let filled = (self.popup.level.clamp(0., 1.) * track.h).round();
        let top = track.y + track.h - filled;
        rect(
            c,
            FRect::new(track.x, top, track.w, filled),
            fade(colors.fill, 255.),
        )?;
        rect(
            c,
            FRect::new(track.x - 3., top - 2., 10., 5.),
            fade(colors.accent, 255.),
        )
    }
    fn skip_popup(&mut self, c: &mut WindowCanvas, p: &Player, w: f32, mid: f32) -> Result<()> {
        let ease = self.skip.step(p.skip_open(), 0.);
        let Some((sum, _)) = p.skipped.filter(|_| ease > 0.) else {
            return Ok(());
        };
        let side = sum.signum() as f32;
        let label = format!("{:+}", sum / 1000);
        let width = label.len() as f32 * step(24) + 20.;
        // Forward skips show on the right, backward skips on the left.
        let x = (w / 2. + side * (w / 4. - (1. - ease) * 16.)).round();
        let r = FRect::new((x - width / 2.).round(), mid - 20., width, 40.);
        let colors = self.theme.colors;
        c.set_blend_mode(BlendMode::Blend);
        rect(c, r, fade(colors.panel, 225. * ease))?;
        c.set_draw_color(fade(colors.line, 255. * ease));
        c.draw_rect(r)?;
        self.center(c, (x, mid), &label, 24, fade(colors.accent, 255. * ease))
    }
    fn preview_controls(&mut self, c: &mut WindowCanvas, p: &Player, w: f32, h: f32) -> Result<()> {
        let Some(m) = &p.media else { return Ok(()) };
        if self.controls.value() == 0. {
            return Ok(());
        }
        let h = h + (54. * (1. - self.controls.value())).round();
        let colors = self.theme.colors;
        c.set_blend_mode(BlendMode::Blend);
        rect(c, FRect::new(0., h - 54., w, 54.), fade(colors.panel, 218.))?;
        let fraction = if p.drag {
            fraction(self.mouse.0, w)
        } else {
            (m.position as f64 / m.duration.max(1) as f64).min(1.)
        };
        let row = h - 35.;
        self.button(
            c,
            (31., row),
            if m.paused { ">" } else { "||" },
            Action::Play,
            true,
        )?;
        let pos = time((fraction * m.duration as f64) as u64);
        let total = time(m.duration);
        let label = if w > 210. {
            format!("{pos} / {total}")
        } else {
            pos
        };
        self.text(
            c,
            (w - 18. - step(14) * label.len() as f32, row),
            &label,
            14,
            colors.ink,
        )?;
        let width = w - 36.;
        let played = width * fraction as f32;
        rect(c, FRect::new(18., h - 14., width, 3.), colors.line)?;
        rect(c, FRect::new(18., h - 14., played, 3.), colors.fill)?;
        rect(c, FRect::new(16. + played, h - 16., 5., 7.), colors.accent)?;
        self.hits
            .push((FRect::new(12., h - 23., w - 24., 23.), Action::Seek));
        Ok(())
    }
    fn present(&mut self, c: &mut WindowCanvas, height: f32, drag: bool) {
        self.drawn = (self.hovered(), self.bar_visible(height as u32, drag));
        c.present();
    }
    pub fn draw(&mut self, c: &mut WindowCanvas, p: &Player, frame: Option<&Frame>) -> Result<()> {
        // Lay out in window units, the ones the mouse uses.
        let (w, h) = c.window().size();
        // SDL reports a failure as 0.
        self.scale = Some(c.window().pixel_density())
            .filter(|d| *d > 0.)
            .unwrap_or(1.);
        c.set_scale(self.scale, self.scale)?;
        let (w, h) = (w as f32, h as f32);
        let full = p.full && p.media.is_some();
        self.transitions(p, h as u32);
        let bar_height = (BAR * self.controls.value()).round();
        let show_bar = bar_height > 0.;
        let bottom = if full || p.preview { h } else { h - BAR };
        self.hits.clear();
        self.audio_left = None;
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
        if let Some(doc) = &p.document {
            self.draw_document(c, doc, &p.name(), w, h)?;
            self.present(c, h, p.drag);
            return Ok(());
        }
        if let Some(pic) = &p.picture {
            self.draw_picture(c, pic, &p.error, w, h, p.preview)?;
            self.present(c, h, p.drag);
            return Ok(());
        }
        if p.preview
            && p.media
                .as_ref()
                .is_some_and(|m| !m.has_video && !m.loading())
        {
            self.hits.push((FRect::new(0., 0., w, h), Action::Screen));
            self.audio_card(c, p, frame, w, h)?;
            if self.controls.moving() {
                c.set_blend_mode(BlendMode::Blend);
                rect(
                    c,
                    FRect::new(0., 0., w, h),
                    fade(
                        self.theme.colors.background,
                        255. * (1. - self.controls.value()),
                    ),
                )?;
            }
            self.volume_popup(c, p, w, h / 2.)?;
            self.present(c, h, p.drag);
            return Ok(());
        }
        if p.media.is_some() {
            self.hits.push((
                FRect::new(
                    0.,
                    0.,
                    w,
                    if show_bar && !p.preview {
                        h - bar_height
                    } else {
                        h
                    },
                ),
                Action::Screen,
            ));
        }
        if let Some(f) = frame {
            let inset = if p.media.as_ref().is_some_and(|m| !m.has_video) {
                36.
            } else {
                0.
            };
            let (fw, fh) = (f.w as f32, f.h as f32);
            let (sw, sh) = if f.turn.sideways() {
                (fh, fw)
            } else {
                (fw, fh)
            };
            let ratio = ((w - inset) / sw).min((bottom - inset) / sh);
            // The turn is around the center, so give the size before it.
            let (dw, dh) = (ratio * fw, ratio * fh);
            c.copy_ex(
                &f.texture,
                FRect::new(0., 0., fw, fh),
                FRect::new((w - dw) / 2., (bottom - dh) / 2., dw, dh),
                f.turn.angle as f64,
                None,
                f.turn.flip,
                false,
            )?;
        } else if p.preview {
            let label = if !p.error.is_empty() {
                &p.error
            } else {
                &p.name()
            };
            self.center(
                c,
                (
                    w / 2.,
                    if p.media.is_some() {
                        bottom / 2.
                    } else {
                        h / 2.
                    },
                ),
                &clip(label, w - 36., 16),
                16,
                self.theme.colors.ink,
            )?;
        } else if !p.media.as_ref().is_some_and(|m| m.loading()) {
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
                "drop files or folders here"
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
        if p.preview {
            self.preview_controls(c, p, w, h)?;
            self.volume_popup(c, p, w, h / 2.)?;
            self.present(c, h, p.drag);
            return Ok(());
        }
        self.volume_popup(c, p, w, (bottom / 2.).round())?;
        self.skip_popup(c, p, w, (bottom / 2.).round())?;
        if show_bar {
            let y = h - bar_height;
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
            let mut offset = if pos >= 3600000 { 134. } else { 96. };
            if p.files.len() > 1 {
                let label = format!("[{}/{}]", p.index + 1, p.files.len());
                let half = (label.len() as f32 * step(17) + 14.) / 2.;
                self.queue_button = offset + half - 7.;
                self.button(
                    c,
                    (self.queue_button, y + 24.),
                    &label,
                    Action::Menu(crate::Menu::Queue),
                    p.menu == Some(crate::Menu::Queue),
                )?;
                offset += half * 2.;
            }
            let name = p.name();
            let end = time_left(w, dur);
            if let Some(m) = &p.media {
                let label = rate_label(m.rate);
                self.button(
                    c,
                    (end - RATE, y + 24.),
                    &label,
                    Action::Menu(crate::Menu::Rate),
                    m.rate != 1.,
                )?;
                self.button(
                    c,
                    (end - TRACKS, y + 24.),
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
        if let Some(menu) = p.menu {
            let mut rows = Vec::new();
            let mut fit = ((h - BAR - 18.) / 27.).max(1.) as usize;
            let mut first = 0;
            match (menu, &p.media) {
                (crate::Menu::Queue, _) => {
                    fit = fit.min(12);
                    // Build only the visible rows, a folder can hold thousands.
                    first = p.scroll.min(p.files.len().saturating_sub(fit));
                    for (i, file) in p.files.iter().enumerate().skip(first).take(fit) {
                        let name = file.file_name().unwrap_or_default().to_string_lossy();
                        rows.push((format!("{}. {name}", i + 1), Action::Item(i), i == p.index));
                    }
                }
                (_, None) => {}
                (crate::Menu::Rate, Some(m)) => {
                    for rate in [0.5, 0.75, 1., 1.25, 1.5, 1.75, 2.] {
                        rows.push((rate_label(rate), Action::Rate(rate), rate == m.rate));
                    }
                }
                (crate::Menu::Tracks, Some(m)) => {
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
            let end = time_left(w, p.media.as_ref().map_or(0, |m| m.duration));
            let (width, button, total) = match menu {
                crate::Menu::Rate => (142., end - RATE, rows.len()),
                crate::Menu::Tracks => (338., end - TRACKS, rows.len()),
                crate::Menu::Queue => (338., self.queue_button, p.files.len()),
            };
            // Center the menu above its button, but keep it inside the window.
            let x = (button - width / 2.).round().min(w - width - 18.).max(18.);
            let count = total.min(fit);
            self.max_scroll = total - count;
            let y = h - BAR - (10. * self.menu_slide.value()).round() - count as f32 * 27.;
            self.hits.push((FRect::new(0., 0., w, h), Action::Close));
            rect(
                c,
                FRect::new(x - 1., y - 1., width + 2., count as f32 * 27. + 2.),
                self.theme.colors.line,
            )?;
            let scroll = p.scroll.min(self.max_scroll);
            for (i, (label, a, active)) in rows
                .into_iter()
                .skip(scroll - first)
                .take(count)
                .enumerate()
            {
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
fn time_left(w: f32, duration: u64) -> f32 {
    w - if duration >= 3600000 { 106. } else { 77. }
}
fn fade(color: Color, alpha: f32) -> Color {
    Color::RGBA(color.r, color.g, color.b, alpha as u8)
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
#[test]
fn volume_popup() {
    let mut p = Popup::new(0.8);
    assert!(!p.moving(false, 0.8));
    assert!(p.moving(true, 0.5));
    p.advance(true, 0.5, 0.016);
    assert!(p.shown > 0. && p.shown < 1.);
    assert!(p.level < 0.8 && p.level > 0.5);
    for _ in 0..60 {
        p.advance(true, 0.5, 0.016);
    }
    assert!(!p.moving(true, 0.5));
    for _ in 0..60 {
        p.advance(false, 0.5, 0.016);
    }
    assert!(!p.moving(false, 0.5));
}

#[test]
fn slide_reverses() {
    let mut slide = Slide::default();
    slide.step(true, 0.1, 0.2);
    assert_eq!(slide.value(), 0.5);
    slide.step(false, 0.02, 0.2);
    assert!(slide.value() > 0. && slide.value() < 0.5 && slide.moving());
    slide.step(true, 0.2, 0.2);
    assert_eq!(slide.value(), 1.);
    assert!(!slide.moving());
    slide.step(false, 0.3, 0.2);
    assert!(!slide.moving());
}

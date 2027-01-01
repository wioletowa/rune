use super::*;
use crate::picture::Picture;

fn rounded(c: &mut WindowCanvas, r: FRect, radius: f32, color: Color) -> Result<()> {
    let radius = radius.min(r.w / 2.).min(r.h / 2.).floor();
    for y in 0..radius as i32 {
        let d = radius - y as f32 - 0.5;
        let inset = (radius - (radius * radius - d * d).sqrt()).round();
        for top in [r.y + y as f32, r.y + r.h - y as f32 - 1.] {
            rect(c, FRect::new(r.x + inset, top, r.w - 2. * inset, 1.), color)?;
        }
    }
    rect(
        c,
        FRect::new(r.x, r.y + radius, r.w, r.h - 2. * radius),
        color,
    )
}

impl Ui<'_> {
    pub fn upload_picture(&mut self, pixels: &image::RgbaImage) -> Result<()> {
        let (w, h) = pixels.dimensions();
        if let Some(texture) = &mut self.picture {
            let size = texture.query();
            if (size.width, size.height) == (w, h) {
                texture.update(None, pixels.as_raw(), w as usize * 4)?;
                return Ok(());
            }
        }
        let mut texture = self
            .creator
            .create_texture_streaming(PixelFormat::RGBA32, w, h)?;
        texture.update(None, pixels.as_raw(), w as usize * 4)?;
        texture.set_blend_mode(BlendMode::Blend);
        self.picture = Some(texture);
        Ok(())
    }

    pub(super) fn draw_picture(
        &mut self,
        c: &mut WindowCanvas,
        pic: &Picture,
        error: &str,
        w: f32,
        h: f32,
        preview: bool,
    ) -> Result<()> {
        let colors = self.theme.colors;
        let panel = w.min(296.);
        let visible = if preview { 0. } else { self.panel_width(w) };
        let area = w - visible;
        if let (Some(t), Some(d)) = (&self.picture, &pic.details) {
            let (iw, ih) = (d.size.0 as f32, d.size.1 as f32);
            let scale = (area / iw).min(h / ih) * pic.zoom;
            let (dw, dh) = (iw * scale, ih * scale);
            let axis = |viewport: f32, extent: f32, offset: f32| {
                let margin = (viewport - extent) * 0.5;
                margin + offset.clamp(margin.min(0.), (-margin).max(0.))
            };
            if area > 0. {
                c.copy(
                    t,
                    None,
                    FRect::new(
                        axis(area, dw, pic.offset.0),
                        axis(h, dh, pic.offset.1),
                        dw,
                        dh,
                    ),
                )?;
            }
            if visible > 0. {
                rect(c, FRect::new(area, 0., panel, h), colors.background)?;
                let mut y = 54. - pic.scroll.min(pic.max_scroll(h));
                for (i, (caption, value)) in d.rows.iter().enumerate() {
                    if i == 2 || *caption == "Создан" {
                        y += 8.;
                    }
                    if y + 54. > 44. && y < h {
                        rounded(
                            c,
                            FRect::new(area + 10., y, panel - 20., 53.),
                            7.,
                            colors.panel,
                        )?;
                        self.text(c, (area + 22., y + 15.), caption, 12, colors.dim)?;
                        self.text(
                            c,
                            (area + 22., y + 35.),
                            &clip(value, panel - 44., 15),
                            15,
                            colors.ink,
                        )?;
                    }
                    y += 54.;
                }
                rect(c, FRect::new(area, 0., panel, 46.), colors.background)?;
            }
        } else if !error.is_empty() {
            self.center(
                c,
                (w / 2., h / 2.),
                &clip(error, w - 32., 15),
                15,
                colors.dim,
            )?;
        }
        if preview {
            return Ok(());
        }
        // Keep both controls legible over light and dark photos.
        for (x, action, label) in [(w - 63., Action::Info, "i"), (w - 24., Action::Quit, "×")] {
            let r = FRect::new(x - 16., 8., 32., 32.);
            self.hits.push((r, action));
            let active = pic.info && action == Action::Info;
            let bg = if contains(r, self.mouse) {
                colors.line
            } else {
                colors.panel
            };
            rounded(c, r, 16., bg)?;
            self.center(
                c,
                (x, 24.),
                label,
                20,
                if active { colors.accent } else { colors.ink },
            )?;
        }
        Ok(())
    }

    pub(super) fn audio_card(
        &mut self,
        c: &mut WindowCanvas,
        p: &Player,
        frame: Option<&Frame>,
        w: f32,
        h: f32,
    ) -> Result<()> {
        let Some(m) = &p.media else { return Ok(()) };
        let colors = self.theme.colors;
        let size = (h - 36.).min(w * 0.34).min(260.);
        let y = (h - size) * 0.5;
        let left = if w >= 340. && size >= 84. {
            if let Some(f) = frame {
                let (fw, fh) = (f.w as f32, f.h as f32);
                let ratio = size / fw.max(fh);
                c.copy(
                    &f.texture,
                    None,
                    FRect::new(
                        18. + (size - fw * ratio) * 0.5,
                        y + (size - fh * ratio) * 0.5,
                        fw * ratio,
                        fh * ratio,
                    ),
                )?;
            } else {
                rounded(c, FRect::new(18., y, size, size), 12., colors.panel)?;
                for (i, level) in [0.18, 0.36, 0.24, 0.56, 0.42, 0.22, 0.32, 0.14]
                    .iter()
                    .enumerate()
                {
                    let height = (size * level).round();
                    let x = 18. + size * (0.5 + (i as f32 - 3.5) * 0.068);
                    rounded(
                        c,
                        FRect::new(x - 2., (h - height) * 0.5, 4., height),
                        2.,
                        colors.accent,
                    )?;
                }
            }
            18. + size + 20.
        } else {
            16.
        };
        self.audio_left = Some(left);
        let [title, artist, album] = m.tags();
        let name = p.name();
        let title = if title.is_empty() {
            std::path::Path::new(&name)
                .file_stem()
                .and_then(|v| v.to_str())
                .unwrap_or(&name)
        } else {
            title
        };
        let width = w - left - 18.;
        let top = (h - 160.).max(0.) / 2.;
        if h >= 108. {
            self.text(
                c,
                (left, top + 18.),
                &clip(title, width, 20),
                20,
                colors.ink,
            )?;
        }
        if h >= 136. {
            let subtitle = [artist, album]
                .into_iter()
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            let fallback = name
                .rsplit_once('.')
                .map(|(_, ext)| ext.to_uppercase())
                .unwrap_or_default();
            let subtitle = if subtitle.is_empty() {
                &fallback
            } else {
                &subtitle
            };
            self.text(
                c,
                (left, top + 48.),
                &clip(subtitle, width, 15),
                15,
                colors.dim,
            )?;
        }
        let row = (top + 102.).min(h - 49.);
        let play = FRect::new(left, row - 18., 36., 36.);
        self.hits.push((play, Action::Play));
        rounded(
            c,
            play,
            18.,
            if contains(play, self.mouse) {
                colors.ink
            } else {
                colors.accent
            },
        )?;
        if m.paused {
            for i in 0..12 {
                let len = (13. - i as f32).round();
                rect(
                    c,
                    FRect::new(left + 14. + i as f32, row - len / 2., 1., len),
                    colors.background,
                )?;
            }
        } else {
            for x in [left + 12., left + 20.] {
                rect(c, FRect::new(x, row - 7., 4., 14.), colors.background)?;
            }
        }
        let progress = if p.drag {
            self.seek_fraction(w)
        } else {
            (m.position as f64 / m.duration.max(1) as f64).min(1.)
        };
        let label = format!(
            "{} / {}",
            time((progress * m.duration as f64) as u64),
            time(m.duration)
        );
        if width > 48. + step(14) * label.len() as f32 {
            self.text(
                c,
                (w - 18. - step(14) * label.len() as f32, row),
                &label,
                14,
                colors.dim,
            )?;
        }
        let track = row + 36.;
        self.hits
            .push((FRect::new(left, track - 11., width, 22.), Action::Seek));
        let played = width * progress as f32;
        rect(c, FRect::new(left, track, width, 3.), colors.line)?;
        rect(c, FRect::new(left, track, played, 3.), colors.accent)?;
        rounded(
            c,
            FRect::new(left + played - 4., track - 3., 9., 9.),
            4.,
            colors.accent,
        )?;
        Ok(())
    }

    pub fn seek_fraction(&self, w: f32) -> f64 {
        let left = self.audio_left.unwrap_or(18.);
        fraction(self.mouse.0 - left + 18., w - left + 18.)
    }
}

impl Ui<'_> {
    pub(super) fn draw_document(
        &mut self,
        c: &mut WindowCanvas,
        doc: &crate::document::Document,
        name: &str,
        w: f32,
        h: f32,
    ) -> Result<()> {
        let colors = self.theme.colors;
        let label = if doc.loading() {
            "Загрузка…"
        } else {
            &doc.content.label
        };
        let label = clip(label, w * 0.42, 14);
        let x = w - 20. - step(14) * label.chars().count() as f32;
        rect(c, FRect::new(0., 0., w, 44.), colors.panel)?;
        self.text(c, (18., 22.), &clip(name, x - 36., 16), 16, colors.ink)?;
        self.text(c, (x, 22.), &label, 14, colors.accent)?;
        if let Some(texture) = &self.picture
            && doc.content.pages > 0
        {
            let q = texture.query();
            let ratio = ((w - 16.) / q.width as f32).min((h - 60.) / q.height as f32);
            let (dw, dh) = (q.width as f32 * ratio, q.height as f32 * ratio);
            c.copy(
                texture,
                None,
                FRect::new((w - dw) * 0.5, (h + 44. - dh) * 0.5, dw, dh),
            )?;
            return Ok(());
        }
        let count = crate::document::Document::rows(h as u32);
        for (i, (number, line)) in doc.lines.iter().skip(doc.scroll).take(count).enumerate() {
            let y = 68. + i as f32 * 22.;
            if let Some(number) = number {
                self.text(c, (12., y), &format!("{number:>5}"), 12, colors.dim)?;
            }
            self.text(c, (64., y), line, 15, colors.ink)?;
        }
        if doc.lines.len() > count {
            let range = h - 54.;
            let thumb = (range * count as f32 / doc.lines.len() as f32).max(16.);
            let top = 49. + (range - thumb) * doc.scroll as f32 / (doc.lines.len() - count) as f32;
            rounded(c, FRect::new(w - 9., top, 4., thumb), 2., colors.dim)?;
        }
        Ok(())
    }
}

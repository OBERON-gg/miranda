//! The overlay's drawing: the F1 menu, the F3 HUD, the FPS pill and the
//! advisor card, as the mockups lay them out. Code says what to draw in the
//! mockups' pixels ([`Ui`]); the card draws it over the picture in one pass
//! ([`pass::Pass`]): rounded boxes with their rims, letters and the logo,
//! blended. `scale` turns mockup pixels into the picture's (1 at 1080 lines).

pub(crate) mod atlas;
pub(crate) mod pass;
pub(crate) mod png;

pub(crate) use atlas::{Face, Picture};

/// A colour as the mockups give it: sRGB, straight alpha.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rgba(pub [f32; 4]);

/// `0xRRGGBB` at alpha `a`.
pub(crate) const fn hex(rgb: u32, a: f32) -> Rgba {
    Rgba([
        ((rgb >> 16) & 0xff) as f32 / 255.0,
        ((rgb >> 8) & 0xff) as f32 / 255.0,
        (rgb & 0xff) as f32 / 255.0,
        a,
    ])
}

impl Rgba {
    pub(crate) const CLEAR: Rgba = Rgba([0.0; 4]);

    /// The same colour at `a` times its alpha.
    pub(crate) fn fade(self, a: f32) -> Rgba {
        let [r, g, b, al] = self.0;
        Rgba([r, g, b, al * a])
    }

    fn premultiplied(self) -> [f32; 4] {
        let [r, g, b, a] = self.0;
        [r * a, g * a, b * a, a]
    }
}

/// The mockups' colours (Tailwind's `hud` theme there), the cyan the logo's.
pub(crate) mod colour {
    use super::{Rgba, hex};
    pub(crate) const BG: Rgba = hex(0x0B0F15, 0.95);
    pub(crate) const RAIL: Rgba = hex(0x0E141D, 1.0);
    pub(crate) const SURFACE: Rgba = hex(0x121822, 1.0);
    pub(crate) const SURFACE_HOVER: Rgba = hex(0x17202D, 1.0);
    pub(crate) const BORDER: Rgba = Rgba([1.0, 1.0, 1.0, 0.08]);
    pub(crate) const CYAN: Rgba = hex(0x2BC4DB, 1.0);
    pub(crate) const AMBER: Rgba = hex(0xF59E0B, 1.0);
    pub(crate) const EMERALD: Rgba = hex(0x10B981, 1.0);
    pub(crate) const TEXT: Rgba = hex(0xF1F5F9, 1.0);
    pub(crate) const MUTED: Rgba = hex(0x8A97A8, 1.0);
    pub(crate) const DIM: Rgba = hex(0x586476, 1.0);
}

/// One box, letter or picture for the pass: the shader's `Inst`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Inst {
    /// Picture pixels: left, top, right, bottom.
    pub rect: [f32; 4],
    /// Atlas texels: left, top, right, bottom.
    pub uv: [f32; 4],
    /// Premultiplied: a box's inside, or a letter's colour.
    pub fill: [f32; 4],
    /// Premultiplied: a box's rim.
    pub border: [f32; 4],
    /// Corner radii in picture pixels: top left, top right, bottom right, bottom left.
    pub radii: [f32; 4],
    /// Rim width in picture pixels; 0 a box, 1 from the atlas.
    pub params: [f32; 4],
}

const BOX: f32 = 0.0;
const TEXTURED: f32 = 1.0;

/// What one frame of the overlay draws.
pub(crate) struct Ui {
    pub atlas: atlas::Atlas,
    /// Picture pixels per mockup pixel.
    pub scale: f32,
    pub insts: Vec<Inst>,
}

impl Default for Ui {
    fn default() -> Self {
        Self::new()
    }
}

impl Ui {
    pub(crate) fn new() -> Ui {
        Ui { atlas: atlas::Atlas::new(), scale: 1.0, insts: Vec::new() }
    }

    /// Starts a frame for a picture `height` lines high, at the player's `nudge` (UI SCALE).
    pub(crate) fn begin(&mut self, height: u32, nudge: f32) {
        self.atlas.begin();
        self.insts.clear();
        self.scale = (height as f32 / 1080.0 * nudge).max(0.5);
    }

    /// Mockup pixels to the picture's, on whole pixels.
    fn px(&self, v: f32) -> f32 {
        (v * self.scale).round()
    }

    /// A filled box with rounded corners.
    pub(crate) fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, fill: Rgba) {
        self.framed(x, y, w, h, radius, fill, Rgba::CLEAR, 0.0);
    }

    /// A box with a rim `rim` mockup pixels wide (at least one picture pixel).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn framed(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, fill: Rgba, border: Rgba, rim: f32) {
        self.cornered(x, y, w, h, [radius; 4], fill, border, rim);
    }

    /// [`Ui::framed`] with a radius for each corner: top left, top right, bottom right, bottom left.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn cornered(&mut self, x: f32, y: f32, w: f32, h: f32, radii: [f32; 4], fill: Rgba, border: Rgba, rim: f32) {
        let (x0, y0) = (self.px(x), self.px(y));
        let (x1, y1) = (self.px(x + w), self.px(y + h));
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let rim = if rim > 0.0 { (rim * self.scale).round().max(1.0) } else { 0.0 };
        self.insts.push(Inst {
            rect: [x0, y0, x1, y1],
            uv: [0.0, 0.0, 1.0, 1.0],
            fill: fill.premultiplied(),
            border: border.premultiplied(),
            radii: radii.map(|r| r * self.scale),
            params: [rim, BOX, 0.0, 0.0],
        });
    }

    /// How wide `text` is in `face` at `size` mockup pixels, in mockup pixels.
    pub(crate) fn measure(&self, face: Face, size: f32, text: &str) -> f32 {
        self.measure_spaced(face, size, text, 0.0)
    }

    /// [`Ui::measure`] with `spacing` mockup pixels more after each letter (CSS's letter-spacing).
    pub(crate) fn measure_spaced(&self, face: Face, size: f32, text: &str, spacing: f32) -> f32 {
        let px = size * self.scale;
        let mut w = 0.0;
        let mut last = None;
        for c in text.chars() {
            if let Some(l) = last {
                w += self.atlas.kern(face, l, c, px);
            }
            w += self.atlas.advance(face, c, px) + spacing * self.scale;
            last = Some(c);
        }
        w / self.scale
    }

    /// `text` in `face` at `size` mockup pixels, its line's top at `y`;
    /// returns its width in mockup pixels.
    pub(crate) fn text(&mut self, face: Face, size: f32, x: f32, y: f32, colour: Rgba, text: &str) -> f32 {
        self.spaced(face, size, x, y, colour, text, 0.0)
    }

    /// [`Ui::text`] with `spacing` mockup pixels more after each letter.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn spaced(&mut self, face: Face, size: f32, x: f32, y: f32, colour: Rgba, text: &str, spacing: f32) -> f32 {
        let px = size * self.scale;
        let (ascent, _) = self.atlas.line(face, px);
        let baseline = (y * self.scale + ascent).round();
        let start = x * self.scale;
        let mut pen = start;
        let mut last = None;
        let fill = colour.premultiplied();
        for c in text.chars() {
            if let Some(l) = last {
                pen += self.atlas.kern(face, l, c, px);
            }
            last = Some(c);
            let Some(e) = self.atlas.letter(face, c, px) else { continue };
            let (w, h) = ((e.uv[2] - e.uv[0]) as f32, (e.uv[3] - e.uv[1]) as f32);
            if w > 0.0 {
                let left = pen.round() + e.xmin as f32;
                let top = baseline - e.ymin as f32 - h;
                self.insts.push(Inst {
                    rect: [left, top, left + w, top + h],
                    uv: e.uv.map(|v| v as f32),
                    fill,
                    border: [0.0; 4],
                    radii: [0.0; 4],
                    params: [0.0, TEXTURED, 0.0, 0.0],
                });
            }
            pen += e.advance + spacing * self.scale;
        }
        (pen - start) / self.scale
    }

    /// `text` with its right end at `right`; returns its width.
    pub(crate) fn text_right(&mut self, face: Face, size: f32, right: f32, y: f32, colour: Rgba, text: &str) -> f32 {
        let w = self.measure(face, size, text);
        self.text(face, size, right - w, y, colour, text)
    }

    /// The height of a line of `face` at `size`, in mockup pixels: ascent and descent.
    pub(crate) fn line_height(&self, face: Face, size: f32) -> f32 {
        let (a, d) = self.atlas.line(face, size * self.scale);
        (a + d) / self.scale
    }

    /// From a line's top to its baseline, in mockup pixels.
    pub(crate) fn ascent(&self, face: Face, size: f32) -> f32 {
        self.atlas.line(face, size * self.scale).0 / self.scale
    }

    /// The line's top for `face` at `size` centred in a box from `y`, `h` high (CSS's line-height).
    pub(crate) fn top_in(&self, face: Face, size: f32, y: f32, h: f32) -> f32 {
        y + (h - self.line_height(face, size)) / 2.0
    }

    /// The line's top that puts the baseline of `face` at `size` at `baseline`.
    pub(crate) fn top_for(&self, face: Face, size: f32, baseline: f32) -> f32 {
        baseline - self.ascent(face, size)
    }

    /// Moves what was added from `from` on by `dx`, `dy` mockup pixels (whole picture pixels).
    pub(crate) fn shift(&mut self, from: usize, dx: f32, dy: f32) {
        let (dx, dy) = (self.px(dx), self.px(dy));
        for i in &mut self.insts[from..] {
            i.rect[0] += dx;
            i.rect[2] += dx;
            i.rect[1] += dy;
            i.rect[3] += dy;
        }
    }

    /// Picture `p` `h` mockup pixels high with its top left at `x`, `y`; returns its width.
    pub(crate) fn picture(&mut self, p: Picture, x: f32, y: f32, h: f32) -> f32 {
        let height = self.px(h).max(1.0) as u32;
        let Some(e) = self.atlas.picture(p, height) else { return h * self.atlas.aspect(p) };
        let (x0, y0) = (self.px(x), self.px(y));
        let (w, hh) = ((e.uv[2] - e.uv[0]) as f32, (e.uv[3] - e.uv[1]) as f32);
        self.insts.push(Inst {
            rect: [x0, y0, x0 + w, y0 + hh],
            uv: e.uv.map(|v| v as f32),
            fill: [1.0; 4],
            border: [0.0; 4],
            radii: [0.0; 4],
            params: [0.0, TEXTURED, 0.0, 0.0],
        });
        w / self.scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_land_on_whole_picture_pixels() {
        let mut ui = Ui::new();
        ui.begin(2160, 1.0);
        assert_eq!(ui.scale, 2.0);
        ui.framed(10.25, 4.0, 380.0, 20.0, 12.0, colour::BG, colour::BORDER, 1.0);
        let i = ui.insts[0];
        assert_eq!(i.rect, [21.0, 8.0, 781.0, 48.0]);
        assert_eq!((i.radii, i.params[0]), ([24.0; 4], 2.0), "radius and rim scaled");
        // Premultiplied.
        assert!((i.fill[0] - colour::BG.0[0] * 0.95).abs() < 1e-6);
    }

    #[test]
    fn text_is_as_wide_as_measured_at_any_scale() {
        for height in [1080, 1440, 2160] {
            let mut ui = Ui::new();
            ui.begin(height, 1.0);
            let w = ui.measure(Face::Mono, 11.0, "142 fps");
            let drawn = ui.text(Face::Mono, 11.0, 0.0, 0.0, colour::TEXT, "142 fps");
            assert!((w - drawn).abs() < 1.0, "{height}: {w} vs {drawn}");
            assert_eq!(ui.insts.len(), 6, "one quad per letter, none for the space");
            // Every letter inside the line box, under its top.
            let line = ui.line_height(Face::Mono, 11.0) * ui.scale;
            assert!(ui.insts.iter().all(|i| i.rect[1] >= -1.0 && i.rect[3] <= line + 1.0), "{height}");
        }
    }

    #[test]
    fn the_wordmark_keeps_its_shape() {
        let mut ui = Ui::new();
        ui.begin(1080, 1.0);
        let w = ui.picture(Picture::Wordmark, 0.0, 0.0, 21.0);
        assert!((w - 21.0 * 449.0 / 96.0).abs() < 1.0, "{w}");
        assert!(w >= 96.0, "the logo guide's smallest wordmark: 96 px wide");
    }
}

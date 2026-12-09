//! The overlay's one texture: letters drawn by fontdue on first use at the
//! size asked, and the logo resampled to the height asked, packed in rows.
//! Premultiplied RGBA, so that the card's smoothing between texels is right;
//! a letter is white, coloured when drawn.

use std::collections::HashMap;

use super::png;

/// Texels on a side.
pub(crate) const SIZE: u32 = 1024;

/// The faces the overlay writes in: the mockups' Inter for words and
/// JetBrains Mono for numbers, each in two weights (`assets/overlay/`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Face {
    Sans,
    SansSemi,
    Mono,
    MonoBold,
}

/// The logo files (`assets/overlay/`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Picture {
    Wordmark,
    Symbol,
}

/// Where something lies in the texture, and how a letter sits on its line.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Entry {
    /// Texels: left, top, right, bottom.
    pub uv: [u32; 4],
    /// From the pen to the bitmap's left edge, and from the baseline up to its bottom edge.
    pub xmin: i32,
    pub ymin: i32,
    pub advance: f32,
}

pub(crate) struct Atlas {
    fonts: [fontdue::Font; 4],
    pictures: [png::Image; 2],
    /// Premultiplied RGBA, `SIZE` by `SIZE`.
    pub texels: Vec<u8>,
    /// Bumped whenever `texels` change: the pass uploads them again.
    pub generation: u64,
    letters: HashMap<(Face, char, u32), Entry>,
    resized: HashMap<(Picture, u32), Entry>,
    /// The packing row: its left end, top and height.
    shelf: (u32, u32, u32),
    /// It ran out of room this frame; emptied at the next.
    full: bool,
}

fn font(bytes: &'static [u8]) -> fontdue::Font {
    fontdue::Font::from_bytes(bytes, fontdue::FontSettings::default()).expect("a shipped font")
}

impl Atlas {
    pub(crate) fn new() -> Atlas {
        let picture = |bytes: &[u8]| png::decode(bytes).expect("a shipped logo");
        Atlas {
            fonts: [
                font(include_bytes!("../../../assets/overlay/Inter-Medium.ttf")),
                font(include_bytes!("../../../assets/overlay/Inter-SemiBold.ttf")),
                font(include_bytes!("../../../assets/overlay/JetBrainsMono-Medium.ttf")),
                font(include_bytes!("../../../assets/overlay/JetBrainsMono-Bold.ttf")),
            ],
            pictures: [
                picture(include_bytes!("../../../assets/overlay/miranda-wordmark-on-dark.png")),
                picture(include_bytes!("../../../assets/overlay/miranda-symbol-cyan.png")),
            ],
            texels: vec![0; (SIZE * SIZE * 4) as usize],
            generation: 1,
            letters: HashMap::new(),
            resized: HashMap::new(),
            // One clear texel at the top left: a shape's UV points there.
            shelf: (2, 0, 2),
            full: false,
        }
    }

    fn face(&self, face: Face) -> &fontdue::Font {
        &self.fonts[face as usize]
    }

    /// It ran out of room since the last [`Atlas::begin`]: what was drawn misses letters.
    pub(crate) fn full(&self) -> bool {
        self.full
    }

    /// At the start of a frame: if it ran out of room, starts again empty.
    pub(crate) fn begin(&mut self) {
        if self.full {
            tracing::info!(letters = self.letters.len(), pictures = self.resized.len(), "overlay atlas full: emptied");
            self.letters.clear();
            self.resized.clear();
            self.texels.fill(0);
            self.shelf = (2, 0, 2);
            self.full = false;
            self.generation += 1;
        }
    }

    /// Room for `w` by `h` texels with a clear texel around, or `None` (until the next frame).
    fn place(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let (mut x, mut y, mut row) = self.shelf;
        if x + w + 1 > SIZE {
            (x, y, row) = (0, y + row + 1, 0);
        }
        if y + h + 1 > SIZE || w + 1 > SIZE {
            self.full = true;
            return None;
        }
        self.shelf = (x + w + 1, y, row.max(h));
        Some((x, y))
    }

    /// Size in the key: quarter pixels.
    fn key(px: f32) -> u32 {
        (px * 4.0).round().max(1.0) as u32
    }

    /// The letter `c` of `face` at `px` pixels, drawn now if it is not there yet.
    pub(crate) fn letter(&mut self, face: Face, c: char, px: f32) -> Option<Entry> {
        let key = (face, c, Self::key(px));
        if let Some(e) = self.letters.get(&key) {
            return Some(*e);
        }
        let px = key.2 as f32 / 4.0;
        let (m, coverage) = self.face(face).rasterize(c, px);
        let (w, h) = (m.width as u32, m.height as u32);
        let (x, y) = if w == 0 || h == 0 { (0, 0) } else { self.place(w, h)? };
        for row in 0..h {
            for col in 0..w {
                let a = coverage[(row * w + col) as usize];
                let at = (((y + row) * SIZE + x + col) * 4) as usize;
                self.texels[at..at + 4].copy_from_slice(&[a, a, a, a]);
            }
        }
        let e = Entry { uv: [x, y, x + w, y + h], xmin: m.xmin, ymin: m.ymin, advance: m.advance_width };
        self.letters.insert(key, e);
        self.generation += 1;
        Some(e)
    }

    /// From the top of a line of `face` at `px` to its baseline, and from the baseline down.
    pub(crate) fn line(&self, face: Face, px: f32) -> (f32, f32) {
        self.face(face).horizontal_line_metrics(px).map_or((px * 0.8, px * 0.2), |l| (l.ascent, -l.descent))
    }

    pub(crate) fn kern(&self, face: Face, left: char, right: char, px: f32) -> f32 {
        self.face(face).horizontal_kern(left, right, px).unwrap_or(0.0)
    }

    /// The advance of `c` without drawing it.
    pub(crate) fn advance(&self, face: Face, c: char, px: f32) -> f32 {
        self.face(face).metrics(c, Self::key(px) as f32 / 4.0).advance_width
    }

    /// Width over height of a picture.
    pub(crate) fn aspect(&self, p: Picture) -> f32 {
        let img = &self.pictures[p as usize];
        img.width as f32 / img.height as f32
    }

    /// Picture `p` resampled to `height` texels (an area average), placed now if it is not there yet.
    pub(crate) fn picture(&mut self, p: Picture, height: u32) -> Option<Entry> {
        let height = height.clamp(1, 512);
        if let Some(e) = self.resized.get(&(p, height)) {
            return Some(*e);
        }
        let img = &self.pictures[p as usize];
        let width = ((img.width as f32 * height as f32 / img.height as f32).round() as u32).max(1);
        let (sw, sh) = (img.width as f32 / width as f32, img.height as f32 / height as f32);
        let mut out = vec![0f32; (width * height * 4) as usize];
        for oy in 0..height {
            for ox in 0..width {
                let (x0, x1) = (ox as f32 * sw, (ox + 1) as f32 * sw);
                let (y0, y1) = (oy as f32 * sh, (oy + 1) as f32 * sh);
                let mut sum = [0f32; 4];
                let mut weight = 0.0;
                for sy in y0.floor() as u32..(y1.ceil() as u32).min(img.height) {
                    let wy = (y1.min(sy as f32 + 1.0) - y0.max(sy as f32)).max(0.0);
                    for sx in x0.floor() as u32..(x1.ceil() as u32).min(img.width) {
                        let wx = (x1.min(sx as f32 + 1.0) - x0.max(sx as f32)).max(0.0);
                        let px = &img.rgba[((sy * img.width + sx) * 4) as usize..][..4];
                        let a = f32::from(px[3]) / 255.0;
                        let w = wx * wy;
                        for i in 0..3 {
                            sum[i] += f32::from(px[i]) / 255.0 * a * w;
                        }
                        sum[3] += a * w;
                        weight += w;
                    }
                }
                let at = ((oy * width + ox) * 4) as usize;
                for i in 0..4 {
                    out[at + i] = sum[i] / weight.max(1e-6);
                }
            }
        }
        let (x, y) = self.place(width, height)?;
        for row in 0..height {
            for col in 0..width {
                let from = ((row * width + col) * 4) as usize;
                let at = (((y + row) * SIZE + x + col) * 4) as usize;
                for i in 0..4 {
                    self.texels[at + i] = (out[from + i] * 255.0).round() as u8;
                }
            }
        }
        let e = Entry { uv: [x, y, x + width, y + height], xmin: 0, ymin: 0, advance: width as f32 };
        self.resized.insert((p, height), e);
        self.generation += 1;
        Some(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_letter_is_drawn_once_and_found_again() {
        let mut a = Atlas::new();
        let g0 = a.generation;
        let e = a.letter(Face::Sans, 'M', 16.0).expect("room");
        assert!(e.uv[2] > e.uv[0] && e.uv[3] > e.uv[1], "a bitmap");
        assert!(e.advance > 8.0);
        let g1 = a.generation;
        assert!(g1 > g0);
        a.letter(Face::Sans, 'M', 16.0).expect("found");
        assert_eq!(a.generation, g1, "not drawn again");
        // Some texel of it is covered, white and premultiplied.
        let covered = (e.uv[1]..e.uv[3]).any(|y| {
            (e.uv[0]..e.uv[2]).any(|x| {
                let t = &a.texels[((y * SIZE + x) * 4) as usize..][..4];
                t[3] > 200 && t[0] == t[3]
            })
        });
        assert!(covered);
    }

    #[test]
    fn a_space_takes_no_room_but_moves_the_pen() {
        let mut a = Atlas::new();
        let e = a.letter(Face::Mono, ' ', 12.0).expect("room");
        assert_eq!(e.uv[0], e.uv[2]);
        assert!(e.advance > 5.0);
        // A monospaced face: every digit as wide.
        let w: Vec<f32> = ('0'..='9').map(|c| a.advance(Face::Mono, c, 12.0)).collect();
        assert!(w.iter().all(|&x| (x - w[0]).abs() < 1e-3), "{w:?}");
    }

    #[test]
    fn the_logo_is_resampled_to_the_height_asked() {
        let mut a = Atlas::new();
        let e = a.picture(Picture::Wordmark, 21).expect("room");
        assert_eq!(e.uv[3] - e.uv[1], 21);
        assert_eq!(e.uv[2] - e.uv[0], (449.0f32 * 21.0 / 96.0).round() as u32);
    }

    #[test]
    fn when_full_it_starts_again_at_the_next_frame() {
        let mut a = Atlas::new();
        let mut placed = 0;
        while a.place(100, 100).is_some() {
            placed += 1;
        }
        assert!(placed >= 81, "{placed}");
        assert!(a.letter(Face::Sans, 'Q', 30.0).is_none(), "no room this frame");
        a.begin();
        assert!(a.letter(Face::Sans, 'Q', 30.0).is_some(), "room again");
    }
}

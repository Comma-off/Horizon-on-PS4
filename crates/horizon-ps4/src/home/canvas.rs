//! Draws the launcher's pages into memory, as the graphics driver isn't running yet: shapes by
//! their distance from each pixel, and text.

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};

pub const WIDTH: usize = 1920;
pub const HEIGHT: usize = 1080;

/// `0xrrggbb`.
pub type Colour = u32;

#[derive(Clone, Copy)]
pub enum Face {
    Regular,
    Medium,
    SemiBold,
    Mono,
}

pub struct Canvas {
    /// `0x80rrggbb`, rows from the top: the PS4's display format.
    pub pixels: Vec<u32>,
    faces: [FontRef<'static>; 4],
}

fn mix(from: u32, to: u32, share: f32) -> u32 {
    let part = |shift: u32| {
        let (a, b) = ((from >> shift & 255) as f32, (to >> shift & 255) as f32);
        ((a + (b - a) * share).round() as u32) << shift
    };
    0x8000_0000 | part(16) | part(8) | part(0)
}

impl Default for Canvas {
    fn default() -> Self {
        use horizon_theme::fonts::{GEIST_MEDIUM, GEIST_MONO, GEIST_REGULAR, GEIST_SEMIBOLD};
        Self {
            pixels: vec![0x8000_0000; WIDTH * HEIGHT],
            faces: [GEIST_REGULAR, GEIST_MEDIUM, GEIST_SEMIBOLD, GEIST_MONO]
                .map(|file| FontRef::try_from_slice(file).expect("a bundled font")),
        }
    }
}

impl Canvas {
    fn blend(&mut self, x: i32, y: i32, colour: Colour, share: f32) {
        if share > 0.0 && (0..WIDTH as i32).contains(&x) && (0..HEIGHT as i32).contains(&y) {
            let pixel = &mut self.pixels[y as usize * WIDTH + x as usize];
            *pixel = mix(*pixel, colour, share.min(1.0));
        }
    }

    /// Fills the whole picture, from the top's colour to the bottom's.
    pub fn gradient(&mut self, top: Colour, bottom: Colour) {
        for (y, row) in self.pixels.chunks_exact_mut(WIDTH).enumerate() {
            row.fill(mix(top, bottom, y as f32 / (HEIGHT - 1) as f32));
        }
    }

    /// Fills where `distance`, from a pixel's centre to the shape's edge, is below zero.
    fn shape(&mut self, [x, y, w, h]: [f32; 4], colour: Colour, distance: impl Fn(f32, f32) -> f32) {
        for py in (y.floor() as i32 - 1)..=((y + h).ceil() as i32) {
            for px in (x.floor() as i32 - 1)..=((x + w).ceil() as i32) {
                let d = distance(px as f32 + 0.5, py as f32 + 0.5);
                self.blend(px, py, colour, (0.5 - d).clamp(0.0, 1.0));
            }
        }
    }

    pub fn rect(&mut self, [x, y, w, h]: [f32; 4], radius: f32, colour: Colour) {
        self.shape([x, y, w, h], colour, |px, py| {
            let dx = (px - x - w / 2.0).abs() - w / 2.0 + radius;
            let dy = (py - y - h / 2.0).abs() - h / 2.0 + radius;
            dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
        });
    }

    /// The pad's Circle.
    pub fn circle_button(&mut self, x: f32, y: f32, size: f32, colour: Colour) {
        let r = size / 2.0;
        self.shape([x, y, size, size], colour, |px, py| {
            ((px - x - r).hypot(py - y - r) - r + 2.0).abs() - 2.0
        });
    }

    /// The pad's Cross.
    pub fn cross_button(&mut self, x: f32, y: f32, size: f32, colour: Colour) {
        let r = size / 2.0;
        self.shape([x, y, size, size], colour, |px, py| {
            let (dx, dy) = ((px - x - r).abs(), (py - y - r).abs());
            let along = ((dx + dy) / 2.0).min(r - 2.0);
            (dx - along).hypot(dy - along) - 2.0
        });
    }

    pub fn text_width(&self, face: Face, size: f32, text: &str) -> f32 {
        let font = self.faces[face as usize].as_scaled(PxScale::from(size));
        let mut last = None;
        text.chars().map(|c| font.glyph_id(c)).fold(0.0, |x, id| {
            let kern = last.replace(id).map_or(0.0, |last| font.kern(last, id));
            x + kern + font.h_advance(id)
        })
    }

    /// Draws one line with its baseline at `y`, and gives where it ends.
    pub fn text(&mut self, face: Face, size: f32, x: f32, y: f32, colour: Colour, text: &str) -> f32 {
        let font = self.faces[face as usize].clone();
        let font = font.as_scaled(PxScale::from(size));
        let (mut x, mut last) = (x, None);
        for c in text.chars() {
            let id = font.glyph_id(c);
            x += last.replace(id).map_or(0.0, |last| font.kern(last, id));
            let glyph = id.with_scale_and_position(size, point(x, y));
            if let Some(outline) = font.outline_glyph(glyph) {
                let from = outline.px_bounds().min;
                outline.draw(|gx, gy, share| {
                    self.blend(from.x as i32 + gx as i32, from.y as i32 + gy as i32, colour, share);
                });
            }
            x += font.h_advance(id);
        }
        x
    }

    /// [`Canvas::text`], cut off with dots where it is wider than `most`.
    #[allow(clippy::too_many_arguments)]
    pub fn text_within(
        &mut self,
        face: Face,
        size: f32,
        x: f32,
        y: f32,
        most: f32,
        colour: Colour,
        text: &str,
    ) -> f32 {
        if self.text_width(face, size, text) <= most {
            return self.text(face, size, x, y, colour, text);
        }
        let mut kept = text.to_owned();
        while kept.pop().is_some() {
            let short = format!("{}…", kept.trim_end());
            if self.text_width(face, size, &short) <= most {
                return self.text(face, size, x, y, colour, &short);
            }
        }
        x
    }

    /// `text` in lines no wider than `most`.
    pub fn wrapped(&self, face: Face, size: f32, most: f32, text: &str) -> Vec<String> {
        let mut lines = vec![String::new()];
        for word in text.split_whitespace() {
            let line = lines.last_mut().expect("never empty");
            let longer = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if line.is_empty() || self.text_width(face, size, &longer) <= most {
                *line = longer;
            } else {
                lines.push(word.to_owned());
            }
        }
        lines
    }
}

//! Typed words as drawn outlines, so they look the same everywhere, Romanian letters included,
//! without putting a font in the file.

use std::sync::OnceLock;

use ttf_parser::{Face, OutlineBuilder};

use crate::geom::{Affine, Point};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Hand {
    #[default]
    Print,
    /// Like written by hand, for signing.
    Script,
}

struct Font(Option<Face<'static>>);

fn font(hand: Hand) -> &'static Font {
    static ALL: [OnceLock<Font>; 2] = [const { OnceLock::new() }; 2];
    ALL[hand as usize].get_or_init(|| {
        let dir = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts");
        let names: &[&str] = match hand {
            Hand::Print => &["segoeui.ttf", "arial.ttf"],
            Hand::Script => &["segoesc.ttf", "Inkfree.ttf", "segoeui.ttf"],
        };
        Font(names.iter().find_map(|n| {
            let bytes: &'static [u8] = Box::leak(std::fs::read(dir.join(n)).ok()?.into_boxed_slice());
            Face::parse(bytes, 0).ok()
        }))
    })
}

#[derive(Clone, Copy, Debug)]
pub enum Step {
    Move(Point),
    Line(Point),
    Curve(Point, Point, Point),
    Close,
}

struct Pen<'a> {
    out: &'a mut Vec<Step>,
    to: Affine,
    at: Point,
}

impl Pen<'_> {
    fn p(&self, x: f32, y: f32) -> Point {
        self.to * Point::new(x.into(), y.into())
    }
}

impl OutlineBuilder for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = self.p(x, y);
        self.out.push(Step::Move(self.at));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.at = self.p(x, y);
        self.out.push(Step::Line(self.at));
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (c, end) = (self.p(x1, y1), self.p(x, y));
        self.out.push(Step::Curve(self.at.lerp(c, 2. / 3.), end.lerp(c, 2. / 3.), end));
        self.at = end;
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.at = self.p(x, y);
        self.out.push(Step::Curve(self.p(x1, y1), self.p(x2, y2), self.at));
    }
    fn close(&mut self) {
        self.out.push(Step::Close);
    }
}

pub const LINE: f64 = 1.35;

/// Walks over the letters: the font, the letter in it, where it begins and how wide it is.
fn walk(text: &str, size: f64, hand: Hand, mut each: impl FnMut(&Face<'static>, ttf_parser::GlyphId, f64, f64, f64)) -> (f64, f64) {
    let (mut wide, mut lines) = (0f64, 0);
    for (n, line) in text.split('\n').enumerate() {
        let (mut x, y) = (0., -(n as f64 * LINE + 1.05) * size);
        for c in line.chars() {
            let c = if c == '\t' { ' ' } else { c };
            let found = [hand, Hand::Print].iter().find_map(|h| font(*h).0.as_ref().and_then(|f| Some((f, f.glyph_index(c)?))));
            let Some((f, g)) = found else { continue };
            let k = size / f64::from(f.units_per_em());
            let step = f64::from(f.glyph_hor_advance(g).unwrap_or(0)) * k;
            each(f, g, x, y, k);
            x += step;
        }
        wide = wide.max(x);
        lines = n + 1;
    }
    (wide, lines as f64 * LINE * size)
}

/// How wide and tall the words are.
pub fn size(text: &str, size: f64, hand: Hand) -> (f64, f64) {
    walk(text, size, hand, |_, _, _, _, _| {})
}

/// The outlines, beginning at 0, 0 and going down.
pub fn outlines(text: &str, size: f64, hand: Hand) -> Vec<Step> {
    let mut out = vec![];
    walk(text, size, hand, |f, g, x, y, k| {
        f.outline_glyph(g, &mut Pen { out: &mut out, to: Affine::new([k, 0., 0., k, x, y]), at: Point::ZERO });
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn romanian_letters_have_outlines() {
        for h in [Hand::Print, Hand::Script] {
            for c in ["ă", "â", "î", "ș", "ț", "Ș"] {
                assert!(outlines(c, 12., h).len() > 4, "{c}");
            }
        }
        let (w, h) = size("Ana\nare mere", 10., Hand::Print);
        assert!(w > 30. && w < 60. && (h - 27.).abs() < 0.01);
    }
}

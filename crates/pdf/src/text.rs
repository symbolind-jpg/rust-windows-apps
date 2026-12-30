//! The letters on a page: where each is, what is chosen between two of them, what is found.

use std::ops::Range;

use hayro_interpret::font::GlyphRun;
use hayro_interpret::hayro_cmap::BfString;
use hayro_interpret::hayro_syntax::Pdf;
use hayro_interpret::hayro_syntax::page::Page;
use hayro_interpret::{BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterCache, InterpreterSettings, SoftMask, interpret_page};
use hayro_interpret::kurbo::BezPath;

use crate::geom::{Affine, Point, Quad, Rect, around};

/// A letter; the spaces and line ends put in between have no place of their own.
#[derive(Clone)]
pub struct Letter {
    pub c: char,
    pub at: Option<Quad>,
    pub line: u32,
}

#[derive(Default)]
pub struct Text(pub Vec<Letter>);

#[derive(Default)]
struct Reader {
    out: Vec<Letter>,
    line: u32,
    /// Where the last letter began and ended, and how tall it was.
    last: Option<(Point, Point, f64)>,
}

impl Reader {
    fn letter(&mut self, text: &str, begin: Point, end: Point, up: Point) {
        let size = (up - begin).hypot();
        if !size.is_finite() || size < 0.1 || !begin.is_finite() || !end.is_finite() {
            return;
        }
        if let Some((b, e, s)) = self.last {
            // The same letter again in the same place only makes it look bold.
            if (begin - b).hypot() < size * 0.08 && self.out.last().is_some_and(|l| text.ends_with(l.c)) {
                return;
            }
            let along = end - begin;
            let along = if along.hypot() < 1e-6 { up - begin } else { along };
            let d = along / along.hypot();
            let gap = begin - e;
            let (right, down) = (gap.dot(d), gap.cross(d).abs());
            if down > s.max(size) * 0.6 || right < -size * 2. {
                self.line += 1;
                self.out.push(Letter { c: '\n', at: None, line: self.line });
            } else if right > size * 0.18 && !text.starts_with(' ') && self.out.last().is_some_and(|l| l.c != ' ') {
                self.out.push(Letter { c: ' ', at: None, line: self.line });
            }
        }
        let (n, tall) = (text.chars().count().max(1) as f64, up - begin);
        for (i, c) in text.chars().enumerate() {
            let c = if c.is_whitespace() || c == '\u{a0}' { ' ' } else { c };
            if c.is_control() || c == '\u{fffd}' {
                continue;
            }
            let (a, b) = (begin.lerp(end, i as f64 / n), begin.lerp(end, (i + 1) as f64 / n));
            let (low, high) = (tall * -0.22, tall * 0.88);
            self.out.push(Letter { c, at: Some([a + low, b + low, b + high, a + high]), line: self.line });
        }
        self.last = Some((begin, end, size));
    }
}

impl Device<'_> for Reader {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'_>>, _: BlendMode, _: bool, _: bool) {}
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, '_>, props: DrawProps<'_>, _: &DrawMode) {
        for g in run.glyphs() {
            let text = match g.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(s)) => s,
                None => continue,
            };
            let at = props.transform * g.transform();
            let wide = f64::from(match &**g {
                hayro_interpret::font::Glyph::Outline(o) => o.advance_width(),
                hayro_interpret::font::Glyph::Type3(t) => t.advance_width(),
            }
            .unwrap_or(500.));
            self.letter(&text, at * Point::ZERO, at * Point::new(wide, 0.), at * Point::new(0., 1000.));
        }
    }
    fn draw_image(&mut self, _: Image<'_, '_>, _: ImageDrawProps<'_>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

fn plain(c: char) -> Option<char> {
    Some(match c.to_lowercase().next()? {
        'ă' | 'â' | 'á' | 'à' | 'ä' | 'ã' | 'å' => 'a',
        'î' | 'í' | 'ì' | 'ï' => 'i',
        'ș' | 'ş' | 'š' => 's',
        'ț' | 'ţ' => 't',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ő' => 'o',
        'ú' | 'ù' | 'û' | 'ü' | 'ű' => 'u',
        'ç' => 'c',
        'ñ' => 'n',
        '’' | '‘' => '\'',
        '„' | '”' | '“' => '"',
        '–' | '—' | '‑' => '-',
        // A mark that stands on the letter before, and the hyphen of a broken word.
        '\u{300}'..='\u{36f}' | '\u{ad}' => return None,
        c => c,
    })
}

/// Ready to be searched for: small letters without marks, one space at most.
pub fn needle(what: &str) -> Vec<char> {
    let mut out: Vec<char> = vec![];
    for c in what.trim().chars().filter_map(plain) {
        let c = if c.is_whitespace() { ' ' } else { c };
        if c != ' ' || out.last() != Some(&' ') {
            out.push(c);
        }
    }
    out
}

impl Text {
    pub fn read(pdf: &Pdf, page: &Page<'_>) -> Self {
        let mut r = Reader::default();
        let cache = InterpreterCache::new();
        let mut cx = Context::new(Affine::IDENTITY, hayro_interpret::kurbo::Rect::new(0., 0., 1., 1.), &cache, pdf.xref(), InterpreterSettings::default());
        interpret_page(page, &mut cx, &mut r);
        Self(r.out)
    }

    /// From words read off a picture, with `to` taking the picture's points to the page's.
    pub fn from_words(lines: &[Vec<comun::words::Word>], to: Affine) -> Self {
        let mut out = vec![];
        for (n, l) in lines.iter().enumerate() {
            let line = n as u32;
            if n > 0 {
                out.push(Letter { c: '\n', at: None, line });
            }
            for (i, (text, [x, y, w, h])) in l.iter().enumerate() {
                if i > 0 {
                    out.push(Letter { c: ' ', at: None, line });
                }
                let (x, y, h) = (f64::from(*x), f64::from(*y), f64::from(*h));
                let step = f64::from(*w) / text.chars().count().max(1) as f64;
                for (k, c) in text.chars().enumerate() {
                    let (a, b) = (x + step * k as f64, x + step * (k + 1) as f64);
                    out.push(Letter { c, at: Some([(a, y + h), (b, y + h), (b, y), (a, y)].map(|p| to * Point::from(p))), line });
                }
            }
        }
        Self(out)
    }

    pub fn is_empty(&self) -> bool {
        !self.0.iter().any(|l| l.at.is_some() && l.c != ' ')
    }

    /// The letter under a point.
    pub fn under(&self, p: Point) -> Option<usize> {
        self.0.iter().position(|l| l.at.is_some_and(|q| near(&q, p).0 <= 0.))
    }

    /// The place between two letters nearest to a point.
    pub fn place(&self, p: Point) -> usize {
        let mut best = (f64::MAX, 0);
        for (i, l) in self.0.iter().enumerate() {
            if let Some(q) = l.at {
                let (far, along) = near(&q, p);
                if far < best.0 {
                    best = (far, if along > 0.5 { i + 1 } else { i });
                }
            }
        }
        best.1
    }

    pub fn word(&self, at: usize) -> Range<usize> {
        let part = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
        self.stretch(at, |a, b| part(a.c) && part(b.c))
    }
    pub fn line(&self, at: usize) -> Range<usize> {
        self.stretch(at, |a, b| a.line == b.line && a.c != '\n' && b.c != '\n')
    }
    fn stretch(&self, at: usize, together: impl Fn(&Letter, &Letter) -> bool) -> Range<usize> {
        if self.0.is_empty() {
            return 0..0;
        }
        let at = at.min(self.0.len() - 1);
        let (mut a, mut b) = (at, at + 1);
        while a > 0 && together(&self.0[a - 1], &self.0[a]) {
            a -= 1;
        }
        while b < self.0.len() && together(&self.0[b - 1], &self.0[b]) {
            b += 1;
        }
        a..b
    }

    pub fn string(&self, r: Range<usize>) -> String {
        self.0[r.start.min(self.0.len())..r.end.min(self.0.len())].iter().map(|l| l.c).collect()
    }

    /// The letters chosen as strips, one for each line.
    pub fn strips(&self, r: Range<usize>) -> Vec<Quad> {
        let mut out: Vec<(u32, Quad)> = vec![];
        for l in &self.0[r.start.min(self.0.len())..r.end.min(self.0.len())] {
            let Some(q) = l.at else { continue };
            match out.last_mut().filter(|(n, s)| *n == l.line && close(s, &q)) {
                Some((_, s)) => (s[1], s[2]) = (q[1], q[2]),
                None => out.push((l.line, q)),
            }
        }
        out.into_iter().map(|s| s.1).collect()
    }

    pub fn find(&self, needle: &[char]) -> Vec<Range<usize>> {
        let mut hay: Vec<(char, usize)> = vec![];
        for (i, l) in self.0.iter().enumerate() {
            if let Some(c) = plain(l.c) {
                let c = if c.is_whitespace() { ' ' } else { c };
                if c != ' ' || hay.last().is_some_and(|h| h.0 != ' ') {
                    hay.push((c, i));
                }
            }
        }
        let mut out = vec![];
        let mut i = 0;
        while !needle.is_empty() && i + needle.len() <= hay.len() {
            if hay[i..].iter().zip(needle).all(|(h, n)| h.0 == *n) {
                out.push(hay[i].1..hay[i + needle.len() - 1].1 + 1);
                i += needle.len();
            } else {
                i += 1;
            }
        }
        out
    }

    #[cfg(test)]
    pub fn all(&self) -> String {
        self.string(0..self.0.len())
    }
}

/// How far a point is from a letter, more so up and down than along; and how far along it is.
fn near(q: &Quad, p: Point) -> (f64, f64) {
    let (wide, tall) = (q[1] - q[0], q[3] - q[0]);
    let (w, h) = (wide.hypot().max(1e-6), tall.hypot().max(1e-6));
    let d = p - q[0];
    let (x, y) = (d.dot(wide) / w, d.dot(tall) / h);
    let out = |v: f64, most: f64| (-v).max(v - most).max(0.);
    (out(x, w) + out(y, h) * 6., x / w)
}

/// Strips of one line join unless a wide empty place is between them, as between two columns.
fn close(a: &Quad, b: &Quad) -> bool {
    (b[0] - a[1]).hypot() < (a[3] - a[0]).hypot() * 4.
}

pub fn frame(strips: &[Quad]) -> Option<Rect> {
    around(strips.iter().flatten().copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(lines: &[&str]) -> Text {
        let mut r = Reader::default();
        for (n, l) in lines.iter().enumerate() {
            let y = 700. - 14. * n as f64;
            for (i, c) in l.chars().enumerate() {
                let x = 50. + 6. * i as f64;
                // Files often leave spaces out and only move along.
                if c != ' ' {
                    r.letter(&c.to_string(), Point::new(x, y), Point::new(x + 6., y), Point::new(x, y + 10.));
                }
            }
        }
        Text(r.out)
    }

    #[test]
    fn words_and_lines_come_out_as_read() {
        let t = typed(&["Ană are mere", "și pere"]);
        assert_eq!(t.all(), "Ană are mere\nși pere");
        let at = t.under(Point::new(50. + 6. * 5.5, 702.)).unwrap();
        assert_eq!(t.string(t.word(at)), "are");
        assert_eq!(t.string(t.line(at)), "Ană are mere");
        let (a, b) = (t.place(Point::new(10., 702.)), t.place(Point::new(500., 688.)));
        assert_eq!(t.string(a..b), t.all());
        assert_eq!(t.strips(a..b).len(), 2);
    }

    #[test]
    fn found_without_minding_marks_or_line_ends() {
        let t = typed(&["Ană are mere", "și pere"]);
        let one = t.find(&needle("  MERE  si "));
        assert_eq!(one.iter().cloned().map(|r| t.string(r)).collect::<Vec<_>>(), ["mere\nși"]);
        assert_eq!(t.find(&needle("ere")).len(), 2);
        assert!(t.find(&needle("")).is_empty() && t.find(&needle("prune")).is_empty());
    }
}

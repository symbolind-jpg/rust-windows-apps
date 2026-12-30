//! What is drawn over a picture. On screen it is GPUI's shapes; in the file, the same shapes as an
//! SVG drawn once at the picture's own size.

use std::fmt::Write as _;

use gpui::{Bounds, PathBuilder, Pixels, Point, SvgRenderer, Window, point, px};
use smooth_platform::image::Pixels as Picture;

/// In the picture's own pixels.
pub type Spot = (f32, f32);

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Pen(Vec<Spot>),
    Marker(Vec<Spot>),
    Arrow(Spot, Spot),
    Frame(Spot, Spot),
    /// The top left corner, the words and the height of the letters.
    Words(Spot, String, f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub shape: Shape,
    pub color: u32,
    pub width: f32,
}

pub const FONT: &str = "Segoe UI";
/// Segoe UI's line, and where the letters stand in it, for letters of height 1.
pub const LINE: f32 = 1.33;
const BASE: f32 = 1.079;
const MARKER_ALPHA: f32 = 0.42;

/// The three corners of an arrow's head, and where its line stops.
fn head(a: Spot, b: Spot, width: f32) -> Option<([Spot; 3], Spot)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy);
    if len < 1. {
        return None;
    }
    let (ux, uy) = (dx / len, dy / len);
    let long = (width * 4.6).min(len);
    let half = long * 0.52;
    let (cx, cy) = (b.0 - ux * long, b.1 - uy * long);
    Some(([b, (cx - uy * half, cy + ux * half), (cx + uy * half, cy - ux * half)], (b.0 - ux * long * 0.8, b.1 - uy * long * 0.8)))
}

impl Shape {
    /// Too small to have been meant.
    pub fn is_nothing(&self) -> bool {
        match self {
            Self::Pen(p) | Self::Marker(p) => p.is_empty(),
            Self::Arrow(a, b) | Self::Frame(a, b) => (a.0 - b.0).abs().max((a.1 - b.1).abs()) < 4.,
            Self::Words(_, t, _) => t.trim().is_empty(),
        }
    }

    /// The same shape after the picture lost `x` on the left and `y` at the top.
    pub fn moved(&self, x: f32, y: f32) -> Self {
        let m = |p: &Spot| (p.0 - x, p.1 - y);
        match self {
            Self::Pen(p) => Self::Pen(p.iter().map(m).collect()),
            Self::Marker(p) => Self::Marker(p.iter().map(m).collect()),
            Self::Arrow(a, b) => Self::Arrow(m(a), m(b)),
            Self::Frame(a, b) => Self::Frame(m(a), m(b)),
            Self::Words(a, t, s) => Self::Words(m(a), t.clone(), *s),
        }
    }
}

impl Mark {
    /// Draws it in the window; words are the caller's, as elements.
    pub fn paint(&self, origin: Point<Pixels>, scale: f32, window: &mut Window) {
        let at = |s: Spot| point(origin.x + px(s.0 * scale), origin.y + px(s.1 * scale));
        let width = px((self.width * scale).max(1.));
        let color = gpui::rgb(self.color);
        let mut draw = |b: PathBuilder, alpha: f32| {
            if let Ok(p) = b.build() {
                window.paint_path(p, gpui::Rgba { a: alpha, ..color });
            }
        };
        match &self.shape {
            Shape::Pen(p) | Shape::Marker(p) => {
                let marker = matches!(self.shape, Shape::Marker(_));
                let Some(first) = p.first() else { return };
                let mut b = PathBuilder::stroke(if marker { width * 4. } else { width });
                b.move_to(at(*first));
                if p.len() == 1 {
                    b.line_to(at((first.0 + 0.5, first.1 + 0.5)));
                }
                for (i, q) in p.iter().enumerate().skip(1) {
                    match p.get(i + 1) {
                        // Through the middles, with the points as handles: no corners.
                        Some(n) => b.curve_to(at(((q.0 + n.0) / 2., (q.1 + n.1) / 2.)), at(*q)),
                        None => b.line_to(at(*q)),
                    }
                }
                draw(b, if marker { MARKER_ALPHA } else { 1. });
            }
            Shape::Arrow(a, b) => {
                let Some((corners, stop)) = head(*a, *b, self.width) else { return };
                let mut line = PathBuilder::stroke(width);
                line.move_to(at(*a));
                line.line_to(at(stop));
                draw(line, 1.);
                let mut tip = PathBuilder::fill();
                tip.add_polygon(&corners.map(at), true);
                draw(tip, 1.);
            }
            Shape::Frame(a, b) => {
                let r = Bounds::from_corners(at((a.0.min(b.0), a.1.min(b.1))), at((a.0.max(b.0), a.1.max(b.1))));
                window.paint_quad(gpui::outline(r, color, gpui::BorderStyle::Solid).border_widths(width).corner_radii(width));
            }
            Shape::Words(..) => {}
        }
    }

    fn svg(&self, out: &mut String) {
        let color = format!("#{:06x}", self.color);
        let w = self.width;
        let _ = match &self.shape {
            Shape::Pen(p) | Shape::Marker(p) => {
                let marker = matches!(self.shape, Shape::Marker(_));
                let Some(f) = p.first() else { return };
                let mut d = format!("M{} {}", f.0, f.1);
                if p.len() == 1 {
                    let _ = write!(d, "L{} {}", f.0 + 0.5, f.1 + 0.5);
                }
                for (i, q) in p.iter().enumerate().skip(1) {
                    let _ = match p.get(i + 1) {
                        Some(n) => write!(d, "Q{} {} {} {}", q.0, q.1, (q.0 + n.0) / 2., (q.1 + n.1) / 2.),
                        None => write!(d, "L{} {}", q.0, q.1),
                    };
                }
                let (width, alpha) = if marker { (w * 4., MARKER_ALPHA) } else { (w, 1.) };
                write!(out, r#"<path d="{d}" fill="none" stroke="{color}" stroke-width="{width}" stroke-opacity="{alpha}" stroke-linejoin="round" stroke-linecap="{}"/>"#, if marker { "butt" } else { "round" })
            }
            Shape::Arrow(a, b) => {
                let Some((c, stop)) = head(*a, *b, w) else { return };
                write!(
                    out,
                    r#"<path d="M{} {}L{} {}" stroke="{color}" stroke-width="{w}"/><path d="M{} {}L{} {}L{} {}Z" fill="{color}"/>"#,
                    a.0, a.1, stop.0, stop.1, c[0].0, c[0].1, c[1].0, c[1].1, c[2].0, c[2].1
                )
            }
            Shape::Frame(a, b) => {
                let (x, y) = (a.0.min(b.0) + w / 2., a.1.min(b.1) + w / 2.);
                let (iw, ih) = (((a.0 - b.0).abs() - w).max(0.5), ((a.1 - b.1).abs() - w).max(0.5));
                write!(out, r#"<rect x="{x}" y="{y}" width="{iw}" height="{ih}" rx="{}" fill="none" stroke="{color}" stroke-width="{w}"/>"#, w / 2.)
            }
            Shape::Words(a, t, s) => {
                let t = t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
                write!(out, r#"<text x="{}" y="{}" font-family="{FONT}" font-weight="600" font-size="{s}" fill="{color}" xml:space="preserve">{t}</text>"#, a.0, a.1 + s * BASE)
            }
        };
    }
}

/// The picture with everything drawn on it.
pub fn together(p: &Picture, marks: &[Mark], svg: &SvgRenderer) -> Option<Picture> {
    if marks.is_empty() {
        return Some(p.clone());
    }
    let mut text = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{0}" height="{1}" viewBox="0 0 {0} {1}">"#, p.w, p.h);
    marks.iter().for_each(|m| m.svg(&mut text));
    text.push_str("</svg>");
    let over = svg.render_single_frame(text.as_bytes(), 1.).ok()?;
    let over = (over.size(0), over.as_bytes(0)?.to_vec());
    let (w, h) = (usize::try_from(over.0.width.0).ok()?, usize::try_from(over.0.height.0).ok()?);
    let mut out = p.clone();
    // The renderer may draw larger than asked, for sharp letters; its pixels are then averaged.
    let k = (w / p.w as usize).max(1);
    if w < p.w as usize * k || h < p.h as usize * k {
        return None;
    }
    let n = (k * k) as u32;
    for y in 0..p.h as usize {
        for x in 0..p.w as usize {
            let mut s = [0u32; 4];
            for yy in y * k..(y + 1) * k {
                for xx in x * k..(x + 1) * k {
                    let i = (yy * w + xx) * 4;
                    let px = &over.1[i..i + 4];
                    let a = u32::from(px[3]);
                    s[3] += a;
                    // The renderer's colours are not yet weighed by how much they cover.
                    for c in 0..3 {
                        s[c] += u32::from(px[c]) * a / 255;
                    }
                }
            }
            if s[3] == 0 {
                continue;
            }
            let i = (y * p.w as usize + x) * 4;
            let a = s[3] / n;
            for c in 0..3 {
                let top = s[c] / n;
                out.bgra[i + c] = (top + u32::from(out.bgra[i + c]) * (255 - a) / 255).min(255) as u8;
            }
            out.bgra[i + 3] = (a + u32::from(out.bgra[i + 3]) * (255 - a) / 255).min(255) as u8;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(marks: &[Mark]) -> Picture {
        let svg = SvgRenderer::new(std::sync::Arc::new(arke_ui::assets::Assets));
        together(&Picture { w: 200, h: 100, bgra: [255, 255, 255, 255].repeat(20000) }, marks, &svg).unwrap()
    }
    fn at(p: &Picture, x: usize, y: usize) -> [u8; 4] {
        p.bgra[(y * 200 + x) * 4..][..4].try_into().unwrap()
    }

    #[test]
    fn a_frame_is_drawn_where_it_was_put_in_its_colour() {
        let p = draw(&[Mark { shape: Shape::Frame((150., 80.), (20., 10.)), color: 0xe5_1c23, width: 4. }]);
        assert_eq!(at(&p, 80, 11), [0x23, 0x1c, 0xe5, 255]);
        assert_eq!(at(&p, 80, 45), [255; 4]);
        assert_eq!(at(&p, 80, 90), [255; 4]);
    }

    #[test]
    fn a_marker_lets_what_is_under_be_read() {
        let p = draw(&[Mark { shape: Shape::Marker(vec![(10., 50.), (100., 50.), (190., 50.)]), color: 0x00_0000, width: 4. }]);
        let c = at(&p, 100, 50)[0];
        assert!((130..170).contains(&c), "{c}");
    }

    #[test]
    fn a_red_marker_on_white_is_as_light_as_on_screen() {
        let p = draw(&[Mark { shape: Shape::Marker(vec![(10., 50.), (100., 50.), (190., 50.)]), color: 0xff_0000, width: 4. }]);
        let c = at(&p, 100, 50);
        assert_eq!(c[2], 255);
        assert!((140..156).contains(&c[0]), "{c:?}");
    }

    #[test]
    fn words_are_drawn_with_romanian_letters_and_signs() {
        let p = draw(&[Mark { shape: Shape::Words((10., 10.), "Șț <&> ă".into(), 40.), color: 0, width: 4. }]);
        let dark = p.bgra.chunks(4).filter(|c| c[0] < 60).count();
        assert!(dark > 300, "{dark}");
        // They start at the corner asked for and stay on their line.
        assert!((0..200).all(|x| at(&p, x, 8)[0] == 255 && at(&p, x, 75)[0] == 255));
    }

    #[test]
    fn an_arrow_points_at_its_end() {
        let ([tip, a, b], stop) = head((0., 0.), (100., 0.), 5.).unwrap();
        assert_eq!(tip, (100., 0.));
        assert!((a.1 + b.1).abs() < 1e-4 && a.0 < stop.0 && stop.0 < 100.);
        assert!(head((3., 3.), (3., 3.), 5.).is_none());
    }
}

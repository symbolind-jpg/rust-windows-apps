//! Points on a page. Everything kept is in the page's own measure, as it is written in the file
//! (72 to an inch, up from the bottom); what is seen is 96 to an inch, down from the top, turned.

pub use hayro_interpret::kurbo::{Affine, Point, Rect, Vec2};

pub const K: f64 = 96. / 72.;

/// Four corners, beginning at the bottom left as the text reads, then around.
pub type Quad = [Point; 4];

/// From the page's measure to what is seen of it.
pub fn seen(crop: Rect, turned: i32) -> Affine {
    let Rect { x0, y0, x1, y1 } = crop;
    let a = match turned.rem_euclid(360) {
        90 => [0., 1., 1., 0., -y0, -x0],
        180 => [-1., 0., 0., 1., x1, -y0],
        270 => [0., -1., -1., 0., y1, x1],
        _ => [1., 0., 0., -1., -x0, y1],
    };
    Affine::scale(K) * Affine::new(a)
}

pub fn size(crop: Rect, turned: i32) -> (f32, f32) {
    let (w, h) = ((crop.width() * K) as f32, (crop.height() * K) as f32);
    if turned.rem_euclid(180) == 90 { (h, w) } else { (w, h) }
}

pub fn around(points: impl IntoIterator<Item = Point>) -> Option<Rect> {
    let mut all = points.into_iter();
    let first = all.next()?;
    Some(all.fold(Rect::from_points(first, first), |r, p| r.union_pt(p)))
}

/// The upright box around a box that was moved.
pub fn moved(r: Rect, by: Affine) -> Rect {
    around([(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|p| by * Point::from(p))).unwrap_or(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_seen_as_it_is_turned() {
        let crop = Rect::new(10., 20., 110., 220.);
        let corner = |t: i32| {
            let p = seen(crop, t) * Point::new(10., 20.);
            ((p.x / K).round() as i32, (p.y / K).round() as i32)
        };
        assert_eq!([0, 90, 180, 270].map(corner), [(0, 200), (0, 0), (100, 0), (200, 100)]);
        for t in [0, 90, 180, 270] {
            let r = moved(crop, seen(crop, t));
            let s = size(crop, t);
            assert!(r.x0.abs() < 0.01 && r.y0.abs() < 0.01 && (r.x1 as f32 - s.0).abs() < 0.01 && (r.y1 as f32 - s.1).abs() < 0.01);
        }
    }
}

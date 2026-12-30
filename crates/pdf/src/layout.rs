//! Where the pages are, one under another, in the window's points.

pub const GAP: f32 = 14.;

#[derive(Default)]
pub struct Column {
    /// Each page's top and size.
    pub pages: Vec<(f32, f32, f32)>,
    pub width: f32,
    pub height: f32,
}

impl Column {
    pub fn new(sizes: &[(f32, f32)], zoom: f32) -> Self {
        let (mut y, mut width) = (GAP, 0f32);
        let pages = sizes
            .iter()
            .map(|(w, h)| {
                let (w, h, top) = ((w * zoom).round(), (h * zoom).round(), y);
                y += h + GAP;
                width = width.max(w);
                (top, w, h)
            })
            .collect();
        Self { pages, width: width + GAP * 2., height: y }
    }
    /// The page at a height.
    pub fn at(&self, y: f32) -> usize {
        self.pages.partition_point(|p| p.0 <= y).saturating_sub(1)
    }
    /// The pages between two heights.
    pub fn between(&self, from: f32, to: f32) -> std::ops::Range<usize> {
        let first = self.pages.partition_point(|p| p.0 + p.2 < from);
        first..self.pages.partition_point(|p| p.0 < to).max(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_found_by_height() {
        let c = Column::new(&[(100., 200.), (300., 100.), (100., 200.)], 2.);
        assert_eq!(c.pages[1], (GAP * 2. + 400., 600., 200.));
        assert_eq!(c.width, 600. + GAP * 2.);
        assert_eq!((c.at(0.), c.at(GAP * 2. + 401.), c.at(1e9)), (0, 1, 2));
        assert_eq!(c.between(0., 100.), 0..1);
        assert_eq!(c.between(300., 500.), 0..2);
        assert_eq!(c.between(c.height, c.height + 10.).len(), 0);
    }
}

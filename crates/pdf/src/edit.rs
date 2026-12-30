//! What was changed on a PDF. The file itself stays as it was read; every change is kept here and
//! put on top of it, so any of them can be taken back.

use std::collections::BTreeMap;
use std::sync::Arc;

use lopdf::ObjectId;

use crate::geom::{Affine, Point, Quad, Rect, around, moved};
use crate::letters::{self, Hand};

pub type Rgb = [u8; 3];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum How {
    Over,
    Under,
    Through,
}

pub struct Picture {
    pub wide: u32,
    pub high: u32,
    /// As it is kept in the file: JPEG when it was one, plain red, green, blue otherwise.
    pub jpeg: Option<Vec<u8>>,
    pub rgb: Vec<u8>,
    /// How solid each point is; empty when all of them are.
    pub alpha: Vec<u8>,
}

#[derive(Clone)]
pub enum Kind {
    Strips(How, Vec<Quad>),
    /// Lines drawn by hand, and how thick.
    Ink(Arc<Vec<Vec<Point>>>, f64),
    /// Typed words, beginning at the top left, and the height of a line.
    Words(String, f64, Hand),
    Note(String),
    /// Fills the square from 0 to 1.
    Picture(Arc<Picture>),
}

/// Something put on a page.
#[derive(Clone)]
pub struct Mark {
    pub id: u32,
    /// The page it is on.
    pub leaf: u32,
    pub kind: Kind,
    pub color: Rgb,
    /// From its own measure to the page's.
    pub at: Affine,
    /// The turn of the changes at which it last became different.
    pub since: u32,
}

pub const NOTE: f64 = 20.;

impl Mark {
    /// The box it takes, in its own measure.
    pub fn room(&self) -> Rect {
        match &self.kind {
            Kind::Strips(_, all) => around(all.iter().flatten().copied()).unwrap_or_default(),
            Kind::Ink(lines, wide) => around(lines.iter().flatten().copied()).unwrap_or_default().inflate(wide * 0.6 + 0.5, wide * 0.6 + 0.5),
            Kind::Words(text, size, hand) => {
                let (w, h) = letters::size(text, *size, *hand);
                Rect::new(0., -h, w.max(2.), 0.)
            }
            Kind::Note(_) => Rect::new(0., 0., NOTE, NOTE),
            Kind::Picture(_) => Rect::new(0., 0., 1., 1.),
        }
    }
    pub fn on_page(&self) -> Rect {
        moved(self.room(), self.at)
    }
    pub fn moves(&self) -> bool {
        !matches!(self.kind, Kind::Strips(..))
    }
    pub fn grows(&self) -> bool {
        matches!(self.kind, Kind::Picture(_) | Kind::Ink(..) | Kind::Words(..))
    }
    pub fn under(&self, p: Point) -> bool {
        match &self.kind {
            Kind::Strips(_, all) => all.iter().any(|q| around(*q).is_some_and(|r| r.contains(p))),
            _ => self.on_page().inflate(2., 2.).contains(p),
        }
    }
}

/// A page as it is shown: which one of which file, and how much it was turned here.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Leaf {
    pub id: u32,
    pub file: usize,
    pub index: usize,
    pub turn: i32,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Filled {
    Text(String),
    /// The name of the look that is on.
    On(Vec<u8>),
}

#[derive(Clone, Default)]
pub struct State {
    pub leaves: Arc<Vec<Leaf>>,
    pub marks: Arc<Vec<Mark>>,
    /// Marks that were already in the file, taken away.
    pub gone: Arc<Vec<ObjectId>>,
    pub fields: Arc<BTreeMap<ObjectId, Filled>>,
    /// Which change this is.
    pub turn: u32,
}

impl State {
    pub fn new(pages: usize) -> Self {
        Self { leaves: Arc::new((0..pages).map(|index| Leaf { id: index as u32, file: 0, index, turn: 0 }).collect()), ..Default::default() }
    }
    /// Pages of the file itself that are not shown any more.
    pub fn dropped(&self, pages: usize) -> Vec<usize> {
        (0..pages).filter(|i| !self.leaves.iter().any(|l| l.file == 0 && l.index == *i)).collect()
    }
}

/// The changes one after another, with those taken back.
#[derive(Default)]
pub struct Past {
    before: Vec<State>,
    after: Vec<State>,
    turn: u32,
}

const KEPT: usize = 200;

impl Past {
    /// Keeps `now` and gives the turn of the change that follows.
    pub fn next(&mut self, now: &State) -> u32 {
        self.before.push(now.clone());
        if self.before.len() > KEPT {
            self.before.remove(0);
        }
        self.after.clear();
        self.turn += 1;
        self.turn
    }
    pub fn back(&mut self, now: &State) -> Option<State> {
        let s = self.before.pop()?;
        self.after.push(now.clone());
        Some(s)
    }
    pub fn forth(&mut self, now: &State) -> Option<State> {
        let s = self.after.pop()?;
        self.before.push(now.clone());
        Some(s)
    }
    pub fn has(&self) -> (bool, bool) {
        (!self.before.is_empty(), !self.after.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_taken_back_and_put_again() {
        let mut p = Past::default();
        let one = State::new(3);
        let mut two = one.clone();
        two.turn = p.next(&one);
        two.leaves = Arc::new(two.leaves.iter().copied().skip(1).collect());
        assert_eq!(two.dropped(3), [0]);
        let was = p.back(&two).unwrap();
        assert_eq!((was.leaves.len(), was.turn, p.has()), (3, 0, (false, true)));
        assert_eq!(p.forth(&was).unwrap().turn, 1);
        assert!(p.forth(&two).is_none());
    }
}

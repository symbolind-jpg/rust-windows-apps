//! Changing: marks, notes, typed words, signing, fields, pages.

use foi::edit::{Filled, How, Kind, Leaf, Mark, NOTE, Picture, Rgb};
use foi::geom::{self, Affine, K, Quad};
use foi::letters::Hand;
use foi::pages::Job;
use foi::read::Ask as Wants;
use foi::write::Added;

use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Pick,
    Strip(How),
    Pen,
    Words,
    Note,
    Sign,
    Picture,
    Rub,
}

pub const INKS: [Rgb; 6] = [[255, 212, 0], [126, 224, 129], [122, 196, 255], [240, 80, 80], [31, 95, 214], [20, 20, 20]];

/// What the pointer holds.
#[derive(Clone, PartialEq)]
pub enum Hold {
    /// The paper itself: where the pointer and the paper were.
    Paper(Point<Pixels>, (f32, f32)),
    Bar(f32),
    /// Text is being chosen.
    Text,
    Ink(usize, Vec<geom::Point>),
    /// A mark, as it was, and where it was taken.
    Move(usize, Affine, geom::Point),
    Grow(usize, Affine, geom::Rect),
    Rub,
}

/// What is typed on the page.
#[derive(Clone)]
pub enum What {
    Words,
    Note,
    /// Which field.
    Field(usize),
}

pub struct Typing {
    pub what: What,
    /// The page, and from the words' own measure to it.
    pub leaf: u32,
    pub at: Affine,
    /// The mark changed, when it is not a new one.
    pub old: Option<u32>,
}

/// What is under the pointer.
#[derive(Clone, PartialEq, Default)]
pub enum Over {
    #[default]
    Nothing,
    Text,
    Link(String),
    Mark,
    /// Something with words of its own to show.
    Note(String),
    Field,
}

/// What a signature is made of: lines drawn on a pad, a name, or a picture.
#[derive(Clone)]
pub enum Sign {
    Lines(Arc<Vec<Vec<geom::Point>>>),
    Name(String),
    Picture(Arc<Picture>),
}

impl Pdfs {
    pub fn dirty(&self) -> bool {
        !self.sizes.is_empty() && self.state.turn != self.saved
    }

    /// Whether the file can be changed; says so when it cannot.
    pub fn can(&mut self, cx: &mut Context<Self>) -> bool {
        if self.fixed {
            self.say(t("PDF-ul ăsta se poate doar citi, nu și modifica."), cx);
        } else if self.info.is_none() {
            self.say(t("O clipă, încă citesc fișierul."), cx);
        } else {
            if self.info.as_ref().is_some_and(|i| i.signed) && !std::mem::replace(&mut self.signed_told, true) {
                self.say(t("PDF-ul e semnat electronic. Dacă îl schimbi, semnătura aia nu mai e valabilă."), cx);
            }
            return true;
        }
        false
    }

    pub fn change(&mut self, make: impl FnOnce(&mut State, u32), cx: &mut Context<Self>) {
        let turn = self.past.next(&self.state);
        let mut s = self.state.clone();
        make(&mut s, turn);
        s.turn = turn;
        self.take(s, cx);
    }
    fn take(&mut self, s: State, cx: &mut Context<Self>) {
        let pages = s.leaves != self.state.leaves;
        self.state = s;
        if pages {
            self.chosen = None;
            let there: Vec<u32> = self.state.leaves.iter().map(|l| l.id).collect();
            self.picked.retain(|p| there.contains(p));
            self.arrange(cx);
        }
        if self.lifted.is_some_and(|l| !self.state.marks.iter().any(|m| m.id == l)) {
            self.lifted = None;
        }
        self.build();
        cx.notify();
    }
    pub fn undo(&mut self, forth: bool, cx: &mut Context<Self>) {
        self.typing = None;
        self.lifted = None;
        let s = if forth { self.past.forth(&self.state) } else { self.past.back(&self.state) };
        if let Some(s) = s {
            self.take(s, cx);
        }
    }

    /// The pages drawn again with what is on them now; what is being moved stays out, the window
    /// draws it itself.
    pub fn build(&mut self) {
        let Some(jobs) = &self.jobs else { return };
        let mut s = self.state.clone();
        if let Some(l) = self.lifted {
            s.marks = Arc::new(s.marks.iter().filter(|m| m.id != l).cloned().collect());
        }
        self.version += 1;
        self.versions.insert(self.version, s.clone());
        jobs.ask(|a| a.push(Job::Build(self.version, s, self.added.clone())));
    }
    pub fn lift(&mut self, id: Option<u32>, cx: &mut Context<Self>) {
        self.old = None;
        if self.lifted != id {
            // Strips never move, so they need not leave the page.
            let moves = |id: Option<u32>| id.and_then(|i| self.state.marks.iter().find(|m| m.id == i)).is_some_and(Mark::moves);
            let again = moves(self.lifted) || moves(id);
            self.lifted = id;
            if again {
                self.build();
            }
            cx.notify();
        }
    }
    pub fn lifted_mark(&self) -> Option<&Mark> {
        self.lifted.and_then(|l| self.state.marks.iter().find(|m| m.id == l))
    }
    pub fn leaf_at(&self, id: u32) -> Option<usize> {
        self.state.leaves.iter().position(|l| l.id == id)
    }

    pub fn add(&mut self, i: usize, kind: Kind, at: Affine, color: Rgb, cx: &mut Context<Self>) -> u32 {
        self.last_mark += 1;
        let (id, leaf) = (self.last_mark, self.state.leaves[i].id);
        self.change(|s, turn| Arc::make_mut(&mut s.marks).push(Mark { id, leaf, kind, color, at, since: turn }), cx);
        id
    }
    pub fn alter(&mut self, id: u32, make: impl FnOnce(&mut Mark), cx: &mut Context<Self>) {
        self.change(
            |s, turn| {
                if let Some(m) = Arc::make_mut(&mut s.marks).iter_mut().find(|m| m.id == id) {
                    make(m);
                    m.since = turn;
                }
            },
            cx,
        );
    }
    /// Takes away the mark that is chosen, whether put now or found in the file.
    pub fn remove(&mut self, cx: &mut Context<Self>) {
        if let Some(l) = self.lifted.take() {
            self.change(|s, _| Arc::make_mut(&mut s.marks).retain(|m| m.id != l), cx);
        } else if let Some((_, id)) = self.old.take() {
            self.change(|s, _| Arc::make_mut(&mut s.gone).push(id), cx);
        }
    }

    /// The marks found in the file that are still there.
    pub fn olds(&self, i: usize) -> Vec<read::Old> {
        let l = self.state.leaves[i];
        if l.file != 0 {
            return vec![];
        }
        self.info.as_ref().and_then(|f| f.pages.get(l.index)).map(|p| p.old.iter().filter(|o| !self.state.gone.contains(&o.id)).cloned().collect()).unwrap_or_default()
    }

    /// The text chosen becomes marked.
    pub fn strip(&mut self, how: How, color: Rgb, cx: &mut Context<Self>) {
        let Some((a, b)) = self.ordered() else { return };
        if !self.can(cx) {
            return;
        }
        let all: Vec<(u32, Vec<Quad>)> = (a.0..=b.0).filter_map(|i| Some((self.state.leaves[i].id, self.text_at(i)?.strips(self.chosen_on(i)?)))).filter(|s| !s.1.is_empty()).collect();
        self.chosen = None;
        let first = self.last_mark + 1;
        self.last_mark += all.len() as u32;
        self.change(
            |s, turn| {
                let marks = Arc::make_mut(&mut s.marks);
                marks.extend(all.into_iter().zip(first..).map(|((leaf, q), id)| Mark { id, leaf, kind: Kind::Strips(how, q), color, at: Affine::IDENTITY, since: turn }));
            },
            cx,
        );
    }

    /// Something as large as said, in points of paper, upright however the page is turned: from
    /// its own measure (up from its bottom left, 0 to 1) to the page's.
    fn upright(&self, i: usize, at: geom::Point, (w, h): (f64, f64)) -> Affine {
        let v = self.seen_as(i);
        let p = v * at;
        v.inverse() * Affine::translate((p.x, p.y + h * K)) * Affine::scale_non_uniform(w * K, -h * K)
    }
    fn seen_as(&self, i: usize) -> Affine {
        let l = self.state.leaves[i];
        let p = self.page_info(&l);
        geom::seen(p.crop, p.turned + l.turn)
    }
    /// Words begin at their top left.
    fn lines_at(&self, i: usize, at: geom::Point) -> Affine {
        self.upright(i, at, (1., 1.)) * Affine::translate((0., 1.))
    }

    pub fn choose_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        self.end_typing(window, cx);
        self.lift(None, cx);
        if tool != Tool::Pick && !self.can(cx) {
            return;
        }
        // Text already chosen is marked at once.
        if let Tool::Strip(how) = tool
            && self.ordered().is_some()
        {
            self.strip(how, self.ink(tool), cx);
            return;
        }
        if self.tool == tool {
            self.tool = Tool::Pick;
        } else {
            self.tool = tool;
            match tool {
                Tool::Sign => {
                    self.tool = Tool::Pick;
                    self.panel = Some(Panel::Sign);
                }
                Tool::Picture => {
                    self.tool = Tool::Pick;
                    self.choose_picture(window, cx);
                }
                _ => {}
            }
        }
        cx.notify();
    }
    pub fn ink(&self, tool: Tool) -> Rgb {
        INKS[self.inks[match tool {
            Tool::Strip(How::Over) | Tool::Note => 0,
            Tool::Strip(_) => 1,
            Tool::Words => 2,
            _ => 3,
        }]]
    }
    pub fn set_ink(&mut self, n: usize, cx: &mut Context<Self>) {
        if let Some(id) = self.lifted {
            self.alter(id, |m| m.color = INKS[n], cx);
            return;
        }
        let k = match self.tool {
            Tool::Strip(How::Over) | Tool::Note => 0,
            Tool::Strip(_) => 1,
            Tool::Words => 2,
            _ => 3,
        };
        self.inks[k] = n;
        cx.notify();
    }

    fn choose_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let asked = comun::files::open(Files { title: t("Pune o poză").into(), kinds: &[("Poze", comun::files::PICTURES)], ..Files::default() }, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(paths) = asked.await else { return };
            let Some(p) = paths.into_iter().next() else { return };
            let made = cx.background_executor().spawn(async move { std::fs::read(p).ok().and_then(|b| write::image(&b)) }).await;
            let _ = this.update(cx, |this, cx| match made {
                Some(p) => {
                    this.placing = Some(Sign::Picture(Arc::new(p)));
                    this.tool = Tool::Picture;
                    this.say(t("Apasă pe pagină, unde vrei poza."), cx);
                }
                None => this.say(t("Nu pot citi poza asta."), cx),
            });
        })
        .detach();
    }

    /// Puts what waits to be placed.
    fn put(&mut self, i: usize, at: geom::Point, cx: &mut Context<Self>) {
        let Some(what) = self.placing.clone() else { return };
        let sign = self.tool == Tool::Sign;
        let wide = |w: f64, h: f64| {
            let k = if sign { (150. / w).min(60. / h) } else { (260. / w).min(320. / h) };
            (w * k, h * k)
        };
        // The point pressed is the middle of it.
        let corner = |this: &Self, (w, h): (f64, f64)| {
            let v = this.seen_as(i);
            let p = v * at;
            v.inverse() * geom::Point::new(p.x - w * K / 2., p.y - h * K / 2.)
        };
        let ink = if sign { INKS[4] } else { INKS[5] };
        let (kind, to) = match what {
            Sign::Picture(p) => {
                let s = wide(p.wide.into(), p.high.into());
                (Kind::Picture(p), self.upright(i, corner(self, s), s))
            }
            Sign::Name(n) => {
                let (w, h) = foi::letters::size(&n, 24., Hand::Script);
                (Kind::Words(n, 24., Hand::Script), self.lines_at(i, corner(self, (w, h))))
            }
            Sign::Lines(all) => {
                let Some(b) = geom::around(all.iter().flatten().copied()) else { return };
                let s = wide(b.width().max(1.), b.height().max(1.));
                let k = s.0 / b.width().max(1.);
                // The pad counts downwards.
                let to = self.upright(i, corner(self, s), s) * Affine::new([1. / b.width().max(1.), 0., 0., -1. / b.height().max(1.), -b.x0 / b.width().max(1.), b.y1 / b.height().max(1.)]);
                (Kind::Ink(all, 1.6 / k), to)
            }
        };
        self.tool = Tool::Pick;
        (self.placing, self.note) = (None, None);
        let id = self.add(i, kind, to, ink, cx);
        self.lift(Some(id), cx);
    }

    // Typing on the page.

    pub fn start_typing(&mut self, what: What, i: usize, at: Affine, old: Option<u32>, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let leaf = self.state.leaves[i].id;
        let hint = match what {
            What::Note => t("Scrie nota, apoi Enter"),
            _ => "",
        };
        self.typed.update(cx, |t, cx| {
            t.set_placeholder(hint, cx);
            t.set_text(text.to_owned(), cx);
            t.select_all_text(cx);
        });
        self.typing = Some(Typing { what, leaf, at, old });
        self.typed.focus_handle(cx).focus(window, cx);
        cx.notify();
    }
    pub fn end_typing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ty) = self.typing.take() else { return };
        self.focus.focus(window, cx);
        cx.notify();
        let text = self.typed.read(cx).text().trim_end().to_owned();
        match ty.what {
            What::Field(n) => {
                let Some(f) = self.info.as_ref().and_then(|i| i.fields.get(n)).cloned() else { return };
                if text != self.value(&f) {
                    self.fill(f.holds, Filled::Text(text), cx);
                }
            }
            What::Words | What::Note => {
                let Some(i) = self.leaf_at(ty.leaf) else { return };
                let words = matches!(ty.what, What::Words);
                let size = self.letters_size;
                let made = |old: Option<&Kind>| match (words, old) {
                    (true, Some(Kind::Words(_, s, h))) => Kind::Words(text.clone(), *s, *h),
                    (true, _) => Kind::Words(text.clone(), size, Hand::Print),
                    _ => Kind::Note(text.clone()),
                };
                match ty.old {
                    Some(id) if text.is_empty() => self.change(|s, _| Arc::make_mut(&mut s.marks).retain(|m| m.id != id), cx),
                    Some(id) => self.alter(id, |m| m.kind = made(Some(&m.kind)), cx),
                    None if text.is_empty() => {}
                    None => {
                        self.add(i, made(None), ty.at, self.ink(if words { Tool::Words } else { Tool::Note }), cx);
                    }
                }
            }
        }
    }
    fn fill(&mut self, holds: read::ObjectId, v: Filled, cx: &mut Context<Self>) {
        self.change(
            |s, _| {
                Arc::make_mut(&mut s.fields).insert(holds, v);
            },
            cx,
        );
    }
    pub fn value(&self, f: &read::Field) -> String {
        match self.state.fields.get(&f.holds) {
            Some(Filled::Text(t)) => t.clone(),
            Some(Filled::On(n)) => String::from_utf8_lossy(n).into_owned(),
            None => f.value.clone(),
        }
    }
    fn field_at(&self, i: usize, p: geom::Point) -> Option<usize> {
        let l = self.state.leaves[i];
        self.info.as_ref().filter(|_| l.file == 0)?.fields.iter().position(|f| f.page == l.index && f.at.contains(p))
    }
    fn open_field(&mut self, i: usize, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.info.as_ref().and_then(|i| i.fields.get(n)).cloned() else { return };
        match &f.ask {
            Wants::Text { .. } => {
                let text = self.value(&f).replace('\n', " ");
                self.start_typing(What::Field(n), i, Affine::IDENTITY, None, &text, window, cx);
            }
            Wants::Tick(on) | Wants::Round(on) => {
                let is = self.value(&f).as_bytes() == on.as_slice();
                let round = matches!(f.ask, Wants::Round(_));
                let v = if is && !round { b"Off".to_vec() } else { on.clone() };
                if !(is && round) {
                    self.fill(f.holds, Filled::On(v), cx);
                }
            }
            Wants::Choice(_) => {
                self.list = Some(n);
                cx.notify();
            }
        }
    }
    /// The next field to type in, or the one before.
    pub fn next_field(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(What::Field(now)), Some(info)) = (self.typing.as_ref().map(|t| t.what.clone()), self.info.clone()) else { return };
        self.end_typing(window, cx);
        // In the order they are read: by page, then from the top down.
        let place = |i: usize| self.state.leaves.iter().position(|l| l.file == 0 && l.index == info.fields[i].page);
        let mut all: Vec<(usize, i64, i64, usize)> = (0..info.fields.len())
            .filter(|i| matches!(info.fields[*i].ask, Wants::Text { .. }))
            .filter_map(|i| {
                let p = place(i)?;
                let r = geom::moved(info.fields[i].at, self.seen_as(p));
                Some((p, (r.y0 / 6.) as i64, r.x0 as i64, i))
            })
            .collect();
        all.sort_unstable();
        let Some(at) = all.iter().position(|a| a.3 == now) else { return };
        let n = all.len();
        let (page, .., field) = all[(at + if back { n - 1 } else { 1 }) % n];
        self.reveal(page, info.fields[field].at, cx);
        self.open_field(page, field, window, cx);
    }
    pub fn pick_choice(&mut self, n: usize, text: String, cx: &mut Context<Self>) {
        self.list = None;
        if let Some(holds) = self.info.as_ref().and_then(|i| i.fields.get(n)).map(|f| f.holds) {
            self.fill(holds, Filled::Text(text), cx);
        }
    }

    // The pointer.

    pub fn press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.end_typing(window, cx);
        self.focus.focus(window, cx);
        (self.list, self.menu) = (None, false);
        self.pressed = e.position;
        cx.notify();
        let y = self.within(e.position).1;
        if let Some((at, len)) = self.bar()
            && e.position.x > self.room.get().right() - px(14.)
        {
            self.hold = Some(Hold::Bar(if (at..at + len).contains(&y) { y - at } else { len / 2. }));
            self.drag(e.position, cx);
            return;
        }
        let paper = Hold::Paper(e.position, (self.x, self.y));
        let Some((i, p)) = self.spot(e.position, false) else {
            self.chosen = None;
            self.lift(None, cx);
            self.hold = Some(paper);
            return;
        };
        self.hold = match self.tool {
            Tool::Pen => Some(Hold::Ink(i, vec![p])),
            Tool::Rub => {
                self.rub(i, p, cx);
                Some(Hold::Rub)
            }
            Tool::Sign | Tool::Picture => {
                self.put(i, p, cx);
                None
            }
            Tool::Words => {
                let old = self.state.marks.iter().rev().find(|m| m.leaf == self.state.leaves[i].id && matches!(m.kind, Kind::Words(..)) && m.under(p)).cloned();
                match old {
                    Some(m) => self.edit_mark(&m, window, cx),
                    None => {
                        // The letters stand on the point pressed.
                        let v = self.seen_as(i);
                        let q = v * p;
                        let top = v.inverse() * geom::Point::new(q.x, q.y - self.letters_size * K * 0.8);
                        self.start_typing(What::Words, i, self.lines_at(i, top), None, "", window, cx);
                    }
                }
                None
            }
            Tool::Note => {
                let at = self.upright(i, p, (1., 1.)) * Affine::translate((0., 1. - NOTE));
                self.start_typing(What::Note, i, at, None, "", window, cx);
                None
            }
            Tool::Pick | Tool::Strip(_) => self.press_pick(e, i, p, window, cx),
        };
        if self.typing.is_some() {
            // The press would give the keyboard back to the window.
            window.prevent_default();
        }
    }

    fn press_pick(&mut self, e: &MouseDownEvent, i: usize, p: geom::Point, window: &mut Window, cx: &mut Context<Self>) -> Option<Hold> {
        let leaf = self.state.leaves[i].id;
        if self.tool == Tool::Pick {
            if let Some(m) = self.lifted_mark().filter(|m| m.leaf == leaf && m.grows()) {
                let r = geom::moved(m.on_page(), self.to_view(i));
                let (x, y) = self.within(e.position);
                if (r.x1 - f64::from(x)).abs() < 12. && (r.y1 - f64::from(y)).abs() < 12. {
                    return Some(Hold::Grow(i, m.at, r));
                }
            }
            if let Some(m) = self.state.marks.iter().rev().find(|m| m.leaf == leaf && m.under(p)).cloned() {
                if e.click_count > 1 && matches!(m.kind, Kind::Words(..) | Kind::Note(_)) {
                    self.edit_mark(&m, window, cx);
                    return None;
                }
                let strips = !m.moves();
                self.lift(Some(m.id), cx);
                if !strips {
                    self.chosen = None;
                    return Some(Hold::Move(i, m.at, p));
                }
            } else {
                self.lift(None, cx);
            }
            if let Some(n) = self.field_at(i, p) {
                self.chosen = None;
                if self.can(cx) {
                    self.open_field(i, n, window, cx);
                }
                return None;
            }
        }
        self.old = None;
        let text = self.text_at(i).cloned();
        let on = text.as_ref().and_then(|t| t.under(p));
        let (Some(t), true) = (text, on.is_some() || matches!(self.tool, Tool::Strip(_))) else {
            self.chosen = None;
            return Some(Hold::Paper(e.position, (self.x, self.y)));
        };
        let at = t.place(p);
        self.chosen = match (e.click_count, on) {
            (2, Some(n)) => Some(t.word(n)).map(|r| ((i, r.start), (i, r.end))),
            (3.., Some(n)) => Some(t.line(n)).map(|r| ((i, r.start), (i, r.end))),
            _ if e.modifiers.shift && self.chosen.is_some() => self.chosen.map(|c| (c.0, (i, at))),
            _ => Some(((i, at), (i, at))),
        };
        (e.click_count < 2).then_some(Hold::Text)
    }

    pub fn edit_mark(&mut self, m: &Mark, window: &mut Window, cx: &mut Context<Self>) {
        let Some(i) = self.leaf_at(m.leaf) else { return };
        let (what, text) = match &m.kind {
            Kind::Words(t, _, _) => (What::Words, t.clone()),
            Kind::Note(t) => (What::Note, t.clone()),
            _ => return,
        };
        self.lift(Some(m.id), cx);
        self.start_typing(what, i, m.at, Some(m.id), &text, window, cx);
    }

    fn rub(&mut self, i: usize, p: geom::Point, cx: &mut Context<Self>) {
        let leaf = self.state.leaves[i].id;
        if let Some(id) = self.state.marks.iter().rev().find(|m| m.leaf == leaf && m.under(p)).map(|m| m.id) {
            self.change(|s, _| Arc::make_mut(&mut s.marks).retain(|m| m.id != id), cx);
        } else if let Some(id) = self.olds(i).iter().rev().find(|o| o.at.contains(p)).map(|o| o.id) {
            self.change(|s, _| Arc::make_mut(&mut s.gone).push(id), cx);
        }
    }

    pub fn drag(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(hold) = self.hold.clone() else { return };
        match hold {
            Hold::Paper(from, (x, y)) => {
                (self.x, self.y) = (x - f32::from(at.x - from.x), y - f32::from(at.y - from.y));
                self.scroll(0., 0., cx);
            }
            Hold::Bar(grab) => {
                let (h, Some((_, len))) = (self.view().1, self.bar()) else { return };
                self.y = (self.within(at).1 - grab) / (h - len).max(1.) * (self.column.height - h);
                self.scroll(0., 0., cx);
            }
            Hold::Text => {
                // Past the edge, the pages go on by themselves a little with every move.
                let (y, h) = (self.within(at).1, self.view().1);
                if y < 0. || y > h {
                    self.scroll(0., if y < 0. { y } else { y - h }.clamp(-40., 40.), cx);
                }
                if let (Some((i, p)), Some((a, _))) = (self.spot(at, true), self.chosen)
                    && let Some(t) = self.text_at(i)
                {
                    self.chosen = Some((a, (i, t.place(p))));
                }
            }
            Hold::Ink(i, mut line) => {
                if let Some((j, p)) = self.spot(at, true).filter(|s| s.0 == i) {
                    if line.last().is_none_or(|l| (*l - p).hypot() > 0.4) {
                        line.push(p);
                    }
                    self.hold = Some(Hold::Ink(j, line));
                }
            }
            Hold::Move(i, was, from) => {
                let (Some(id), (x, y)) = (self.lifted, self.within(at)) else { return };
                let p = self.to_view(i).inverse() * geom::Point::new(x.into(), y.into());
                self.nudge(id, Affine::translate(p - from) * was);
            }
            Hold::Grow(i, was, r) => {
                let (Some(id), (x, y)) = (self.lifted, self.within(at)) else { return };
                let k = ((f64::from(x) - r.x0) / r.width().max(1.)).max((f64::from(y) - r.y0) / r.height().max(1.)).clamp(0.1, 20.);
                let v = self.to_view(i);
                let about = Affine::translate((r.x0, r.y0)) * Affine::scale(k) * Affine::translate((-r.x0, -r.y0));
                self.nudge(id, v.inverse() * about * v * was);
            }
            Hold::Rub => {
                if let Some((i, p)) = self.spot(at, false) {
                    self.rub(i, p, cx);
                }
            }
        }
        cx.notify();
    }
    /// Moves a mark without making a change of it yet.
    fn nudge(&mut self, id: u32, at: Affine) {
        if let Some(m) = Arc::make_mut(&mut self.state.marks).iter_mut().find(|m| m.id == id) {
            m.at = at;
        }
    }

    pub fn release(&mut self, at: Point<Pixels>, _: &mut Window, cx: &mut Context<Self>) {
        let still = (at.x - self.pressed.x).abs().max((at.y - self.pressed.y).abs()) < px(4.);
        match self.hold.take() {
            Some(Hold::Ink(i, line)) => {
                self.add(i, Kind::Ink(Arc::new(vec![line]), self.pen), Affine::IDENTITY, self.ink(Tool::Pen), cx);
            }
            Some(Hold::Move(_, was, _) | Hold::Grow(_, was, _)) => {
                if let Some((id, now)) = self.lifted_mark().map(|m| (m.id, m.at)).filter(|m| m.1 != was) {
                    // What is kept for going back is the place before.
                    self.nudge(id, was);
                    self.alter(id, |m| m.at = now, cx);
                }
            }
            Some(Hold::Text) => {
                if let Tool::Strip(how) = self.tool {
                    self.strip(how, self.ink(self.tool), cx);
                }
                if still && self.ordered().is_none() {
                    self.chosen = None;
                    self.click(at, cx);
                }
            }
            Some(Hold::Paper(..)) if still => self.click(at, cx),
            _ => {}
        }
        cx.notify();
    }

    /// A press that did not move: links lead on, marks of the file are chosen.
    fn click(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((i, p)) = self.spot(at, false).filter(|_| self.tool == Tool::Pick) else { return };
        let l = self.state.leaves[i];
        if let Some(o) = self.olds(i).iter().rev().find(|o| o.at.contains(p)) {
            self.old = Some((i, o.id));
            return;
        }
        if let Some(k) = self.page_info(&l).links.iter().rev().find(|k| k.at.contains(p)) {
            self.follow(&k.to, l.file, cx);
        }
    }

    pub fn hover(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        self.pointer = e.position;
        if self.hold.is_some() || self.sizes.is_empty() {
            return;
        }
        let over = self.spot(e.position, false).map_or(Over::Nothing, |(i, p)| {
            let l = self.state.leaves[i];
            if self.tool == Tool::Pick {
                if let Some(m) = self.state.marks.iter().rev().find(|m| m.leaf == l.id && m.under(p)) {
                    return match &m.kind {
                        Kind::Note(t) => Over::Note(t.clone()),
                        _ => Over::Mark,
                    };
                }
                if self.field_at(i, p).is_some() {
                    return Over::Field;
                }
                if let Some(o) = self.olds(i).iter().rev().find(|o| o.at.contains(p)) {
                    return if o.text.is_empty() { Over::Mark } else { Over::Note(o.text.clone()) };
                }
                if let Some(k) = self.page_info(&l).links.iter().rev().find(|k| k.at.contains(p)) {
                    return Over::Link(match &k.to {
                        read::To::Web(at) => at.clone(),
                        read::To::Page(n, _) => f("Pagina {}", &[&(n + 1)]),
                    });
                }
            }
            if self.text_at(i).is_some_and(|t| t.under(p).is_some()) { Over::Text } else { Over::Nothing }
        });
        if over != self.over {
            self.over = over;
            cx.notify();
        }
    }

    // Pages.

    /// The pages the panel's actions are for: those picked, or the one looked at.
    pub fn meant(&self) -> Vec<u32> {
        if self.picked.is_empty() { self.state.leaves.get(self.page()).map(|l| l.id).into_iter().collect() } else { self.picked.clone() }
    }
    pub fn turn_pages(&mut self, by: i32, cx: &mut Context<Self>) {
        let ids = self.meant();
        if self.can(cx) {
            self.change(|s, _| Arc::make_mut(&mut s.leaves).iter_mut().filter(|l| ids.contains(&l.id)).for_each(|l| l.turn = (l.turn + by).rem_euclid(360)), cx);
        }
    }
    pub fn drop_pages(&mut self, cx: &mut Context<Self>) {
        let ids = self.meant();
        if ids.len() >= self.state.leaves.len() {
            self.say(t("Un PDF are nevoie de cel puțin o pagină."), cx);
        } else if self.can(cx) {
            self.picked.clear();
            self.change(|s, _| Arc::make_mut(&mut s.leaves).retain(|l| !ids.contains(&l.id)), cx);
            self.say(t("Am scos pagina. Ctrl+Z o aduce înapoi."), cx);
        }
    }
    /// The pages carried go where another one is.
    pub fn move_pages(&mut self, carried: u32, to: u32, cx: &mut Context<Self>) {
        let ids = if self.picked.contains(&carried) { self.picked.clone() } else { vec![carried] };
        if ids.contains(&to) || !self.can(cx) {
            return;
        }
        let place = |id| self.leaf_at(id).unwrap_or(0);
        let after = place(carried) < place(to);
        self.change(
            |s, _| {
                let (moved, mut rest): (Vec<Leaf>, Vec<Leaf>) = s.leaves.iter().partition(|l| ids.contains(&l.id));
                let at = rest.iter().position(|l| l.id == to).map_or(rest.len(), |i| i + usize::from(after));
                rest.splice(at..at, moved);
                s.leaves = Arc::new(rest);
            },
            cx,
        );
    }
    pub fn ask_for_pages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can(cx) {
            return;
        }
        let asked = comun::files::open(Files { title: t("Adaugă pagini sau poze").into(), button: t("Adaugă").into(), kinds: ADDED, many: true, ..Files::default() }, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if let Some(paths) = asked.await {
                let _ = this.update(cx, |this, cx| this.add_files(paths, cx));
            }
        })
        .detach();
    }
    pub fn add_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if let Some(j) = self.jobs.as_ref().filter(|_| !paths.is_empty()) {
            j.ask(|a| a.push(Job::Add(paths)));
            self.say(t("Adaug paginile…"), cx);
        }
    }
    pub fn bring_in(&mut self, files: Vec<Arc<Added>>, bad: &[String], cx: &mut Context<Self>) {
        if let Some(b) = bad.first() {
            self.say(f("Nu pot adăuga „{}”: nu e PDF sau poză, ori are parolă.", &[b]), cx);
        }
        if files.is_empty() {
            return;
        }
        let after = self.meant().last().and_then(|id| self.leaf_at(*id)).map_or(self.state.leaves.len(), |i| i + 1);
        let mut new = vec![];
        for a in files {
            self.added.push(Arc::clone(&a));
            for index in 0..a.info.pages.len() {
                self.last_leaf += 1;
                new.push(Leaf { id: self.last_leaf, file: self.added.len(), index, turn: 0 });
            }
        }
        let n = new.len();
        self.picked = new.iter().map(|l| l.id).collect();
        self.change(
            |s, _| {
                Arc::make_mut(&mut s.leaves).splice(after..after, new);
            },
            cx,
        );
        self.go(after, cx);
        if bad.is_empty() {
            self.say(if n == 1 { t("Am adăugat o pagină.").to_owned() } else { f("Am adăugat {} pagini.", &[&n]) }, cx);
        }
    }

    // Saving.

    /// A new file, asked for by name.
    pub fn save_as(&mut self, end: &str, make: impl FnOnce(PathBuf, State, Vec<Arc<Added>>) -> Job + 'static, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can(cx) {
            return;
        }
        self.end_typing(window, cx);
        self.lift(None, cx);
        let Some(p) = self.path.clone() else { return };
        let asked = comun::files::save(Files { kinds: PDFS, dir: p.parent().map(Path::to_path_buf), name: format!("{}{end}.pdf", name(&p)), ..Files::default() }, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(mut to) = asked.await else {
                let _ = this.update(cx, |this, _| this.after = None);
                return;
            };
            if to.extension().is_none_or(|e| !e.eq_ignore_ascii_case("pdf")) {
                to.as_mut_os_string().push(".pdf");
            }
            let _ = this.update(cx, |this, cx| {
                if let Some(j) = &this.jobs {
                    j.ask(|a| a.push(make(to, this.state.clone(), this.added.clone())));
                    this.say(t("Salvez…"), cx);
                }
            });
        })
        .detach();
    }
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end_typing(window, cx);
        self.lift(None, cx);
        if !self.dirty() {
            return;
        }
        let Some(p) = self.path.clone() else { return };
        // Changed by another program meanwhile: ours goes beside it.
        let now = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
        if now.is_some() && now != self.written {
            self.say(t("Fișierul s-a schimbat între timp. Salvează-l cu alt nume."), cx);
            self.save_as("", Job::Save, window, cx);
            return;
        }
        if let Some(j) = &self.jobs {
            j.ask(|a| a.push(Job::Save(p, self.state.clone(), self.added.clone())));
        }
    }
    pub fn was_saved(&mut self, s: pages::Saved, window: &mut Window, cx: &mut Context<Self>) {
        use pages::Saved;
        match s {
            Saved::Done(p, turn) => {
                self.saved = turn;
                self.written = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
                window.set_window_title(&format!("{} · {TITLE}", name(&p)));
                panels::remember(&p);
                self.path = Some(p);
                self.say(t("Salvat."), cx);
                match self.after.take() {
                    Some(Some(next)) if !self.dirty() => self.open(next, window, cx),
                    Some(None) if !self.dirty() => window.remove_window(),
                    _ => {}
                }
            }
            Saved::Copy(p) => {
                let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let size = std::fs::metadata(&p).map_or(0., |m| m.len() as f64 / 1e6);
                self.say(f("Am salvat „{}”, {} MB.", &[&n, &format!("{size:.1}")]), cx);
            }
            Saved::Same => self.say(t("PDF-ul ăsta nu se poate face mai mic."), cx),
            Saved::Failed(why) => {
                self.after = None;
                eprintln!("{why}");
                self.say(t("N-am putut salva. Fișierul e deschis în alt program sau folderul nu mă lasă."), cx);
            }
        }
    }
}

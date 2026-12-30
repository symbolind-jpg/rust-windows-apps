//! Reading: opening, the pages in the window, moving among them, choosing and finding text.

use std::collections::HashMap;
use std::hash::{Hash as _, Hasher as _};
use std::ops::Range;

use foi::edit::{Filled, Leaf};
use foi::geom::{self, Affine};
use foi::pages::Spot;
use foi::read::Page;
use foi::text;

use super::*;

/// A page as drawn: how wide, and what was on it.
pub struct Sharp {
    pub wide: u32,
    pub stamp: u64,
    pub has: Vec<(u32, u32)>,
    pub turn: i32,
    pub picture: Arc<RenderImage>,
}

/// What was looked for, and where it is.
#[derive(Default)]
pub struct Found {
    pub what: Vec<char>,
    pub all: HashMap<Spot, Vec<Range<usize>>>,
    pub at: usize,
    /// Jump to the first one as soon as it is found.
    pub first: bool,
}

/// Two places in the text: the page among those shown and the letter on it.
pub type Chosen = ((usize, usize), (usize, usize));

/// Everything on a page that changes how it is drawn.
pub fn stamp(leaf: &Leaf, s: &State, info: Option<&Info>) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    leaf.turn.hash(&mut h);
    for m in s.marks.iter().filter(|m| m.leaf == leaf.id) {
        (m.id, m.since).hash(&mut h);
    }
    if let Some(info) = info.filter(|_| leaf.file == 0) {
        for o in info.pages.get(leaf.index).into_iter().flat_map(|p| &p.old).filter(|o| s.gone.contains(&o.id)) {
            o.id.hash(&mut h);
        }
        for (f, v) in info.fields.iter().filter(|f| f.page == leaf.index).filter_map(|f| Some((f, s.fields.get(&f.holds)?))) {
            f.id.hash(&mut h);
            match v {
                Filled::Text(t) => t.hash(&mut h),
                Filled::On(n) => n.hash(&mut h),
            }
        }
    }
    h.finish()
}

impl Pdfs {
    pub fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.dirty() {
            self.ask = Some(Ask::Leave(Some(path)));
            cx.notify();
            return;
        }
        self.keep_place();
        self.close_all();
        let path = std::path::absolute(&path).unwrap_or(path);
        self.round += 1;
        let (round, a) = (self.round, self.answers.clone());
        self.desk = Some(pages::open(path.clone(), move |s| a.send((round, s)).is_ok()));
        let old = self.sharp.drain().map(|s| s.1.picture).chain(self.small.drain().map(|s| s.1.1)).collect();
        drop_later(old, cx);
        self.start = util::reg_u32(HKEY_CURRENT_USER, PLACES, &path.to_string_lossy()).map(|p| p as usize);
        self.sizes.clear();
        self.asked.clear();
        self.column = Column::default();
        (self.x, self.y, self.fit, self.locked, self.failed) = (0., 0., Fit::Width, None, false);
        (self.state, self.drawn, self.past, self.saved) = (State::default(), State::default(), Past::default(), 0);
        (self.panel, self.menu, self.list, self.placing, self.after, self.over) = (None, false, None, None, None, Over::Nothing);
        (self.last_mark, self.signed_told) = (0, false);
        (self.info, self.fixed, self.bytes, self.now, self.password_used) = (None, false, None, None, None);
        (self.version, self.drawn_version) = (0, 0);
        self.versions.clear();
        self.added.clear();
        self.texts.clear();
        self.read_asked.clear();
        self.picked.clear();
        self.chosen = None;
        self.found.all.clear();
        (self.lifted, self.old, self.typing, self.tool) = (None, None, None, Tool::Pick);
        self.written = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        window.set_window_title(&format!("{} · {TITLE}", name(&path)));
        self.path = Some(path);
        cx.notify();
    }

    pub fn close_all(&mut self) {
        if let Some(d) = self.desk.take() {
            d.close();
        }
        if let Some(d) = self.jobs.take() {
            d.close();
        }
        if let Some(d) = self.letters.take() {
            d.close();
        }
    }

    pub fn keep_place(&self) {
        let Some(p) = self.path.as_ref().filter(|_| !self.sizes.is_empty()) else { return };
        let p = p.to_string_lossy();
        if self.page() > 0 {
            let _ = util::reg_set_u32(HKEY_CURRENT_USER, PLACES, &p, self.page() as u32);
        } else if util::reg_u32(HKEY_CURRENT_USER, PLACES, &p).is_some() {
            util::reg_delete(HKEY_CURRENT_USER, PLACES, &p);
        }
    }

    pub fn answer(&mut self, s: Said, window: &mut Window, cx: &mut Context<Self>) {
        match s {
            Said::Open(sizes, bytes, password) => {
                self.state = State::new(sizes.len());
                self.drawn = self.state.clone();
                self.last_leaf = sizes.len() as u32;
                self.base = sizes;
                (self.side, self.finding) = (if self.side == Side::Contents { Side::None } else { self.side }, false);
                self.found = Found::default();
                self.locked = None;
                self.password.update(cx, |p, cx| p.set_text("", cx));
                self.focus.focus(window, cx);
                self.seen = (0., 0.);
                let (round, a, b) = (self.round, self.answers.clone(), self.answers.clone());
                self.letters = Some(pages::letters(password.clone(), move |s| a.send((round, s)).is_ok()));
                self.jobs = Some(pages::changes(Arc::clone(&bytes), password.clone(), move |s| b.send((round, s)).is_ok()));
                (self.now, self.bytes, self.password_used) = (Some(Arc::clone(&bytes)), Some(bytes), password);
                self.arrange(cx);
                if let Some(p) = self.start.take() {
                    self.go(p, cx);
                }
                if let Some(p) = &self.path {
                    panels::remember(p);
                }
            }
            Said::Locked(wrong) => {
                self.locked = Some(wrong);
                self.password.focus_handle(cx).focus(window, cx);
            }
            Said::Failed => self.failed = true,
            Said::Fresh(v) => {
                if let Some(s) = self.versions.remove(&v) {
                    self.drawn = s;
                    self.drawn_version = v;
                    self.versions.retain(|k, _| *k > v);
                    self.asked.clear();
                }
            }
            Said::Page((i, w), v, Some(p)) => {
                let Some(leaf) = self.drawn.leaves.get(i).filter(|_| v == self.drawn_version).copied() else {
                    drop_later(vec![p], cx);
                    return;
                };
                let stamp = stamp(&leaf, &self.drawn, self.info.as_deref());
                let old = if w == SMALL {
                    self.small.insert(leaf.id, (stamp, p)).map(|s| s.1)
                } else {
                    let has = self.drawn.marks.iter().filter(|m| m.leaf == leaf.id).map(|m| (m.id, m.since)).collect();
                    self.sharp.insert(leaf.id, Sharp { wide: w, stamp, has, turn: leaf.turn, picture: p }).map(|s| s.picture)
                };
                drop_later(old.into_iter().collect(), cx);
            }
            Said::Page(_, _, None) => {}
            Said::Text(spot, t) => {
                if !self.found.what.is_empty() {
                    self.found.all.insert(spot, t.find(&self.found.what));
                }
                self.texts.insert(spot, t);
                if self.found.first {
                    self.jump_to_first(cx);
                }
            }
            Said::Info(None) => self.fixed = true,
            Said::Info(i) => self.info = i,
            Said::Built(PRINT, Ok(b)) => self.print_now(b, cx),
            Said::Built(v, Ok(b)) => {
                self.now = Some(Arc::clone(&b));
                if let Some(d) = &self.desk {
                    d.ask(|a| a.fresh = Some((v, b)));
                }
            }
            Said::Built(..) => self.say(t("N-am putut pune modificarea pe PDF-ul ăsta."), cx),
            Said::Saved(s) => self.was_saved(s, window, cx),
            Said::Added(files, bad) => self.bring_in(files, &bad, cx),
        }
    }

    pub fn unlock(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let p = self.password.read(cx).text().to_owned();
        if let Some(d) = self.desk.as_ref().filter(|_| !p.is_empty()) {
            d.ask(|a| a.password = Some(p));
            self.password.update(cx, |p, cx| p.set_text("", cx));
        }
    }

    // The pages in the window.

    pub fn size_of(&self, l: &Leaf) -> (f32, f32) {
        let (w, h) = if l.file == 0 {
            self.base.get(l.index).copied().unwrap_or((794., 1123.))
        } else {
            self.added.get(l.file - 1).and_then(|a| a.info.pages.get(l.index)).map_or((794., 1123.), |p| geom::size(p.crop, p.turned))
        };
        if l.turn.rem_euclid(180) == 90 { (h, w) } else { (w, h) }
    }

    /// After the pages themselves changed.
    pub fn arrange(&mut self, cx: &mut Context<Self>) {
        self.sizes = self.state.leaves.iter().map(|l| self.size_of(l)).collect();
        self.lay(cx);
    }

    pub fn view(&self) -> (f32, f32) {
        let r = self.room.get().size;
        (f32::from(r.width).max(50.), f32::from(r.height).max(50.))
    }
    /// The page looked at: the one a third of the way down.
    pub fn page(&self) -> usize {
        self.column.at(self.y + self.view().1 / 3.)
    }

    fn hold_in(&mut self) {
        let (w, h) = self.view();
        self.x = self.x.clamp(0., (self.column.width - w).max(0.));
        self.y = self.y.clamp(0., (self.column.height - h).max(0.));
    }

    /// Lays the pages for the room there is, keeping the place in the text.
    pub fn lay(&mut self, cx: &mut Context<Self>) {
        let (w, h) = self.view();
        let zoom = match self.fit {
            Fit::Free => self.zoom,
            Fit::Width => {
                let widest = self.sizes.iter().map(|s| s.0).fold(1., f32::max);
                ((w - GAP * 2. - 10.) / widest).clamp(0.1, 2.)
            }
            Fit::Page => {
                let s = self.sizes.get(self.page()).copied().unwrap_or((794., 1123.));
                ((w - GAP * 2. - 10.) / s.0).min((h - GAP * 2.) / s.1).clamp(0.05, 5.)
            }
        };
        self.zoom_at(zoom, (w / 2., 0.), cx);
        self.seen = (w, h);
    }

    /// Another zoom, with the paper under `at` staying there.
    fn zoom_at(&mut self, zoom: f32, at: (f32, f32), cx: &mut Context<Self>) {
        let (w, _) = self.view();
        let i = self.column.at(self.y + at.1);
        let old = self.column.pages.get(i).copied();
        let left = |c: &Column, x: f32, pw: f32| if c.width <= w { (w - pw) / 2. } else { (c.width - pw) / 2. - x };
        // Where on the page the point is, as a part of it.
        let part = old.map(|(top, pw, ph)| ((at.0 - left(&self.column, self.x, pw)) / pw, (self.y + at.1 - top) / ph));
        self.zoom = zoom;
        self.column = Column::new(&self.sizes, zoom);
        // Room under the last page, so the tools never stay over its end.
        self.column.height += TOOLS;
        if let (Some((px_, py)), Some(&(top, pw, ph))) = (part, self.column.pages.get(i)) {
            self.y = top + py * ph - at.1;
            self.x = if self.column.width <= w { 0. } else { (self.column.width - pw) / 2. + px_ * pw - at.0 };
        }
        self.hold_in();
        self.zoomed += 1;
        let turn = self.zoomed;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REST).await;
            let _ = this.update(cx, |this, cx| {
                if this.zoomed == turn {
                    this.zoomed = 0;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub fn zoom_by(&mut self, k: f32, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if self.sizes.is_empty() {
            return;
        }
        let (w, h) = self.view();
        let at = at.map_or((w / 2., h / 2.), |p| self.within(p));
        self.fit = Fit::Free;
        self.zoom_at((self.zoom * k).clamp(0.1, 5.), at, cx);
    }
    pub fn set_fit(&mut self, fit: Fit, cx: &mut Context<Self>) {
        let page = self.page();
        self.fit = fit;
        self.lay(cx);
        if fit == Fit::Page {
            self.go(page, cx);
        }
    }

    pub fn go(&mut self, page: usize, cx: &mut Context<Self>) {
        if let Some(p) = self.column.pages.get(page.min(self.column.pages.len().saturating_sub(1))) {
            self.y = p.0 - GAP;
            self.hold_in();
            cx.notify();
        }
    }
    pub fn scroll(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        self.x += dx;
        self.y += dy;
        self.hold_in();
        cx.notify();
    }
    /// Brings a part of a page into view, when it is not.
    pub fn reveal(&mut self, i: usize, r: geom::Rect, cx: &mut Context<Self>) {
        let (w, h) = self.view();
        let r = geom::moved(r, self.to_view(i));
        let (top, low) = (r.y0 as f32, r.y1 as f32);
        if top < 40. || low > h - TOOLS {
            self.y += top - h * 0.35;
        }
        let (left, right) = (r.x0 as f32, r.x1 as f32);
        if left < 10. || right > w - 20. {
            self.x += left - w * 0.3;
        }
        self.hold_in();
        cx.notify();
    }

    /// The page as the screen has it: left, top, width, height.
    pub fn place(&self, i: usize) -> (f32, f32, f32, f32) {
        let (w, _) = self.view();
        let (top, pw, ph) = self.column.pages[i];
        let left = if self.column.width <= w { (w - pw) / 2. } else { (self.column.width - pw) / 2. - self.x };
        (left, top - self.y, pw, ph)
    }
    pub fn page_info(&self, l: &Leaf) -> Page {
        let known = if l.file == 0 { self.info.as_ref().and_then(|i| i.pages.get(l.index)) } else { self.added.get(l.file - 1).and_then(|a| a.info.pages.get(l.index)) };
        known.cloned().unwrap_or_else(|| {
            let s = self.base.get(l.index).copied().unwrap_or((794., 1123.));
            Page { crop: geom::Rect::new(0., 0., f64::from(s.0) / geom::K, f64::from(s.1) / geom::K), ..Page::default() }
        })
    }
    /// From a page's measure to the window's points, from the corner of the paper.
    pub fn to_view(&self, i: usize) -> Affine {
        let l = self.state.leaves[i];
        let p = self.page_info(&l);
        let (left, top, pw, _) = self.place(i);
        let turned = p.turned + l.turn;
        let k = f64::from(pw) / f64::from(geom::size(p.crop, turned).0).max(1.);
        Affine::translate((f64::from(left), f64::from(top))) * Affine::scale(k) * geom::seen(p.crop, turned)
    }
    pub fn within(&self, p: Point<Pixels>) -> (f32, f32) {
        let r = self.room.get();
        (f32::from(p.x - r.left()), f32::from(p.y - r.top()))
    }
    /// The page under a point of the window, and where on it, in its own measure.
    pub fn spot(&self, p: Point<Pixels>, near: bool) -> Option<(usize, geom::Point)> {
        let (x, y) = self.within(p);
        let i = self.column.at(self.y + y);
        if i >= self.sizes.len() {
            return None;
        }
        let (left, top, w, h) = self.place(i);
        let on = (left..left + w).contains(&x) && (top..top + h).contains(&y);
        (on || near).then(|| (i, self.to_view(i).inverse() * geom::Point::new(x.into(), y.into())))
    }

    /// Asks for the pages in view as sharp as the screen, then their neighbours and the small ones.
    pub fn fetch(&mut self, scale: f32, cx: &mut Context<Self>) {
        let Some(desk) = self.desk.clone().filter(|_| !self.sizes.is_empty()) else { return };
        let (_, h) = self.view();
        let seen = self.column.between(self.y, self.y + h);
        let wide = |i: usize| ((self.column.pages[i].1 * scale).round() as u32).max(1);
        let near = seen.start.saturating_sub(2)..(seen.end + 2).min(self.sizes.len());
        let info = self.info.as_deref();
        let at = |id: u32| self.drawn.leaves.iter().position(|l| l.id == id);
        let mut list: Vec<Want> = vec![];
        if self.zoomed == 0 {
            for i in seen.clone().chain(near.clone().filter(|i| !seen.contains(i))) {
                let Some(d) = at(self.state.leaves[i].id) else { continue };
                let (w, s) = (wide(i), stamp(&self.drawn.leaves[d], &self.drawn, info));
                if self.sharp.get(&self.state.leaves[i].id).is_none_or(|p| p.wide != w || p.stamp != s) {
                    list.push((d, w));
                }
            }
        }
        if self.side == Side::Pages {
            let (a, b) = self.small_wanted.get();
            for i in a..b.min(self.sizes.len()) {
                let Some(d) = at(self.state.leaves[i].id) else { continue };
                let s = stamp(&self.drawn.leaves[d], &self.drawn, info);
                if self.small.get(&self.state.leaves[i].id).is_none_or(|p| p.0 != s) {
                    list.push((d, SMALL));
                }
            }
        }
        let keep: Vec<u32> = near.clone().map(|i| self.state.leaves[i].id).collect();
        let gone: Vec<u32> = self.sharp.keys().filter(|i| !keep.contains(i)).copied().collect();
        let gone = gone.into_iter().filter_map(|i| self.sharp.remove(&i)).map(|s| s.picture).collect();
        drop_later(gone, cx);
        if list != self.asked {
            self.asked.clone_from(&list);
            desk.ask(|a| a.list = list);
        }
        // The letters: of what is seen first, of every page while something is looked for.
        let mut read: Vec<Spot> = vec![];
        let more = if self.found.what.is_empty() { 0..0 } else { 0..self.sizes.len() };
        for i in seen.chain(more) {
            let l = self.state.leaves[i];
            let s = (l.file, l.index);
            if !self.texts.contains_key(&s) && !read.contains(&s) {
                read.push(s);
            }
        }
        if read != self.read_asked
            && let (Some(d), Some(b)) = (&self.letters, &self.bytes)
        {
            self.read_asked.clone_from(&read);
            let list = read.into_iter().map(|s| (s, if s.0 == 0 { Arc::clone(b) } else { Arc::clone(&self.added[s.0 - 1].bytes) })).collect();
            d.ask(|a| *a = list);
        }
    }

    // Text.

    pub fn text_at(&self, i: usize) -> Option<&Arc<Text>> {
        let l = self.state.leaves.get(i)?;
        self.texts.get(&(l.file, l.index))
    }
    pub fn ordered(&self) -> Option<Chosen> {
        self.chosen.map(|(a, b)| if a <= b { (a, b) } else { (b, a) }).filter(|(a, b)| a != b)
    }
    /// The letters chosen on a page.
    pub fn chosen_on(&self, i: usize) -> Option<Range<usize>> {
        let (a, b) = self.ordered()?;
        if i < a.0 || i > b.0 {
            return None;
        }
        let all = self.text_at(i)?.0.len();
        Some(if i == a.0 { a.1 } else { 0 }..if i == b.0 { b.1 } else { all })
    }
    pub fn chosen_text(&self) -> String {
        let Some((a, b)) = self.ordered() else { return String::new() };
        let parts: Vec<String> = (a.0..=b.0).filter_map(|i| Some(self.text_at(i)?.string(self.chosen_on(i)?))).collect();
        parts.join("\n").trim().replace('\n', "\r\n")
    }
    pub fn copy(&mut self, cx: &mut Context<Self>) {
        let text = self.chosen_text();
        if !text.is_empty() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            self.say(t("Textul e copiat."), cx);
        }
    }
    pub fn choose_page(&mut self, cx: &mut Context<Self>) {
        let i = self.page();
        if let Some(n) = self.text_at(i).map(|t| t.0.len()) {
            self.chosen = Some(((i, 0), (i, n)));
            cx.notify();
        }
    }

    // Finding.

    pub fn look_for(&mut self, cx: &mut Context<Self>) {
        self.found = Found { what: text::needle(self.search.read(cx).text()), first: true, ..Found::default() };
        if !self.found.what.is_empty() {
            self.found.all = self.texts.iter().map(|(s, t)| (*s, t.find(&self.found.what))).collect();
        }
        self.jump_to_first(cx);
        cx.notify();
    }
    /// Every place found, in the order of the pages.
    pub fn hits(&self) -> Vec<(usize, Range<usize>)> {
        self.state.leaves.iter().enumerate().flat_map(|(i, l)| self.found.all.get(&(l.file, l.index)).into_iter().flatten().map(move |r| (i, r.clone()))).collect()
    }
    /// Whether every page was looked through.
    pub fn looked(&self) -> bool {
        self.state.leaves.iter().all(|l| self.texts.contains_key(&(l.file, l.index)))
    }
    fn jump_to_first(&mut self, cx: &mut Context<Self>) {
        let (now, hits) = (self.page(), self.hits());
        // The first one from where the reader is; the ones before it only once all is read.
        let next = hits.iter().position(|h| h.0 >= now);
        let until = next.map_or(self.sizes.len(), |i| hits[i].0);
        let read = (now..until).all(|i| self.text_at(i).is_some());
        if let Some(i) = next.filter(|_| read).or_else(|| (self.looked() && !hits.is_empty()).then_some(0)) {
            self.found.first = false;
            self.show_hit(i, &hits, cx);
        }
    }
    pub fn step_hit(&mut self, back: bool, cx: &mut Context<Self>) {
        let hits = self.hits();
        if !hits.is_empty() {
            let n = hits.len();
            self.show_hit((self.found.at + if back { n - 1 } else { 1 }) % n, &hits, cx);
        }
    }
    fn show_hit(&mut self, at: usize, hits: &[(usize, Range<usize>)], cx: &mut Context<Self>) {
        self.found.at = at;
        let (i, r) = &hits[at];
        if let Some(f) = self.text_at(*i).and_then(|t| text::frame(&t.strips(r.clone()))) {
            self.reveal(*i, f, cx);
        }
    }

    pub fn follow(&mut self, to: &read::To, file: usize, cx: &mut Context<Self>) {
        match to {
            read::To::Web(at) => {
                util::open(at);
            }
            read::To::Page(p, high) => {
                let Some(i) = self.state.leaves.iter().position(|l| l.file == file && l.index == *p) else { return };
                self.go(i, cx);
                if let Some(y) = high {
                    let x = self.page_info(&self.state.leaves[i]).crop.x0;
                    let v = self.to_view(i) * geom::Point::new(x, *y);
                    self.scroll(0., v.y as f32 - GAP, cx);
                }
            }
        }
    }
}

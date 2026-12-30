//! What is drawn over the pages: what is chosen and found, the marks being moved, the tools.

use foi::edit::{Kind, Mark, Rgb};
use foi::geom::{self, Affine, K, Quad};
use foi::letters::{self, Step};
use gpui::{CursorStyle, PathBuilder, Rgba, img, point};

use super::tools::INKS;
use super::*;

fn ink(c: Rgb, a: f32) -> Rgba {
    Rgba { r: f32::from(c[0]) / 255., g: f32::from(c[1]) / 255., b: f32::from(c[2]) / 255., a }
}

/// Something drawn in the window's points, from the corner of the paper.
enum Ink {
    Area(Quad, Rgba),
    Line(Vec<geom::Point>, f64, Rgba),
    Letters(Vec<Step>, Affine, Rgba),
}

impl Ink {
    fn paint(self, o: Point<Pixels>, window: &mut Window) {
        let at = |p: geom::Point| point(o.x + px(p.x as f32), o.y + px(p.y as f32));
        let (b, color) = match self {
            Self::Area(q, c) => {
                let mut b = PathBuilder::fill();
                b.add_polygon(&q.map(at), true);
                (b, c)
            }
            Self::Line(p, wide, c) => {
                let Some(first) = p.first() else { return };
                let mut b = PathBuilder::stroke(px((wide as f32).max(0.6)));
                b.move_to(at(*first));
                if p.len() == 1 {
                    b.line_to(at(*first + geom::Vec2::new(0.6, 0.6)));
                }
                for (i, q) in p.iter().enumerate().skip(1) {
                    match p.get(i + 1) {
                        // Through the middles, with the points as handles: no corners.
                        Some(n) => b.curve_to(at(q.midpoint(*n)), at(*q)),
                        None => b.line_to(at(*q)),
                    }
                }
                (b, c)
            }
            Self::Letters(all, to, c) => {
                let mut b = PathBuilder::fill();
                for s in all {
                    match s {
                        Step::Move(p) => b.move_to(at(to * p)),
                        Step::Line(p) => b.line_to(at(to * p)),
                        Step::Curve(p, q, e) => b.cubic_bezier_to(at(to * e), at(to * p), at(to * q)),
                        Step::Close => b.close(),
                    }
                }
                (b, c)
            }
        };
        if let Ok(p) = b.build() {
            window.paint_path(p, color);
        }
    }
}

fn quad(q: &Quad, v: Affine) -> Quad {
    q.map(|p| v * p)
}
fn scale(v: Affine) -> f64 {
    v.determinant().abs().sqrt()
}

fn mark(m: &Mark, v: Affine, out: &mut Vec<Ink>) {
    let to = v * m.at;
    match &m.kind {
        Kind::Strips(how, all) => {
            for q in all {
                let q = quad(q, to);
                match how {
                    How::Over => out.push(Ink::Area(q, ink(m.color, 0.45))),
                    _ => {
                        let part = if *how == How::Under { 0.1 } else { 0.48 };
                        out.push(Ink::Line(vec![q[0].lerp(q[3], part), q[1].lerp(q[2], part)], (q[3] - q[0]).hypot() * 0.055, ink(m.color, 1.)));
                    }
                }
            }
        }
        Kind::Ink(lines, wide) => out.extend(lines.iter().map(|l| Ink::Line(l.iter().map(|p| to * *p).collect(), wide * scale(to), ink(m.color, 1.)))),
        Kind::Words(text, size, hand) => out.push(Ink::Letters(letters::outlines(text, *size, *hand), to, ink(m.color, 1.))),
        Kind::Note(_) => {
            let r = m.room();
            let c = |x: f64, y: f64| to * geom::Point::new(r.x0 + r.width() * x, r.y0 + r.height() * y);
            out.push(Ink::Area([c(0.05, 0.05), c(0.95, 0.05), c(0.95, 0.95), c(0.05, 0.95)], ink(m.color, 1.)));
            for y in [0.7, 0.5, 0.3] {
                out.push(Ink::Line(vec![c(0.22, y), c(0.78, y)], 1.2 * scale(to), ink([60, 50, 20], 0.8)));
            }
        }
        // A picture is an element of its own.
        Kind::Picture(_) => {}
    }
}

/// A frame at a place of the paper.
fn at(r: geom::Rect) -> gpui::Div {
    div().absolute().left(px(r.x0 as f32)).top(px(r.y0 as f32)).w(px(r.width() as f32)).h(px(r.height() as f32))
}

fn same_shape(p: &RenderImage, w: f32, h: f32) -> bool {
    let s = p.size(0);
    let k = (s.width.0 as f32 / s.height.0.max(1) as f32) / (w / h.max(1.));
    (0.96..1.04).contains(&k)
}

impl Pdfs {
    pub fn cursor(&self) -> CursorStyle {
        match self.hold {
            Some(Hold::Paper(..) | Hold::Move(..)) => return CursorStyle::ClosedHand,
            Some(Hold::Text) => return CursorStyle::IBeam,
            Some(Hold::Grow(..)) => return CursorStyle::ResizeUpLeftDownRight,
            _ => {}
        }
        match self.tool {
            Tool::Pick => match self.over {
                Over::Nothing => CursorStyle::Arrow,
                Over::Text => CursorStyle::IBeam,
                Over::Mark | Over::Note(_) => CursorStyle::OpenHand,
                Over::Link(_) | Over::Field => CursorStyle::PointingHand,
            },
            Tool::Strip(_) => CursorStyle::IBeam,
            _ => CursorStyle::Crosshair,
        }
    }

    pub fn bar(&self) -> Option<(f32, f32)> {
        let h = self.view().1;
        let more = self.column.height - h;
        (more > 1.).then(|| {
            let len = (h * h / self.column.height).max(32.);
            (self.y / more * (h - len), len)
        })
    }

    fn picture_of(&mut self, p: &Arc<foi::edit::Picture>) -> Option<Arc<RenderImage>> {
        let key = Arc::as_ptr(p) as usize;
        if let Some(i) = self.pictures.get(&key) {
            return Some(Arc::clone(i));
        }
        let mut bgra: Vec<u8> = Vec::with_capacity(p.rgb.len() / 3 * 4);
        for (i, c) in p.rgb.chunks_exact(3).enumerate() {
            bgra.extend([c[2], c[1], c[0], p.alpha.get(i).copied().unwrap_or(255)]);
        }
        let i = Arc::new(RenderImage::new([image::Frame::new(image::RgbaImage::from_raw(p.wide, p.high, bgra)?)]));
        self.pictures.insert(key, Arc::clone(&i));
        Some(i)
    }

    pub fn paper(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.failed || self.locked.is_some() || self.path.is_none() {
            return self.empty(window, cx);
        }
        let h = self.view().1;
        let k = window.scale_factor();
        let snap = |v: f32| px((v * k).round() / k);
        let shown = self.column.between(self.y, self.y + h);
        let mut inks: Vec<Ink> = vec![];
        let mut above: Vec<AnyElement> = vec![];
        let mut all: Vec<AnyElement> = vec![];
        let hits = if self.found.what.is_empty() { vec![] } else { self.hits() };
        for i in shown {
            let (left, top, pw, ph) = self.place(i);
            let leaf = self.state.leaves[i];
            let sharp = self.sharp.get(&leaf.id).filter(|s| s.turn == leaf.turn && same_shape(&s.picture, pw, ph));
            let picture = sharp.map(|s| Arc::clone(&s.picture)).or_else(|| self.small.get(&leaf.id).map(|s| Arc::clone(&s.1)).filter(|p| same_shape(p, pw, ph)));
            all.push(
                div().absolute().left(snap(left)).top(snap(top)).w(snap(pw)).h(snap(ph)).bg(gpui::white()).shadow(theme::elev_2()).children(picture.map(|p| img(p).size_full().object_fit(gpui::ObjectFit::Fill))).into_any_element(),
            );
            let v = self.to_view(i);
            // The marks the picture does not have yet, and the one that is lifted.
            let missing: Vec<Mark> = self
                .state
                .marks
                .iter()
                .filter(|m| m.leaf == leaf.id)
                .filter(|m| !(sharp.is_some_and(|s| s.has.contains(&(m.id, m.since))) || self.typing.as_ref().is_some_and(|t| t.old == Some(m.id))))
                .cloned()
                .collect();
            for m in &missing {
                mark(m, v, &mut inks);
                if let Kind::Picture(p) = &m.kind {
                    let c = (v * m.at).as_coeffs();
                    if c[1].abs() < 0.01
                        && c[2].abs() < 0.01
                        && let Some(p) = self.picture_of(p)
                    {
                        above.push(at(geom::moved(m.on_page(), v)).child(img(p).size_full().object_fit(gpui::ObjectFit::Fill)).into_any_element());
                    }
                }
            }
            if let Some(text) = self.text_at(i) {
                for (n, (_, r)) in hits.iter().enumerate().filter(|(_, h)| h.0 == i) {
                    let c = if n == self.found.at { ink([255, 140, 0], 0.5) } else { ink([255, 220, 60], 0.4) };
                    inks.extend(text.strips(r.clone()).iter().map(|q| Ink::Area(quad(q, v), c)));
                }
                if let Some(r) = self.chosen_on(i) {
                    inks.extend(text.strips(r).iter().map(|q| Ink::Area(quad(q, v), ink([51, 132, 255], 0.32))));
                }
            }
            if let Some(Hold::Ink(j, line)) = &self.hold
                && *j == i
            {
                inks.push(Ink::Line(line.iter().map(|p| v * *p).collect(), self.pen * scale(v), ink(self.ink(Tool::Pen), 1.)));
            }
            // Where there is something to fill in.
            if let Some(info) = self.info.as_ref().filter(|_| leaf.file == 0) {
                above.extend(info.fields.iter().filter(|f| f.page == leaf.index).map(|f| at(geom::moved(f.at, v)).rounded(px(2.)).bg(ink([51, 132, 255], 0.10)).into_any_element()));
            }
            if let Some(m) = missing.iter().find(|m| Some(m.id) == self.lifted && m.moves()) {
                above.extend(self.frame(geom::moved(m.on_page(), v), m.grows()));
            } else if let Some(r) = self.lifted_mark().filter(|m| m.leaf == leaf.id && !m.moves()).map(|m| geom::moved(m.on_page(), v)) {
                above.extend(self.frame(r, false));
            }
            if let Some(o) = self.old.filter(|o| o.0 == i).and_then(|o| self.olds(i).into_iter().find(|x| x.id == o.1)) {
                above.extend(self.frame(geom::moved(o.at, v), false));
            }
        }
        // Held only while the pages with them are in the window.
        if self.lifted.is_none() && self.pictures.len() > 6 {
            let old = self.pictures.drain().map(|p| p.1).collect();
            drop_later(old, cx);
        }
        div()
            .relative()
            .size_full()
            .children(all)
            .child(canvas(|_, _, _| {}, move |b, (), window, _| inks.into_iter().for_each(|i| i.paint(b.origin, window))).absolute().inset_0())
            .children(above)
            .children(self.bar().map(|(at, len)| div().absolute().right(px(4.)).top(px(at)).w(px(5.)).h(px(len)).rounded_full().bg(gpui::rgba(0x8080_80a0))))
            .into_any_element()
    }

    fn frame(&self, r: geom::Rect, grows: bool) -> Vec<AnyElement> {
        let r = r.inflate(3., 3.);
        let mut out = vec![at(r).border_1().border_color(theme::signal()).rounded(px(2.)).into_any_element()];
        if grows {
            out.push(at(geom::Rect::new(r.x1 - 6., r.y1 - 6., r.x1 + 6., r.y1 + 6.)).rounded_full().bg(gpui::white()).border_2().border_color(theme::signal()).into_any_element());
        }
        out
    }

    /// The colours, for the tool or for the mark that is chosen.
    fn colors(&self, now: Rgb, cx: &mut Context<Self>) -> Vec<AnyElement> {
        INKS.iter()
            .enumerate()
            .map(|(n, c)| {
                div()
                    .id(("ink", n))
                    .a11y_toggle(t("Culoare"), *c == now)
                    .flex_none()
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .when(*c == now, |d| d.border_2().border_color(theme::text_subtle()))
                    .hover(|s| s.bg(theme::wash()))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| this.set_ink(n, cx)))
                    .child(div().size(px(14.)).rounded_full().bg(ink(*c, 1.)).border_1().border_color(theme::line()))
                    .into_any_element()
            })
            .collect()
    }

    fn float() -> gpui::Div {
        div().flex().items_center().gap(theme::s_2()).p(theme::s_4()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_float())
    }

    /// What stands over the paper: the tools, finding, what goes with what is chosen, typing.
    pub fn over_paper(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (w, h) = self.view();
        let mut all: Vec<AnyElement> = vec![];
        // The tools.
        let tools: [(Tool, Icon, &'static str); 10] = [
            (Tool::Pick, Icon::Cursor, t("Alege text (V)")),
            (Tool::Strip(How::Over), Icon::Marker, t("Evidențiază (H)")),
            (Tool::Strip(How::Under), Icon::Underline, t("Subliniază (U)")),
            (Tool::Strip(How::Through), Icon::Strike, t("Taie cu o linie")),
            (Tool::Pen, Icon::Brush, t("Desenează (P)")),
            (Tool::Words, Icon::Font, t("Scrie pe pagină (T)")),
            (Tool::Note, Icon::Note, t("Pune o notă (N)")),
            (Tool::Sign, Icon::Sign, t("Semnează")),
            (Tool::Picture, Icon::Image, t("Pune o poză")),
            (Tool::Rub, Icon::Eraser, t("Șterge ce ai pus")),
        ];
        let (back, forth) = self.past.has();
        let colored = matches!(self.tool, Tool::Strip(_) | Tool::Pen | Tool::Words | Tool::Note);
        let mut bar = Self::float();
        for (n, (tool, icon, label)) in tools.into_iter().enumerate() {
            bar = bar.child(Self::tool(("tool", n), icon, label, cx, move |this, window, cx| this.choose_tool(tool, window, cx)).selected(self.tool == tool));
        }
        bar = bar.when(colored, |d| d.child(Self::line()).children(self.colors(self.ink(self.tool), cx)));
        if matches!(self.tool, Tool::Pen | Tool::Words) {
            let words = self.tool == Tool::Words;
            let now = if words { self.letters_size } else { self.pen };
            let step = move |this: &mut Self, up: bool, cx: &mut Context<Self>| {
                if words {
                    this.letters_size = (this.letters_size + if up { 2. } else { -2. }).clamp(6., 72.);
                } else {
                    this.pen = (this.pen + if up { 1. } else { -1. }).clamp(1., 20.);
                }
                cx.notify();
            };
            bar = bar
                .child(Self::line())
                .child(Self::word("thin", "−".into(), t("Mai mic"), cx, move |this, _, cx| step(this, false, cx)))
                .child(div().w(px(20.)).flex().justify_center().text_size(theme::fs_12()).child(format!("{now:.0}")))
                .child(Self::word("thick", "+".into(), t("Mai mare"), cx, move |this, _, cx| step(this, true, cx)));
        }
        bar = bar
            .child(Self::line())
            .child(Self::tool("undo", Icon::Undo, t("Înapoi (Ctrl+Z)"), cx, |t, _, cx| t.undo(false, cx)).disabled(!back))
            .child(Self::tool("redo", Icon::Redo, t("Refă (Ctrl+Y)"), cx, |t, _, cx| t.undo(true, cx)).disabled(!forth));
        if !window.is_fullscreen() {
            all.push(div().absolute().bottom(px(16.)).left_0().right_0().flex().justify_center().child(bar.occlude()).into_any_element());
        }
        // Finding.
        if self.finding {
            let hits = self.hits().len();
            let what = if self.found.what.is_empty() {
                String::new()
            } else if hits == 0 {
                if self.looked() { t("Nu e").to_owned() } else { t("Caut…").to_owned() }
            } else {
                format!("{} / {hits}{}", self.found.at + 1, if self.looked() { "" } else { "+" })
            };
            all.push(
                div()
                    .absolute()
                    .top(px(12.))
                    .right(px(20.))
                    .child(motion::appear(
                        Self::float()
                            .occlude()
                            .child(components::field(&self.search, window, cx).w(px(240.)))
                            .child(div().min_w(px(56.)).flex().justify_center().text_size(theme::fs_12()).text_color(theme::text_muted()).child(what))
                            .child(Self::tool("prev", Icon::ArrowUp, t("Cel dinainte (Shift+Enter)"), cx, |t, _, cx| t.step_hit(true, cx)))
                            .child(Self::tool("next", Icon::ArrowUp, t("Următorul (Enter)"), cx, |t, _, cx| t.step_hit(false, cx)).turn(std::f32::consts::PI))
                            .child(Self::tool("stop", Icon::Close, t("Închide căutarea"), cx, Self::end_finding)),
                        "finding",
                        0.,
                        -motion::SLIDE,
                    ))
                    .into_any_element(),
            );
        }
        if self.hold.is_none() && self.typing.is_none() {
            all.extend(self.chosen_bar(w, h, cx));
        }
        all.extend(self.typing_box(window, cx));
        all.extend(self.choices(cx));
        match &self.over {
            Over::Link(to) => {
                let to: String = to.chars().take(120).collect();
                all.push(div().absolute().left(px(12.)).bottom(px(16.)).max_w(px(w * 0.7)).child(Self::float().px(theme::s_12()).text_size(theme::fs_12()).child(to)).into_any_element());
            }
            Over::Note(text) if self.hold.is_none() && self.typing.is_none() => {
                let (x, y) = self.within(self.pointer);
                all.push(
                    div()
                        .absolute()
                        .left(px((x + 14.).min(w - 290.).max(4.)))
                        .top(px((y + 18.).min(h - 80.)))
                        .child(Self::float().px(theme::s_12()).py(theme::s_8()).max_w(px(280.)).child(div().min_w_0().child(text.clone())))
                        .into_any_element(),
                );
            }
            _ => {}
        }
        div().absolute().inset_0().overflow_hidden().children(all).into_any_element()
    }

    /// The small bar beside the text or the mark that is chosen.
    fn chosen_bar(&mut self, w: f32, h: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (r, bar, wide) = if let Some(m) = self.lifted_mark().cloned() {
            let r = geom::moved(m.on_page(), self.to_view(self.leaf_at(m.leaf)?));
            let colors = !matches!(m.kind, Kind::Picture(_));
            let words = matches!(m.kind, Kind::Words(..) | Kind::Note(_));
            let bar = Self::float()
                .when(colors, |d| d.children(self.colors(m.color, cx)).child(Self::line()))
                .when(words, |d| {
                    d.child(Self::tool("edit", Icon::Rename, t("Schimbă textul"), cx, |this, window, cx| {
                        if let Some(m) = this.lifted_mark().cloned() {
                            this.edit_mark(&m, window, cx);
                        }
                    }))
                })
                .child(Self::tool("rub", Icon::Trash, t("Șterge (Delete)"), cx, |t, _, cx| t.remove(cx)));
            (r, bar, 60. + if colors { 160. } else { 0. })
        } else if let Some((i, id)) = self.old {
            let o = self.olds(i).into_iter().find(|o| o.id == id)?;
            let bar = Self::float().child(Self::tool("rub", Icon::Trash, t("Șterge (Delete)"), cx, |this, _, cx| {
                if this.can(cx) {
                    this.remove(cx);
                }
            }));
            (geom::moved(o.at, self.to_view(i)), bar, 50.)
        } else {
            let (_, b) = self.ordered().filter(|_| self.tool == Tool::Pick)?;
            let i = b.0;
            let r = self.text_at(i).and_then(|t| foi::text::frame(&t.strips(self.chosen_on(i)?)))?;
            let strip = |how: How| {
                move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                    let color = this.ink(Tool::Strip(how));
                    this.strip(how, color, cx);
                }
            };
            let bar = Self::float()
                .child(Self::tool("copy", Icon::Copy, t("Copiază (Ctrl+C)"), cx, |t, _, cx| t.copy(cx)))
                .child(Self::tool("over", Icon::Marker, t("Evidențiază"), cx, strip(How::Over)))
                .child(Self::tool("under", Icon::Underline, t("Subliniază"), cx, strip(How::Under)))
                .child(Self::tool("through", Icon::Strike, t("Taie cu o linie"), cx, strip(How::Through)));
            (geom::moved(r, self.to_view(i)), bar, 160.)
        };
        // Out of sight, there is nothing to stand beside.
        if r.y1 < 0. || r.y0 > f64::from(h) {
            return None;
        }
        let x = (((r.x0 + r.x1) / 2.) as f32 - wide / 2.).clamp(8., (w - wide - 24.).max(8.));
        let (above, below) = (r.y0 as f32 - 50., r.y1 as f32 + 10.);
        let y = if below + 44. < h - TOOLS { below } else { above.max(8.) };
        Some(div().absolute().left(px(x)).top(px(y)).child(bar.occlude()).into_any_element())
    }

    fn typing_box(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ty = self.typing.as_ref()?;
        let i = self.leaf_at(ty.leaf)?;
        let v = self.to_view(i);
        let (w, _) = self.view();
        let el = match ty.what {
            What::Field(n) => {
                let fld = self.info.as_ref()?.fields.get(n)?;
                let r = geom::moved(fld.at, v);
                let size = (if fld.size > 0. { fld.size * scale(v) } else { r.height() * 0.6 }).clamp(9., 40.);
                at(geom::Rect::new(r.x0, r.y0, r.x1.max(r.x0 + 40.), r.y1.max(r.y0 + 18.))).flex().items_center().px(px(2.)).text_size(px(size as f32)).line_height(px((size * 1.3) as f32))
            }
            What::Words => {
                let size = ty.old.and_then(|o| self.state.marks.iter().find(|m| m.id == o)).map_or(self.letters_size, |m| if let Kind::Words(_, s, _) = m.kind { s } else { self.letters_size });
                let r = geom::moved(geom::Rect::new(0., -size * letters::LINE, 1., 0.), v * ty.at);
                let tall = r.height().clamp(12., 140.);
                let left = (r.x0 as f32).clamp(0., (w - 120.).max(0.));
                let shown = self.typed.read(cx).text();
                let wide = (letters::size(shown, size, foi::letters::Hand::Print).0 * scale(v * ty.at)) as f32 + 40.;
                div().absolute().left(px(left)).top(px(r.y0 as f32)).w(px(wide.max(160.).min(w - left - 10.))).h(px(tall as f32)).flex().items_center().text_size(px((tall / letters::LINE) as f32)).line_height(px(tall as f32))
            }
            What::Note => {
                let p = v * ty.at * geom::Point::new(0., 0.);
                div().absolute().left(px((p.x as f32).clamp(4., (w - 290.).max(4.)))).top(px(p.y as f32 + 6.)).w(px(280.)).p(theme::s_8()).rounded(theme::r_8()).shadow(theme::elev_float())
            }
        };
        let _ = window;
        Some(el.occlude().bg(gpui::white()).text_color(gpui::black()).border_1().border_color(theme::signal()).child(div().flex_1().min_w_0().child(self.typed.clone())).into_any_element())
    }

    /// The choices of a field.
    fn choices(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let n = self.list?;
        let info = Arc::clone(self.info.as_ref()?);
        let fld = info.fields.get(n)?;
        let read::Ask::Choice(all) = &fld.ask else { return None };
        let i = self.state.leaves.iter().position(|l| l.file == 0 && l.index == fld.page)?;
        let r = geom::moved(fld.at, self.to_view(i));
        let now = self.value(fld);
        let rows = all.iter().enumerate().map(|(k, c)| {
            let text = c.clone();
            components::MenuRow::new(("choice", k), c.clone()).marks(true).checked(*c == now).on_click(cx.listener(move |this, _, _, cx| this.pick_choice(n, text.clone(), cx)))
        });
        let list = div().id("choices").occlude().absolute().left(px(r.x0 as f32)).top(px(r.y1 as f32 + 2.)).min_w(px((r.width() as f32).max(140.))).max_h(px(280.)).overflow_y_scroll().py(theme::s_4()).rounded(theme::r_12()).bg(theme::overlay()).shadow(theme::elev_menu()).children(rows);
        Some(list.into_any_element())
    }

    /// Nothing opened, or it could not be.
    fn empty(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let middle = || div().size_full().flex().flex_col().items_center().justify_center().gap(theme::s_16());
        let icon = |i: Icon, s: f32| gpui::svg().path(i.path()).size(px(s)).text_color(theme::text_subtle());
        let muted = |s: &'static str| div().text_color(theme::text_muted()).child(s);
        if self.failed {
            return middle().child(muted(t("Nu pot citi fișierul ăsta: nu e PDF sau e stricat."))).into_any_element();
        }
        if let Some(wrong) = self.locked {
            return middle()
                .child(icon(Icon::Lock, 40.))
                .child(muted(if wrong { t("Parola nu e bună. Mai încearcă.") } else { t("PDF-ul ăsta are parolă.") }))
                .child(components::field(&self.password, window, cx).w(px(260.)))
                .child(Button::new("unlock", t("Deschide")).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| this.unlock(window, cx))))
                .into_any_element();
        }
        let recent = panels::recent();
        let rows = recent.into_iter().take(8).enumerate().map(|(i, p)| {
            let dir = p.parent().map(|d| d.display().to_string()).unwrap_or_default();
            let n = name(&p);
            div()
                .id(("recent", i))
                .a11y_button(n.clone())
                .w_full()
                .px(theme::s_12())
                .py(theme::s_8())
                .rounded(theme::r_8())
                .cursor_pointer()
                .hover(|s| s.bg(theme::wash()))
                .on_click(cx.listener(move |this, _, window, cx| this.open(p.clone(), window, cx)))
                .child(div().w_full().truncate().child(n))
                .child(theme::type_detail(div()).w_full().truncate().child(dir))
        });
        let rows: Vec<_> = rows.collect();
        middle()
            .child(icon(Icon::KfDocuments, 64.))
            .child(muted(t("Trage aici un PDF.")))
            .child(Button::new("choose", t("Alege un PDF")).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| this.choose(window, cx))))
            .when(!rows.is_empty(), |d| d.child(div().w(px(420.)).max_w_full().mt(theme::s_8()).flex().flex_col().child(theme::type_detail(div()).px(theme::s_12()).pb(theme::s_4()).child(t("Deschise de curând"))).children(rows)))
            .into_any_element()
    }
}

const _: f64 = K;

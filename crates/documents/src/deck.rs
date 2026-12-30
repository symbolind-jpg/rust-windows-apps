//! The slides of a PowerPoint file: one under the other, or one at a time on the whole screen.

use std::rc::Rc;
use std::sync::Arc;

use arke_ui::scrollbar::{self, ScrollbarDrag};
use arke_ui::theme::{self, UiFont as _};
use comun::{f, t};
use gpui::{AnyElement, App, Context, FocusHandle, Focusable, FontWeight, HighlightStyle, KeyDownEvent, MouseButton, ObjectFit, ScrollHandle, ScrollEvent, StyledText, UnderlineStyle, Window, div, img, point, prelude::*, px, rgb};

use crate::slides::{Deck, Item, Line, Look, What};
use crate::word::Align;

const GAP: f32 = 24.;

pub struct Show {
    pub deck: Deck,
    focus: FocusHandle,
    scroll: ScrollHandle,
    bar: ScrollbarDrag,
    /// The slide on the whole screen.
    pub alone: Option<usize>,
    pub zoom: f32,
    pub find: String,
    pub found: Vec<usize>,
    at: usize,
}

impl Focusable for Show {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn letters(lines: &[Line], k: f32) -> Vec<AnyElement> {
    let style = |l: &Look| HighlightStyle { color: l.color.map(|c| rgb(c).into()), font_weight: l.bold.then_some(FontWeight::BOLD), font_style: l.italic.then_some(gpui::FontStyle::Italic), underline: l.underline.then(|| UnderlineStyle { thickness: px(1.), ..UnderlineStyle::default() }), ..HighlightStyle::default() };
    lines
        .iter()
        .map(|l| {
            let mut text = String::new();
            let mut looks = vec![];
            for (s, look) in &l.runs {
                let from = text.len();
                text.push_str(s);
                looks.push((from..text.len(), style(look)));
            }
            let size = l.runs.iter().max_by_key(|r| r.0.len()).map_or(l.look.size, |r| r.1.size) * k;
            let color = l.runs.first().map_or(l.look.color, |r| r.1.color).unwrap_or(0x1A_1A_1A);
            div()
                .flex()
                .pl(px(l.left * k))
                .pt(px(l.before * k))
                .text_size(px(size.max(1.)))
                .line_height(px((size * 1.2).max(1.)))
                .text_color(rgb(color))
                .children(l.bullet.clone().map(|b| div().flex_none().w(px(size * 1.1)).child(b)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .map(|d| match l.align {
                            Align::Left => d,
                            Align::Center => d.text_center(),
                            Align::Right => d.text_right(),
                        })
                        .child(if text.is_empty() { StyledText::new(" ") } else { StyledText::new(text).with_highlights(looks) }),
                )
                .into_any_element()
        })
        .collect()
}

fn item(i: &Item, k: f32) -> AnyElement {
    let base = div().absolute().left(px(i.at.x * k)).top(px(i.at.y * k)).w(px((i.at.w * k).max(1.))).h(px((i.at.h * k).max(1.)));
    match &i.what {
        What::Picture(Some(p)) => base.child(img(Arc::clone(p)).size_full().object_fit(ObjectFit::Fill)).into_any_element(),
        What::Picture(None) | What::Other => {
            let text = if matches!(i.what, What::Other) { t("Grafic") } else { t("Imagine") };
            base.border_1().border_color(rgb(0xB0_B0_B0)).flex().items_center().justify_center().text_size(px(14. * k)).text_color(rgb(0x80_80_80)).child(text).into_any_element()
        }
        What::Table(rows) => base
            .flex()
            .flex_col()
            .border_t_1()
            .border_l_1()
            .border_color(rgb(0xB0_B0_B0))
            .children(rows.iter().map(|r| div().flex().children(r.iter().map(|(w, back, lines)| div().flex_none().w(px(w * k)).px(px(9.6 * k)).py(px(4.8 * k)).border_r_1().border_b_1().border_color(rgb(0xB0_B0_B0)).when_some(*back, |d, c| d.bg(rgb(c))).children(letters(lines, k))))))
            .into_any_element(),
        What::Text(lines) => base
            .when_some(i.fill, |d, c| d.bg(rgb(c)))
            .when_some(i.line, |mut d, (w, c)| {
                let w = px((w * k).max(1.));
                let s = d.style();
                (s.border_widths.top, s.border_widths.right, s.border_widths.bottom, s.border_widths.left) = (Some(w.into()), Some(w.into()), Some(w.into()), Some(w.into()));
                d.border_color(rgb(c))
            })
            .rounded(px(i.round * k))
            .pl(px(i.inset[0] * k))
            .pt(px(i.inset[1] * k))
            .pr(px(i.inset[2] * k))
            .pb(px(i.inset[3] * k))
            .flex()
            .flex_col()
            .map(|d| match i.anchor {
                1 => d.justify_center(),
                2 => d.justify_end(),
                _ => d,
            })
            .children(letters(lines, k))
            .into_any_element(),
    }
}

impl Show {
    pub fn new(deck: Deck, cx: &mut Context<Self>) -> Self {
        Self { deck, focus: cx.focus_handle(), scroll: ScrollHandle::new(), bar: ScrollbarDrag::default(), alone: None, zoom: 1., find: String::new(), found: vec![], at: 0 }
    }

    fn slide(&self, n: usize, k: f32) -> gpui::Div {
        let s = &self.deck.slides[n];
        div()
            .relative()
            .flex_none()
            .w(px(self.deck.width * k))
            .h(px(self.deck.height * k))
            .overflow_hidden()
            .bg(rgb(s.back.unwrap_or(0xFF_FF_FF)))
            .children(s.picture.clone().map(|p| img(p).absolute().size_full().object_fit(ObjectFit::Fill)))
            .children(s.items.iter().map(|i| item(i, k)))
    }

    pub fn present(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.deck.slides.is_empty() {
            return;
        }
        self.alone = if self.alone.is_some() { None } else { Some(self.first_seen(window)) };
        if window.is_fullscreen() != self.alone.is_some() {
            window.toggle_fullscreen();
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn scale(&self, window: &Window) -> f32 {
        let w = self.scroll.bounds().size.width;
        let w = if w > px(0.) { f32::from(w) } else { f32::from(window.viewport_size().width) };
        ((w - 2. * GAP) / self.deck.width).min(1.15) * self.zoom
    }

    fn first_seen(&self, window: &Window) -> usize {
        let one = self.deck.height * self.scale(window) + GAP;
        ((-f32::from(self.scroll.offset().y) / one).round().max(0.) as usize).min(self.deck.slides.len().saturating_sub(1))
    }

    fn go(&mut self, n: usize, window: &Window, cx: &mut Context<Self>) {
        self.at = n;
        let one = self.deck.height * self.scale(window) + GAP;
        self.scroll.set_offset(point(px(0.), px(-(n as f32 * one)).max(-self.scroll.max_offset().y)));
        cx.notify();
    }

    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let last = self.deck.slides.len().saturating_sub(1);
        match self.alone {
            // Past the last one the show is over.
            Some(n) if by == 1 && n == last => self.present(window, cx),
            Some(n) => {
                self.alone = Some(n.saturating_add_signed(by).min(last));
                cx.notify();
            }
            None => self.go(self.first_seen(window).saturating_add_signed(by).min(last), window, cx),
        }
    }

    pub fn resize(&mut self, by: f32, cx: &mut Context<Self>) {
        self.zoom = if by == 0. { 1. } else { ((self.zoom + by) * 10.).round().clamp(2., 10.) / 10. };
        cx.notify();
    }

    pub fn look(&mut self) {
        self.found = if self.find.is_empty() { vec![] } else { (0..self.deck.slides.len()).filter(|n| !crate::page::places(&self.deck.slides[*n].words, &self.find).is_empty()).collect() };
    }

    pub fn next(&mut self, back: bool, window: &Window, cx: &mut Context<Self>) -> Option<usize> {
        let at = self.at;
        let i = if back { self.found.iter().rposition(|f| *f < at).or_else(|| self.found.len().checked_sub(1)) } else { self.found.iter().position(|f| *f > at).or_else(|| (!self.found.is_empty()).then_some(0)) }?;
        self.go(self.found[i], window, cx);
        Some(i)
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ctrl = e.keystroke.modifiers.control;
        match e.keystroke.key.as_str() {
            "f5" => self.present(window, cx),
            "escape" if self.alone.is_some() => self.present(window, cx),
            "right" | "down" | "pagedown" | "space" | "enter" => self.step(1, window, cx),
            "left" | "up" | "pageup" | "backspace" => self.step(-1, window, cx),
            "home" => self.step(isize::MIN / 2, window, cx),
            "end" => self.step(isize::MAX / 2, window, cx),
            "+" | "=" if ctrl => self.resize(0.1, cx),
            "-" if ctrl => self.resize(-0.1, cx),
            "0" if ctrl => self.resize(0., cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for Show {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = div().id("deck").size_full().relative().ui_font().track_focus(&self.focus).key_context("Deck").on_key_down(cx.listener(Self::key));
        if let Some(n) = self.alone {
            let v = window.viewport_size();
            let k = (f32::from(v.width) / self.deck.width).min(f32::from(v.height) / self.deck.height);
            return base.bg(rgb(0)).flex().items_center().justify_center().on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.step(1, window, cx))).child(self.slide(n, k));
        }
        let k = self.scale(window);
        let one = self.deck.height * k + GAP;
        let n = self.deck.slides.len();
        let top = -f32::from(self.scroll.offset().y);
        let view = f32::from(self.scroll.bounds().size.height).max(600.);
        let from = (((top - 400.) / one).floor().max(0.) as usize).min(n);
        let to = (((top + view + 400.) / one).ceil() as usize).min(n);
        base.child(
            div()
                .id("slides")
                .size_full()
                .overflow_scroll()
                .track_scroll(&self.scroll)
                .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                    if e.modifiers.control {
                        cx.stop_propagation();
                        let by = f32::from(e.delta.pixel_delta(px(20.)).y);
                        if by != 0. {
                            this.resize(0.1 * by.signum(), cx);
                        }
                    } else {
                        cx.notify();
                    }
                }))
                .child(div().relative().w_full().min_w(px(self.deck.width * k + 2. * GAP)).h(px(one * n as f32 + GAP)).children((from..to).map(|i| {
                    let found = !self.find.is_empty() && self.found.contains(&i);
                    div().absolute().top(px(GAP + one * i as f32)).left_0().right_0().flex().justify_center().child(
                        self.slide(i, k)
                            .id(("slide", i))
                            .aria_label(f("Diapozitivul {}", &[&(i + 1)]))
                            .shadow(theme::elev_2())
                            .when(found, |d| d.border_2().border_color(theme::signal())),
                    )
                }))),
        )
        .child(crate::page::again(cx.weak_entity(), self.scroll.clone(), self.scroll.bounds().size))
        .child(scrollbar::scrollbar(self.scroll.clone(), Rc::clone(&self.bar)))
    }
}

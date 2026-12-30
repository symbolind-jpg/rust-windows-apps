//! Screens: how they stand, how large text is, and the night light.

use std::time::Duration;

use super::*;
use crate::night::{Hour, Night};
use crate::place::{self, Rect, Side, Use};

#[derive(Default)]
pub struct Place {
    screens: Vec<place::Screen>,
    plugged: usize,
    pub(crate) night: Option<Night>,
    night_at: u32,
}

/// The hour half an hour later or earlier, around midnight too.
fn half((h, m): Hour, later: bool) -> Hour {
    let t = (i32::from(h) * 60 + i32::from(m)) / 30 * 30 + if later { 30 } else { -30 };
    let t = t.rem_euclid(24 * 60);
    ((t / 60) as u8, (t % 60) as u8)
}

impl Settings {
    pub(crate) fn read_screens(&mut self) {
        self.displays = win::displays();
        self.place.screens = place::shape().map(|s| s.screens()).unwrap_or_default();
        self.place.plugged = place::plugged();
    }

    /// Puts the screens another way on a thread, then asks whether that is fine.
    fn try_shape(&mut self, title: &'static str, to: impl FnOnce(&place::Shape) -> Option<place::Shape> + Send + 'static, cx: &mut Context<Self>) {
        let Some(was) = place::shape() else { return };
        self.later(
            "shape",
            move || {
                let now = to(&was).filter(|n| n.put(false));
                (was, now)
            },
            move |this, (was, now), cx| match now {
                Some(_) => this.tried(
                    title.to_owned(),
                    || {
                        // What stands now, as Windows itself settled it.
                        if let Some(s) = place::shape() {
                            s.put(true);
                        }
                    },
                    move || {
                        was.put(true);
                    },
                    cx,
                ),
                None => this.say(t("Ecranele nu primesc asta."), cx),
            },
        );
        cx.notify();
    }

    fn try_use(&mut self, how: Use, cx: &mut Context<Self>) {
        let Some(was) = place::shape() else { return };
        self.later(
            "screens",
            move || (place::use_screens(how), was),
            |this, (done, was), cx| {
                if done {
                    this.tried(
                        t("Se vede cum trebuie?").to_owned(),
                        || {},
                        move || {
                            was.put(true);
                        },
                        cx,
                    );
                } else {
                    this.say(t("Ecranele nu primesc asta."), cx);
                }
            },
        );
        cx.notify();
    }

    /// Something about one screen that Windows keeps at once, so going back is doing it again.
    fn try_one<T: Copy + Send + 'static>(&mut self, title: String, device: String, was: T, now: T, set: fn(&str, T) -> bool, cx: &mut Context<Self>) {
        self.later(
            "screen",
            move || (set(&device, now), device),
            move |this, (done, device), cx| {
                if done {
                    this.tried(
                        title,
                        || {},
                        move || {
                            set(&device, was);
                        },
                        cx,
                    );
                } else {
                    this.say(t("Ecranul nu primește asta."), cx);
                }
            },
        );
        cx.notify();
    }

    pub(super) fn screens(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = vec![];
        out.extend(self.together(cx));
        for (i, d) in self.displays.iter().enumerate() {
            out.push(self.screen(i, d, cx));
        }
        out.push(self.night_light(cx));
        out
    }

    /// The picture of how they stand, and which of them work, when there is more than one.
    fn together(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.place.plugged < 2 {
            return None;
        }
        let mut card = Card::new().title(t("Cum stau ecranele"));
        let rects: Vec<Rect> = self.place.screens.iter().map(|s| s.at).collect();
        if rects.len() > 1 {
            card = card.child(self.map(&rects));
        }
        if self.place.plugged == 2 {
            let same = rects.len() == 2 && rects[0] == rects[1];
            let track = [(t("Amândouă"), Use::Both), (t("La fel pe amândouă"), Use::Same), (t("Doar primul"), Use::First), (t("Doar al doilea"), Use::Second)].into_iter().fold(Segmented::new(), |t, (name, how)| {
                let on = match how {
                    Use::Both => rects.len() == 2 && !same,
                    Use::Same => same,
                    Use::First | Use::Second => false,
                };
                t.child(pill(format!("use-{name}"), name, on).on_click(cx.listener(move |this, _, _, cx| {
                    if !on {
                        this.try_use(how, cx);
                    }
                })))
            });
            card = card.child(row(glyph(Icon::Monitor), t("Care merg"), "", track));
        }
        Some(card.into_any_element())
    }

    #[expect(clippy::cast_precision_loss, reason = "a picture of a few thousand pixels")]
    fn map(&self, rects: &[Rect]) -> AnyElement {
        let left = rects.iter().map(|r| r.x).min().unwrap_or(0);
        let top = rects.iter().map(|r| r.y).min().unwrap_or(0);
        let wide = rects.iter().map(|r| r.x + r.w).max().unwrap_or(1) - left;
        let high = rects.iter().map(|r| r.y + r.h).max().unwrap_or(1) - top;
        let scale = (520. / wide.max(1) as f32).min(150. / high.max(1) as f32);
        let at = |v: i32| theme::scaled_px(v as f32 * scale);
        let all = rects.iter().zip(&self.place.screens).map(|(r, s)| {
            let n = self.displays.iter().position(|d| d.device == s.device).map_or(0, |i| i + 1);
            div()
                .absolute()
                .left(at(r.x - left))
                .top(at(r.y - top))
                .w(at(r.w))
                .h(at(r.h))
                .p(px(2.))
                .child(div().size_full().rounded(theme::r_4()).bg(theme::wash_strong()).border_1().border_color(theme::line_strong()).flex().items_center().justify_center().child(theme::type_window_title(div()).child(format!("{n}"))))
        });
        div().p(theme::s_16()).flex().justify_center().child(div().relative().w(at(wide)).h(at(high)).children(all)).into_any_element()
    }

    fn screen(&self, i: usize, d: &win::Display, cx: &mut Context<Self>) -> AnyElement {
        let place = self.place.screens.iter().find(|s| s.device == d.device);
        let several = self.displays.len() > 1;
        let title = if d.primary && several { f("Ecranul {} (principal)", &[&(i + 1)]) } else { f("Ecranul {}", &[&(i + 1)]) };
        let name = place.map(|p| p.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| t("Ecran").into());
        let main: AnyElement = if several && !d.primary {
            let device = d.device.clone();
            Button::new(("main-screen", i), t("Fă-l principal")).key_stop().on_click(cx.listener(move |this, _, _, cx| {
                let device = device.clone();
                this.try_shape(t("E bine așa?"), move |s| s.main(&device), cx);
            })).into_any_element()
        } else {
            div().into_any_element()
        };
        let mut card = Card::new().title(title).child(row(glyph(Icon::Monitor), name, format!("{} × {}", d.w, d.h), main));
        // The size it is made for, the few below it of the same shape, and the one it has.
        let shape = |s: &(u32, u32)| d.sizes.first().is_some_and(|f| s.0.abs_diff(s.1 * f.0 / f.1) < 24);
        let mut sizes: Vec<(u32, u32)> = d.sizes.iter().copied().filter(shape).take(4).collect();
        if !sizes.contains(&(d.w, d.h)) {
            sizes.push((d.w, d.h));
        }
        if sizes.len() > 1 {
            let track = sizes.into_iter().fold(Segmented::new(), |t, s| {
                let (device, was, on) = (d.device.clone(), (d.w, d.h, d.hz), s == (d.w, d.h));
                t.child(pill(format!("size{i}-{}", s.0), format!("{} × {}", s.0, s.1), on).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(hz) = win::rate_at(&device, s, was.2).filter(|_| !on) {
                        this.try_rate(device.clone(), was, (s.0, s.1, hz), cx);
                    }
                })))
            });
            card = card.child(row(glyph(Icon::Dimensions), t("Rezoluție"), t("Prima e cea mai clară"), track));
        }
        if let Some(p) = place.filter(|p| p.scales.len() > 1) {
            let near = p.scales.iter().position(|s| *s == p.scale).unwrap_or(0);
            // Six are enough: up to the one it has and a few above.
            let from = near.saturating_sub(3).min(p.scales.len().saturating_sub(6));
            let track = p.scales.iter().skip(from).take(6).fold(Segmented::new(), |t, s| {
                let (device, was, now) = (d.device.clone(), p.scale, *s);
                t.child(pill(format!("scale{i}-{s}"), format!("{s}%"), now == was).on_click(cx.listener(move |this, _, _, cx| {
                    if now != was {
                        this.try_one(f("Se citește bine la {}%?", &[&now]), device.clone(), was, now, place::set_scale, cx);
                    }
                })))
            });
            card = card.child(row(glyph(Icon::Font), t("Mărimea textului"), "", track));
        }
        if let Some(l) = self.light.iter().find(|l| l.monitor == d.id) {
            let id = d.id;
            let control = div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .child(self.slide(&format!("light{i}"), l.level, cx, move |this, v| {
                    if let Some(l) = this.light.iter_mut().find(|l| l.monitor == id) {
                        l.level = v;
                    }
                    let _ = this.light_tx.send(power::Cmd::Set(id, v));
                }))
                .child(number(percent(l.level)).w(theme::scaled_px(48.)));
            card = card.child(row(glyph(Icon::Sun), t("Luminozitate"), "", control));
        }
        // Windows says 59 for the 59.94 that is sold as 60.
        let hz_now = if d.hz % 10 == 9 && d.rates.contains(&(d.hz + 1)) { d.hz + 1 } else { d.hz };
        // The rates people choose from; the odd ones in between (59, 119) are the same to the eye.
        let rates: Vec<u32> = d.rates.iter().copied().filter(|r| *r >= 60 && !d.rates.contains(&(r + 1)) || *r == hz_now).collect();
        let shown = rates.len().saturating_sub(5);
        let rates = rates.iter().enumerate().filter(|(n, r)| *n >= shown || **r == hz_now).map(|(_, r)| *r);
        let track = rates.fold(Segmented::new(), |t, hz| {
            let (device, was) = (d.device.clone(), (d.w, d.h, d.hz));
            t.child(pill(format!("hz{i}-{hz}"), hz.to_string(), hz == hz_now).on_click(cx.listener(move |this, _, _, cx| {
                if hz != hz_now {
                    this.try_rate(device.clone(), was, (was.0, was.1, hz), cx);
                }
            })))
        });
        card = card.child(row(glyph(Icon::Refresh), t("Cât de lin se mișcă"), f("Acum {} de imagini pe secundă (Hz)", &[&hz_now]), track));
        let Some(p) = place else { return card.into_any_element() };
        if several {
            let rects: Vec<Rect> = self.place.screens.iter().map(|s| s.at).collect();
            let now = self.place.screens.iter().position(|s| s.device == d.device).and_then(|at| place::side(&rects, at));
            let track = [(t("În stânga"), Side::Left), (t("În dreapta"), Side::Right), (t("Deasupra"), Side::Above), (t("Dedesubt"), Side::Below)].into_iter().fold(Segmented::new(), |all, (name, side)| {
                let (device, on) = (d.device.clone(), now == Some(side));
                all.child(pill(format!("side{i}-{name}"), name, on).on_click(cx.listener(move |this, _, _, cx| {
                    let device = device.clone();
                    if !on {
                        this.try_shape(t("Mouse-ul trece bine dintr-un ecran în altul?"), move |s| s.beside(&device, side), cx);
                    }
                })))
            });
            card = card.child(row(glyph(Icon::Split), t("Unde stă pe birou"), t("Față de celelalte ecrane"), track));
        }
        let track = ["Normal", t("Pe verticală"), t("Răsturnat"), t("Vertical invers")].into_iter().zip(0u8..).fold(Segmented::new(), |all, (name, to)| {
            let (device, on) = (d.device.clone(), p.turned == to);
            all.child(pill(format!("turn{i}-{to}"), name, on).on_click(cx.listener(move |this, _, _, cx| {
                let device = device.clone();
                if !on {
                    this.try_shape(t("Se vede cum trebuie?"), move |s| s.turn(&device, to), cx);
                }
            })))
        });
        card = card.child(row(glyph(Icon::Undo), t("Cum e întors"), "", track));
        if let Some(on) = p.hdr {
            let (e, device) = (cx.entity(), d.device.clone());
            let switch = Switch::new(("hdr", i), on).label("HDR").key_stop().on_toggle(move |to, _, cx| {
                let device = device.clone();
                e.update(cx, |this, cx| this.try_one(t("Culorile arată bine?").to_owned(), device, on, to, place::set_hdr, cx));
            });
            card = card.child(row(glyph(Icon::Image), t("Culori HDR"), t("Mai multă lumină și culoare în filme și jocuri care știu"), switch));
        }
        card.into_any_element()
    }

    /// Shows it at once, and writes it a moment after the last change.
    fn change_night(&mut self, set: impl FnOnce(&mut Night), cx: &mut Context<Self>) {
        let Some(n) = &mut self.place.night else { return };
        set(n);
        self.place.night_at += 1;
        let at = self.place.night_at;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let _ = this.update(cx, |this, _| {
                if let Some(n) = this.place.night.filter(|_| this.place.night_at == at) {
                    this.later("night", move || crate::night::set(n), move |this, done, cx| {
                        if !done && this.place.night_at == at {
                            this.place.night = crate::night::read();
                            this.say(t("Windows nu m-a lăsat să schimb asta."), cx);
                        }
                    });
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn night_light(&self, cx: &mut Context<Self>) -> AnyElement {
        let card = Card::new().title(t("Lumină de noapte")).description(t("Culori mai calde seara, mai blânde cu ochii"));
        let Some(n) = self.place.night else {
            // Left alone when it is kept in a way that is not known.
            return card.child(self.windows_row(link(t("Se schimbă din Windows"), t("Pe calculatorul ăsta e ținută altfel decât știu eu"), "", Icon::Sun, "ms-settings:nightlight"), cx)).into_any_element();
        };
        let e = cx.entity();
        let switch = |id: &'static str, on: bool, set: fn(&mut Night, bool)| {
            let e = e.clone();
            Switch::new(id, on).label(id).key_stop().on_toggle(move |on, _, cx| e.update(cx, |this, cx| this.change_night(|n| set(n, on), cx)))
        };
        let e2 = cx.entity();
        let warm = div().flex().items_center().gap(theme::s_12()).child(theme::type_detail(div()).child(t("Puțin"))).child(
            div().w(theme::scaled_px(240.)).child(slider(n.warmth, self.drag("warmth"), Rc::new(move |v, _, cx: &mut App| e2.update(cx, |this, cx| this.change_night(|n| n.warmth = v, cx)))).w_full()),
        ).child(theme::type_detail(div()).child(t("Mult")));
        let mut card = card
            .child(row(glyph(Icon::Sun), t("Lumină de noapte"), if n.on { t("Pornită acum") } else { t("Oprită acum") }, switch(t("Lumină de noapte"), n.on, |n, on| n.on = on)))
            .child(row(glyph(Icon::Theme), t("Cât de caldă"), t("Se vede pe ecran cât timp e pornită"), warm))
            .child(row(glyph(Icon::Clock), t("Pornește singură"), "", switch(t("Pornește singură"), n.by_itself, |n, on| n.by_itself = on)));
        if n.by_itself {
            let track = [(t("La apus"), true), (t("La ore fixe"), false)].into_iter().fold(Segmented::new(), |t, (name, sun)| t.child(pill(name, name, n.with_sun == sun).on_click(cx.listener(move |this, _, _, cx| this.change_night(|n| n.with_sun = sun, cx)))));
            card = card.child(row(glyph(Icon::Sun), t("Când"), if n.with_sun { t("După soare; Windows trebuie să știe unde ești") } else { "" }, track));
            if !n.with_sun {
                let hour = |id: &'static str, at: Hour, cx: &mut Context<Self>, set: fn(&mut Night, bool)| {
                    let step = |later: bool, cx: &mut Context<Self>| Button::new(SharedString::from(format!("{id}-{later}")), if later { "+" } else { "−" }).key_stop().on_click(cx.listener(move |this, _, _, cx| this.change_night(|n| set(n, later), cx)));
                    div().flex().items_center().gap(theme::s_8()).child(step(false, cx)).child(div().w(theme::scaled_px(56.)).flex().justify_center().child(format!("{:02}:{:02}", at.0, at.1))).child(step(true, cx))
                };
                card = card
                    .child(row(glyph(Icon::Clock), t("Pornește la"), "", hour("from", n.from, cx, |n, later| n.from = half(n.from, later))))
                    .child(row(glyph(Icon::Clock), t("Se oprește la"), "", hour("to", n.to, cx, |n, later| n.to = half(n.to, later))));
            }
        }
        card.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hours_go_by_halves_and_around_midnight() {
        assert_eq!(half((21, 0), true), (21, 30));
        assert_eq!(half((23, 30), true), (0, 0));
        assert_eq!(half((0, 0), false), (23, 30));
        assert_eq!(half((7, 10), false), (6, 30));
    }
}

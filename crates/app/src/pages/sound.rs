//! The microphone part of the sound page.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use super::*;
use crate::mic;

#[derive(Default)]
pub struct Ears {
    mics: Vec<mic::Mic>,
    /// How loud it hears now, while somebody tries it.
    level: Option<f32>,
    trying: Arc<AtomicU32>,
}

impl Settings {
    pub(crate) fn read_mics(&mut self, cx: &mut Context<Self>) {
        self.stop_trying();
        self.later("mics", mic::list, |this, m, _| this.ears.mics = m);
        cx.notify();
    }

    /// The page may be left while the microphone is open: it is closed with it.
    fn stop_trying(&mut self) {
        self.ears.trying.fetch_add(1, Relaxed);
        self.ears.level = None;
    }

    fn try_mic(&mut self, cx: &mut Context<Self>) {
        if self.ears.level.is_some() {
            self.stop_trying();
            cx.notify();
            return;
        }
        self.ears.level = Some(0.);
        let (turn, page) = (Arc::clone(&self.ears.trying), self.turn.load(Relaxed));
        let mine = turn.load(Relaxed);
        let a = self.answers.clone();
        mic::hear(turn, mine, move |v| {
            let _ = a.send(Msg::Do(Box::new(move |this, cx| {
                if this.ears.trying.load(Relaxed) != mine {
                    return;
                }
                if v < 0. {
                    this.stop_trying();
                    this.say(t("Microfonul nu se lasă ascultat. Vezi la „Cine te aude și te vede” dacă programele au voie."), cx);
                } else if this.turn.load(Relaxed) == page {
                    this.ears.level = Some(v);
                } else {
                    this.stop_trying();
                }
            })));
        });
        cx.notify();
    }

    pub(super) fn hearing(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mics = &self.ears.mics;
        let Some(used) = mics.iter().find(|m| m.main).or(mics.first()) else { return vec![] };
        let (id, toggled, muted) = (used.id.clone(), used.id.clone(), used.muted);
        let volume = div()
            .flex()
            .items_center()
            .gap(theme::s_8())
            .child(self.slide("mic", used.volume, cx, move |this, v| {
                if let Some(m) = this.ears.mics.iter_mut().find(|m| m.id == id) {
                    m.volume = v;
                }
                let id = id.clone();
                this.later("mic volume", move || mic::set_volume(&id, v), |_, _, _| {});
            }))
            .child(number(percent(used.volume)).w(theme::scaled_px(48.)))
            .child(IconButton::new("mic-mute", if muted { Icon::VolumeMuted } else { Icon::Volume }, t("Pune sau scoate microfonul de pe mut")).size(IconButtonSize::Medium).quiet().key_stop().on_click(cx.listener(move |this, _, _, _| {
                let id = toggled.clone();
                this.later(
                    "mic mute",
                    move || {
                        mic::set_muted(&id, !muted);
                        mic::list()
                    },
                    |this, m, _| this.ears.mics = m,
                );
            })));
        let trying = self.ears.level.is_some();
        let test = div()
            .flex()
            .items_center()
            .gap(theme::s_12())
            .children(self.ears.level.map(|v| div().w(theme::scaled_px(200.)).child(div().h(px(6.)).w_full().rounded(theme::R_FULL).bg(theme::wash_strong()).child(div().h_full().w(gpui::relative(v)).rounded(theme::R_FULL).bg(theme::signal())))))
            .child(Button::new("mic-try", if trying { t("Oprește") } else { t("Încearcă") }).key_stop().on_click(cx.listener(|this, _, _, cx| this.try_mic(cx))));
        let mut card = Card::new().title(t("Microfon"));
        if mics.len() > 1 {
            card = card.children(
                mics.iter()
                    .enumerate()
                    .map(|(i, m)| {
                        let id = m.id.clone();
                        choice(("mic", i), Icon::Phone, m.name.clone(), "", m.main).on_click(cx.listener(move |this, _, _, _| {
                            let id = id.clone();
                            this.later(
                                "mic choose",
                                move || {
                                    mic::choose(&id);
                                    mic::list()
                                },
                                |this, m, cx| {
                                    this.stop_trying();
                                    this.ears.mics = m;
                                    cx.notify();
                                },
                            );
                        }))
                    })
                    .collect::<Vec<_>>(),
            );
        }
        let name = if mics.len() > 1 { t("Cât de tare te aude").to_owned() } else { used.name.clone() };
        let card = card.child(row(glyph(Icon::Volume), name, if muted { t("E pe mut") } else { "" }, volume)).child(row(glyph(Icon::Bolt), t("Te aude?"), t("Vorbește și uită-te la linie. Nu se înregistrează nimic"), test));
        vec![card.into_any_element()]
    }
}

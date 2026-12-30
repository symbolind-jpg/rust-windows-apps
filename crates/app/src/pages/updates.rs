//! Windows' updates, and whether what guards the computer is on.

use super::*;
use crate::admin::{self, Done, MOST_WEEKS, Order};
use crate::updates::{self, Step, Update};
use crate::Question;

#[derive(Default)]
pub struct News {
    /// What the last look found; the error is Windows' own number.
    found: Option<Result<Vec<Update>, String>>,
    looking: bool,
    /// Something with an administrator's rights is under way.
    working: bool,
    step: Option<Step>,
    restart: bool,
    paused: Option<i64>,
}

/// "6 ianuarie", "January 6".
fn day(utc: i64) -> String {
    let (_, m, d) = updates::date(util::to_local(utc));
    match m {
        1 => f("{} ianuarie", &[&d]),
        2 => f("{} februarie", &[&d]),
        3 => f("{} martie", &[&d]),
        4 => f("{} aprilie", &[&d]),
        5 => f("{} mai", &[&d]),
        6 => f("{} iunie", &[&d]),
        7 => f("{} iulie", &[&d]),
        8 => f("{} august", &[&d]),
        9 => f("{} septembrie", &[&d]),
        10 => f("{} octombrie", &[&d]),
        11 => f("{} noiembrie", &[&d]),
        _ => f("{} decembrie", &[&d]),
    }
}

fn count(n: usize) -> String {
    match n {
        1 => t("O actualizare așteaptă").to_owned(),
        n if n < 20 => f("{} actualizări așteaptă", &[&n]),
        n => f("{} de actualizări așteaptă", &[&n]),
    }
}

impl Settings {
    pub(crate) fn read_updates(&mut self, cx: &mut Context<Self>) {
        self.read_pause();
        if self.updates.found.is_none() {
            self.look_for_updates(cx);
        }
    }

    fn read_pause(&self) {
        self.later("pause", || (updates::restart_needed(), updates::paused(util::now()), crate::about::guards()), |this, (restart, paused, guards), _| {
            (this.updates.restart, this.updates.paused) = (restart, paused);
            this.rest_of.guards = Some(guards);
        });
    }

    fn look_for_updates(&mut self, cx: &mut Context<Self>) {
        if self.updates.looking || self.updates.working {
            return;
        }
        self.updates.looking = true;
        self.later("updates", updates::look, |this, found, _| (this.updates.looking, this.updates.found) = (false, Some(found)));
        cx.notify();
    }

    fn install_updates(&mut self, chosen: Vec<Update>, cx: &mut Context<Self>) {
        let title = if chosen.len() == 1 { t("Instalezi actualizarea?").to_owned() } else { f("Instalezi {} actualizări?", &[&chosen.len()]) };
        let terms = if chosen.iter().any(|u| u.terms) { format!(" {}", t("Prin instalare accepți și termenii Microsoft pentru ele.")) } else { String::new() };
        let text = t("Poate dura și o jumătate de oră. Lucrezi în continuare, dar nu opri calculatorul. Windows cere voie de administrator.").to_owned() + &terms;
        let ids: Vec<String> = chosen.into_iter().map(|u| u.id).collect();
        self.put(
            Question::new(title, text, t("Instalează"), move |this, _, cx| {
                (this.updates.working, this.updates.step) = (true, None);
                let (order, a) = (Order::Install(ids.clone()), this.answers.clone());
                this.later(
                    "install",
                    move || {
                        admin::ask(&order, |line| {
                            if let Some(s) = Step::parse(line) {
                                let _ = a.send(Msg::Do(Box::new(move |this, _| this.updates.step = Some(s))));
                            }
                        })
                    },
                    |this, done, cx| {
                        (this.updates.working, this.updates.step) = (false, None);
                        this.read_pause();
                        if done != Done::Refused {
                            this.look_for_updates(cx);
                        }
                        this.say(
                            match done {
                                Done::Yes => t("Gata, sunt instalate."),
                                Done::Restart => t("Gata. Se termină la repornire."),
                                Done::No => t("Nu s-au instalat toate. Încearcă din nou mai târziu."),
                                Done::Refused => t("N-am instalat nimic."),
                            },
                            cx,
                        );
                    },
                );
                cx.notify();
            }),
            cx,
        );
    }

    fn pause_updates(&mut self, weeks: u32, cx: &mut Context<Self>) {
        self.updates.working = true;
        self.later("pause", move || admin::ask(&Order::Pause(weeks), |_| {}), move |this, done, cx| {
            this.updates.working = false;
            this.read_pause();
            this.say(
                match (done, weeks) {
                    (Done::Yes | Done::Restart, 0) => t("Actualizările vin din nou singure."),
                    (Done::Yes | Done::Restart, _) => t("Actualizările sunt în pauză."),
                    (Done::No, _) => t("Windows nu a reușit."),
                    (Done::Refused, _) => t("N-am schimbat nimic."),
                },
                cx,
            );
        });
        cx.notify();
    }

    pub(super) fn updating(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let u = &self.updates;
        let list: &[Update] = u.found.as_ref().and_then(|f| f.as_ref().ok()).map_or(&[], Vec::as_slice);
        let main: Vec<Update> = list.iter().filter(|u| !u.optional && !u.asks).cloned().collect();
        let (title, about) = match (&u.found, u.looking, u.working, u.step) {
            (_, _, true, Some(s)) if s.installing => (f("Se instalează {} din {}", &[&s.at, &s.of]), t("Poate dura. Nu opri calculatorul").to_owned()),
            (_, _, true, Some(s)) => (f("Se descarcă {} din {}", &[&s.at, &s.of]), t("Poți lucra mai departe").to_owned()),
            (_, _, true, None) => (t("Aștept voia de administrator…").to_owned(), String::new()),
            (_, true, ..) | (None, ..) => (t("Caut actualizări…").to_owned(), t("Poate dura un minut").to_owned()),
            (Some(Err(e)), ..) => (t("Nu am putut căuta").to_owned(), f("Ai internet? Windows a răspuns {}", &[e])),
            (Some(Ok(l)), ..) if !l.iter().any(|u| !u.optional) => (t("Windows e la zi").to_owned(), String::new()),
            (Some(Ok(l)), ..) => (count(l.iter().filter(|u| !u.optional).count()), String::new()),
        };
        let busy = u.looking || u.working;
        let buttons = div()
            .flex()
            .gap(theme::s_8())
            .child(Button::new("look", t("Caută din nou")).disabled(busy).key_stop().on_click(cx.listener(|this, _, _, cx| this.look_for_updates(cx))))
            .when(!main.is_empty(), |d| d.child(Button::new("install", t("Instalează")).uac_shield().disabled(busy).key_stop().on_click(cx.listener(move |this, _, _, cx| this.install_updates(main.clone(), cx)))));
        let mut first = Card::new().mt(theme::s_8()).child(row(glyph(Icon::Update), title, about, buttons));
        if let Some(s) = u.step.filter(|_| u.working) {
            #[expect(clippy::cast_precision_loss, reason = "a share of a few")]
            let done = ((s.at - 1) as f32 + if s.installing { 0.5 } else { 0.1 }) / s.of as f32;
            first = first.child(div().pl(theme::scaled_px(56.)).pr(theme::s_16()).pb(theme::s_16()).child(div().h(px(6.)).w_full().rounded(theme::R_FULL).bg(theme::wash_strong()).child(div().h_full().w(gpui::relative(done)).rounded(theme::R_FULL).bg(theme::signal()))));
        }
        if u.restart {
            first = first.child(row(glyph(Icon::Power), t("Așteaptă o repornire"), t("Unele actualizări se termină când pornește din nou"), Button::new("restart", t("Repornește")).disabled(u.working).key_stop().on_click(cx.listener(|this, _, _, cx| {
                this.put(Question::new(t("Repornești calculatorul?"), t("Salvează întâi ce ai deschis: programele se închid."), t("Repornește"), |_, _, _| util::session::restart()).danger(), cx);
            }))));
        }
        let mut out = vec![first.into_any_element()];
        for (optional, title, about) in [(false, t("Ce așteaptă"), ""), (true, t("La alegere"), t("Drivere și probe. Nu ai nevoie de ele dacă totul merge"))] {
            let rows: Vec<AnyElement> = list
                .iter()
                .enumerate()
                .filter(|(_, u)| u.optional == optional)
                .map(|(i, u)| {
                    let one = u.clone();
                    let about = match (u.asks, u.ready, u.size) {
                        (true, ..) => t("Întreabă ceva la instalare: se pune din fereastra Windows").to_owned(),
                        (_, true, _) => t("Descărcată deja").to_owned(),
                        (.., 0) => String::new(),
                        (.., n) => f("Cel mult {}", &[&amount(n)]),
                    };
                    let button = if u.asks {
                        Button::new(("one-update", i), t("Vezi în Windows")).key_stop().on_click(|_, _, _| {
                            util::open("ms-settings:windowsupdate");
                        })
                    } else {
                        Button::new(("one-update", i), t("Doar asta")).uac_shield().disabled(busy).key_stop().on_click(cx.listener(move |this, _, _, cx| this.install_updates(vec![one.clone()], cx)))
                    };
                    row(glyph(Icon::Update), u.name.clone(), about, button).into_any_element()
                })
                .collect();
            if !rows.is_empty() {
                out.push(Card::new().title(title).when(!about.is_empty(), |c| c.description(about)).children(rows).into_any_element());
            }
        }
        let track = (0..=MOST_WEEKS).filter(|w| *w != 4).fold(Segmented::new(), |all, w| {
            let name = match w {
                0 => t("Fără pauză").to_owned(),
                1 => t("O săptămână").to_owned(),
                w => format!("{w}"),
            };
            let on = w == 0 && u.paused.is_none();
            all.child(pill(format!("pause{w}"), name, on).on_click(cx.listener(move |this, _, _, cx| {
                if !on && !this.updates.working {
                    this.pause_updates(w, cx);
                }
            })))
        });
        let until = u.paused.map_or_else(|| t("Câte săptămâni să nu vină nimic. Windows cere voie de administrator").to_owned(), |t| f("În pauză până pe {}", &[&day(t)]));
        out.push(Card::new().title(t("Pauză")).child(row(glyph(Icon::Pause), t("Lasă-le pe mai târziu"), until, track)).into_any_element());
        out.extend(self.guarding(cx));
        out
    }

    /// Shown, never changed from here.
    fn guarding(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let g = self.rest_of.guards?;
        let line = |name: &'static str, about: &'static str, on: Option<bool>| {
            let (said, colour) = match on {
                Some(true) => (t("Pornit"), theme::text_muted()),
                Some(false) => (t("Oprit"), theme::danger()),
                None => (t("Nu se știe"), theme::text_muted()),
            };
            row(glyph(Icon::Lock), name, about, div().text_color(colour).child(said))
        };
        let card = Card::new()
            .title(t("Siguranță"))
            .description(t("Aici doar se văd. De schimbat se schimbă numai din fereastra Windows, ca să nu le poată opri un program"))
            .child(line("Antivirus", t("Verifică fișierele"), g.antivirus))
            .child(line("Firewall", t("Ține străinii departe de calculator"), g.firewall))
            .child(line(t("Întrebarea de administrator"), t("Un program nu schimbă Windows fără să te întrebe"), g.asks))
            .child(self.windows_row(link(t("Deschide Securitatea Windows"), "", "", Icon::Lock, "windowsdefender:"), cx));
        Some(card.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_said_as_people_do() {
        assert_eq!(count(1), "O actualizare așteaptă");
        assert_eq!(count(3), "3 actualizări așteaptă");
        assert_eq!(count(21), "21 de actualizări așteaptă");
    }
}

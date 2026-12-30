//! The clock and the time zone.

use super::*;
use crate::admin::{self, Done, Order};
use crate::clock::{self, Clock, Zone};
use crate::Question;

#[derive(Default)]
pub struct Time {
    clock: Option<Clock>,
    zones: Vec<Zone>,
    /// Windows' question about an administrator is on the screen, or its order under way.
    waiting: bool,
}

impl Settings {
    pub(crate) fn read_time(&self) {
        self.later("time", || (clock::read(), clock::zones()), |this, (c, z), _| (this.time.clock, this.time.zones) = (Some(c), z));
    }

    /// Something only an administrator may do: Windows asks, then it is done by our other copy.
    fn order(&mut self, order: Order, done: &'static str, cx: &mut Context<Self>) {
        self.time.waiting = true;
        self.later("order", move || admin::ask(&order, |_| {}), move |this, how, cx| {
            this.time.waiting = false;
            this.read_time();
            this.say(
                match how {
                    Done::Yes | Done::Restart => done,
                    Done::No => t("Windows nu a reușit."),
                    Done::Refused => t("N-am schimbat nimic."),
                },
                cx,
            );
        });
        cx.notify();
    }

    pub(super) fn timing(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(c) = &self.time.clock else { return vec![Card::new().mt(theme::s_8()).child(quiet(t("Mă uit…"))).into_any_element()] };
        let zone = self.time.zones.iter().find(|z| z.key == c.zone).map_or_else(|| c.zone.clone(), |z| z.name.clone());
        let waiting = self.time.waiting;
        let picking = self.rest_of.picking;
        let change = Button::new("zone", if picking { t("Renunță") } else { t("Schimbă") }).key_stop().on_click(cx.listener(move |this, _, window, cx| this.open_pick(!picking, window, cx)));
        let mut clock_card = Card::new().mt(theme::s_8()).child(row(glyph(Icon::Globe), zone, t("Fusul orar"), change));
        if let Some(on) = c.follows {
            let e = cx.entity();
            let switch = Switch::new("follow", on).label(t("Fusul orar se schimbă singur")).disabled(waiting).key_stop().on_toggle(move |on, _, cx| {
                e.update(cx, |this, cx| this.order(Order::AutoZone(on), if on { t("Fusul orar se schimbă singur de acum.") } else { t("Fusul orar rămâne cum îl alegi tu.") }, cx));
            });
            clock_card = clock_card.child(row(glyph(Icon::Refresh), t("Se schimbă singur când călătorești"), t("Are nevoie de locație. Windows cere voie de administrator"), switch));
        }
        let e = cx.entity();
        let automatic = Switch::new("ntp", c.automatic).label(t("Ora de pe internet")).disabled(waiting).key_stop().on_toggle(move |on, _, cx| {
            e.update(cx, |this, cx| {
                let done = if on { t("Ora se ia de pe internet.") } else { t("Ora nu se mai ia de pe internet.") };
                if on {
                    this.order(Order::AutoTime(true), done, cx);
                } else {
                    let q = Question::new(t("Oprești ora de pe internet?"), t("Ceasul rămâne în urmă încet, iar unele pagini de internet nu se mai deschid când ora e greșită."), t("Oprește"), move |this, _, cx| this.order(Order::AutoTime(false), done, cx));
                    this.put(q, cx);
                }
            });
        });
        let from = if c.automatic && !c.server.is_empty() { f("De la {}. Windows cere voie de administrator", &[&c.server]) } else { t("Windows cere voie de administrator").to_owned() };
        let clock_card = clock_card.child(row(glyph(Icon::Clock), t("Ora de pe internet"), from, automatic)).child(row(
            glyph(Icon::Update),
            t("Potrivește ceasul acum"),
            t("Dacă a rămas în urmă sau a luat-o înainte"),
            Button::new("sync", if waiting { t("Aștept…") } else { t("Potrivește") }).uac_shield().disabled(waiting || !c.automatic).key_stop().on_click(cx.listener(|this, _, _, cx| this.order(Order::SyncTime, t("Ceasul e potrivit."), cx))),
        ));
        let mut out = vec![clock_card.into_any_element()];
        if picking {
            let rows = self.time.zones.iter().map(|z| (z.name.clone(), String::new(), z.key == c.zone));
            out.push(self.pick_list(t("Alege fusul orar"), rows, window, cx, |this, i, cx| {
                let Some(z) = this.time.zones.get(i) else { return };
                let done = clock::set_zone(&z.key);
                this.rest_of.picking = false;
                this.read_time();
                this.say(if done { t("Am schimbat fusul orar.") } else { t("Windows nu m-a lăsat să schimb asta.") }, cx);
            }));
        }
        let set = |id: &'static str, done: bool, this: &mut Self, cx: &mut Context<Self>| {
            if !done {
                this.say(t("Windows nu m-a lăsat să schimb asta."), cx);
            }
            let _ = id;
            this.read_time();
        };
        let hours = [("13:00", true), ("1:00 PM", false)].into_iter().fold(Segmented::new(), |t, (name, h24)| {
            let on = c.h24 == h24;
            t.child(pill(name, name, on).on_click(cx.listener(move |this, _, _, cx| {
                if !on {
                    set("hours", clock::set_h24(h24), this, cx);
                }
            })))
        });
        let days = [(t("Luni"), 0), (t("Sâmbătă"), 5), (t("Duminică"), 6)].into_iter().fold(Segmented::new(), |t, (name, day)| {
            let on = c.first_day == day;
            t.child(pill(name, name, on).on_click(cx.listener(move |this, _, _, cx| {
                if !on {
                    set("days", clock::set_first_day(day), this, cx);
                }
            })))
        });
        let written = Card::new().title(t("Cum se scriu")).child(row(glyph(Icon::Clock), t("Ora"), "", hours)).child(row(glyph(Icon::Calendar), t("Săptămâna începe"), "", days));
        out.push(written.into_any_element());
        out
    }
}

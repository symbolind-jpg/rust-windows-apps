//! Internet, Wi-Fi and Bluetooth.

use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc;
use std::time::Duration;

use smooth_platform::net;

use super::*;
use crate::bt::{self, Asks, Kind, Paired};
use crate::wifi::{self, Fail};
use crate::Question;

#[derive(Default)]
pub struct Near {
    known: Option<Vec<bt::Device>>,
    /// Found around, while and after somebody looked.
    around: Option<Vec<bt::Device>>,
    looking: bool,
    /// The device something is being done with, by address.
    busy: Option<String>,
    remembered: Vec<String>,
    details: Option<wifi::Details>,
    joining: Option<String>,
    /// Wi-Fi and Bluetooth as they were before airplane mode.
    before: Option<(bool, bool)>,
    networks_shown: bool,
}

/// "Semnal foarte bun", in words: percents say little.
fn signal(percent: u32) -> &'static str {
    match percent {
        75.. => t("Semnal foarte bun"),
        50..75 => t("Semnal bun"),
        25..50 => t("Semnal slab"),
        _ => t("Semnal foarte slab"),
    }
}

/// "1 Gb/s", "866 Mb/s".
fn speed(bits: u64) -> String {
    #[expect(clippy::cast_precision_loss, reason = "shown with one decimal")]
    let v = bits as f64;
    if v >= 1e9 { decimals(&format!("{:.1} Gb/s", v / 1e9).replace(".0 ", " ")) } else { format!("{:.0} Mb/s", v / 1e6) }
}

fn picture(k: Kind) -> Icon {
    match k {
        Kind::Ears => Icon::Headphones,
        Kind::Hand => Icon::Grip,
        Kind::Phone => Icon::Phone,
        Kind::Computer => Icon::Monitor,
        Kind::Other => Icon::Bluetooth,
    }
}

impl Settings {
    /// Reads what Windows does not announce by itself.
    pub(crate) fn read_net(&self) {
        let bluetooth = self.net.bluetooth == Some(true);
        let wifi = self.net.wifi.is_some();
        self.later(
            "near",
            move || (bluetooth.then(bt::known), if wifi { wifi::remembered() } else { vec![] }, wifi::details()),
            |this, (known, remembered, details), _| {
                (this.near.known, this.near.remembered, this.near.details) = (known, remembered, details);
            },
        );
    }

    /// Looks again every few seconds while the page is open.
    pub(crate) fn watch_net(&mut self, cx: &mut Context<Self>) {
        (self.near.around, self.near.looking, self.near.networks_shown) = (None, false, false);
        self.read_net();
        let mine = self.turn.load(Relaxed);
        cx.spawn(async move |this, cx| {
            for i in 1u32.. {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                let on = this.update(cx, |this, _| {
                    let on = this.turn.load(Relaxed) == mine;
                    if on {
                        this.read_net();
                        // The first look asks the card to search; what it found is there a little later.
                        if i == 1 || i % 5 == 0 {
                            let _ = this.net_tx.send(net::Cmd::Scan);
                        }
                    }
                    on
                });
                if !on.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// A mouse or keyboard that would stop working with Bluetooth.
    fn hand_on_bluetooth(&self) -> Option<String> {
        self.near.known.iter().flatten().find(|d| d.connected && d.kind == Kind::Hand).map(|d| d.name.clone())
    }

    fn radios(&mut self, wifi: Option<bool>, bluetooth: Option<bool>, cx: &mut Context<Self>) {
        let go = move |this: &mut Self| {
            if let Some(on) = wifi {
                let _ = this.net_tx.send(net::Cmd::WifiPower(on));
            }
            if let Some(on) = bluetooth {
                let _ = this.net_tx.send(net::Cmd::BluetoothPower(on));
            }
        };
        match self.hand_on_bluetooth().filter(|_| bluetooth == Some(false)) {
            Some(name) => self.put(Question::new(t("Oprești Bluetooth?"), f("{} merge prin Bluetooth și n-o să mai răspundă. Ai nevoie de un mouse cu fir ca să-l pornești la loc.", &[&name]), t("Oprește"), move |this, _, _| go(this)).danger(), cx),
            None => go(self),
        }
        cx.notify();
    }

    fn join(&mut self, ssid: String, password: Option<String>, cx: &mut Context<Self>) {
        self.near.joining = Some(ssid.clone());
        self.later(
            "join",
            move || {
                let done = wifi::join(&ssid, password.as_deref());
                (ssid, done, password.is_some())
            },
            |this, (ssid, done, with_password), cx| {
                this.near.joining = None;
                let _ = this.net_tx.send(net::Cmd::Scan);
                this.read_net();
                match done {
                    Ok(()) => this.say(f("Ești legat la {}.", &[&ssid]), cx),
                    Err(Fail::Gone) => this.say(f("Nu mai văd rețeaua {}.", &[&ssid]), cx),
                    Err(Fail::Refused) if with_password => this.say(f("{} nu te-a primit. Verifică parola.", &[&ssid]), cx),
                    Err(Fail::Refused | Fail::No) => this.say(f("Nu m-am putut lega la {}.", &[&ssid]), cx),
                    Err(Fail::Account) => this.put(
                        Question::new(f("{} cere un cont", &[&ssid]), t("E o rețea de firmă sau de școală: vrea nume și parolă, uneori și un certificat. Pentru ea se deschide lista Windows."), t("Deschide"), |_, _, _| {
                            util::open("ms-availablenetworks:");
                        }),
                        cx,
                    ),
                }
            },
        );
        cx.notify();
    }

    fn ask_password(&mut self, ssid: String, cx: &mut Context<Self>) {
        self.typed.update(cx, |i, cx| {
            i.set_masked(true, cx);
            i.set_placeholder(t("Parola"), cx);
        });
        let title = f("Parola pentru {}", &[&ssid]);
        let mut q = Question::new(title, t("Are cel puțin 8 caractere. O ține minte Windows, nu programul ăsta."), t("Leagă-te"), move |this, p, cx| this.join(ssid.clone(), Some(p), cx));
        q.typed = Some(wifi::fits);
        self.put(q, cx);
    }

    pub(super) fn network(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = vec![self.connection(cx)];
        out.extend(self.wireless(cx));
        out.extend(self.bluetooth(cx));
        out
    }

    fn connection(&self, cx: &mut Context<Self>) -> AnyElement {
        let n = &self.net;
        let name = if n.name.is_empty() { t("Nicio legătură").to_owned() } else { n.name.clone() };
        let how = match (n.name.is_empty(), n.wireless) {
            (true, _) => "",
            (_, true) => t("Prin Wi-Fi"),
            _ => t("Prin cablu"),
        };
        let state = div().text_color(if n.online { theme::text_muted() } else { theme::danger() }).child(if n.online { t("Merge") } else { t("Nu merge") });
        let mut card = Card::new().mt(theme::s_8()).child(row(glyph(Icon::Globe), name, how, state));
        if let Some(d) = &self.near.details {
            let ip = d.ip.clone();
            let copy = IconButton::new("copy-ip", Icon::Copy, t("Copiază adresa")).size(IconButtonSize::Medium).quiet().key_stop().on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(ip.clone()));
                this.say(t("Am copiat adresa."), cx);
            }));
            card = card.child(row(glyph(Icon::Info), f("Adresa (IP): {}", &[&d.ip]), f("Routerul: {} · DNS: {}", &[&d.router, &d.dns]), copy));
            if d.down > 0 {
                card = card.child(row(glyph(Icon::Bolt), t("Viteza legăturii"), t("Până la router; internetul poate fi mai lent"), div().text_color(theme::text_muted()).child(speed(d.down.min(d.up.max(1))))));
            }
        }
        if n.wifi.is_some() || n.bluetooth.is_some() {
            let off = n.wifi != Some(true) && n.bluetooth != Some(true);
            let e = cx.entity();
            let switch = Switch::new("airplane", off).label(t("Mod avion")).key_stop().on_toggle(move |on, _, cx| {
                e.update(cx, |this, cx| {
                    let has = (this.net.wifi, this.net.bluetooth);
                    if on {
                        this.near.before = Some((has.0 == Some(true), has.1 == Some(true)));
                        this.radios(has.0.map(|_| false), has.1.map(|_| false), cx);
                    } else {
                        let before = this.near.before.take().unwrap_or((true, true));
                        this.radios(has.0.map(|_| before.0), has.1.map(|_| before.1), cx);
                    }
                });
            });
            card = card.child(row(glyph(Icon::Power), t("Mod avion"), t("Oprește Wi-Fi și Bluetooth deodată"), switch));
        }
        card.into_any_element()
    }

    fn wireless(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let n = &self.net;
        let Some(on) = n.wifi else { return vec![] };
        let e = cx.entity();
        let switch = Switch::new("wifi", on).label("Wi-Fi").key_stop().on_toggle(move |on, _, cx| e.update(cx, |this, cx| this.radios(Some(on), None, cx)));
        let mut card = Card::new().title("Wi-Fi").child(row(glyph(Icon::Wifi), "Wi-Fi", if on { t("Pornit") } else { t("Oprit") }, switch));
        if on && n.blocked {
            card = card.child(row(glyph(Icon::Lock), t("Nu văd rețelele din jur"), t("Windows le arată doar cu locația pornită"), Button::new("location", t("Vezi permisiunile")).key_stop().on_click(cx.listener(|this, _, window, cx| this.show(Page::Senses, window, cx)))));
        } else if on {
            let few = if self.near.networks_shown { usize::MAX } else { 6 };
            for (i, w) in n.networks.iter().take(few).enumerate() {
                card = card.child(self.wifi_row(i, w, cx));
            }
            if n.networks.is_empty() {
                card = card.child(quiet(t("Nu văd nicio rețea în jur.")));
            }
            let more = n.networks.len().saturating_sub(6);
            let buttons = div()
                .flex()
                .gap(theme::s_8())
                .when(more > 0 && !self.near.networks_shown, |d| {
                    d.child(Button::new("more-networks", f("Încă {}", &[&more])).key_stop().on_click(cx.listener(|this, _, _, cx| {
                        this.near.networks_shown = true;
                        cx.notify();
                    })))
                })
                .child(Button::new("rescan", t("Caută din nou")).key_stop().on_click(cx.listener(|this, _, _, cx| {
                    let _ = this.net_tx.send(net::Cmd::Scan);
                    this.say(t("Caut rețele…"), cx);
                })));
            card = card.child(row(glyph(Icon::Search), t("Rețele din jur"), t("Lista se face singură la loc din când în când"), buttons));
        }
        let mut out = vec![card.into_any_element()];
        if !self.near.remembered.is_empty() {
            let rows: Vec<AnyElement> = self
                .near
                .remembered
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let name = name.clone();
                    let forget = IconButton::new(("forget-net", i), Icon::Trash, f("Uită {}", &[&name])).size(IconButtonSize::Medium).quiet().danger(true).key_stop().on_click(cx.listener({
                        let name = name.clone();
                        move |this, _, _, cx| {
                            let gone = name.clone();
                            let q = Question::new(f("Uiți rețeaua {}?", &[&name]), t("Data viitoare îți cere din nou parola."), t("Uită"), move |this, _, cx| {
                                let ok = wifi::forget(&gone);
                                this.say(if ok { t("Am uitat-o.") } else { t("Windows nu m-a lăsat s-o uit.") }, cx);
                                let _ = this.net_tx.send(net::Cmd::Scan);
                                this.read_net();
                            });
                            this.put(q.danger(), cx);
                        }
                    }));
                    row(glyph(Icon::Wifi), name, "", forget).into_any_element()
                })
                .collect();
            out.push(Card::new().title(t("Rețele știute")).description(t("La astea se leagă singur, fără să mai ceară parola")).children(rows).into_any_element());
        }
        out
    }

    fn wifi_row(&self, i: usize, w: &net::Wifi, cx: &mut Context<Self>) -> AnyElement {
        let joining = self.near.joining.as_ref();
        let about = if joining == Some(&w.ssid) {
            t("Mă leg…").to_owned()
        } else if w.connected {
            f("Legat · {}", &[&signal(w.signal)])
        } else if w.known {
            f("Știu parola · {}", &[&signal(w.signal)])
        } else if w.secure {
            f("Cu parolă · {}", &[&signal(w.signal)])
        } else {
            f("Fără parolă · {}", &[&signal(w.signal)])
        };
        let (ssid, known, secure) = (w.ssid.clone(), w.known, w.secure);
        let button = if w.connected {
            Button::new(("leave", i), t("Dezleagă-te")).key_stop().on_click(cx.listener(|this, _, _, _| {
                let _ = this.net_tx.send(net::Cmd::Disconnect);
                let _ = this.net_tx.send(net::Cmd::Scan);
            }))
        } else {
            Button::new(("join", i), t("Leagă-te")).disabled(joining.is_some()).key_stop().on_click(cx.listener(move |this, _, _, cx| {
                let ssid = ssid.clone();
                if known {
                    this.join(ssid, None, cx);
                } else if secure {
                    this.ask_password(ssid, cx);
                } else {
                    let title = f("Te legi la {}?", &[&ssid]);
                    this.put(Question::new(title, t("Rețeaua nu are parolă: oricine e pe ea poate încerca să vadă ce faci. Pentru bancă sau parole, mai bine alta."), t("Leagă-te"), move |this, _, cx| this.join(ssid.clone(), None, cx)), cx);
                }
            }))
        };
        row(glyph(if w.secure { Icon::Lock } else { Icon::Wifi }), w.ssid.clone(), about, button).into_any_element()
    }

    /// Does something to a device on a thread, and shows that it is being done.
    fn with_device(&mut self, address: String, work: impl FnOnce() -> &'static str + Send + 'static, cx: &mut Context<Self>) {
        self.near.busy = Some(address);
        self.later("device", work, |this, said, cx| {
            this.near.busy = None;
            this.read_net();
            if !said.is_empty() {
                this.say(said, cx);
            }
        });
        cx.notify();
    }

    fn look_around(&mut self, cx: &mut Context<Self>) {
        (self.near.around, self.near.looking) = (Some(vec![]), true);
        let (turn, mine, a, b) = (std::sync::Arc::clone(&self.turn), self.turn.load(Relaxed), self.answers.clone(), self.answers.clone());
        util::thread("around", move || {
            bt::search(&turn, mine, move |d| {
                let _ = a.send(Msg::Do(Box::new(move |this, _| {
                    let known = this.near.known.iter().flatten().any(|k| k.address == d.address);
                    if let Some(all) = &mut this.near.around
                        && !known
                        && !all.iter().any(|o| o.address == d.address)
                    {
                        all.push(d);
                    }
                })));
            });
            let _ = b.send(Msg::Do(Box::new(move |this, _| {
                if this.turn.load(Relaxed) == mine {
                    this.near.looking = false;
                }
            })));
        });
        cx.notify();
    }

    fn pair(&mut self, d: bt::Device, cx: &mut Context<Self>) {
        self.near.busy = Some(d.address.clone());
        let (answers, name) = (self.answers.clone(), d.name.clone());
        let ask = move |what: Asks| {
            let (tx, rx) = mpsc::channel::<Option<String>>();
            let (name, waits) = (name.clone(), !matches!(what, Asks::Type(_)));
            let _ = answers.send(Msg::Do(Box::new(move |this, cx| {
                let no = tx.clone();
                let q = match what {
                    Asks::Type(n) => {
                        let mut q = Question::new(f("Scrie {} pe {}", &[&n, &name]), t("Apoi apasă Enter pe el."), t("Gata"), |_, _, _| {});
                        q.cancel = t("Închide");
                        q
                    }
                    Asks::Same(n) => Question::new(f("Pe {} scrie {}?", &[&name, &n]), t("Dacă numărul e altul, e alt aparat: nu-l lega."), t("Da, același"), move |_, _, _| {
                        let _ = tx.send(Some(String::new()));
                    }),
                    Asks::Number => {
                        this.typed.update(cx, |i, cx| {
                            i.set_masked(false, cx);
                            i.set_placeholder(t("Codul"), cx);
                        });
                        let mut q = Question::new(f("Codul pentru {}", &[&name]), t("E scris pe aparat sau în cartea lui. De obicei 0000 sau 1234."), t("Leagă"), move |_, n, _| {
                            let _ = tx.send(Some(n));
                        });
                        q.typed = Some(|s| (1..=16).contains(&s.len()));
                        q
                    }
                };
                this.put(
                    q.or(move |_, _, _| {
                        let _ = no.send(None);
                    }),
                    cx,
                );
            })));
            if waits { rx.recv_timeout(Duration::from_secs(45)).ok().flatten() } else { None }
        };
        self.later(
            "pair",
            move || (bt::pair(&d.id, ask), d),
            |this, (done, d), cx| {
                this.near.busy = None;
                // A number still on the screen is no longer needed.
                this.no(cx);
                if done == Paired::Yes
                    && let Some(all) = &mut this.near.around
                {
                    all.retain(|o| o.address != d.address);
                }
                this.read_net();
                let name = d.name;
                this.say(
                    match done {
                        Paired::Yes => f("{} e adăugat.", &[&name]),
                        Paired::NotReady => f("{} nu e gata. Ține-l aproape, în modul de căutare.", &[&name]),
                        Paired::Refused => f("{} a refuzat, sau codul nu era bun.", &[&name]),
                        Paired::No => f("Nu am reușit să adaug {}.", &[&name]),
                    },
                    cx,
                );
            },
        );
        cx.notify();
    }

    fn bluetooth(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(on) = self.net.bluetooth else { return vec![] };
        let e = cx.entity();
        let switch = Switch::new("bluetooth", on).label("Bluetooth").key_stop().on_toggle(move |on, _, cx| e.update(cx, |this, cx| this.radios(None, Some(on), cx)));
        let mut card = Card::new().title("Bluetooth").child(row(glyph(Icon::Bluetooth), "Bluetooth", if on { t("Pornit") } else { t("Oprit") }, switch));
        if !on {
            return vec![card.into_any_element()];
        }
        for (i, d) in self.near.known.iter().flatten().enumerate() {
            let busy = self.near.busy.as_ref() == Some(&d.address);
            let state = match (busy, d.connected, d.battery) {
                (true, ..) => t("Lucrez…").to_owned(),
                (_, true, Some(b)) => f("Legat · baterie {}%", &[&b]),
                (_, true, None) => t("Legat").to_owned(),
                (_, false, _) if d.sound => t("Nu e legat").to_owned(),
                _ => t("Nu e legat · se leagă singur când îl pornești").to_owned(),
            };
            let (container, connected, address) = (d.container, d.connected, d.address.clone());
            let (gone, name) = (d.address.clone(), d.name.clone());
            let buttons = div()
                .flex()
                .items_center()
                .gap(theme::s_8())
                .when(d.sound, |b| {
                    b.child(Button::new(("link", i), if connected { t("Dezleagă") } else { t("Leagă") }).disabled(self.near.busy.is_some()).key_stop().on_click(cx.listener(move |this, _, _, cx| {
                        let work = move || match (bt::connect(container, !connected), connected) {
                            (true, _) => "",
                            (false, true) => t("Nu s-a putut dezlega."),
                            (false, false) => t("Nu răspunde. Pornește-l și ține-l aproape."),
                        };
                        this.with_device(address.clone(), work, cx);
                    })))
                })
                .child(IconButton::new(("unpair", i), Icon::Trash, f("Scoate {}", &[&d.name])).size(IconButtonSize::Medium).quiet().danger(true).key_stop().on_click(cx.listener(move |this, _, _, cx| {
                    let gone = gone.clone();
                    let q = Question::new(f("Scoți {}?", &[&name]), t("Ca să-l folosești din nou, îl adaugi iar."), t("Scoate"), move |this, _, cx| {
                        let address = gone.clone();
                        this.with_device(gone.clone(), move || if bt::forget(&address) { t("L-am scos.") } else { t("Windows nu m-a lăsat să-l scot.") }, cx);
                    });
                    this.put(q.danger(), cx);
                })));
            card = card.child(row(glyph(picture(d.kind)), d.name.clone(), state, buttons));
        }
        let look = Button::new("pair", if self.near.looking { t("Caut…") } else { t("Caută") }).disabled(self.near.looking).key_stop().on_click(cx.listener(|this, _, _, cx| this.look_around(cx)));
        card = card.child(row(glyph(Icon::Plus), t("Adaugă un aparat"), t("Pune-l întâi în modul de căutare: de obicei ții apăsat butonul lui"), look));
        let mut out = vec![card.into_any_element()];
        if let Some(all) = &self.near.around {
            let rows: Vec<AnyElement> = all
                .iter()
                .enumerate()
                .map(|(i, d)| {
                    let busy = self.near.busy.as_ref() == Some(&d.address);
                    let one = d.clone();
                    let add = Button::new(("add", i), if busy { t("Se leagă…") } else { t("Adaugă") }).disabled(self.near.busy.is_some()).key_stop().on_click(cx.listener(move |this, _, _, cx| this.pair(one.clone(), cx)));
                    row(glyph(picture(d.kind)), d.name.clone(), "", add).into_any_element()
                })
                .collect();
            let empty = rows.is_empty();
            let said = if self.near.looking { t("Caut…") } else { t("N-am găsit nimic nou. E pornit și în modul de căutare?") };
            out.push(Card::new().title(t("În jur")).children(rows).when(empty, |c| c.child(quiet(said))).into_any_element());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_are_short() {
        assert_eq!(speed(1_000_000_000), "1 Gb/s");
        assert_eq!(speed(2_500_000_000), "2,5 Gb/s");
        assert_eq!(speed(866_700_000), "867 Mb/s");
    }

    #[test]
    fn signals_are_words() {
        assert_eq!([0, 25, 50, 75, 100].map(signal), ["Semnal foarte slab", "Semnal slab", "Semnal bun", "Semnal foarte bun", "Semnal foarte bun"]);
    }
}

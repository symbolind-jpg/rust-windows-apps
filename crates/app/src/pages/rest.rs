//! Smaller parts: lists to pick from, keyboard layouts, which program opens what, the heaviest
//! folders, and what this computer is.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicU32;

use super::*;
use crate::about::{Computer, Guards};
use crate::kinds::Kind;
use crate::layouts::{self, Layout};
use crate::weigh::{self, Part};
use crate::Question;

#[derive(Default)]
pub struct Rest {
    /// A long list is open, with a search over it.
    pub(crate) picking: bool,
    pub(crate) layouts: Vec<Layout>,
    every: Vec<Layout>,
    pub(crate) kinds: Option<Vec<Kind>>,
    pub(crate) about: Option<(Computer, Guards)>,
    pub(crate) guards: Option<Guards>,
    pub(crate) weighed: Option<Weighed>,
    weigh_turn: Arc<AtomicU32>,
}

pub struct Weighed {
    path: PathBuf,
    parts: Vec<Part>,
    done: bool,
}

/// "3 zile și 4 ore", "2 ore", "12 minute".
fn lasted(seconds: u64) -> String {
    let (d, h, m) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    let days = |d| if d == 1 { t("o zi").to_owned() } else { f("{} zile", &[&d]) };
    let hours = |h| if h == 1 { t("o oră").to_owned() } else { f("{} ore", &[&h]) };
    match (d, h) {
        (0, 0) if m == 1 => t("un minut").to_owned(),
        (0, 0) => f("{} minute", &[&m]),
        (0, h) => hours(h),
        (d, 0) => days(d),
        (d, h) => f("{} și {}", &[&days(d), &hours(h)]),
    }
}

impl Settings {
    pub(super) fn open_pick(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.rest_of.picking = open;
        self.pick.update(cx, |i, cx| i.set_text("", cx));
        if open {
            self.pick.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    /// A long list with a search over it. Rows are a name, a second line, and whether it is the
    /// one in use; `chosen` gets the place in the list.
    pub(super) fn pick_list(&self, title: &'static str, rows: impl Iterator<Item = (String, String, bool)>, window: &Window, cx: &mut Context<Self>, chosen: fn(&mut Self, usize, &mut Context<Self>)) -> AnyElement {
        const MOST: usize = 40;
        let words = fold(self.pick.read(cx).text().trim());
        let found: Vec<(usize, (String, String, bool))> = rows
            .enumerate()
            .filter(|(_, r)| {
                let all = fold(&format!("{} {}", r.0, r.1));
                words.split_whitespace().all(|w| all.contains(w))
            })
            .collect();
        let more = found.len().saturating_sub(MOST);
        let rows: Vec<AnyElement> = found
            .into_iter()
            .take(MOST)
            .map(|(i, (name, about, on))| choice(("pick", i), Icon::Globe, name, about, on).on_click(cx.listener(move |this, _, _, cx| {
                chosen(this, i, cx);
                cx.notify();
            })).into_any_element())
            .collect();
        let empty = rows.is_empty();
        Card::new()
            .title(title)
            .child(div().px(theme::s_16()).py(theme::s_8()).child(components::field(&self.pick, window, cx)))
            .children(rows)
            .when(empty, |c| c.child(quiet(t("Nimic cu numele ăsta."))))
            .when(more > 0, |c| c.child(quiet(f("Și încă {}. Scrie câteva litere ca să le găsești.", &[&more]))))
            .into_any_element()
    }

    /// The languages and layouts of the keyboard.
    pub(super) fn typing(&self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mine = &self.rest_of.layouts;
        let rows: Vec<AnyElement> = mine
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let l = l.clone();
                let (name, of) = (l.name.clone(), l.of.clone());
                let gone = IconButton::new(("layout", i), Icon::Trash, f("Scoate {}", &[&name])).size(IconButtonSize::Medium).quiet().danger(true).disabled(mine.len() < 2).key_stop().on_click(cx.listener(move |this, _, _, cx| {
                    let l = l.clone();
                    let q = Question::new(f("Scoți {}?", &[&l.name]), t("O pui la loc oricând, tot de aici."), t("Scoate"), move |this, _, _| {
                        let l = l.clone();
                        this.later("layout", move || (layouts::remove(&l), layouts::mine()), |this, (done, mine), cx| {
                            this.rest_of.layouts = mine;
                            this.say(if done { t("Am scos-o.") } else { t("Windows nu m-a lăsat s-o scot.") }, cx);
                        });
                    });
                    this.put(q.danger(), cx);
                }));
                row(glyph(Icon::Font), name, of, gone).into_any_element()
            })
            .collect();
        let picking = self.rest_of.picking;
        let add = Button::new("add-layout", if picking { t("Renunță") } else { t("Adaugă") }).key_stop().on_click(cx.listener(move |this, _, window, cx| {
            if this.rest_of.every.is_empty() {
                this.later("layouts", layouts::every, |this, all, _| this.rest_of.every = all);
            }
            this.open_pick(!picking, window, cx);
        }));
        let card = Card::new().title(t("Limbi de scris")).description(t("Treci de la una la alta cu tasta Windows și spațiu")).children(rows).child(row(glyph(Icon::Plus), t("Altă limbă sau altă așezare a literelor"), "", add));
        let mut out = vec![card.into_any_element()];
        if picking {
            let rows = self.rest_of.every.iter().map(|l| (l.name.clone(), l.of.clone(), mine.iter().any(|m| m.id.eq_ignore_ascii_case(&l.id))));
            out.push(self.pick_list(t("Alege ce adaugi"), rows, window, cx, |this, i, cx| {
                let Some(l) = this.rest_of.every.get(i).cloned() else { return };
                if this.rest_of.layouts.iter().any(|m| m.id.eq_ignore_ascii_case(&l.id)) {
                    this.say(t("O ai deja."), cx);
                    return;
                }
                this.rest_of.picking = false;
                this.later("layout", move || (layouts::add(&l), layouts::mine()), |this, (done, mine), cx| {
                    this.rest_of.layouts = mine;
                    this.say(if done { t("Am adăugat-o.") } else { t("Windows nu m-a lăsat s-o adaug.") }, cx);
                });
            }));
        }
        out
    }

    /// What opens which files, and what is left to Windows.
    pub(super) fn others(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let kinds = match &self.rest_of.kinds {
            None => vec![quiet(t("Mă uit…"))],
            Some(all) => all
                .iter()
                .map(|k| {
                    let icon = if k.exe.is_empty() { glyph(Icon::OpenWith) } else { self.program_icon(&k.exe) };
                    let program = if k.program.is_empty() { t("Nimic").to_owned() } else { k.program.clone() };
                    row(icon, k.name, k.about, div().text_color(theme::text_muted()).child(program)).into_any_element()
                })
                .collect(),
        };
        let opens = Card::new().mt(theme::s_8()).title(t("Cu ce se deschid")).children(kinds);
        let links = Card::new()
            .title(t("Doar în Windows"))
            .description(t("Parolele, siguranța și driverele le ține Windows în ferestrele lui, ca să nu le schimbe un program în locul tău"))
            .children(links().into_iter().map(|l| self.windows_row(l, cx)).collect::<Vec<_>>());
        vec![opens.into_any_element(), links.into_any_element()]
    }

    pub(super) fn weigh(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        use std::sync::atomic::Ordering::Relaxed;
        let turn = Arc::clone(&self.rest_of.weigh_turn);
        let mine = turn.fetch_add(1, Relaxed) + 1;
        self.rest_of.weighed = Some(Weighed { path: path.clone(), parts: vec![], done: false });
        let a = self.answers.clone();
        util::thread("weigh", move || {
            weigh::weigh(&path, &turn, mine, |parts, done| {
                let parts = parts.iter().take(30).cloned().collect();
                let _ = a.send(Msg::Do(Box::new(move |this, _| {
                    let now = this.rest_of.weigh_turn.load(Relaxed);
                    if let Some(w) = this.rest_of.weighed.as_mut().filter(|_| now == mine) {
                        (w.parts, w.done) = (parts, done);
                    }
                })));
            });
        });
        cx.notify();
    }

    /// Leaving the page ends the weighing.
    pub(crate) fn stop_weighing(&mut self) {
        self.rest_of.weigh_turn.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.rest_of.weighed = None;
    }

    pub(super) fn heavy(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let w = self.rest_of.weighed.as_ref()?;
        let most = w.parts.first().map_or(1, |p| p.size.max(1));
        let up = w.path.parent().map(PathBuf::from);
        let here = w.path.clone();
        let head = div()
            .flex()
            .gap(theme::s_8())
            .children(up.map(|up| Button::new("weigh-up", t("Înapoi")).key_stop().on_click(cx.listener(move |this, _, _, cx| this.weigh(up.clone(), cx)))))
            .child(Button::new("weigh-open", t("Deschide")).key_stop().on_click(move |_, _, _| {
                util::open(&here.to_string_lossy());
            }));
        let rows: Vec<AnyElement> = w
            .parts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let into = p.path.clone();
                #[expect(clippy::cast_precision_loss, reason = "a share of the largest")]
                let share = p.size as f32 / most as f32;
                let line = div().w(theme::scaled_px(160.)).child(div().h(px(6.)).w(gpui::relative(share.max(0.01))).rounded(theme::R_FULL).bg(theme::signal()));
                let r = row(glyph(if p.folder { Icon::Folder } else { Icon::PageLine }), p.name.clone(), "", div().flex().items_center().gap(theme::s_12()).child(line).child(number(if p.size < 1 << 20 { t("sub 1 MB").to_owned() } else { amount(p.size) })));
                if p.folder {
                    r.id(("part", i)).a11y_button(p.name.clone()).cursor_pointer().key_stop().hover(|s| s.bg(theme::wash())).on_click(cx.listener(move |this, _, _, cx| this.weigh(into.clone(), cx))).into_any_element()
                } else {
                    r.into_any_element()
                }
            })
            .collect();
        let said = if w.done { t("Apasă pe un folder ca să vezi ce e în el") } else { t("Încă socotesc…") };
        let empty = rows.is_empty() && w.done;
        Some(Card::new().title(t("Ce ocupă loc")).child(row(glyph(Icon::Drive), w.path.to_string_lossy().into_owned(), said, head)).children(rows).when(empty, |c| c.child(quiet(t("E gol, sau Windows nu mă lasă să mă uit.")))).into_any_element())
    }

    pub(super) fn about(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some((c, _)) = &self.rest_of.about else { return vec![Card::new().mt(theme::s_8()).child(quiet(t("Mă uit…"))).into_any_element()] };
        let gb = |b: u64| amount(b);
        let mut lines = vec![(Icon::Monitor, t("Numele calculatorului"), c.name.clone()), (Icon::Bolt, t("Procesor"), f("{}, {} fire", &[&c.processor, &c.threads])), (Icon::Density, t("Memorie"), gb(c.memory))];
        lines.extend(c.graphics.iter().map(|(n, m)| (Icon::Image, t("Placa video"), if *m > 1 << 30 { format!("{n}, {}", gb(*m)) } else { n.clone() })));
        if !c.board.trim().is_empty() {
            lines.push((Icon::Tray, t("Placa de bază"), c.board.clone()));
        }
        lines.push((Icon::Window, "Windows", c.windows.clone()));
        lines.push((Icon::Info, t("Versiunea exactă"), c.build.clone()));
        let text = lines.iter().map(|(_, n, v)| format!("{n}: {v}")).collect::<Vec<_>>().join("\r\n");
        let rows: Vec<AnyElement> = lines.into_iter().map(|(icon, name, value)| row(glyph(icon), value, name, div()).into_any_element()).collect();
        let copy = Button::new("copy-about", t("Copiază tot")).key_stop().on_click(cx.listener(move |this, _, _, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
            this.say(t("Am copiat. Îl lipești unde ai nevoie."), cx);
        }));
        let card = Card::new().mt(theme::s_8()).children(rows);
        let other = Card::new().mt(theme::s_12()).child(row(glyph(Icon::Copy), t("Pentru cine te ajută cu calculatorul"), t("Toate rândurile de sus, ca text"), copy)).child(row(glyph(Icon::Clock), f("Pornit de {}", &[&lasted(c.up)]), "", div()));
        vec![card.into_any_element(), other.into_any_element()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_is_said_as_people_do() {
        assert_eq!(lasted(60), "un minut");
        assert_eq!(lasted(720), "12 minute");
        assert_eq!(lasted(3_700), "o oră");
        assert_eq!(lasted(86_400), "o zi");
        assert_eq!(lasted(3 * 86_400 + 4 * 3600), "3 zile și 4 ore");
    }
}

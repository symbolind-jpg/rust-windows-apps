//! What is asked or told over the film: a time, an address, the keys, what the file is.

use arke_ui::components::{Button, ButtonVariant, Dialog, DialogButtons, DialogWidth, Keycap, dialog, field};
use arke_ui::theme;
use comun::{f, t};
use gpui::{AnyElement, Context, Focusable as _, SharedString, Window, div, prelude::*, px};

use crate::container::Kind;
use crate::menu::named;
use crate::{Films, clock, list, point};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    Time,
    Address,
    Keys,
    About,
}

/// The keys, as the page about them says them; shown through `t`.
pub const KEYS: [(&str, &[(&str, &str)]); 6] = [
    ("Redare", &[("Spațiu", "Pornește sau oprește"), ("← →", "Înapoi, înainte 5 secunde"), ("Shift+← →", "3 secunde"), ("Alt+← →", "10 secunde"), ("Ctrl+← →", "Un minut"), ("Ctrl+Alt+← →", "5 minute"), ("Ctrl+T", "Mergi la un moment"), ("Home", "De la început"), ("E", "Cadrul următor"), ("[ ]", "Mai încet, mai repede"), ("=", "Viteza normală"), ("X", "Repetă o parte: începutul, capătul, gata")]),
    ("Sunet", &[("↑ ↓", "Mai tare, mai încet"), ("Rotița", "Mai tare, mai încet"), ("M", "Fără sunet"), ("B", "Următoarea pistă de sunet"), ("Shift+G H", "Mai devreme, mai târziu")]),
    ("Subtitrare", &[("S", "Arată sau ascunde"), ("V", "Următoarea subtitrare"), ("G H", "Mai devreme, mai târziu"), ("Shift+↑ ↓", "Litere mai mari, mai mici"), ("Ctrl+Rotița", "Litere mai mari, mai mici")]),
    ("Imagine", &[("F", "Tot ecranul"), ("I", "Fereastră mică"), ("O", "Mereu deasupra"), ("Shift+S", "Fotografiază cadrul"), ("A", "Proporții"), ("C", "Decupare"), ("Z", "Mai aproape"), ("Shift+Z", "Mai departe"), ("T", "Rotește")]),
    ("Listă", &[("L", "Arată lista"), ("N P", "Următorul, cel dinainte"), ("Shift+N P", "Capitolul următor, cel dinainte"), ("R", "Amestecă"), ("Shift+R", "Repetă lista, fișierul, nimic"), ("Ctrl+Y", "Salvează lista")]),
    ("Deschide", &[("Ctrl+O", "Fișier"), ("Ctrl+F", "Folder"), ("Ctrl+N", "Adresă de pe internet"), ("Ctrl+I", "Despre fișier"), ("F1", "Taste")]),
];

/// A key as it is written on the keyboard, or what the wheel is called.
fn key_said(key: &'static str) -> &'static str {
    // The others are the same everywhere, and single letters are no words.
    if key.contains("Spațiu") || key.contains("Rotița") { t(key) } else { key }
}

/// `1:02:03`, `12:30`, or only the minute.
pub fn moment(text: &str) -> Option<f64> {
    let parts: Vec<f64> = text.trim().split([':', '.']).map(|p| p.trim().parse::<u32>().ok().map(f64::from)).collect::<Option<_>>()?;
    match parts[..] {
        [m] => Some(m * 60.),
        [m, s] => Some(m * 60. + s),
        [h, m, s] => Some(h * 3600. + m * 60. + s),
        _ => None,
    }
}

fn megabytes(n: u64) -> String {
    let m = n as f64 / 1_048_576.;
    point(if m >= 1024. { format!("{:.1} GB", m / 1024.) } else { format!("{m:.1} MB") })
}

impl Films {
    pub fn ask(&mut self, what: Asked, window: &mut Window, cx: &mut Context<Self>) {
        self.asked = Some(what);
        self.wrong = false;
        match what {
            Asked::Time | Asked::Address => {
                self.typed.update(cx, |t, cx| {
                    t.set_placeholder(if what == Asked::Time { "1:05:30" } else { "https://" }, cx);
                    t.set_text("", cx);
                });
                let focus = self.typed.read(cx).focus_handle(cx);
                window.focus(&focus, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asked = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Enter in the box, or the button under it.
    pub fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.typed.read(cx).text().trim().to_owned();
        match self.asked {
            Some(Asked::Time) => match moment(&text) {
                Some(t) => {
                    self.dismiss(window, cx);
                    self.seek(t, cx);
                }
                None => self.wrong = true,
            },
            Some(Asked::Address) => {
                let address = std::path::PathBuf::from(&text);
                if list::is_address(&address) {
                    self.dismiss(window, cx);
                    self.open(address, window, cx);
                } else {
                    self.wrong = true;
                }
            }
            _ => self.dismiss(window, cx),
        }
        cx.notify();
    }

    fn about(&self) -> Vec<(&'static str, String)> {
        let mut all = vec![];
        let Some(p) = &self.path else { return all };
        all.push((t("Unde"), p.display().to_string()));
        if let Ok(m) = std::fs::metadata(p) {
            all.push((t("Mărime"), megabytes(m.len())));
        }
        if let Some(l) = self.now.length {
            all.push((t("Durată"), clock(l)));
        }
        let Some(i) = &self.inside else { return all };
        for track in i.of(Kind::Picture).take(1) {
            let size = i.size.map(|(w, h)| format!("{w} × {h}"));
            let frames = i.frames.map(|n| f("{} cadre pe secundă", &[&point(((n * 100.).round() / 100.).to_string())]));
            all.push((t("Imagine"), [Some(track.said()), size, frames].into_iter().flatten().collect::<Vec<_>>().join(" · ")));
        }
        for s in i.of(Kind::Sound) {
            all.push((t("Sunet"), named(&s.language, &s.name, &s.said()).unwrap_or_else(|| s.said())));
        }
        for w in i.of(Kind::Words) {
            all.push((t("Subtitrare"), named(&w.language, &w.name, &w.said()).unwrap_or_else(|| w.said())));
        }
        all
    }

    pub fn dialog(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let what = self.asked?;
        let e = cx.entity();
        let close = move |window: &mut Window, cx: &mut gpui::App| e.update(cx, |this, cx| this.dismiss(window, cx));
        let (out, no) = (close.clone(), close.clone());
        let room = f32::from(window.viewport_size().height);
        let title: SharedString = match what {
            Asked::Time => t("Mergi la un moment").into(),
            Asked::Address => t("Adresă de pe internet").into(),
            Asked::Keys => t("Taste").into(),
            Asked::About => t("Despre fișier").into(),
        };
        let mut d = Dialog::new("asked", title).viewport(window.viewport_size()).on_dismiss(move |_, window, cx| out(window, cx));
        d = match what {
            Asked::Time | Asked::Address => {
                let (message, wrong, go) = if what == Asked::Time { (t("Minutul, sau minute:secunde, sau ore:minute:secunde."), t("Scrie de exemplu 12:30."), t("Mergi")) } else { (t("Un film sau o melodie, ori un flux .m3u8."), t("Adresa începe cu https:// sau http://."), t("Deschide")) };
                let yes = Button::new("yes", go).variant(ButtonVariant::Primary).on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx)));
                d.message(message)
                    .child(field(&self.typed, window, cx))
                    .when(self.wrong, |d| d.child(dialog::error_line(wrong)))
                    .buttons(DialogButtons::new(Button::new("no", t("Renunță")).on_click(move |_, window, cx| no(window, cx)), yes))
            }
            Asked::Keys => {
                let groups = KEYS.iter().map(|(name, keys)| {
                    div().flex().flex_col().gap(theme::s_4()).child(theme::type_card_heading(div()).pb(theme::s_2()).child(t(name))).children(keys.iter().map(|(key, does)| {
                        div().flex().items_center().gap(theme::s_12()).child(div().w(px(116.)).flex_none().flex().child(Keycap::new(key_said(key)))).child(div().flex_1().min_w_0().child(t(does)))
                    }))
                });
                // Two groups under each other, as many columns as there is room for.
                let mut columns: Vec<gpui::Div> = vec![];
                for (i, g) in groups.enumerate() {
                    if i % 2 == 0 {
                        columns.push(div().flex_1().min_w(px(270.)).flex().flex_col().gap(theme::s_16()).child(g));
                    } else if let Some(c) = columns.pop() {
                        columns.push(c.child(g));
                    }
                }
                d.w(px(980.)).child(div().id("keys").max_h(px((room - 110.).max(80.))).overflow_y_scroll().flex().flex_wrap().gap(theme::s_24()).children(columns))
            }
            Asked::About => {
                let rows = self.about().into_iter().map(|(name, says)| div().flex().gap(theme::s_12()).child(div().w(px(80.)).flex_none().text_color(theme::text_muted()).child(name)).child(div().flex_1().min_w_0().child(says)));
                d.width(DialogWidth::Form).child(div().id("about").max_h(px((room - 150.).max(80.))).overflow_y_scroll().flex().flex_col().gap(theme::s_8()).children(rows))
            }
        };
        let corner = gpui::point(px(0.), px(0.));
        Some(gpui::deferred(gpui::anchored().position(corner).child(d)).with_priority(2).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_are_understood() {
        assert_eq!([moment("12"), moment("12:30"), moment(" 1:02:03 "), moment("1.05")], [Some(720.), Some(750.), Some(3723.), Some(65.)]);
        assert_eq!([moment(""), moment("a"), moment("1:2:3:4"), moment("-1")], [None; 4]);
        assert_eq!([megabytes(1_572_864), megabytes(3 << 30)], ["1.5 MB", "3.0 GB"].map(|s| point(s.into())));
    }
}

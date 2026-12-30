//! Our own small windows: what went wrong, a zip on its way, and the switch of the program.

use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use arke_ui::a11y;
use arke_ui::assets::Icon;
use arke_ui::chrome::ChromeExt as _;
use arke_ui::components::{Button, ButtonSize, ButtonVariant};
use arke_ui::theme::{self, UiFont as _};
use comun::{f, t};
use gpui::{AnyElement, App, Context, FocusHandle, KeyDownEvent, Render, Window, WindowControlArea, div, prelude::*, px, size, svg};

use crate::work::Progress;
use crate::{ID, TITLE, guard, menu};

enum About {
    Trouble { what: String, why: String },
    Zip { name: String, now: Arc<Progress> },
    Switch,
}

struct Notice {
    about: About,
    focus: FocusHandle,
}

pub fn trouble(what: String, why: String, cx: &mut App) {
    open(About::Trouble { what, why: why.trim().to_owned() }, cx);
}

/// Shown only when it takes a while.
pub fn zipping(name: String, now: Arc<Progress>, cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(600)).await;
        if !now.done.load(Relaxed) {
            cx.update(|cx| open(About::Zip { name, now }, cx));
        }
    })
    .detach();
}

/// The program started by hand: whether the menu is on, and its switch.
pub fn switch(cx: &mut App) {
    open(About::Switch, cx);
}

fn open(about: About, cx: &mut App) {
    let all = size(px(420.), px(196.));
    let mut options = comun::options(TITLE, ID, all, all, cx);
    options.focus = !menu::quiet();
    let made = cx.open_window(options, |window, cx| {
        comun::apply_look(window);
        cx.new(|cx| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            if matches!(about, About::Zip { .. }) {
                cx.spawn_in(window, async move |this, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_millis(120)).await;
                        let over = this.update_in(cx, |this: &mut Notice, window, cx| {
                            cx.notify();
                            let over = matches!(&this.about, About::Zip { now, .. } if now.done.load(Relaxed));
                            if over {
                                window.remove_window();
                            }
                            over
                        });
                        if over.unwrap_or(true) {
                            return;
                        }
                    }
                })
                .detach();
            }
            Notice { about, focus }
        })
    });
    if made.is_ok() && !menu::quiet() {
        cx.activate(true);
    }
}

impl Notice {
    /// The button that is filled, which Enter presses too.
    fn yes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let About::Zip { now, .. } = &self.about {
            now.stop.store(true, Relaxed);
        } else if matches!(self.about, About::Switch) && !guard::is_running() {
            guard::start();
        }
        window.remove_window();
        cx.notify();
    }

    fn words(&self) -> (Icon, String, String) {
        match &self.about {
            About::Trouble { what, why } => (Icon::Warning, what.clone(), why.clone()),
            About::Zip { name, now } => (Icon::Zip, f("Fac arhiva „{}”", &[name]), f("{} %", &[&now.percent.load(Relaxed)])),
            About::Switch if guard::is_running() => (Icon::Check, t("Meniul de pe desktop e pornit").into(), t("Clic dreapta pe desktop îl deschide. Cu Shift apare cel din Windows.").into()),
            About::Switch => (Icon::Info, t("Meniul de pe desktop e oprit").into(), t("Clic dreapta pe desktop deschide meniul din Windows.").into()),
        }
    }
}

impl Render for Notice {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        a11y::sync(window);
        let (icon, what, why) = self.words();
        let close = cx.listener(|_, _: &gpui::ClickEvent, window, _| window.remove_window());
        let yes = cx.listener(|this, _: &gpui::ClickEvent, window, cx| this.yes(window, cx));
        let filled = |id: &'static str, text: &'static str| Button::new(id, text).size(ButtonSize::Regular).variant(ButtonVariant::Primary);
        let plain = |id: &'static str, text: &'static str| Button::new(id, text).size(ButtonSize::Regular);
        let buttons: Vec<AnyElement> = match &self.about {
            About::Trouble { .. } => vec![filled("bine", t("Bine")).on_click(yes).into_any_element()],
            About::Zip { .. } => vec![plain("opreste", t("Oprește")).on_click(yes).into_any_element()],
            About::Switch if guard::is_running() => vec![
                plain("opreste", t("Oprește"))
                    .on_click(cx.listener(|_, _, window, _| {
                        guard::stop();
                        window.remove_window();
                    }))
                    .into_any_element(),
                filled("bine", t("Bine")).on_click(yes).into_any_element(),
            ],
            About::Switch => vec![plain("inchide", t("Închide")).on_click(close).into_any_element(), filled("porneste", t("Pornește")).on_click(yes).into_any_element()],
        };
        let bar = if let About::Zip { now, .. } = &self.about { Some(now.percent.load(Relaxed)) } else { None };
        div()
            .id("root")
            .size_full()
            .flex()
            .flex_col()
            .ui_font()
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .bg(theme::overlay())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| match e.keystroke.key.as_str() {
                "enter" if !matches!(this.about, About::Zip { .. }) => this.yes(window, cx),
                "escape" if matches!(this.about, About::Zip { .. }) => this.yes(window, cx),
                "escape" => window.remove_window(),
                _ => {}
            }))
            .child(
                div()
                    .h(theme::h_ctl())
                    .flex_none()
                    .pl(theme::s_16())
                    .flex()
                    .items_center()
                    .caption_area(WindowControlArea::Drag)
                    .child(div().text_size(theme::fs_12()).text_color(theme::text_muted()).child(TITLE)),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(theme::s_16())
                    .pt(theme::s_8())
                    .flex()
                    .gap(theme::s_12())
                    .child(svg().path(icon.path()).size(px(20.)).flex_none().text_color(theme::text_muted()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(theme::s_4())
                            .child(div().font_weight(theme::FW_STRONG).child(what))
                            .child(div().text_color(theme::text_muted()).child(why))
                            .children(bar.map(|p| div().mt(theme::s_8()).h(px(6.)).w_full().rounded_full().bg(theme::wash_strong()).child(div().h_full().rounded_full().bg(theme::signal()).w(gpui::relative(p as f32 / 100.))))),
                    ),
            )
            .child(div().flex_none().p(theme::s_16()).flex().justify_end().gap(theme::s_8()).children(buttons))
    }
}

//! Desktop: our menu under the right button of the mouse, on the desktop, in Arke's design. A
//! guard without a window waits for the press; the menu lives in a second process of it.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod desk;
mod guard;
mod menu;
mod notice;
mod pack;
mod rows;
mod shell;
mod work;

use arke_ui::assets::Assets;
use arke_ui::{components, motion};
use gpui::{App, QuitMode};
use smooth_platform::util;

const TITLE: &str = "Desktop";
const ID: &str = "Birou";

fn main() {
    let me = comun::install::Program { id: ID, title: TITLE, was: &[], folder: "Birou", file: "birou.exe", about: comun::t("Meniul de pe desktop"), opens: None };
    if me.started_for_setup() {
        return;
    }
    // SAFETY: said once, before anything is measured or shown.
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let asked = std::env::args().nth(1);
    let menu = match asked.as_deref() {
        // Windows starts it so when the user signs in.
        Some("--paza") => return guard::run(),
        Some("--opreste") => {
            guard::stop();
            return;
        }
        #[cfg(feature = "proba")]
        Some("--proba-paza") => return guard::trial(12, &std::env::args().nth(2).unwrap_or_default()),
        #[cfg(feature = "proba")]
        Some("--proba-lant") => return guard::chain(&std::env::args().nth(2).unwrap_or_default()),
        #[cfg(feature = "proba")]
        Some("--proba-citire") => return shell::trial_read(&std::env::args().nth(2).unwrap_or_default()),
        Some("--meniu") => true,
        _ => false,
    };
    let app = gpui_platform::application().with_assets(Assets);
    app.with_quit_mode(if menu { QuitMode::Explicit } else { QuitMode::LastWindowClosed }).run(move |cx: &mut App| {
        components::dialog::bind_keys(cx);
        motion::set_system_setting(util::system_look().animations);
        if menu {
            menu::start(shell::Place::desktop, cx);
        } else {
            #[cfg(feature = "proba")]
            if asked.as_deref() == Some("--proba-zip") {
                let now = std::sync::Arc::new(work::Progress::default());
                now.percent.store(62, std::sync::atomic::Ordering::Relaxed);
                return notice::zipping("Poze.zip".into(), now, cx);
            }
            notice::switch(cx);
        }
    });
}

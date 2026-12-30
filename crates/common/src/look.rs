use arke_ui::theme;
use gpui::{Window, WindowBackgroundAppearance};
use smooth_platform::util::{self, reg_u32};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::core::BOOL;

/// A dark or light window frame, which Mica takes its colour from.
fn dark_frame(hwnd: isize, dark: bool) {
    let on = BOOL::from(dark);
    // SAFETY: a BOOL and its size.
    unsafe {
        let _ = DwmSetWindowAttribute(HWND(hwnd as *mut _), DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const on).cast(), 4);
    }
}

/// Dark or light, accent and material, as chosen in Arke, so the two always match.
pub fn apply(window: &mut Window) {
    crate::menu::text_box_words();
    let arke = std::env::var("APPDATA")
        .ok()
        .and_then(|d| std::fs::read_to_string(std::path::Path::new(&d).join(r"Arke\settings.json")).ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .unwrap_or_default();
    let is = |key: &str| arke.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_owned();
    let dark = match is("theme").as_str() {
        "dark" => true,
        "light" => false,
        _ => reg_u32(HKEY_CURRENT_USER, r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "AppsUseLightTheme") == Some(0),
    };
    theme::set_dark(dark);
    theme::set_dark_style(match is("dark_shade").as_str() {
        "gray" => theme::DarkStyle::Gray,
        "pure" => theme::DarkStyle::Pure,
        _ => theme::DarkStyle::Black,
    });
    let accent = is("accent");
    theme::set_accent(match accent.as_str() {
        "windows" => util::system_look().accent,
        a => a.strip_prefix('#').and_then(|h| u32::from_str_radix(h, 16).ok()),
    });
    let mica = is("material") != "solid" && util::win11() && util::system_look().transparency;
    theme::set_mica_available(util::win11());
    theme::set_mica(mica);
    window.set_background_appearance(if mica { WindowBackgroundAppearance::MicaBackdrop } else { WindowBackgroundAppearance::Opaque });
    if let Ok(h) = raw_window_handle::HasWindowHandle::window_handle(window)
        && let raw_window_handle::RawWindowHandle::Win32(h) = h.as_raw()
    {
        dark_frame(h.hwnd.get(), dark);
        crate::title::keep_windows_menu_away(HWND(h.hwnd.get() as *mut _));
    }
    window.refresh();
}

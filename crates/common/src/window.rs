use arke_ui::a11y::A11yExt as _;
use arke_ui::assets::Icon;
use arke_ui::chrome::{self, ChromeExt as _};
use arke_ui::theme::{self, UiFont as _};
use gpui::{App, Bounds, Context, Pixels, SharedString, Size, TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowOptions, div, prelude::*, svg};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetWindowThreadProcessId, IsIconic, PostMessageW, SW_RESTORE, SetForegroundWindow, ShowWindow, WM_CLOSE};
use windows::core::{HSTRING, PWSTR};

/// A window that draws its own bar, in the middle of the screen.
pub fn options(title: &str, id: &str, size: Size<Pixels>, smallest: Size<Pixels>, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
        titlebar: Some(TitlebarOptions { title: Some(SharedString::from(title.to_owned())), appears_transparent: true, ..Default::default() }),
        window_decorations: Some(chrome::DECORATIONS),
        window_min_size: Some(smallest),
        app_id: Some(id.to_owned()),
        window_background: WindowBackgroundAppearance::MicaBackdrop,
        ..Default::default()
    }
}

/// Closes as the user would, so a program with something unsaved can ask.
pub(crate) fn ask_to_close(window: &mut Window) {
    use raw_window_handle::RawWindowHandle;
    if let Ok(RawWindowHandle::Win32(h)) = raw_window_handle::HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        // SAFETY: a message without pointers, to our own window.
        let _ = unsafe { PostMessageW(Some(HWND(h.hwnd.get() as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
}

/// The window with this title that belongs to this same program. Windows' own programs have plain
/// names too: its Settings must not be taken for ours.
fn ours(title: &str) -> Option<HWND> {
    let me = std::env::current_exe().ok()?.file_name()?.to_ascii_lowercase();
    let title = HSTRING::from(title);
    let mut after = None;
    // SAFETY: plain calls on handles from Windows, each checked; the process handle is closed.
    unsafe {
        while let Ok(h) = FindWindowExW(None, after, None, &title) {
            after = Some(h);
            let mut id = 0;
            GetWindowThreadProcessId(h, Some(&raw mut id));
            let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else { continue };
            let mut path = [0u16; 1024];
            let mut len = path.len() as u32;
            let named = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &raw mut len).is_ok();
            let _ = CloseHandle(p);
            let path = std::path::PathBuf::from(String::from_utf16_lossy(&path[..len as usize]));
            if named && path.file_name().is_some_and(|n| n.to_ascii_lowercase() == me) {
                return Some(h);
            }
        }
    }
    None
}

/// Brings the window that is already open to the front. `false`: there is none.
pub fn show_running(title: &str) -> bool {
    // SAFETY: a window handle from Windows, used at once.
    unsafe {
        let Some(h) = ours(title) else { return false };
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        SetForegroundWindow(h).as_bool()
    }
}

/// Minimize, maximize and close, as in Arke, and the menu of the title bar.
pub fn caption_buttons(window: &Window) -> impl IntoElement + use<> {
    Caption { large: window.is_maximized() }
}

#[derive(IntoElement)]
struct Caption {
    large: bool,
}

impl RenderOnce for Caption {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let bar = window.use_keyed_state("title-menu", cx, |window, cx| crate::title::Bar::new(window, cx));
        buttons(self.large).child(bar)
    }
}

fn buttons(large: bool) -> gpui::Div {
    let button = |id: &'static str, icon: Icon, area: WindowControlArea| {
        let close = area == WindowControlArea::Close;
        div()
            .id(id)
            .a11y_button(match area {
                WindowControlArea::Min => crate::t("Ascunde fereastra"),
                WindowControlArea::Max => crate::t("Mărește"),
                _ => crate::t("Închide fereastra"),
            })
            .a11y_on_click(move |window, _| match area {
                WindowControlArea::Min => window.minimize_window(),
                WindowControlArea::Max => window.zoom_window(),
                _ => ask_to_close(window),
            })
            .group(id)
            .size(theme::h_ctl())
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(theme::r_8())
            .caption_area(area)
            .hover(move |s| s.bg(if close { theme::danger() } else { theme::wash_strong() }))
            .child(svg().path(icon.path()).size(theme::icon()).text_color(theme::text_muted()).when(close, |d| d.group_hover(id, |s| s.text_color(theme::on_signal()))))
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::s_2())
        .child(button("win-min", Icon::WinMin, WindowControlArea::Min))
        .child(button("win-max", if large { Icon::WinRestore } else { Icon::WinMax }, WindowControlArea::Max))
        .child(button("win-close", Icon::WinClose, WindowControlArea::Close))
}

/// The few words shown when the pointer rests on a button.
pub struct Hint(pub SharedString);

impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pt(theme::s_8()).child(
            div()
                .ui_font()
                .px(theme::s_8())
                .py(theme::s_4())
                .rounded(theme::r_8())
                .bg(theme::overlay())
                .shadow(theme::elev_float())
                .text_size(theme::fs_12())
                .text_color(theme::text())
                .child(self.0.clone()),
        )
    }
}

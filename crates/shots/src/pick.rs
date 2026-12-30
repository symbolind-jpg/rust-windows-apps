//! The frozen screen, on which a part is chosen: drag a frame, press a window, or Enter for all.

use std::sync::Arc;

use arke_ui::a11y::A11yExt as _;
use arke_ui::theme::{self, UiFont as _};
use gpui::{AnyWindowHandle, App, Bounds, Context, DisplayId, FocusHandle, Global, KeyDownEvent, MouseButton, MouseMoveEvent, ObjectFit, RenderImage, StyledImage as _, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, img, prelude::*, px};
use smooth_platform::image::Pixels;

use crate::screen::{self, Area, Screen};

/// What the chosen part becomes.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Want {
    #[default]
    Picture,
    Words,
    Film,
}

impl Want {
    const ALL: [(Self, &'static str); 3] = [(Self::Picture, "Poză"), (Self::Words, "Text"), (Self::Film, "Film")];
}

/// A part of one monitor.
pub struct Chosen {
    pub want: Want,
    pub monitor: u64,
    pub on: Area,
    /// Inside the monitor.
    pub area: Area,
    pub pixels: Pixels,
    pub sound: bool,
    pub voice: bool,
}

struct Asks {
    want: Want,
    sound: bool,
    voice: bool,
}
impl Global for Asks {}

const KEPT: &str = r"Software\CapturileMele";

/// Whether a film has sound is remembered; what to take is asked anew each time.
pub fn want(w: Want, cx: &mut App) {
    use smooth_platform::util::reg_u32;
    use windows::Win32::System::Registry::HKEY_CURRENT_USER as ME;
    cx.set_global(Asks { want: w, sound: reg_u32(ME, KEPT, "Sunet") != Some(0), voice: reg_u32(ME, KEPT, "Microfon") == Some(1) });
}

/// A part is being chosen right now.
pub fn going(cx: &mut App) -> bool {
    !cx.default_global::<Picking>().0.is_empty()
}

/// The windows a choice is made on, one for each screen.
#[derive(Default)]
pub struct Picking(Vec<AnyWindowHandle>);
impl Global for Picking {}

struct Pick {
    focus: FocusHandle,
    pixels: Pixels,
    monitor: (u64, Area),
    shown: Arc<RenderImage>,
    windows: Vec<Area>,
    from: Option<(i32, i32)>,
    now: (i32, i32),
    /// Where the pointer is; words go to the screen it is on.
    here: bool,
}

pub fn texture(p: &Pixels) -> Option<Arc<RenderImage>> {
    let buffer = image::RgbaImage::from_raw(p.w, p.h, p.bgra.clone())?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

/// Covers every screen with its own picture. `false`: there was none to show.
pub fn start(screens: Vec<Screen>, cx: &mut App) -> bool {
    let mut open = vec![];
    for s in screens {
        let Some(shown) = texture(&s.picture) else { continue };
        let display = cx.displays().into_iter().find(|d| u64::from(d.id()) == s.id);
        let bounds = display.as_ref().map_or_else(Bounds::default, |d| d.bounds());
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            display_id: display.map(|d| -> DisplayId { d.id() }),
            window_background: WindowBackgroundAppearance::Opaque,
            ..Default::default()
        };
        let at = s.at;
        let opened = cx.open_window(options, |window, cx| {
            exactly(window, at);
            cx.new(|cx| {
                let this = Pick { focus: cx.focus_handle(), pixels: s.picture, monitor: (s.id, at), shown, windows: s.windows, from: None, now: (-1, -1), here: false };
                this.focus.focus(window, cx);
                this
            })
        });
        if let Ok(w) = opened {
            open.push(w.into());
        }
    }
    let any = !open.is_empty();
    cx.set_global(Picking(open));
    any
}

/// To the pixel over its monitor, whatever its scale is.
fn exactly(window: &Window, at: Area) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{HWND_TOPMOST, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos};
    if let Ok(raw_window_handle::RawWindowHandle::Win32(h)) = raw_window_handle::HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        let h = HWND(h.hwnd.get() as *mut _);
        // SAFETY: our own window, just made.
        unsafe {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), at.l, at.t, at.w(), at.h(), SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(h);
        }
    }
}

/// Closes them all and says what was chosen.
fn end(chosen: Option<Chosen>, cx: &mut App) {
    let open = std::mem::take(&mut cx.default_global::<Picking>().0);
    // After this event: one of them is the window it came from.
    cx.defer(move |cx| {
        crate::chosen(chosen, cx);
        for w in open {
            let _ = w.update(cx, |_, window, _| window.remove_window());
        }
    });
}

impl Pick {
    /// What would be taken now.
    fn area(&self) -> Option<Area> {
        let all = Area { l: 0, t: 0, r: self.pixels.w as i32, b: self.pixels.h as i32 };
        match self.from {
            Some(f) if self.dragged() => Area::of(f, self.now).inside(all),
            _ if self.here => Some(self.windows.iter().find(|w| w.has(self.now.0, self.now.1)).copied().unwrap_or(all)),
            _ => None,
        }
    }

    fn dragged(&self) -> bool {
        self.from.is_some_and(|f| (f.0 - self.now.0).abs().max((f.1 - self.now.1).abs()) > 5)
    }

    fn take(&self, a: Option<Area>, cx: &mut App) {
        let asks = cx.global::<Asks>();
        let (want, sound, voice) = (asks.want, asks.sound, asks.voice);
        let all = Area { l: 0, t: 0, r: self.pixels.w as i32, b: self.pixels.h as i32 };
        let part = a.and_then(|a| Some(Chosen { want, monitor: self.monitor.0, on: self.monitor.1, area: a.inside(all)?, pixels: screen::cut(&self.pixels, a)?, sound, voice }));
        end(part, cx);
    }

    /// The words at the top: what to take, and how.
    fn asks(cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let a = cx.global::<Asks>();
        let (want, sound, voice) = (a.want, a.sound, a.voice);
        let pill = |name: &'static str, on: bool| {
            div()
                .id(name)
                .a11y_toggle(name, on)
                .px(theme::s_12())
                .py(theme::s_4())
                .rounded(theme::r_8())
                .cursor_pointer()
                .map(|d| if on { d.bg(theme::signal()).text_color(theme::on_signal()) } else { d.hover(|s| s.bg(theme::wash())) })
                .child(name)
        };
        let kinds = Want::ALL.map(|(w, name)| {
            pill(comun::t(name), want == w).on_click(cx.listener(move |_, _, _, cx| turn(w, cx)))
        });
        let mark = |name: &'static str, on: bool| {
            div()
                .id(name)
                .a11y_toggle(name, on)
                .flex()
                .items_center()
                .gap(theme::s_8())
                .px(theme::s_8())
                .py(theme::s_4())
                .rounded(theme::r_8())
                .cursor_pointer()
                .hover(|s| s.bg(theme::wash()))
                .child(div().size(px(14.)).rounded(px(4.)).border_1().border_color(if on { theme::signal() } else { theme::text_muted() }).when(on, |d| d.bg(theme::signal())))
                .child(name)
        };
        let how = (want == Want::Film).then(|| {
            div()
                .flex()
                .gap(theme::s_4())
                .child(mark(comun::t("Sunetul din PC"), sound).on_click(cx.listener(|_, _, _, cx| keep("Sunet", |a| &mut a.sound, cx))))
                .child(mark(comun::t("Vocea mea"), voice).on_click(cx.listener(|_, _, _, cx| keep("Microfon", |a| &mut a.voice, cx))))
        });
        let hint = match want {
            Want::Picture => comun::t("Trage un cadru sau apasă pe o fereastră. Enter: tot ecranul. Esc: renunț."),
            Want::Words => comun::t("Trage peste textul pe care îl vrei copiat."),
            Want::Film => comun::t("Alege ce filmez. Enter: tot ecranul."),
        };
        div()
            .id("asks")
            .occlude()
            .cursor_default()
            // A press here is not the start of a frame.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .items_center()
            .gap(theme::s_12())
            .p(theme::s_8())
            .pr(theme::s_16())
            .rounded(theme::r_12())
            .bg(theme::overlay())
            .shadow(theme::elev_float())
            .child(div().flex().gap(theme::s_2()).children(kinds))
            .children(how)
            .child(div().text_color(theme::text_muted()).child(hint))
    }
}

/// Another kind, on every screen at once.
fn turn(w: Want, cx: &mut App) {
    cx.global_mut::<Asks>().want = w;
    cx.refresh_windows();
}

fn keep(name: &str, which: impl Fn(&mut Asks) -> &mut bool, cx: &mut App) {
    let on = which(cx.global_mut::<Asks>());
    *on = !*on;
    let _ = smooth_platform::util::reg_set_u32(windows::Win32::System::Registry::HKEY_CURRENT_USER, KEPT, name, u32::from(*on));
    cx.refresh_windows();
}

impl Render for Pick {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let k = window.scale_factor();
        let view = window.viewport_size();
        let spot = move |p: gpui::Point<gpui::Pixels>| ((f32::from(p.x) * k).round() as i32, (f32::from(p.y) * k).round() as i32);
        let l = |v: i32| px(v as f32 / k);
        let dim = gpui::rgba(0x0000_0073);
        let mut over = vec![];
        if let Some(a) = self.area() {
            let shade = || div().absolute().bg(dim);
            over.push(shade().top_0().left_0().right_0().h(l(a.t)));
            over.push(shade().bottom_0().left_0().right_0().top(l(a.b)));
            over.push(shade().left_0().top(l(a.t)).h(l(a.h())).w(l(a.l)));
            over.push(shade().right_0().top(l(a.t)).h(l(a.h())).left(l(a.r)));
            over.push(div().absolute().left(l(a.l)).top(l(a.t)).w(l(a.w())).h(l(a.h())).border_2().border_color(theme::signal()));
            if self.dragged() {
                // Under the frame, or inside it where there is no room.
                let y = if l(a.b) + px(40.) < view.height { l(a.b) + px(8.) } else { l(a.b) - px(40.) };
                over.push(
                    div()
                        .absolute()
                        .left(l(a.l) + px(8.))
                        .top(y)
                        .px(theme::s_8())
                        .py(theme::s_4())
                        .rounded(theme::r_8())
                        .bg(theme::overlay())
                        .shadow(theme::elev_float())
                        .text_size(theme::fs_12())
                        .child(format!("{} × {}", a.w(), a.h())),
                );
            }
        } else {
            over.push(div().absolute().inset_0().bg(dim));
        }
        let hint = (self.here && self.from.is_none()).then(|| {
            div().absolute().top(px(32.)).left_0().right_0().flex().justify_center().child(Self::asks(cx))
        });
        div()
            .id("pick")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .overflow_hidden()
            .cursor_crosshair()
            .ui_font()
            .text_size(theme::fs_14())
            .text_color(theme::text())
            .child(img(Arc::clone(&self.shown)).absolute().inset_0().size_full().object_fit(ObjectFit::Fill))
            .children(over)
            .children(hint)
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, window, cx| {
                if !this.here {
                    // Keys go to the screen the pointer is on.
                    window.activate_window();
                    this.focus.focus(window, cx);
                }
                this.here = true;
                this.now = spot(e.position);
                cx.notify();
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !*over && this.from.is_none() {
                    this.here = false;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                    this.here = true;
                    this.now = spot(e.position);
                    this.from = Some(this.now);
                    cx.notify();
                }),
            )
            .on_mouse_down(MouseButton::Right, cx.listener(|_, _, _, cx| end(None, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |this, e: &gpui::MouseUpEvent, _, cx| {
                    if this.from.is_some() {
                        this.now = spot(e.position);
                        this.take(this.area(), cx);
                    }
                }),
            )
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| match e.keystroke.key.as_str() {
                "escape" => end(None, cx),
                "enter" | "space" => this.take(Some(Area { l: 0, t: 0, r: this.pixels.w as i32, b: this.pixels.h as i32 }), cx),
                "p" | "1" => turn(Want::Picture, cx),
                "t" | "2" => turn(Want::Words, cx),
                "f" | "3" => turn(Want::Film, cx),
                _ => {}
            }))
    }
}

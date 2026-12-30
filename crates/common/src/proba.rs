//! Keys and clicks from the file named by PROBA_PASI; it is emptied once done.

use std::time::Duration;

use gpui::{AnyWindowHandle, App, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, ScrollDelta, ScrollEvent, Window, point, px};

fn step(line: &str, window: &mut Window, cx: &mut App) {
    let (what, rest) = line.split_once(' ').unwrap_or((line, ""));
    let n: Vec<f32> = rest.split(' ').filter_map(|w| w.parse().ok()).collect();
    let at = point(px(n.first().copied().unwrap_or(0.)), px(n.get(1).copied().unwrap_or(0.)));
    let modifiers = Modifiers { shift: rest.contains("shift"), control: rest.contains("ctrl"), ..Default::default() };
    match what {
        "key" => {
            if let Ok(k) = Keystroke::parse(String::leak(rest.to_owned())) {
                window.dispatch_keystroke(k, cx);
            }
        }
        "type" => {
            for c in rest.chars() {
                let key = Keystroke { modifiers: Modifiers::default(), key: c.to_string(), key_char: Some(c.to_string()), ..Default::default() };
                window.dispatch_keystroke(key, cx);
            }
        }
        "down" => {
            let button = if rest.contains("right") { MouseButton::Right } else { MouseButton::Left };
            window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button, position: at, modifiers, click_count: n.get(2).map_or(1, |c| *c as usize), first_mouse: false }), cx);
        }
        "move" => {
            window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position: at, pressed_button: Some(MouseButton::Left), modifiers }), cx);
        }
        "up" => {
            window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at, modifiers, click_count: 1 }), cx);
        }
        "wheel" => {
            let delta = ScrollDelta::Lines(point(0., n.get(2).copied().unwrap_or(0.)));
            window.dispatch_event(PlatformInput::Scroll(ScrollEvent { position: at, delta, modifiers, ..Default::default() }), cx);
        }
        _ => {}
    }
}

pub fn follow(window: AnyWindowHandle, cx: &mut App) {
    let Some(file) = std::env::var_os("PROBA_PASI") else { return };
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_millis(60)).await;
            let steps = std::fs::read_to_string(&file).unwrap_or_default();
            if steps.is_empty() {
                continue;
            }
            for line in steps.lines() {
                if window.update(cx, |_, window, cx| step(line, window, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(40)).await;
            }
            let _ = std::fs::write(&file, "");
        }
    })
    .detach();
}

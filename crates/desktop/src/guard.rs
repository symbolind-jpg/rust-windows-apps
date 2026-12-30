//! Waits for a right press on the desktop and gives it to our menu. No window, no drawing. It
//! reads the mouse from outside (a low level hook of this process) and puts nothing into Explorer.
//!
//! Anything that is not surely ours goes on to Windows, and when the menu does not come, Windows
//! is asked for its own: a press is never lost.

use std::cell::Cell;
use std::io::{BufRead as _, BufReader, Write as _};
use std::os::windows::process::CommandExt as _;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

use flume::{Receiver, RecvTimeoutError, Sender};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, CreateMutexW, GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEINPUT, SendInput, VK_CONTROL, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;

use crate::desk;

/// What the mouse did, as far as it matters here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    RightDown { x: i32, y: i32, shift: bool, ctrl: bool },
    RightUp,
    OtherDown { x: i32, y: i32 },
    Move { x: i32, y: i32 },
}

/// The right button, between its press and its release.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Held {
    #[default]
    No,
    /// Taken from Windows at this point.
    Ours(i32, i32),
    /// It turned out to be a drag: the press is being given back. `true` once it was let go too.
    GivingBack(bool),
}

/// What the menu hears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tell {
    Press { x: i32, y: i32, ctrl: bool },
    Release,
    Away,
    /// The menu said this.
    Said(Said),
    /// The menu ended; the number tells which one, as a new one may already run.
    Gone(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Said {
    Warm,
    Shown,
    Cannot,
    Closed,
    Asleep,
}

/// How far the mouse may move with the button held before it is a drag.
const DRAG: i32 = 8;

struct Now {
    /// The menu runs, or can be started.
    ready: bool,
    /// It is on the screen.
    open: bool,
}

/// Whether the event is kept from Windows, what the menu is told, and whether a drag begins.
fn next(held: &mut Held, e: Event, now: Now, on_desktop: impl FnOnce(i32, i32) -> bool, on_menu: impl FnOnce(i32, i32) -> bool) -> (bool, Option<Tell>, bool) {
    match e {
        Event::RightDown { x, y, shift, ctrl } => {
            if now.ready && !shift && on_desktop(x, y) {
                *held = Held::Ours(x, y);
                return (true, Some(Tell::Press { x, y, ctrl }), false);
            }
            *held = Held::No;
            (false, (now.open && !on_menu(x, y)).then_some(Tell::Away), false)
        }
        Event::RightUp => match *held {
            Held::No => (false, None, false),
            Held::Ours(..) => {
                *held = Held::No;
                (true, Some(Tell::Release), false)
            }
            Held::GivingBack(_) => {
                *held = Held::GivingBack(true);
                (true, None, false)
            }
        },
        Event::OtherDown { x, y } => (false, (now.open && !on_menu(x, y)).then_some(Tell::Away), false),
        Event::Move { x, y } => match *held {
            Held::Ours(a, b) if (x - a).abs() > DRAG || (y - b).abs() > DRAG => {
                *held = Held::GivingBack(false);
                (false, Some(Tell::Away), true)
            }
            _ => (false, None, false),
        },
    }
}

static TELL: OnceLock<Sender<Tell>> = OnceLock::new();
static READY: AtomicBool = AtomicBool::new(false);
static OPEN: AtomicBool = AtomicBool::new(false);
static MENU: AtomicU32 = AtomicU32::new(0);
/// Marks what this program sends itself, so it is let through.
const OURS: usize = 0x6269_726f;
const GIVE_BACK: u32 = WM_APP;

thread_local! {
    static HELD: Cell<Held> = const { Cell::new(Held::No) };
    /// How many events came, to know that Windows still sends them.
    static HEARD: Cell<u32> = const { Cell::new(0) };
}

fn on_menu(x: i32, y: i32) -> bool {
    let mut id = 0;
    // SAFETY: plain calls.
    unsafe { GetWindowThreadProcessId(WindowFromPoint(POINT { x, y }), Some(&raw mut id)) };
    id == MENU.load(Relaxed)
}

unsafe extern "system" fn hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Windows passes a valid structure when the code is 0; the rest are plain calls.
    unsafe {
        if code == 0 {
            HEARD.set(HEARD.get().wrapping_add(1));
            let what = w.0 as u32;
            // Nearly all there is: the mouse moves, with nothing held.
            if what == WM_MOUSEMOVE && !matches!(HELD.get(), Held::Ours(..)) {
                return CallNextHookEx(None, code, w, l);
            }
            let m = &*(l.0 as *const MSLLHOOKSTRUCT);
            let (x, y) = (m.pt.x, m.pt.y);
            let down = |k: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| GetAsyncKeyState(i32::from(k.0)) < 0;
            let e = match what {
                _ if m.dwExtraInfo == OURS => None,
                WM_RBUTTONDOWN => Some(Event::RightDown { x, y, shift: down(VK_SHIFT), ctrl: down(VK_CONTROL) }),
                WM_RBUTTONUP => Some(Event::RightUp),
                WM_LBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => Some(Event::OtherDown { x, y }),
                WM_MOUSEMOVE => Some(Event::Move { x, y }),
                _ => None,
            };
            if let Some(e) = e {
                let mut held = HELD.get();
                let now = Now { ready: READY.load(Relaxed), open: OPEN.load(Relaxed) };
                let (keep, tell, drag) = next(&mut held, e, now, desk::at, on_menu);
                HELD.set(held);
                if let (Some(tell), Some(to)) = (tell, TELL.get()) {
                    let _ = to.send(tell);
                }
                if drag {
                    let _ = PostThreadMessageW(GetCurrentThreadId(), GIVE_BACK, WPARAM(0), LPARAM(0));
                }
                if keep {
                    return LRESULT(1);
                }
            }
        }
        CallNextHookEx(None, code, w, l)
    }
}

/// The press taken goes to Windows after all, where a drag with the right button starts.
fn give_back() {
    let Held::GivingBack(let_go) = HELD.replace(Held::No) else { return };
    let one = |flags| INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: flags, dwExtraInfo: OURS, ..Default::default() } } };
    let all = [one(MOUSEEVENTF_RIGHTDOWN), one(MOUSEEVENTF_RIGHTUP)];
    // SAFETY: sends the presses given.
    unsafe { SendInput(&all[..if let_go { 2 } else { 1 }], size_of::<INPUT>() as i32) };
}

/// Looks where the pointer is, and holds the hook only while it is over the desktop: everywhere
/// else, in a game too, the mouse goes past this program without waking it.
#[derive(Default)]
struct Watch {
    hook: Option<HHOOK>,
    at: POINT,
    heard: u32,
    /// Looks since the pointer last moved.
    still: u32,
    timer: usize,
    every: u32,
}

/// How often it looks, in milliseconds: often enough that nobody gets from a window to the
/// desktop and presses in between; seldom when the mouse rests.
const fn pace(still: u32) -> u32 {
    if still < 30 { 60 } else { 250 }
}

impl Watch {
    fn take(&mut self) {
        if let Some(h) = self.hook.take() {
            // SAFETY: the hook set below.
            let _ = unsafe { UnhookWindowsHookEx(h) };
        }
        HELD.set(Held::No);
    }

    fn look(&mut self) {
        let mut p = POINT::default();
        // SAFETY: a plain call; it fails while Windows asks for a password.
        if unsafe { GetCursorPos(&raw mut p) }.is_err() {
            return;
        }
        let (moved, heard) = (p != self.at, HEARD.get());
        let wanted = OPEN.load(Relaxed) || HELD.get() != Held::No || desk::at(p.x, p.y);
        // Windows drops a hook without a word when it once waited too long for it.
        let dropped = moved && heard == self.heard;
        if self.hook.is_some() && (!wanted || dropped) {
            self.take();
        }
        if wanted && self.hook.is_none() {
            // SAFETY: a hook of this thread, which pumps messages.
            self.hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(hook), None, 0) }.ok();
        }
        self.still = if moved { 0 } else { self.still.saturating_add(1) };
        (self.at, self.heard) = (p, HEARD.get());
        let every = pace(self.still);
        if every != self.every {
            self.every = every;
            // SAFETY: a timer of this thread; given its number, it only changes its pace.
            self.timer = unsafe { SetTimer(None, self.timer, every, None) };
        }
    }
}

/// Until the user signs out, or the program is asked to stop.
pub fn run() {
    // SAFETY: a mutex that lives as long as the program, a hook and a message loop of this thread.
    unsafe {
        let _one = CreateMutexW(None, false, &HSTRING::from(RUNNING));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        let me = GetCurrentThreadId();
        let (tx, rx) = flume::unbounded();
        let _ = TELL.set(tx.clone());
        comun::one::listen(STOP, move |_| drop(PostThreadMessageW(me, WM_QUIT, WPARAM(0), LPARAM(0))));
        let _ = std::thread::Builder::new().stack_size(128 * 1024).spawn(move || Menu::new(tx).serve(&rx));
        // The mouse of the whole computer waits for this thread.
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        let mut watch = Watch::default();
        watch.look();
        let mut m = MSG::default();
        while GetMessageW(&raw mut m, None, 0, 0).as_bool() {
            match m.message {
                GIVE_BACK => give_back(),
                WM_TIMER => watch.look(),
                _ => {}
            }
        }
        watch.take();
    }
}

const RUNNING: &str = r"Local\Birou.Paza";
/// Under this name the running one is asked to stop.
const STOP: &str = "Birou.Stop";

pub fn is_running() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    // SAFETY: the handle is closed at once.
    unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &HSTRING::from(RUNNING)).map(|h| CloseHandle(h)).is_ok() }
}

pub fn stop() -> bool {
    comun::one::hand_over(STOP, None)
}

/// Started on its own, for when this one ends.
pub fn start() {
    if let Ok(me) = std::env::current_exe() {
        let _ = Command::new(me).arg("--paza").creation_flags(CREATE_NO_WINDOW.0).spawn();
    }
}

/// The process that draws the menu, kept ready.
struct Menu {
    tx: Sender<Tell>,
    now: Option<(Child, ChildStdin)>,
    /// Where Windows' own menu goes if ours does not come by then.
    waiting: Option<(Instant, i32, i32)>,
    pressed: (i32, i32),
    /// The press it has not answered yet, told again to a new one if it was just ending.
    unanswered: Option<String>,
    /// It ended because nobody needed it.
    asleep: bool,
    /// When it was last started, so a broken one is not started without end.
    started: Option<Instant>,
}

const PATIENCE: Duration = Duration::from_millis(1500);
/// The menu stays at hand this long after it was used; then only the guard is left in memory.
const AT_HAND: Duration = Duration::from_secs(180);

impl Menu {
    const fn new(tx: Sender<Tell>) -> Self {
        Self { tx, now: None, waiting: None, pressed: (0, 0), unanswered: None, asleep: false, started: None }
    }

    fn start(&mut self) {
        (self.started, self.asleep) = (Some(Instant::now()), false);
        let Ok(me) = std::env::current_exe() else { return };
        let Ok(mut c) = Command::new(me).arg("--meniu").stdin(Stdio::piped()).stdout(Stdio::piped()).creation_flags(CREATE_NO_WINDOW.0).spawn() else { return };
        let (Some(to), Some(from)) = (c.stdin.take(), c.stdout.take()) else { return };
        let (tx, id) = (self.tx.clone(), c.id());
        MENU.store(id, Relaxed);
        let _ = std::thread::Builder::new().stack_size(128 * 1024).spawn(move || {
            for line in BufReader::with_capacity(64, from).lines() {
                let said = match line.as_deref() {
                    Ok("cald") => Said::Warm,
                    Ok("da") => Said::Shown,
                    Ok("nu") => Said::Cannot,
                    Ok("gata") => Said::Closed,
                    Ok("somn") => Said::Asleep,
                    Ok(_) => continue,
                    Err(_) => break,
                };
                let _ = tx.send(Tell::Said(said));
            }
            let _ = tx.send(Tell::Gone(id));
        });
        self.now = Some((c, to));
    }

    fn end(&mut self) {
        READY.store(false, Relaxed);
        OPEN.store(false, Relaxed);
        if let Some((mut c, _)) = self.now.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn say(&mut self, line: &str) -> bool {
        self.now.as_mut().is_some_and(|(_, to)| to.write_all(line.as_bytes()).and_then(|()| to.flush()).is_ok())
    }

    fn windows_menu(&mut self) {
        self.unanswered = None;
        #[cfg(feature = "proba")]
        if std::env::var_os("BIROU_PROBA").is_some() {
            FELL_BACK.fetch_add(u32::from(self.waiting.take().is_some()), Relaxed);
            return;
        }
        if let (Some((_, x, y)), Some(view)) = (self.waiting.take(), desk::view()) {
            desk::windows_menu(view, x, y);
        }
    }

    fn serve(mut self, rx: &Receiver<Tell>) {
        self.start();
        loop {
            let got = match self.waiting {
                Some((until, ..)) => rx.recv_deadline(until),
                None if self.asleep => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                // One that broke is started again after a while, not in a hurry.
                None if self.now.is_none() => rx.recv_timeout(Duration::from_secs(5)),
                None => rx.recv_timeout(at_hand()),
            };
            match got {
                Ok(Tell::Press { x, y, ctrl }) => {
                    self.pressed = (x, y);
                    self.waiting = None;
                    if self.asleep {
                        // It is there about when the button is let go.
                        self.start();
                    }
                    let line = format!("p {x} {y} {}\n", u8::from(ctrl));
                    self.say(&line);
                    self.unanswered = Some(line);
                }
                Ok(Tell::Release) => {
                    self.waiting = Some((Instant::now() + PATIENCE, self.pressed.0, self.pressed.1));
                    if !self.say("r\n") {
                        self.windows_menu();
                        self.end();
                    }
                }
                Ok(Tell::Away) => {
                    self.unanswered = None;
                    self.say("a\n");
                }
                Ok(Tell::Said(Said::Warm)) => READY.store(true, Relaxed),
                Ok(Tell::Said(Said::Shown)) => {
                    (self.waiting, self.unanswered) = (None, None);
                    OPEN.store(true, Relaxed);
                }
                Ok(Tell::Said(Said::Cannot)) => self.windows_menu(),
                Ok(Tell::Said(Said::Closed)) => OPEN.store(false, Relaxed),
                Ok(Tell::Said(Said::Asleep)) => {
                    if let Some((mut c, _)) = self.now.take() {
                        let _ = c.wait();
                    }
                    self.asleep = true;
                    if let Some(line) = self.unanswered.clone() {
                        self.start();
                        self.say(&line);
                        if self.waiting.is_some() {
                            self.say("r\n");
                        }
                    }
                }
                Ok(Tell::Gone(id)) => {
                    if self.now.as_ref().is_some_and(|(c, _)| c.id() == id) {
                        self.windows_menu();
                        self.end();
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if self.waiting.is_some() {
                        // Stuck: Windows' menu now, and a fresh one of ours for the next time.
                        self.windows_menu();
                        self.end();
                    } else if self.now.is_some() {
                        self.say("s\n");
                    }
                    if self.now.is_none() && self.started.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
                        self.start();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

#[cfg(feature = "proba")]
static FELL_BACK: AtomicU32 = AtomicU32::new(0);

fn at_hand() -> Duration {
    if cfg!(feature = "proba") && std::env::var_os("BIROU_PROBA").is_some() { Duration::from_secs(1) } else { AT_HAND }
}

/// The guard and its menu, without the mouse and without the desktop: shown, put to sleep, woken
/// by a press, broken, started again.
#[cfg(feature = "proba")]
pub fn chain(out: &str) {
    use std::fmt::Write as _;
    let (tx, rx) = flume::unbounded();
    let to = tx.clone();
    std::thread::spawn(move || Menu::new(to).serve(&rx));
    let mut said = String::new();
    let until = |what: &dyn Fn() -> bool| {
        let start = Instant::now();
        while !what() && start.elapsed() < Duration::from_secs(4) {
            std::thread::sleep(Duration::from_millis(1));
        }
        (what(), start.elapsed().as_millis())
    };
    let press = || {
        let _ = tx.send(Tell::Press { x: 500, y: 400, ctrl: false });
        std::thread::sleep(Duration::from_millis(90));
        let _ = tx.send(Tell::Release);
    };
    let _ = writeln!(said, "ready {:?}", until(&|| READY.load(Relaxed)));
    let first = MENU.load(Relaxed);
    press();
    let _ = writeln!(said, "shown {:?}", until(&|| OPEN.load(Relaxed)));
    let _ = tx.send(Tell::Away);
    let _ = writeln!(said, "closed {:?}", until(&|| !OPEN.load(Relaxed)));
    std::thread::sleep(Duration::from_millis(2500));
    let _ = writeln!(said, "asleep, ready stays {}", READY.load(Relaxed));
    press();
    let _ = writeln!(said, "woken and shown {:?}, another process {}", until(&|| OPEN.load(Relaxed)), MENU.load(Relaxed) != first);
    let _ = tx.send(Tell::Away);
    until(&|| !OPEN.load(Relaxed));
    // One that breaks.
    let _ = Command::new("taskkill").args(["/F", "/PID", &MENU.load(Relaxed).to_string()]).creation_flags(CREATE_NO_WINDOW.0).output();
    let _ = writeln!(said, "broken, not ready {:?}", until(&|| !READY.load(Relaxed)));
    press();
    std::thread::sleep(Duration::from_millis(100));
    let _ = writeln!(said, "Windows' menu asked for {}", FELL_BACK.load(Relaxed));
    std::thread::sleep(Duration::from_secs(4));
    let _ = writeln!(said, "ready again {:?}", until(&|| READY.load(Relaxed)));
    let _ = std::fs::write(out, said);
}

/// Watches for a few seconds without taking anything, and writes what it saw: whether the desktop
/// is told apart, and what it costs.
#[cfg(feature = "proba")]
pub fn trial(seconds: u64, out: &str) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryThreadCycleTime(thread: *mut core::ffi::c_void, cycles: *mut u64) -> i32;
    }
    // SAFETY: as in `run`; nothing is ready, so nothing is ever kept from Windows.
    unsafe {
        let me = GetCurrentThreadId();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(seconds));
            let _ = PostThreadMessageW(me, WM_QUIT, WPARAM(0), LPARAM(0));
        });
        let cycles = || {
            let mut n = 0;
            QueryThreadCycleTime(GetCurrentThread().0, &raw mut n);
            n
        };
        let (mut looks, mut hooked) = (0, 0);
        let mut watch = Watch::default();
        let before = cycles();
        watch.look();
        let mut m = MSG::default();
        while GetMessageW(&raw mut m, None, 0, 0).as_bool() {
            if m.message == WM_TIMER {
                watch.look();
                looks += 1;
                hooked += u32::from(watch.hook.is_some());
            }
        }
        let spent = (cycles() - before) as f64 / 3.2e6;
        // As with the menu on the screen: held, then let go.
        OPEN.store(true, Relaxed);
        watch.look();
        let held = watch.hook.is_some();
        OPEN.store(false, Relaxed);
        watch.look();
        let let_go = watch.hook.is_none() || desk::at(watch.at.x, watch.at.y);
        watch.take();
        // Where the desktop shows through, over all the screens.
        let (l, t, w, h) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
        let (mut all, mut desktop) = (0, 0);
        for y in (t..t + h).step_by(20) {
            for x in (l..l + w).step_by(20) {
                all += 1;
                desktop += u32::from(desk::at(x, y));
            }
        }
        let text = format!(
            "{seconds} s: looked {looks} times, hook held at {hooked} of them, {} mouse events seen, processor {spent:.2} ms in all\nhook set when wanted {held}, let go after {let_go}\npoints {all} desktop {desktop}\nview {:?}\n",
            HEARD.get(),
            desk::view().map(|v| (desk::class(v), desk::class(GetAncestor(v, GA_ROOT))))
        );
        let _ = std::fs::write(out, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READY_NOW: Now = Now { ready: true, open: false };
    fn go(held: &mut Held, e: Event, now: Now, desktop: bool) -> (bool, Option<Tell>, bool) {
        next(held, e, now, |_, _| desktop, |_, _| false)
    }
    const fn press(shift: bool) -> Event {
        Event::RightDown { x: 10, y: 20, shift, ctrl: false }
    }

    #[test]
    fn a_press_on_the_desktop_is_ours_with_its_release() {
        let mut h = Held::No;
        assert_eq!(go(&mut h, press(false), READY_NOW, true), (true, Some(Tell::Press { x: 10, y: 20, ctrl: false }), false));
        assert_eq!(go(&mut h, Event::Move { x: 14, y: 21 }, READY_NOW, true), (false, None, false));
        assert_eq!(go(&mut h, Event::RightUp, READY_NOW, true), (true, Some(Tell::Release), false));
        assert_eq!(go(&mut h, Event::RightUp, READY_NOW, true), (false, None, false), "a release alone is not ours");
    }

    #[test]
    fn everything_else_goes_to_windows() {
        for (e, now, desktop) in [(press(true), READY_NOW, true), (press(false), READY_NOW, false), (press(false), Now { ready: false, open: false }, true)] {
            let mut h = Held::No;
            assert_eq!(go(&mut h, e, now, desktop), (false, None, false));
            assert_eq!(go(&mut h, Event::RightUp, READY_NOW, desktop), (false, None, false));
        }
    }

    #[test]
    fn it_looks_less_often_when_the_mouse_rests() {
        assert!(pace(0) <= 60 && pace(1000) >= 250);
    }

    #[test]
    fn a_drag_is_given_back_whole() {
        let mut h = Held::No;
        go(&mut h, press(false), READY_NOW, true);
        assert_eq!(go(&mut h, Event::Move { x: 30, y: 20 }, READY_NOW, true), (false, Some(Tell::Away), true));
        assert_eq!(h, Held::GivingBack(false));
        // Let go before the press got back: the release waits its turn.
        assert_eq!(go(&mut h, Event::RightUp, READY_NOW, true), (true, None, false));
        assert_eq!(h, Held::GivingBack(true));
    }

    #[test]
    fn a_press_beside_the_open_menu_closes_it_and_goes_on() {
        let open = || Now { ready: true, open: true };
        let mut h = Held::No;
        assert_eq!(go(&mut h, Event::OtherDown { x: 1, y: 1 }, open(), true), (false, Some(Tell::Away), false));
        assert_eq!(next(&mut h, Event::OtherDown { x: 1, y: 1 }, open(), |_, _| false, |_, _| true), (false, None, false));
        assert_eq!(go(&mut h, press(false), open(), false), (false, Some(Tell::Away), false));
        assert!(go(&mut h, press(false), open(), true).0, "on the desktop again: the menu moves there");
    }
}

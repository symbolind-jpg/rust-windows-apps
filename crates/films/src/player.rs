//! The thread that plays: the window asks, it answers.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};

use crate::engine::{OpenRequest, Opened, Player, PlayerEvent};

pub enum Do {
    /// The number comes back with every answer, so late ones about another film are left out.
    Open { id: u64, path: PathBuf, from: f64, volume: f64, rate: f64 },
    Play,
    Pause,
    Seek(f64),
    Volume(f64),
    Rate(f64),
}

pub enum Said {
    Opened(Opened),
    Failed(String),
    Frame(usize),
    At(f64),
    Playing(bool),
    Ended,
    Resized { width: u32, height: u32, handles: Vec<u64> },
}

/// Between looks for a new frame.
const LOOK: Duration = Duration::from_millis(3);
/// Between two places told.
const TELL: Duration = Duration::from_millis(125);
/// After a jump the new frame may take this long.
const SETTLE: Duration = Duration::from_millis(1500);

pub fn run(asked: &flume::Receiver<Do>, say: &dyn Fn(u64, Said) -> bool) {
    let mut now: Option<(u64, Player)> = None;
    let mut playing = false;
    let mut busy_until = Instant::now();
    let mut told = Instant::now();
    let mut precise = false;
    let mut picture = false;
    let mut awake = ES_CONTINUOUS;
    loop {
        let busy = playing || Instant::now() < busy_until;
        // SAFETY: plain calls, each start of the timer paired with an end; the screen stays on
        // only while something plays, and Windows forgets it with the thread.
        unsafe {
            if busy != precise {
                precise = busy;
                if busy { timeBeginPeriod(1) } else { timeEndPeriod(1) };
            }
            let want = match (playing, picture) {
                (true, true) => ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED,
                (true, false) => ES_CONTINUOUS | ES_SYSTEM_REQUIRED,
                _ => ES_CONTINUOUS,
            };
            if want != awake {
                awake = want;
                SetThreadExecutionState(want);
            }
        }
        let first = if now.is_none() {
            match asked.recv() {
                Ok(d) => Some(d),
                Err(_) => return,
            }
        } else {
            match asked.recv_timeout(if busy { LOOK } else { Duration::from_secs(1) }) {
                Ok(d) => Some(d),
                Err(_) if asked.is_disconnected() => return,
                Err(_) => None,
            }
        };
        let mut seek = None;
        for d in first.into_iter().chain(asked.try_iter()) {
            match d {
                Do::Open { id, path, from, volume, rate } => {
                    // The one before lets go of the card first.
                    now = None;
                    seek = None;
                    playing = false;
                    let Some(adapter_luid) = gpui_windows::adapter_luid() else {
                        say(id, Said::Failed("no adapter".into()));
                        continue;
                    };
                    let request = OpenRequest { path: &path, adapter_luid, arke_pid: std::process::id(), max_width: 3840, max_height: 2160 };
                    match Player::open(&request) {
                        Ok((p, opened)) => {
                            picture = opened.width > 0;
                            p.set_volume(volume);
                            p.set_rate(rate);
                            if from > 0. {
                                p.seek(from);
                            }
                            p.play();
                            playing = true;
                            now = Some((id, p));
                            say(id, Said::Opened(opened));
                        }
                        Err(e) => {
                            say(id, Said::Failed(e.to_string()));
                        }
                    }
                }
                // While the bar is dragged only the last place matters.
                Do::Seek(to) => seek = Some(to),
                other => {
                    let Some((_, p)) = &now else { continue };
                    match other {
                        Do::Play => p.play(),
                        Do::Pause => p.pause(),
                        Do::Volume(v) => p.set_volume(v),
                        Do::Rate(r) => p.set_rate(r),
                        _ => {}
                    }
                    busy_until = Instant::now() + SETTLE;
                }
            }
        }
        let Some((id, p)) = &mut now else { continue };
        if let Some(to) = seek {
            p.seek(to);
            busy_until = Instant::now() + SETTLE;
        }
        let mut alive = true;
        for e in p.events() {
            alive &= match e {
                PlayerEvent::Playing => {
                    playing = true;
                    say(*id, Said::Playing(true))
                }
                PlayerEvent::Paused => {
                    playing = false;
                    say(*id, Said::Playing(false))
                }
                PlayerEvent::Ended => {
                    playing = false;
                    say(*id, Said::Ended)
                }
                PlayerEvent::Resized { width, height, handles } => say(*id, Said::Resized { width, height, handles }),
                PlayerEvent::Error(e) => {
                    playing = false;
                    say(*id, Said::Failed(e))
                }
            };
        }
        if let Some((frame, _)) = p.tick() {
            alive &= say(*id, Said::Frame(frame));
        }
        if busy && told.elapsed() >= TELL {
            told = Instant::now();
            alive &= say(*id, Said::At(p.position()));
        }
        if !alive {
            return;
        }
    }
}

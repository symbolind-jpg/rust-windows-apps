//! The thread that plays: the window asks, it answers.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use smooth_platform::image::Pixels;
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};

use crate::container::{self, Kind};
use crate::list;
use crate::engine::{OpenRequest, Opened, Player, PlayerEvent};

pub enum Do {
    /// The number comes back with every answer, so late ones about another film are left out.
    Open { id: u64, path: PathBuf, from: f64, volume: f64, rate: f64, delay: i32 },
    Play,
    Pause,
    Seek(f64),
    Volume(f64),
    /// How much later than the picture the sound comes, in thousandths of a second.
    SoundDelay(i32),
    Rate(f64),
    /// The next picture, and stay on it.
    Step,
    /// Plays this sound track, by its number.
    Sound(u32),
    /// From one place to another, over and over.
    Loop(Option<(f64, f64)>),
    /// Turns the picture, in degrees to the right.
    Turn(u16),
    /// Asks for the picture shown now.
    Photo,
}

pub enum Said {
    Opened(Opened),
    Failed(String),
    Frame(usize),
    At(f64),
    Playing(bool),
    Ended,
    Photo(Option<Pixels>),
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
    let mut round: Option<(f64, f64)> = None;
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
                Do::Open { id, path, from, volume, rate, delay } => {
                    // The one before lets go of the card first.
                    now = None;
                    seek = None;
                    playing = false;
                    round = None;
                    let Some(adapter_luid) = gpui_windows::adapter_luid() else {
                        say(id, Said::Failed("no adapter".into()));
                        continue;
                    };
                    let request = OpenRequest { path: &path, adapter_luid, arke_pid: std::process::id(), max_width: 3840, max_height: 2160, changes: vec![] };
                    // Windows refuses a film whose only sound it doesn't know: then without it.
                    let opened = Player::open(&request).or_else(|e| {
                        let changes = if list::is_address(&path) { vec![] } else { container::look(&path).filter(|i| i.of(Kind::Picture).next().is_some()).map(|i| i.silence).unwrap_or_default() };
                        if changes.is_empty() { Err(e) } else { Player::open(&OpenRequest { changes, ..request }).map_err(|_| e) }
                    });
                    match opened {
                        Ok((p, opened)) => {
                            picture = opened.width > 0;
                            p.set_volume(volume);
                            p.set_sound_delay(delay);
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
                    let Some((id, p)) = &mut now else { continue };
                    match other {
                        Do::Play => p.play(),
                        Do::Pause => p.pause(),
                        Do::Volume(v) => p.set_volume(v),
                        Do::SoundDelay(ms) => p.set_sound_delay(ms),
                        Do::Rate(r) => p.set_rate(r),
                        Do::Step => p.step(),
                        Do::Sound(n) => p.choose_sound(n),
                        Do::Loop(part) => round = part,
                        Do::Turn(by) => p.turn(by),
                        Do::Photo => {
                            let photo = p.photo().map(|(w, h, bgra)| Pixels { w, h, bgra });
                            say(*id, Said::Photo(photo));
                        }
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
        if let Some((from, to)) = round
            && playing
            && seek.is_none()
        {
            let at = p.position();
            // Well past its end somebody jumped there: the part is left alone until they are back.
            if at >= to && at < to + 1. {
                p.seek(from);
            }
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

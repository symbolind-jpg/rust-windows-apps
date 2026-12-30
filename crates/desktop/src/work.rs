//! The thread that talks to the desktop: looks at what was pressed, and does what was chosen.
//! What can take long (pasting, zipping, the Recycle Bin) gets a thread of its own, so the next
//! menu never waits for it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use comun::{f, t};
use flume::{Receiver, Sender};
use smooth_platform::util;
use windows::Win32::Foundation::{E_ABORT, ERROR_CANCELLED, LPARAM, WPARAM};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{FWF_AUTOARRANGE, FWF_NOICONS, FWF_SNAPTOGRID};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, TranslateMessage, WM_APP};
use windows::core::{Error, HRESULT, Result};

use crate::desk;
use crate::pack;
use crate::rows::{self, Do};
use crate::shell::{self, Item, Place, Seen, With};

pub enum Ask {
    /// Look at this point of the screen; `more` with Ctrl held.
    Look { turn: u64, x: i32, y: i32, more: bool },
    Do(Do),
}

pub enum Answer {
    Seen(u64, Result<Seen>),
    Programs(u64, Vec<String>),
    /// Something did not work: what, and why.
    Trouble(String, String),
    /// A zip on its way; the flag stops it.
    Zipping { name: String, now: Arc<Progress> },
}

/// How far a zip is.
#[derive(Default)]
pub struct Progress {
    pub percent: AtomicU32,
    pub stop: AtomicBool,
    pub done: AtomicBool,
}

#[derive(Clone)]
pub struct Worker {
    asks: Sender<Ask>,
    thread: u32,
}

impl Worker {
    pub fn ask(&self, a: Ask) {
        let _ = self.asks.send(a);
        // SAFETY: a message without pointers to our own thread.
        let _ = unsafe { PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0)) };
    }

    /// `open`: how the folder view is reached; the tests have one of their own.
    pub fn start(open: impl Fn() -> Result<Place> + Send + 'static) -> Option<(Self, Receiver<Answer>)> {
        let (asks, todo) = flume::unbounded();
        let (tell, answers) = flume::unbounded();
        let (ready, thread) = flume::unbounded();
        std::thread::Builder::new()
            .name("desktop".into())
            .spawn(move || {
                let mut m = MSG::default();
                // SAFETY: COM and the messages of this thread, which it needs to pump: windows of
                // COM live on it.
                unsafe {
                    let _ = OleInitialize(None);
                    let _ = PeekMessageW(&raw mut m, None, 0, 0, PM_NOREMOVE);
                    let _ = ready.send(GetCurrentThreadId());
                    let mut hand = Hand { open: Box::new(open), place: None, seen: Seen::default(), at: (0, 0), programs: vec![], tell };
                    while GetMessageW(&raw mut m, None, 0, 0).as_bool() {
                        while let Ok(a) = todo.try_recv() {
                            hand.take(a);
                        }
                        let _ = TranslateMessage(&raw const m);
                        DispatchMessageW(&raw const m);
                    }
                    drop(hand);
                    OleUninitialize();
                }
            })
            .ok()?;
        let thread = thread.recv().ok()?;
        Some((Self { asks, thread }, answers))
    }
}

struct Hand {
    open: Box<dyn Fn() -> Result<Place>>,
    place: Option<Place>,
    seen: Seen,
    at: (i32, i32),
    programs: Vec<With>,
    tell: Sender<Answer>,
}

/// The user said no themselves, which is no trouble.
fn meant(e: &Error) -> bool {
    e.code() == E_ABORT || e.code() == ERROR_CANCELLED.to_hresult() || e.code() == HRESULT(0x8027_0000_u32 as i32)
}

/// How many threads are still changing files.
static WORKING: AtomicU32 = AtomicU32::new(0);

pub fn working() -> bool {
    WORKING.load(Relaxed) > 0
}

/// On a thread of its own, with COM.
fn aside(tell: &Sender<Answer>, failed: String, work: impl FnOnce() -> Result<()> + Send + 'static) {
    let tell = tell.clone();
    WORKING.fetch_add(1, Relaxed);
    std::thread::spawn(move || {
        // SAFETY: COM of this thread, ended with it.
        unsafe {
            let _ = OleInitialize(None);
        }
        if let Err(e) = work()
            && !meant(&e)
        {
            let _ = tell.send(Answer::Trouble(failed, e.message()));
        }
        // SAFETY: as above.
        unsafe { OleUninitialize() };
        WORKING.fetch_sub(1, Relaxed);
    });
}

fn run(program: (&str, &str), args: &str) -> Result<()> {
    if desk::program(program.0, program.1).is_some_and(|p| util::run(&p, args, false)) { Ok(()) } else { Err(windows::Win32::Foundation::ERROR_FILE_NOT_FOUND.into()) }
}

impl Hand {
    fn take(&mut self, a: Ask) {
        #[cfg(feature = "proba")]
        if let Some(kind) = std::env::var_os("BIROU_PROBA") {
            return self.pretend(a, &kind.to_string_lossy());
        }
        match a {
            Ask::Look { turn, x, y, more } => {
                let seen = self.look(x, y, more);
                let one = seen.as_ref().ok().filter(|s| s.items.len() == 1 && !s.items[0].folder).and_then(|s| s.items[0].path.clone());
                let _ = self.tell.send(Answer::Seen(turn, seen));
                self.programs = one.map(|p| shell::programs(&p)).unwrap_or_default();
                let _ = self.tell.send(Answer::Programs(turn, self.programs.iter().map(|w| w.name.clone()).collect()));
            }
            Ask::Do(what) => {
                if let Err(e) = self.make(what)
                    && !meant(&e)
                {
                    let _ = self.tell.send(Answer::Trouble(self.failed(what), e.message()));
                }
            }
        }
    }

    /// For the pictures of the menu: nothing is looked at and nothing is done.
    #[cfg(feature = "proba")]
    fn pretend(&self, a: Ask, kind: &str) {
        let file = |n: &str, to: &str| Item { name: n.into(), path: Some(PathBuf::from(r"C:\Birou").join(n)), leads_to: Some(to.into()), can_copy: true, can_move: true, can_rename: true, can_delete: true, has_properties: true, ..Item::default() };
        match a {
            Ask::Look { turn, .. } => {
                let items = match kind {
                    "fisier" => vec![file("raport.pdf", r"C:\Birou\raport.pdf")],
                    "program" => vec![file("Joc.lnk", r"C:\Joc\joc.exe")],
                    "multe" => vec![file("a.pdf", r"C:\a.pdf"), file("b.pdf", r"C:\b.pdf")],
                    "eroare" => return drop(self.tell.send(Answer::Seen(turn, Err(E_ABORT.into())))),
                    _ => vec![],
                };
                let seen = Seen { items, shown: shell::Shown { size: 48, arranged: false, grid: true, icons: true, sort: Some(shell::Sort::Name) }, can_paste: false, folder: PathBuf::new() };
                let _ = self.tell.send(Answer::Seen(turn, Ok(seen)));
                let _ = self.tell.send(Answer::Programs(turn, vec!["PDF".into(), "Notes".into()]));
            }
            Ask::Do(Do::Refresh) => drop(self.tell.send(Answer::Trouble(self.failed(Do::Paste), "Discul e plin.".into()))),
            Ask::Do(what) => println!("facut {what:?}"),
        }
    }

    /// Asked for anew each time, so Explorer may have been restarted in between.
    fn look(&mut self, x: i32, y: i32, more: bool) -> Result<Seen> {
        self.at = (x, y);
        self.place = None;
        let place = (self.open)()?;
        let on_icon = place.choose(x, y, more)?;
        self.seen = place.read(on_icon)?;
        self.place = Some(place);
        Ok(self.seen.clone())
    }

    fn failed(&self, what: Do) -> String {
        let name = match &*self.seen.items {
            [one] => one.name.clone(),
            many => f("{} fișiere", &[&many.len()]),
        };
        match what {
            Do::Open | Do::With(_) | Do::OtherProgram | Do::Admin | Do::Show => f("„{}” nu s-a deschis", &[&name]),
            Do::Cut | Do::Copy | Do::CopyPath => t("Nu am putut copia").into(),
            Do::Paste => t("Nu am putut lipi").into(),
            Do::NewFolder | Do::NewText | Do::NewNote => t("Nu am putut face fișierul").into(),
            Do::Rename => f("„{}” nu poate fi redenumit", &[&name]),
            Do::Shortcut => t("Nu am putut face comanda rapidă").into(),
            Do::Bin => f("„{}” nu a ajuns la coș", &[&name]),
            Do::Zip => t("Nu am putut face arhiva").into(),
            _ => t("Nu a mers").into(),
        }
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.seen.items.iter().filter_map(|i| i.path.clone()).collect()
    }

    fn make(&mut self, what: Do) -> Result<()> {
        let Some(place) = &self.place else { return Ok(()) };
        let items = &self.seen.items;
        let folder = place.folder().to_owned();
        match what {
            Do::Open => items.iter().try_for_each(|i| shell::open(i, None)),
            Do::With(i) => self.programs.get(i).map_or(Ok(()), |w| w.open(&place.data()?)),
            Do::OtherProgram => items.first().map_or(Ok(()), |i| shell::open(i, Some("openas"))),
            Do::Admin => items.first().map_or(Ok(()), |i| shell::open(i, Some("runas"))),
            Do::Show => {
                if let Some(p) = items.first().and_then(|i| i.leads_to.as_ref()) {
                    // Arke takes the window over, with the file chosen in it.
                    util::reveal(&p.to_string_lossy());
                }
                Ok(())
            }
            Do::Cut => place.to_clipboard(true),
            Do::Copy => place.to_clipboard(false),
            Do::CopyPath => shell::copy_text(&shell::as_text(&self.paths())),
            Do::Rename => place.rename(),
            Do::Shortcut => {
                for i in items {
                    let made = shell::shortcut(&folder, i, &f("{} - comandă rapidă", &[&i.name]))?;
                    if items.len() == 1 {
                        place.show_new(&made, None, false);
                    }
                }
                Ok(())
            }
            Do::Zip => {
                self.zip(folder, items);
                Ok(())
            }
            Do::Bin => {
                let paths = self.paths();
                aside(&self.tell, self.failed(what), move || shell::recycle(&paths));
                Ok(())
            }
            Do::Properties => place.properties(items),
            Do::NewFolder => {
                let made = shell::make(&folder, t("Folder nou"), "")?;
                place.show_new(&made, Some(self.at), true);
                Ok(())
            }
            Do::NewText => {
                let made = shell::make(&folder, t("Fișier text nou"), "txt")?;
                place.show_new(&made, Some(self.at), true);
                Ok(())
            }
            Do::NewNote => {
                let made = shell::make(&folder, t("Notiță nouă"), "txt")?;
                place.show_new(&made, Some(self.at), false);
                run(rows::NOTES, &format!("\"{}\"", made.display()))
            }
            Do::Paste => {
                aside(&self.tell, self.failed(what), move || shell::paste(&folder));
                Ok(())
            }
            Do::Undo => place.undo(),
            Do::Size(n) => place.set_size(n),
            Do::Arrange => place.set_flag(FWF_AUTOARRANGE, !self.seen.shown.arranged),
            Do::Grid => place.set_flag(FWF_SNAPTOGRID, !self.seen.shown.grid),
            Do::Icons => place.set_flag(FWF_NOICONS, self.seen.shown.icons),
            Do::Sort(by) => place.sort(by),
            Do::Refresh => place.refresh(),
            Do::Arke => run(rows::ARKE, &format!("\"{}\"", folder.display())),
            Do::Terminal => run(rows::TERMINAL, &format!("\"{}\"", folder.display())),
            Do::Capture => run(rows::CAPTURE, "--acum"),
            Do::Screens => run(rows::SETTINGS, "--ecrane"),
            Do::Wallpaper => run(rows::SETTINGS, "--aspect"),
            Do::Windows => {
                desk::windows_menu(place.window(), self.at.0, self.at.1);
                Ok(())
            }
        }
    }

    fn zip(&self, folder: PathBuf, items: &[Item]) {
        let files = self.paths();
        let name = match items {
            [one] => one.path.as_deref().and_then(|p| if one.folder { p.file_name() } else { p.file_stem() }).map_or_else(|| one.name.clone(), |n| n.to_string_lossy().into_owned()),
            _ => t("Arhivă").to_owned(),
        };
        let to = shell::free(&folder, &name, "zip");
        let now = Arc::new(Progress::default());
        let _ = self.tell.send(Answer::Zipping { name: to.file_name().unwrap_or_default().to_string_lossy().into_owned(), now: Arc::clone(&now) });
        aside(&self.tell, self.failed(Do::Zip), move || {
            let made = pack::pack(&files, &to, |a, b| {
                now.percent.store((a * 100 / b.max(1)) as u32, Relaxed);
                !now.stop.load(Relaxed)
            });
            now.done.store(true, Relaxed);
            made.map_err(|e| if now.stop.load(Relaxed) { E_ABORT.into() } else { e.into() })
        });
    }
}

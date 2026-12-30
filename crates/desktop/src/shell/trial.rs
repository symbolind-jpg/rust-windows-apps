//! The whole of it tried on a folder view of our own: a second process shows a folder made for
//! this, the way Explorer shows the desktop, and the first works on it from outside. Both live on
//! a window station of their own, with its own clipboard and no way to the mouse, the keyboard or
//! the screen of whoever sits at the computer.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, E_NOTIMPL, HWND, LPARAM, LRESULT, RECT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, IStream, MSHCTX_LOCAL, MSHLFLAGS_NORMAL, STREAM_SEEK_SET};
use windows::Win32::System::Ole::{IOleWindow, IOleWindow_Impl, OLEMENUGROUPWIDTHS, OleInitialize};
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::{AccessibleObjectFromWindow, IAccessible};
use windows::Win32::UI::Controls::TBBUTTON;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, Result, implement, w};

use super::*;
use crate::shell;

const FOLDER: &str = "BIROU_PROBA";

// Two calls behind a part of `windows` nothing else here needs.
windows_core::link!("ole32.dll" "system" fn CoMarshalInterface(to: *mut core::ffi::c_void, id: *const windows::core::GUID, what: *mut core::ffi::c_void, how: u32, rest: *const core::ffi::c_void, flags: u32) -> windows::core::HRESULT);
windows_core::link!("ole32.dll" "system" fn CoUnmarshalInterface(from: *mut core::ffi::c_void, id: *const windows::core::GUID, to: *mut *mut core::ffi::c_void) -> windows::core::HRESULT);

#[implement(IShellBrowser, IOleWindow)]
struct Browser {
    window: HWND,
    view: RefCell<Option<IShellView>>,
}

impl IOleWindow_Impl for Browser_Impl {
    fn GetWindow(&self) -> Result<HWND> {
        Ok(self.window)
    }
    fn ContextSensitiveHelp(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

impl IShellBrowser_Impl for Browser_Impl {
    fn InsertMenusSB(&self, _: HMENU, _: *mut OLEMENUGROUPWIDTHS) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetMenuSB(&self, _: HMENU, _: isize, _: HWND) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn RemoveMenusSB(&self, _: HMENU) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetStatusTextSB(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn EnableModelessSB(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
    fn TranslateAcceleratorSB(&self, _: *const MSG, _: u16) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn BrowseObject(&self, _: *const windows::Win32::UI::Shell::Common::ITEMIDLIST, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetViewStateStream(&self, _: u32) -> Result<IStream> {
        Err(E_NOTIMPL.into())
    }
    fn GetControlWindow(&self, _: u32) -> Result<HWND> {
        Err(E_NOTIMPL.into())
    }
    fn SendControlMsg(&self, _: u32, _: u32, _: WPARAM, _: LPARAM, _: *mut LRESULT) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn QueryActiveShellView(&self) -> Result<IShellView> {
        self.view.borrow().clone().ok_or_else(|| E_NOTIMPL.into())
    }
    fn OnViewWindowActive(&self, _: windows::core::Ref<IShellView>) -> Result<()> {
        Ok(())
    }
    fn SetToolbarItems(&self, _: *const TBBUTTON, _: u32, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

/// The folder of the trial, in the processes it starts. They end by themselves, whatever happens.
fn folder() -> Option<PathBuf> {
    let at = std::env::var_os(FOLDER).map(PathBuf::from)?;
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(45));
        std::process::exit(1);
    });
    Some(at)
}

/// The second process: shows the folder and hands out its view.
#[test]
#[ignore = "started by the trial"]
fn host() {
    let Some(at) = folder() else { return };
    // SAFETY: a window and a view of this thread, and a message loop until it is ended.
    unsafe {
        let _ = OleInitialize(None);
        let top = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("birou"), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0, 0, 900, 700, None, None, None, None).unwrap();
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(at.join("birou").as_path()), None).unwrap();
        let inside: IShellFolder = item.BindToHandler(None, &BHID_SFObject).unwrap();
        let view: IShellView = inside.CreateViewObject(top).unwrap();
        let browser = Browser { window: top, view: RefCell::new(Some(view.clone())) };
        let browser: IShellBrowser = browser.into();
        let how = FOLDERSETTINGS { ViewMode: FVM_ICON.0 as u32, fFlags: (FWF_DESKTOP.0 | FWF_SNAPTOGRID.0) as u32 };
        view.CreateViewWindow(None::<&IShellView>, &raw const how, &browser, &RECT { left: 0, top: 0, right: 880, bottom: 660 }).unwrap();
        let _ = ShowWindow(top, SW_SHOW);
        let _ = ShowWindow(top, SW_SHOW);
        let _ = SetForegroundWindow(top);
        view.UIActivate(SVUIA_ACTIVATE_FOCUS.0 as u32).unwrap();
        let stream = SHCreateMemStream(None).unwrap();
        CoMarshalInterface(stream.as_raw(), &IShellView::IID, view.as_raw(), MSHCTX_LOCAL.0 as u32, std::ptr::null(), MSHLFLAGS_NORMAL.0 as u32).ok().unwrap();
        let mut bytes = vec![0u8; 4096];
        let mut n = 0;
        stream.Seek(0, STREAM_SEEK_SET, None).unwrap();
        let _ = stream.Read(bytes.as_mut_ptr().cast(), 4096, Some(&raw mut n));
        std::fs::write(at.join("vedere.tmp"), &bytes[..n as usize]).unwrap();
        std::fs::rename(at.join("vedere.tmp"), at.join("vedere")).unwrap();
        let mut m = MSG::default();
        while GetMessageW(&raw mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&raw const m);
            DispatchMessageW(&raw const m);
        }
    }
}

/// Runs one of the tests here as a process of its own, on the desktop named.
fn run(test: &str, desktop: Option<&str>) -> PROCESS_INFORMATION {
    let exe = std::env::current_exe().unwrap();
    let mut line: Vec<u16> = format!("\"{}\" --ignored --exact shell::trial::{test} --nocapture --test-threads 1", exe.display()).encode_utf16().chain([0]).collect();
    let mut desktop: Option<Vec<u16>> = desktop.map(|d| d.encode_utf16().chain([0]).collect());
    let start = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, lpDesktop: desktop.as_mut().map_or(PWSTR::null(), |d| PWSTR(d.as_mut_ptr())), ..Default::default() };
    let mut p = PROCESS_INFORMATION::default();
    // SAFETY: every string outlives the call.
    unsafe { CreateProcessW(None, Some(PWSTR(line.as_mut_ptr())), None, None, false, CREATE_NO_WINDOW, None, None, &raw const start, &raw mut p).unwrap() };
    p
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(8), "waited in vain: {what}");
        pump();
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn pump() {
    let mut m = MSG::default();
    // SAFETY: the messages of this thread.
    unsafe {
        while PeekMessageW(&raw mut m, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&raw const m);
        }
    }
}

/// The middle of an icon on the screen. Its number in the list is its number in the view.
fn middle(place: &Place, file: &str) -> (i32, i32) {
    let list = desk::child(place.window, w!("SysListView32")).expect("the view has the desktop's list");
    let i = place.find(&place.folder.join(file)).unwrap_or_else(|| panic!("no icon {file}"));
    let (mut x, mut y, mut a, mut b) = (0, 0, 0, 0);
    // SAFETY: as in the parent.
    unsafe {
        let mut raw = std::ptr::null_mut();
        AccessibleObjectFromWindow(list, OBJID_CLIENT.0 as u32, &IAccessible::IID, &raw mut raw).unwrap();
        let acc = IAccessible::from_raw(raw);
        assert_eq!(acc.get_accName(&number(i + 1)).unwrap().to_string(), place.name(i).unwrap());
        acc.accLocation(&raw mut x, &raw mut y, &raw mut a, &raw mut b, &number(i + 1)).unwrap();
    }
    (x + a / 2, y + b / 3)
}

/// The box where a name is typed is open under the icon meant, with its name in it. What is
/// typed there and how it is taken is Explorer's own work.
fn being_named(place: &Place, file: &Path) {
    let list = desk::child(place.window, w!("SysListView32")).unwrap();
    let mut edit = HWND::default();
    until("the name can be typed", || {
        edit = desk::child(list, w!("Edit")).unwrap_or_default();
        !edit.is_invalid()
    });
    let mut b = [0u16; 128];
    // SAFETY: messages to the box in the view of the trial, which fill the text given.
    unsafe {
        let n = SendMessageW(edit, WM_GETTEXT, Some(WPARAM(b.len())), Some(LPARAM(b.as_mut_ptr() as isize)));
        let shown = String::from_utf16_lossy(&b[..n.0 as usize]);
        assert!(shown == file.file_name().unwrap().to_string_lossy() || shown == file.file_stem().unwrap().to_string_lossy(), "{shown}");
        PostMessageW(Some(edit), WM_KEYDOWN, WPARAM(0x0d), LPARAM(0)).unwrap();
    }
    until("the box is gone", || desk::child(list, w!("Edit")).is_none());
}

fn place(at: &Path) -> Place {
    let bytes = std::fs::read(at.join("vedere")).unwrap();
    // SAFETY: as in the parent.
    unsafe {
        let stream = SHCreateMemStream(Some(&bytes)).unwrap();
        let mut view = std::ptr::null_mut();
        CoUnmarshalInterface(stream.as_raw(), &IShellView::IID, &raw mut view).ok().unwrap();
        Place::of(IShellView::from_raw(view)).unwrap()
    }
}

/// The first process.
#[test]
#[ignore = "started by the trial"]
fn inside() {
    let Some(at) = folder() else { return };
    // SAFETY: COM on this thread, as the menu runs it.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = OleInitialize(None);
    }
    let host = run("host", None);
    let log = at.join("spus");
    let done = std::panic::catch_unwind(|| steps(&at));
    // SAFETY: the process started above.
    unsafe {
        let _ = TerminateProcess(host.hProcess, 0);
    }
    let said = match done {
        Ok(()) => "bine".to_owned(),
        Err(e) => e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_owned())).unwrap_or_default(),
    };
    let steps = std::fs::read_to_string(at.join("pasi")).unwrap_or_default();
    std::fs::write(log, format!("{said}\n{steps}")).unwrap();
}

fn step(at: &Path, what: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::fs::OpenOptions::new().append(true).create(true).open(at.join("pasi")).unwrap(), "{what}");
}

fn steps(at: &Path) {
    let desk = at.join("birou");
    let say = |s: &str| step(at, s);
    until("the view is up", || at.join("vedere").exists());
    let place = place(at);
    assert_eq!(place.folder(), desk);
    // SAFETY: as in the parent.
    until("all icons are there", || unsafe { place.icons.ItemCount(SVGIO_ALLVIEW) } == Ok(6));
    say("vedere");

    // Under the pointer.
    let a = middle(&place, "a.txt");
    let start = Instant::now();
    assert!(place.choose(a.0, a.1, false).unwrap());
    let seen = place.read(true).unwrap();
    say(&format!("citit in {:?}", start.elapsed()));
    assert_eq!(seen.items.len(), 1);
    let it = &seen.items[0];
    assert!(it.can_copy && it.can_move && it.can_rename && it.can_delete && it.has_properties && !it.folder);
    assert_eq!(it.path.as_deref(), Some(&*desk.join("a.txt")));
    // With Ctrl another joins, and a press on one of them keeps both.
    let b = middle(&place, "b c.txt");
    assert!(place.choose(b.0, b.1, true).unwrap());
    assert!(place.choose(a.0, a.1, false).unwrap());
    let two = place.read(true).unwrap();
    assert_eq!(two.items.len(), 2);
    assert_eq!(as_text(&two.items.iter().filter_map(|i| i.path.clone()).collect::<Vec<_>>()).lines().count(), 2);
    let d = middle(&place, "dosar");
    assert!(place.choose(d.0, d.1, false).unwrap());
    assert!(place.read(true).unwrap().items[0].folder);
    let l = middle(&place, "leaga.lnk");
    assert!(place.choose(l.0, l.1, false).unwrap());
    assert_eq!(place.read(true).unwrap().items[0].leads_to.as_deref(), Some(&*desk.join("a.txt")));
    assert!(!place.choose(870, 640, false).unwrap(), "the empty place is no icon");
    assert!(place.selection().is_err() || place.items().unwrap().is_empty(), "nothing stays chosen");
    say("ales");

    // View and sorting.
    for size in [96, 32, 48] {
        place.set_size(size).unwrap();
        assert_eq!(place.shown().unwrap().size, size);
    }
    let grid = place.shown().unwrap().grid;
    place.set_flag(FWF_SNAPTOGRID, !grid).unwrap();
    assert_eq!(place.shown().unwrap().grid, !grid);
    place.set_flag(FWF_AUTOARRANGE, true).unwrap();
    assert!(place.shown().unwrap().arranged);
    place.set_flag(FWF_AUTOARRANGE, false).unwrap();
    place.set_flag(FWF_NOICONS, true).unwrap();
    assert!(!place.shown().unwrap().icons);
    assert!(!place.choose(a.0, a.1, false).unwrap(), "an icon that is not shown is not there");
    place.set_flag(FWF_NOICONS, false).unwrap();
    assert!(place.shown().unwrap().icons);
    place.sort(Sort::Size).unwrap();
    assert_eq!(place.sorted().map(|s| s.0), Some(Sort::Size));
    place.sort(Sort::Name).unwrap();
    let one = place.sorted().unwrap();
    place.sort(Sort::Name).unwrap();
    assert_ne!(place.sorted().unwrap().1, one.1, "twice turns it round");
    place.refresh().unwrap();
    until("the icons are back", || place.find(&desk.join("a.txt")).is_some());
    say("aratat");

    // Copy and paste, through this station's own clipboard, which an earlier trial may have used.
    copy_text("").unwrap();
    assert!(!place.read(false).unwrap().can_paste);
    let a = middle(&place, "a.txt");
    place.choose(a.0, a.1, false).unwrap();
    place.to_clipboard(false).unwrap();
    until("the clipboard has it", || place.read(false).unwrap().can_paste);
    paste(&desk.join("dosar")).unwrap();
    until("the copy is there", || desk.join("dosar").join("a.txt").exists());
    assert!(desk.join("a.txt").exists());
    say("copiat");
    let b = middle(&place, "b c.txt");
    place.choose(b.0, b.1, false).unwrap();
    place.to_clipboard(true).unwrap();
    until("the cut is there", || place.read(false).unwrap().can_paste);
    paste(&desk.join("dosar")).unwrap();
    until("it moved", || desk.join("dosar").join("b c.txt").exists() && !desk.join("b c.txt").exists());
    say("mutat");
    copy_text("un rând").unwrap();
    assert!(!place.read(false).unwrap().can_paste, "words are nothing a folder takes");

    // New ones, and their names.
    let new = make(&desk, "Folder nou", "").unwrap();
    assert!(new.is_dir());
    assert!(place.show_new(&new, Some((600, 400)), true));
    being_named(&place, &new);
    assert_eq!(place.items().unwrap()[0].path.as_deref(), Some(&*new));
    let (x, y) = middle(&place, "Folder nou");
    say(&format!("folder nou, la {x},{y} pentru 600,400"));
    let text = make(&desk, "Text nou", "txt").unwrap();
    assert_eq!(std::fs::metadata(&text).unwrap().len(), 0);
    assert_eq!(make(&desk, "Text nou", "txt").unwrap(), desk.join("Text nou (2).txt"));
    // No Explorer lives on this station to carry the word of changes.
    let _ = place.refresh();
    until("the view learned of it", || place.find(&text).is_some());
    let t = middle(&place, "Text nou.txt");
    place.choose(t.0, t.1, false).unwrap();
    place.rename().unwrap();
    being_named(&place, &text);
    say("redenumit");

    // Shortcuts, programs, starting.
    let a = middle(&place, "a.txt");
    place.choose(a.0, a.1, false).unwrap();
    let seen = place.read(true).unwrap();
    let link = shortcut(&desk, &seen.items[0], "a.txt - comandă rapidă").unwrap();
    assert_eq!(target(&link).as_deref(), seen.items[0].path.as_deref());
    say(&format!("programe pentru txt: {}", programs(&desk.join("a.txt")).len()));
    assert!(!programs(&desk.join("a.txt")).is_empty());
    assert!(place.data().is_ok());
    let _ = place.refresh();
    until("the starter is shown", || place.find(&desk.join("porneste.lnk")).is_some());
    let p = middle(&place, "porneste.lnk");
    place.choose(p.0, p.1, false).unwrap();
    open(&place.read(true).unwrap().items[0], None).unwrap();
    until("the program started", || at.join("semn").exists());
    say("pornit");

    // To the Recycle Bin and back.
    let gone = desk.join("Text nou.txt");
    recycle(std::slice::from_ref(&gone)).unwrap();
    assert!(!gone.exists());
    say("sters");
    place.undo().unwrap();
    let start = Instant::now();
    while !gone.exists() && start.elapsed() < Duration::from_secs(4) {
        pump();
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(gone.exists(), "Explorer takes back what we did");
    say("adus inapoi");
    through_the_menu(at);
    say("prin meniu");
}

/// The same through the thread of the menu, as a press and a row of it ask.
fn through_the_menu(at: &Path) {
    use crate::rows::Do;
    use crate::work::{self, Answer, Ask, Worker};
    let desk = at.join("birou");
    let from = at.to_owned();
    let (w, answers) = Worker::start(move || Ok(place(&from))).unwrap();
    let mine = place(at);
    let turn = std::cell::Cell::new(0);
    let look = |(x, y): (i32, i32)| {
        turn.set(turn.get() + 1);
        w.ask(Ask::Look { turn: turn.get(), x, y, more: false });
        loop {
            match answers.recv_timeout(Duration::from_secs(5)).unwrap() {
                Answer::Seen(n, seen) if n == turn.get() => return seen.unwrap(),
                Answer::Trouble(a, b) => panic!("{a}: {b}"),
                _ => {}
            }
        }
    };
    const EMPTY: (i32, i32) = (870, 640);
    assert!(look(EMPTY).items.is_empty());
    w.ask(Ask::Do(Do::Size(96)));
    until("larger", || mine.shown().unwrap().size == 96);
    w.ask(Ask::Do(Do::Size(48)));
    until("as before", || mine.shown().unwrap().size == 48);
    w.ask(Ask::Do(Do::NewFolder));
    let new = desk.join(comun::t("Folder nou"));
    let second = shell::free(&desk, comun::t("Folder nou"), "");
    until("a new folder", || new.is_dir() || second.is_dir());
    let _ = mine.refresh();
    until("the file is shown", || mine.find(&desk.join("a.txt")).is_some());
    assert_eq!(look(middle(&mine, "a.txt")).items.len(), 1);
    w.ask(Ask::Do(Do::Zip));
    until("the archive", || desk.join("a.zip").exists() && !work::working());
    look(middle(&mine, "a.txt"));
    w.ask(Ask::Do(Do::Copy));
    until("copied", can_paste);
    look(EMPTY);
    w.ask(Ask::Do(Do::Paste));
    // A second one of the same name: Windows names it itself.
    until("pasted beside it", || std::fs::read_dir(&desk).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("a ")).count() == 1);
    let _ = mine.refresh();
    until("the file is shown", || mine.find(&desk.join("a.txt")).is_some());
    look(middle(&mine, "a.txt"));
    w.ask(Ask::Do(Do::Bin));
    until("to the bin", || !desk.join("a.txt").exists());
    until("nothing is left to do", || !work::working());
    w.ask(Ask::Do(Do::Undo));
    until("back from it", || desk.join("a.txt").exists());
    // What does not work is said.
    look(EMPTY);
    std::fs::rename(&desk, at.join("alt loc")).ok();
    if !desk.exists() {
        w.ask(Ask::Do(Do::NewText));
        until("the trouble is told", || answers.try_iter().any(|a| matches!(a, Answer::Trouble(..))));
        step(at, "eroarea e spusa");
    }
}

/// What the starter in the folder runs.
#[test]
#[ignore = "started by the trial"]
fn sign() {
    if let Some(at) = folder() {
        std::fs::write(at.join("semn"), "da").unwrap();
    }
}

#[test]
fn on_a_folder_of_our_own() {
    let temp = tempfile::Builder::new().prefix("birou-proba").tempdir().unwrap();
    let desk = temp.path().join("birou");
    std::fs::create_dir_all(desk.join("dosar")).unwrap();
    std::fs::write(desk.join("a.txt"), "unu").unwrap();
    std::fs::write(desk.join("b c.txt"), "doi și ceva").unwrap();
    std::fs::write(desk.join("ultimul.dat"), "trei").unwrap();
    let exe = std::env::current_exe().unwrap();
    // SAFETY: as in the parent; the station and its desktop are closed at the end.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link = |name: &str, to: &Path, with: &str| {
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL).unwrap();
            l.SetPath(&HSTRING::from(to)).unwrap();
            l.SetArguments(&HSTRING::from(with)).unwrap();
            l.SetShowCmd(SW_SHOWMINNOACTIVE).unwrap();
            l.cast::<IPersistFile>().unwrap().Save(&HSTRING::from(desk.join(name).as_path()), true).unwrap();
        };
        link("leaga.lnk", &desk.join("a.txt"), "");
        link("porneste.lnk", &exe, "--ignored --exact shell::trial::sign");
        std::env::set_var(FOLDER, temp.path());
        let mine = GetProcessWindowStation().unwrap();
        // Windows names it itself; a name of ours would ask for an administrator.
        let station = CreateWindowStationW(None, 0, 0x37f, None).unwrap();
        let mut name = [0u16; 128];
        GetUserObjectInformationW(windows::Win32::Foundation::HANDLE(station.0), UOI_NAME, Some(name.as_mut_ptr().cast()), 256, None).unwrap();
        let name = String::from_utf16_lossy(&name[..name.iter().position(|c| *c == 0).unwrap_or(0)]);
        assert_ne!(name, "WinSta0");
        SetProcessWindowStation(station).unwrap();
        let desktop = CreateDesktopW(w!("masa"), None, None, DESKTOP_CONTROL_FLAGS(0), 0x1ff, None);
        SetProcessWindowStation(mine).unwrap();
        let desktop = desktop.unwrap();
        let p = run("inside", Some(&format!("{name}\\masa")));
        let ended = WaitForSingleObject(p.hProcess, 50_000) == WAIT_OBJECT_0;
        if !ended {
            println!("too slow");
        }
        let _ = CloseHandle(p.hProcess);
        let _ = CloseHandle(p.hThread);
        let _ = CloseDesktop(desktop);
        let _ = CloseWindowStation(station);
        let said = std::fs::read_to_string(temp.path().join("spus")).unwrap_or_default();
        let steps = std::fs::read_to_string(temp.path().join("pasi")).unwrap_or_default();
        println!("{said}");
        assert!(ended && said.starts_with("bine"), "{said}\n{steps}");
    }
}

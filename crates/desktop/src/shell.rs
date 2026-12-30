//! The desktop's folder view: what is under the pointer, what is chosen, and what the menu does
//! with it. Everything goes through the view's documented interfaces, from outside Explorer.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{E_ABORT, E_FAIL, HWND, LPARAM, POINT, PROPERTYKEY, WPARAM};
use windows::Win32::Storage::EnhancedStorage::{PKEY_DateModified, PKEY_ItemNameDisplay, PKEY_ItemTypeText, PKEY_Size};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, DVASPECT_CONTENT, FORMATETC, IDataObject, IPersistFile, IServiceProvider, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::{IsClipboardFormatAvailable, RegisterClipboardFormatW};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, OleFlushClipboard, OleSetClipboard};
use windows::Win32::System::SystemServices::{SFGAO_CANCOPY, SFGAO_CANDELETE, SFGAO_CANMOVE, SFGAO_CANRENAME, SFGAO_FLAGS, SFGAO_FOLDER, SFGAO_HASPROPSHEET, SFGAO_LINK, SFGAO_STREAM};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Accessibility::{AccessibleObjectFromWindow, IAccessible};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{OBJID_CLIENT, PostMessageW, SW_SHOWNORMAL, WM_COMMAND};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, Result, s, w};

use crate::desk;

/// One chosen icon.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    /// `None` for the Recycle Bin and others that are no files.
    pub path: Option<PathBuf>,
    /// What Windows opens it by.
    pub parsing: String,
    pub folder: bool,
    pub can_copy: bool,
    pub can_move: bool,
    pub can_rename: bool,
    pub can_delete: bool,
    pub has_properties: bool,
    /// The program a shortcut leads to, or the file itself.
    pub leads_to: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Name,
    Size,
    Kind,
    Date,
}

impl Sort {
    pub const ALL: [Self; 4] = [Self::Name, Self::Size, Self::Kind, Self::Date];
    const fn key(self) -> PROPERTYKEY {
        match self {
            Self::Name => PKEY_ItemNameDisplay,
            Self::Size => PKEY_Size,
            Self::Kind => PKEY_ItemTypeText,
            Self::Date => PKEY_DateModified,
        }
    }
}

/// How the icons are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub size: i32,
    pub arranged: bool,
    pub grid: bool,
    pub icons: bool,
    pub sort: Option<Sort>,
}

/// What the menu needs to know of the place pressed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// Empty when the press was on the empty desktop.
    pub items: Vec<Item>,
    pub shown: Shown,
    pub can_paste: bool,
    pub folder: PathBuf,
}

/// An open folder view.
pub struct Place {
    view: IShellView,
    icons: IFolderView2,
    window: HWND,
    folder: PathBuf,
}

/// Text Windows made for us.
fn taken(p: PWSTR) -> String {
    // SAFETY: the string is ours once returned, and freed after it is copied.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0.cast()));
        s
    }
}

fn number(n: i32) -> VARIANT {
    VARIANT::from(n)
}

impl Place {
    /// The owner's desktop, as Explorer has it.
    pub fn desktop() -> Result<Self> {
        // SAFETY: COM runs on this thread, every pointer outlives its call.
        unsafe {
            let all: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
            let mut h = 0;
            let found = all.FindWindowSW(&number(CSIDL_DESKTOP as i32), &VARIANT::default(), SWC_DESKTOP, &raw mut h, SWFO_NEEDDISPATCH)?;
            let browser: IShellBrowser = found.cast::<IServiceProvider>()?.QueryService(&SID_STopLevelBrowser)?;
            Self::of(browser.QueryActiveShellView()?)
        }
    }

    pub fn of(view: IShellView) -> Result<Self> {
        // SAFETY: as above; what the view hands out is freed.
        unsafe {
            let icons: IFolderView2 = view.cast()?;
            let window = view.GetWindow()?;
            let at = icons.GetFolder::<IPersistFolder2>()?.GetCurFolder()?;
            let folder = SHGetNameFromIDList(at, SIGDN_FILESYSPATH).map(taken);
            CoTaskMemFree(Some(at.cast_const().cast()));
            Ok(Self { view, icons, window, folder: PathBuf::from(folder?) })
        }
    }

    pub const fn window(&self) -> HWND {
        self.window
    }

    /// The name of the icon at `index`, as the view shows it.
    fn name(&self, index: i32) -> Result<String> {
        // SAFETY: as above.
        unsafe { self.icons.GetItem::<IShellItem>(index)?.GetDisplayName(SIGDN_NORMALDISPLAY).map(taken) }
    }

    /// The icon at this point of the screen: asked of the list the way a screen reader asks, then
    /// matched with the view by name, so the wrong file can never be meant.
    pub fn hit(&self, x: i32, y: i32) -> Result<Option<i32>> {
        let Some(list) = desk::child(self.window, w!("SysListView32")) else { return Ok(None) };
        // SAFETY: as above; the variant says which part of the union holds the number.
        unsafe {
            let mut raw = std::ptr::null_mut();
            AccessibleObjectFromWindow(list, OBJID_CLIENT.0 as u32, &IAccessible::IID, &raw mut raw)?;
            let list = IAccessible::from_raw(raw);
            let under = list.accHitTest(x, y)?;
            let inner = &under.Anonymous.Anonymous;
            let id = if inner.vt == VT_I4 { inner.Anonymous.lVal } else { 0 };
            if id == 0 {
                return Ok(None);
            }
            let said = list.get_accName(&number(id))?.to_string();
            if self.name(id - 1).is_ok_and(|n| n == said) {
                return Ok(Some(id - 1));
            }
            Err(E_FAIL.into())
        }
    }

    fn chosen(&self, index: i32) -> Result<bool> {
        // SAFETY: as above; the list is freed.
        unsafe {
            let id = self.icons.Item(index)?;
            let state = self.icons.GetSelectionState(id);
            CoTaskMemFree(Some(id.cast_const().cast()));
            Ok(state? & SVSI_SELECT.0 as u32 != 0)
        }
    }

    /// Chooses what is under the pointer, as Windows does before its menu: an icon that is part of
    /// the choice keeps the others, another one is chosen alone, the empty desktop clears it.
    pub fn choose(&self, x: i32, y: i32, more: bool) -> Result<bool> {
        // The list still answers for icons that are not shown.
        let index = if self.shown()?.icons { self.hit(x, y)? } else { None };
        let how = match index {
            None => SVSI_DESELECTOTHERS.0,
            Some(i) if self.chosen(i)? => return Ok(true),
            Some(_) if more => SVSI_SELECT.0 | SVSI_FOCUSED.0 | SVSI_SELECTIONMARK.0,
            Some(_) => SVSI_SELECT.0 | SVSI_DESELECTOTHERS.0 | SVSI_FOCUSED.0 | SVSI_SELECTIONMARK.0,
        };
        // SAFETY: as above.
        unsafe { self.icons.SelectItem(index.unwrap_or(-1), how as u32)? };
        Ok(index.is_some())
    }

    fn selection(&self) -> Result<IShellItemArray> {
        // SAFETY: as above.
        unsafe { self.icons.GetSelection(false) }
    }

    fn items(&self) -> Result<Vec<Item>> {
        // SAFETY: as above.
        unsafe {
            let all = self.selection()?;
            (0..all.GetCount()?).map(|i| item(&all.GetItemAt(i)?)).collect()
        }
    }

    fn shown(&self) -> Result<Shown> {
        // SAFETY: as above.
        unsafe {
            let (mut mode, mut size) = (FVM_ICON, 0);
            self.icons.GetViewModeAndIconSize(&raw mut mode, &raw mut size)?;
            let flags = self.icons.GetCurrentFolderFlags()?;
            let has = |f: FOLDERFLAGS| flags & f.0 as u32 != 0;
            Ok(Shown { size, arranged: has(FWF_AUTOARRANGE), grid: has(FWF_SNAPTOGRID), icons: !has(FWF_NOICONS), sort: self.sorted().map(|s| s.0) })
        }
    }

    fn sorted(&self) -> Option<(Sort, SORTDIRECTION)> {
        let mut now = [SORTCOLUMN::default()];
        // SAFETY: fills the one column given.
        unsafe { self.icons.GetSortColumns(&mut now).ok()? };
        Sort::ALL.into_iter().find(|s| s.key() == now[0].propkey).map(|s| (s, now[0].direction))
    }

    /// Everything the menu shows. `on_icon` is what [`Self::choose`] answered.
    pub fn read(&self, on_icon: bool) -> Result<Seen> {
        Ok(Seen { items: if on_icon { self.items()? } else { vec![] }, shown: self.shown()?, can_paste: can_paste(), folder: self.folder.clone() })
    }

    pub fn set_size(&self, size: i32) -> Result<()> {
        // SAFETY: as above.
        unsafe { self.icons.SetViewModeAndIconSize(FVM_ICON, size) }
    }

    pub fn set_flag(&self, flag: FOLDERFLAGS, on: bool) -> Result<()> {
        // SAFETY: as above.
        unsafe { self.icons.SetCurrentFolderFlags(flag.0 as u32, if on { flag.0 as u32 } else { 0 }) }
    }

    /// Sorts; asked again for the same, the other way round.
    pub fn sort(&self, by: Sort) -> Result<()> {
        let first = if by == Sort::Date || by == Sort::Size { SORT_DESCENDING } else { SORT_ASCENDING };
        let direction = match self.sorted() {
            Some((s, d)) if s == by => SORTDIRECTION(-d.0),
            _ => first,
        };
        // SAFETY: as above.
        unsafe { self.icons.SetSortColumns(&[SORTCOLUMN { propkey: by.key(), direction }]) }
    }

    pub fn refresh(&self) -> Result<()> {
        // SAFETY: as above.
        unsafe { self.view.Refresh() }
    }

    /// Takes back the last change to files, as Ctrl+Z on the desktop does.
    pub fn undo(&self) -> Result<()> {
        const UNDO: usize = 0x701b;
        // SAFETY: a message without pointers to the view's own window.
        unsafe { PostMessageW(Some(self.window), WM_COMMAND, WPARAM(UNDO), LPARAM(0)) }
    }

    /// Starts typing a new name under the chosen icon.
    pub fn rename(&self) -> Result<()> {
        // SAFETY: as above.
        unsafe {
            let index = self.icons.GetSelectedItem(-1)?;
            self.icons.SelectItem(index, (SVSI_SELECT.0 | SVSI_DESELECTOTHERS.0 | SVSI_FOCUSED.0 | SVSI_ENSUREVISIBLE.0 | SVSI_EDIT.0) as u32)
        }
    }

    /// The icon of this file, once the view has learned of it.
    fn find(&self, path: &Path) -> Option<i32> {
        // SAFETY: as above.
        unsafe {
            let n = self.icons.ItemCount(SVGIO_ALLVIEW).ok()?;
            // New ones come last.
            (0..n).rev().find(|&i| {
                let at = self.icons.GetItem::<IShellItem>(i).and_then(|it| it.GetDisplayName(SIGDN_FILESYSPATH)).map(taken);
                at.is_ok_and(|p| Path::new(&p) == path)
            })
        }
    }

    /// Chooses the new file, at the point pressed, and starts typing its name when `edit`.
    pub fn show_new(&self, path: &Path, at: Option<(i32, i32)>, edit: bool) -> bool {
        for turn in 0..40 {
            if let Some(i) = self.find(path) {
                let how = SVSI_SELECT.0 | SVSI_DESELECTOTHERS.0 | SVSI_FOCUSED.0 | SVSI_ENSUREVISIBLE.0;
                if let Some(at) = at {
                    let _ = self.place(i, at);
                }
                // SAFETY: as above.
                return unsafe { self.icons.SelectItem(i, (how | if edit { SVSI_EDIT.0 } else { 0 }) as u32).is_ok() };
            }
            // The word of a new file can get lost; then the view looks again.
            if turn == 12 {
                let _ = self.refresh();
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        false
    }

    fn place(&self, index: i32, at: (i32, i32)) -> Result<()> {
        let from = desk::child(self.window, w!("SysListView32")).unwrap_or(self.window);
        let mut p = POINT { x: at.0, y: at.1 };
        // SAFETY: as above; the list is freed.
        unsafe {
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(from, &raw mut p);
            let mut cell = POINT::default();
            let _ = self.icons.GetSpacing(&raw mut cell);
            // The pointer ends up on the icon, not on its corner.
            p.x -= cell.x / 2;
            p.y -= cell.y / 3;
            let id = self.icons.Item(index)?;
            let done = self.icons.SelectAndPositionItems(1, &id.cast_const(), Some(&raw const p), SVSI_POSITIONITEM.0 as u32);
            CoTaskMemFree(Some(id.cast_const().cast()));
            done
        }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Copies what is chosen, or cuts it: it moves when it is put somewhere.
    pub fn to_clipboard(&self, cut: bool) -> Result<()> {
        let data = self.data()?;
        let how = if cut { DROPEFFECT_MOVE } else { DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_LINK.0) };
        // SAFETY: the memory holds one number and is the data's once given; COM on this thread.
        unsafe {
            let m = GlobalAlloc(GMEM_MOVEABLE, 4)?;
            GlobalLock(m).cast::<u32>().write(how.0);
            let _ = GlobalUnlock(m);
            let what = FORMATETC { cfFormat: RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) as u16, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
            let held = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: m }, pUnkForRelease: std::mem::ManuallyDrop::new(None) };
            data.SetData(&raw const what, &raw const held, true)?;
            OleSetClipboard(&data)?;
            // It stays there without us too.
            OleFlushClipboard()
        }
    }

    /// Windows' own page about what is chosen.
    pub fn properties(&self, items: &[Item]) -> Result<()> {
        match items {
            [one] => open(one, Some("properties")),
            // SAFETY: COM on this thread, which stays alive for the pages.
            _ => unsafe { SHMultiFileProperties(&self.data()?, 0) },
        }
    }

    /// What is chosen, as it goes to another program.
    pub fn data(&self) -> Result<IDataObject> {
        // SAFETY: as above.
        unsafe { self.selection()?.BindToHandler(None, &BHID_DataObject) }
    }
}

fn item(it: &IShellItem) -> Result<Item> {
    let asked = SFGAO_FOLDER | SFGAO_STREAM | SFGAO_LINK | SFGAO_CANCOPY | SFGAO_CANMOVE | SFGAO_CANRENAME | SFGAO_CANDELETE | SFGAO_HASPROPSHEET;
    // SAFETY: COM on this thread, strings are freed.
    unsafe {
        let can = it.GetAttributes(asked)?;
        let has = |f: SFGAO_FLAGS| can & f == f;
        let path = it.GetDisplayName(SIGDN_FILESYSPATH).map(|p| PathBuf::from(taken(p))).ok();
        let leads_to = if has(SFGAO_LINK) { path.as_deref().and_then(target) } else { path.clone() };
        Ok(Item {
            name: taken(it.GetDisplayName(SIGDN_NORMALDISPLAY)?),
            parsing: taken(it.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)?),
            // A zip is a folder to Windows too, but also a file.
            folder: has(SFGAO_FOLDER) && !has(SFGAO_STREAM),
            can_copy: has(SFGAO_CANCOPY),
            can_move: has(SFGAO_CANMOVE),
            can_rename: has(SFGAO_CANRENAME),
            can_delete: has(SFGAO_CANDELETE) && path.is_some(),
            has_properties: has(SFGAO_HASPROPSHEET),
            path,
            leads_to,
        })
    }
}

/// Where a shortcut leads, as written in it: nothing is searched for.
fn target(link: &Path) -> Option<PathBuf> {
    let mut b = [0u16; 1024];
    // SAFETY: COM on this thread; the buffer is filled up to its length.
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL).ok()?;
        l.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(link), windows::Win32::System::Com::STGM_READ).ok()?;
        l.GetPath(&mut b, std::ptr::null_mut(), 0).ok()?;
    }
    let n = b.iter().position(|c| *c == 0)?;
    (n > 0).then(|| PathBuf::from(String::from_utf16_lossy(&b[..n])))
}

/// Whether the clipboard has something a folder can take.
fn can_paste() -> bool {
    // SAFETY: plain calls; the names are literals.
    unsafe {
        let named = |n: PCWSTR| IsClipboardFormatAvailable(RegisterClipboardFormatW(n)).is_ok();
        IsClipboardFormatAvailable(u32::from(CF_HDROP.0)).is_ok() || named(w!("Shell IDList Array")) || named(w!("FileGroupDescriptorW"))
    }
}

/// Puts what is on the clipboard into the folder; a move clears it. Explorer's own paste, so
/// files from archives and other programs work, with its progress and its undo.
pub fn paste(folder: &Path) -> Result<()> {
    // SAFETY: COM on this thread; the structure outlives the call.
    unsafe {
        let at: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(folder), None)?;
        let inside: IShellFolder = at.BindToHandler(None, &BHID_SFObject)?;
        let menu: IContextMenu = inside.CreateViewObject(HWND::default())?;
        let how = CMINVOKECOMMANDINFO { cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32, lpVerb: s!("paste"), nShow: SW_SHOWNORMAL.0, fMask: SEE_MASK_NOASYNC, ..Default::default() };
        menu.InvokeCommand(&raw const how)
    }
}

/// Changes files the way Explorer does: it can be undone, and what goes away goes to the Recycle
/// Bin. Where there is none, Windows asks first.
fn change(what: impl FnOnce(&IFileOperation) -> Result<()>) -> Result<()> {
    // SAFETY: COM on this thread.
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        op.SetOperationFlags(FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOFX_ADDUNDORECORD | FOFX_RECYCLEONDELETE | FOF_NOCONFIRMMKDIR)?;
        what(&op)?;
        op.PerformOperations()?;
        if op.GetAnyOperationsAborted()?.as_bool() { Err(E_ABORT.into()) } else { Ok(()) }
    }
}

fn whole(path: &Path) -> Result<IShellItem> {
    // SAFETY: COM on this thread; the string outlives the call.
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path), None) }
}

pub fn recycle(paths: &[PathBuf]) -> Result<()> {
    change(|op| {
        for p in paths {
            // SAFETY: as above.
            unsafe { op.DeleteItem(&whole(p)?, None)? };
        }
        Ok(())
    })
}

/// Makes an empty file or a folder with a free name, and says where.
pub fn make(folder: &Path, name: &str, ext: &str) -> Result<PathBuf> {
    let path = free(folder, name, ext);
    let kind = if ext.is_empty() { FILE_ATTRIBUTE_DIRECTORY } else { FILE_ATTRIBUTE_NORMAL };
    let file = path.file_name().unwrap_or_default().to_os_string();
    // SAFETY: as above.
    change(|op| unsafe { op.NewItem(&whole(folder)?, kind.0, &HSTRING::from(file.as_os_str()), None, None) })?;
    if path.exists() { Ok(path) } else { Err(E_FAIL.into()) }
}

/// `name.ext`, or `name (2).ext` and on where that is taken.
pub fn free(folder: &Path, name: &str, ext: &str) -> PathBuf {
    let dot = if ext.is_empty() { String::new() } else { format!(".{ext}") };
    let first = folder.join(format!("{name}{dot}"));
    if !first.exists() {
        return first;
    }
    (2..).map(|n| folder.join(format!("{name} ({n}){dot}"))).find(|p| !p.exists()).unwrap_or(first)
}

/// A shortcut beside the file, or on the desktop for what is no file.
pub fn shortcut(folder: &Path, it: &Item, name: &str) -> Result<PathBuf> {
    let at = free(folder, name, "lnk");
    // SAFETY: COM on this thread; the list is freed, every string outlives its call.
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL)?;
        match &it.path {
            Some(p) => {
                l.SetPath(&HSTRING::from(p.as_path()))?;
                if let Some(dir) = p.parent() {
                    l.SetWorkingDirectory(&HSTRING::from(dir))?;
                }
            }
            None => {
                let mut id = std::ptr::null_mut();
                SHParseDisplayName(&HSTRING::from(it.parsing.as_str()), None, &raw mut id, 0, None)?;
                let done = l.SetIDList(id);
                CoTaskMemFree(Some(id.cast_const().cast()));
                done?;
            }
        }
        l.cast::<IPersistFile>()?.Save(&HSTRING::from(at.as_path()), true)?;
        let name = HSTRING::from(at.as_path());
        SHChangeNotify(SHCNE_CREATE, SHCNF_PATHW, Some(name.as_ptr().cast()), None);
    }
    Ok(at)
}

/// Opens it with a verb of Windows, or the usual one.
pub fn open(it: &Item, verb: Option<&str>) -> Result<()> {
    let (file, verb) = (HSTRING::from(it.parsing.as_str()), verb.map(HSTRING::from));
    let dir = it.path.as_deref().and_then(Path::parent).map(HSTRING::from);
    let ptr = |s: &Option<HSTRING>| s.as_ref().map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr()));
    let mut how = SHELLEXECUTEINFOW { cbSize: size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | if verb.is_some() { SEE_MASK_INVOKEIDLIST } else { 0 }, lpVerb: ptr(&verb), lpFile: PCWSTR(file.as_ptr()), lpDirectory: ptr(&dir), nShow: SW_SHOWNORMAL.0, ..Default::default() };
    // SAFETY: the structure and its strings outlive the call.
    unsafe { ShellExecuteExW(&raw mut how) }
}

/// A program that opens such files.
#[derive(Clone)]
pub struct With {
    pub name: String,
    by: IAssocHandler,
}

/// The programs Windows recommends for this kind of file.
pub fn programs(file: &Path) -> Vec<With> {
    let Some(ext) = file.extension() else { return vec![] };
    let ext = HSTRING::from(format!(".{}", ext.to_string_lossy()));
    let mut all: Vec<With> = vec![];
    // SAFETY: COM on this thread; the strings are freed.
    unsafe {
        let Ok(list) = SHAssocEnumHandlers(&ext, ASSOC_FILTER_RECOMMENDED) else { return all };
        let mut next = [None];
        while list.Next(&mut next, None).is_ok() {
            let Some(by) = next[0].take() else { break };
            let name = by.GetUIName().map(taken).unwrap_or_default();
            if !name.is_empty() && !all.iter().any(|w| w.name == name) {
                all.push(With { name, by });
            }
            if all.len() == 12 {
                break;
            }
        }
    }
    all
}

impl With {
    pub fn open(&self, files: &IDataObject) -> Result<()> {
        // SAFETY: COM on this thread.
        unsafe { self.by.Invoke(files) }
    }
}

/// Reads the real desktop and changes nothing on it: whether it is reached, whether its list and
/// its view agree on every icon, and how long a look takes. No names are written.
#[cfg(feature = "proba")]
pub fn trial_read(out: &str) {
    // SAFETY: COM on this thread.
    let _ = unsafe { windows::Win32::System::Ole::OleInitialize(None) };
    let start = std::time::Instant::now();
    let said = (|| {
        let p = Place::desktop()?;
        let reached = start.elapsed();
        let shown = p.shown()?;
        let read = start.elapsed();
        // SAFETY: as in `hit`.
        let (n, same, found) = unsafe {
            let n = p.icons.ItemCount(SVGIO_ALLVIEW)?;
            let mut raw = std::ptr::null_mut();
            AccessibleObjectFromWindow(desk::child(p.window, w!("SysListView32")).unwrap_or_default(), OBJID_CLIENT.0 as u32, &IAccessible::IID, &raw mut raw)?;
            let acc = IAccessible::from_raw(raw);
            let same = (0..n).filter(|&i| acc.get_accName(&number(i + 1)).is_ok_and(|a| p.name(i).is_ok_and(|b| a == b.as_str()))).count();
            let found = (0..n).filter(|&i| {
                let (mut x, mut y, mut a, mut b) = (0, 0, 0, 0);
                acc.accLocation(&raw mut x, &raw mut y, &raw mut a, &raw mut b, &number(i + 1)).is_ok() && p.hit(x + a / 2, y + b / 3) == Ok(Some(i))
            });
            (n, same, found.count())
        };
        Ok::<_, windows::core::Error>(format!("reached in {reached:?}, read in {read:?}\n{shown:?}\nicons {n}, same name {same}, found under their point {found}\nfolder there {}\nview {}\n", p.folder.is_dir(), Some(p.window) == desk::view()))
    })();
    let _ = std::fs::write(out, said.unwrap_or_else(|e| e.to_string()));
}

/// Text on the clipboard.
pub fn copy_text(text: &str) -> Result<()> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Ole::CF_UNICODETEXT;
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    // SAFETY: the memory is as long as the text, and Windows' once it is on the clipboard.
    unsafe {
        let mut open = OpenClipboard(None);
        for _ in 0..10 {
            if open.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            open = OpenClipboard(None);
        }
        open?;
        let done = (|| {
            EmptyClipboard()?;
            let m = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)?;
            std::ptr::copy_nonoverlapping(wide.as_ptr(), GlobalLock(m).cast(), wide.len());
            let _ = GlobalUnlock(m);
            SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(m.0))).inspect_err(|_| drop(GlobalFree(Some(m)))).map(drop)
        })();
        let _ = CloseClipboard();
        done
    }
}

/// The paths as text, one on a line; the ones with a space inside quotes, ready for a terminal.
pub fn as_text(paths: &[PathBuf]) -> String {
    paths.iter().map(|p| p.to_string_lossy()).map(|p| if p.contains(' ') { format!("\"{p}\"") } else { p.into_owned() }).collect::<Vec<_>>().join("\r\n")
}

#[cfg(test)]
mod trial;

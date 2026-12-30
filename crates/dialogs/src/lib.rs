//! Windows gives programs its window for opening and saving files through two COM classes. This
//! library stands in for them: it makes the real one, passes on everything it is told, and when it
//! is time to show it, asks `alege.exe` (`crates/pick`), next to it, to show ours instead.
//!
//! Whatever ours cannot do goes to the real one: controls of the program's own, kinds that are not
//! plain endings, things that are not files. So does everything else that goes wrong before our
//! window is on the screen. Nothing here may panic: it runs inside other programs.

mod ask;

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_NORMAL, WIN32_FIND_DATAW};
use windows::Win32::System::Com::{BIND_OPTS, CoTaskMemFree, CreateBindCtx, IClassFactory, IClassFactory_Impl, STGM_CREATE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::Ole::{IOleWindow, IOleWindow_Impl};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyDescriptionList, IPropertyStore};
use windows::Win32::UI::Shell::*;
use windows::core::{BOOL, IUnknownImpl, GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, PWSTR, Ref, Result, implement, s, w};

use ask::{Answer, Request};

/// What the program told, kept for our window.
struct Mine {
    theirs: IFileDialog,
    saving: bool,
    title: RefCell<Option<String>>,
    button: RefCell<Option<String>>,
    /// `*.png;*.jpg` and the name.
    kinds: RefCell<Vec<(String, String)>>,
    /// From 1, as Windows counts.
    kind: Cell<u32>,
    name: RefCell<Option<String>>,
    folder: RefCell<Option<String>>,
    /// Where to begin when nothing was chosen before.
    default: RefCell<Option<String>>,
    ending: RefCell<Option<String>>,
    /// Something ours has no place for was asked.
    only_theirs: Cell<bool>,
    events: RefCell<Vec<(u32, IFileDialogEvents)>>,
    answer: RefCell<Option<Vec<String>>>,
    closed: Cell<Option<HRESULT>>,
    owner: Cell<HWND>,
}

/// SAFETY: for texts a program passes to a COM method: null, or ends with a zero.
fn text(p: PCWSTR) -> Option<String> {
    if p.is_null() { None } else { unsafe { p.to_string() }.ok() }
}

/// Where a thing of the shell is on the disk.
fn path_of(item: &IShellItem) -> Option<String> {
    unsafe {
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let text = p.to_string().ok();
        CoTaskMemFree(Some(p.0.cast()));
        text
    }
}

fn item(path: &str) -> Result<IShellItem> {
    unsafe { SHCreateItemFromParsingName(&HSTRING::from(path), None) }
}

fn items(paths: &[String]) -> Result<IShellItemArray> {
    let mut lists = Vec::with_capacity(paths.len());
    let mut failed = None;
    for p in paths {
        match item(p).and_then(|i| unsafe { SHGetIDListFromObject(&i) }) {
            Ok(l) => lists.push(l),
            Err(e) => failed = Some(e),
        }
    }
    let consts: Vec<_> = lists.iter().map(|l| l.cast_const()).collect();
    let all = match failed {
        Some(e) => Err(e),
        None => unsafe { SHCreateShellItemArrayFromIDLists(&consts) },
    };
    for l in lists {
        unsafe { CoTaskMemFree(Some(l.cast())) };
    }
    all
}

impl Mine {
    fn new(theirs: IFileDialog, saving: bool) -> Self {
        Self {
            theirs,
            saving,
            title: RefCell::default(),
            button: RefCell::default(),
            kinds: RefCell::default(),
            kind: Cell::new(1),
            name: RefCell::default(),
            folder: RefCell::default(),
            default: RefCell::default(),
            ending: RefCell::default(),
            only_theirs: Cell::new(false),
            events: RefCell::default(),
            answer: RefCell::default(),
            closed: Cell::new(None),
            owner: Cell::default(),
        }
    }

    /// The program puts controls of its own in the window.
    fn extra(&self) -> Result<IFileDialogCustomize> {
        self.only_theirs.set(true);
        self.theirs.cast()
    }

    fn first(&self) -> Option<String> {
        self.answer.borrow().as_ref().and_then(|a| a.first().cloned())
    }

    /// `None`: only Windows' window can do this.
    fn request(&self) -> Option<Request> {
        let options = unsafe { self.theirs.GetOptions() }.ok()?;
        if self.only_theirs.get() || options.contains(FOS_ALLNONSTORAGEITEMS) {
            return None;
        }
        Request {
            saving: self.saving,
            many: options.contains(FOS_ALLOWMULTISELECT),
            folders: options.contains(FOS_PICKFOLDERS),
            title: self.title.borrow().clone(),
            button: self.button.borrow().clone(),
            name: self.name.borrow().clone(),
            folder: self.folder.borrow().clone(),
            default: self.default.borrow().clone(),
            ending: self.ending.borrow().clone(),
            kinds: vec![],
            kind: self.kind.get().saturating_sub(1),
        }
        .with_kinds(&self.kinds.borrow())
    }

    fn show(&self, me: &IFileDialog, owner: HWND) -> Result<()> {
        self.answer.replace(None);
        self.closed.set(None);
        self.owner.set(owner);
        loop {
            let Some(r) = self.request() else { return unsafe { self.theirs.Show(Some(owner)) } };
            match ask::ask(&r, owner, &|| self.closed.get().is_some()) {
                Answer::Theirs => return unsafe { self.theirs.Show(Some(owner)) },
                Answer::GaveUp => return Err(self.closed.get().unwrap_or(HRESULT::from_win32(ERROR_CANCELLED.0)).into()),
                Answer::Chosen(paths, kind) => {
                    self.kind.set(kind + 1);
                    if let Some(d) = paths.first().and_then(|p| std::path::Path::new(p).parent()) {
                        self.folder.replace(Some(d.to_string_lossy().into_owned()));
                    }
                    self.answer.replace(Some(paths));
                    if self.agreed(me) {
                        // The program may have closed it from there, with an answer of its own.
                        return self.closed.get().map_or(Ok(()), |hr| hr.ok());
                    }
                    self.answer.replace(None);
                }
            }
        }
    }

    /// Programs may look at what was chosen and ask for something else.
    fn agreed(&self, me: &IFileDialog) -> bool {
        let events: Vec<_> = self.events.borrow().iter().map(|e| e.1.clone()).collect();
        // SAFETY: called as COM calls it; the answer that says no is not an error, so the usual
        // way of calling would lose it.
        events.iter().all(|e| unsafe { (Interface::vtable(e).OnFileOk)(e.as_raw(), me.as_raw()) } != S_FALSE)
    }
}

/// The same for opening and for saving.
macro_rules! dialog {
    ($class:ident, $asked:ident) => {
        impl IModalWindow_Impl for $class {
            fn Show(&self, owner: HWND) -> Result<()> {
                let me: IFileDialog = self.to_interface::<$asked>().cast()?;
                self.mine.show(&me, owner)
            }
        }

        impl IFileDialog_Impl for $class {
            fn SetFileTypes(&self, n: u32, kinds: *const COMDLG_FILTERSPEC) -> Result<()> {
                if n == 0 || kinds.is_null() {
                    return Err(E_INVALIDARG.into());
                }
                let kinds = unsafe { std::slice::from_raw_parts(kinds, n as usize) };
                unsafe { self.mine.theirs.SetFileTypes(kinds) }?;
                self.mine.kinds.replace(kinds.iter().map(|k| (text(k.pszSpec).unwrap_or_default(), text(k.pszName).unwrap_or_default())).collect());
                Ok(())
            }
            fn SetFileTypeIndex(&self, i: u32) -> Result<()> {
                self.mine.kind.set(i);
                unsafe { self.mine.theirs.SetFileTypeIndex(i) }
            }
            fn GetFileTypeIndex(&self) -> Result<u32> {
                if self.mine.answer.borrow().is_some() { Ok(self.mine.kind.get()) } else { unsafe { self.mine.theirs.GetFileTypeIndex() } }
            }
            fn Advise(&self, events: Ref<IFileDialogEvents>) -> Result<u32> {
                let cookie = unsafe { self.mine.theirs.Advise(events.as_ref()) }?;
                if let Some(e) = events.as_ref() {
                    self.mine.events.borrow_mut().push((cookie, e.clone()));
                }
                Ok(cookie)
            }
            fn Unadvise(&self, cookie: u32) -> Result<()> {
                let gone = {
                    let mut all = self.mine.events.borrow_mut();
                    all.iter().position(|e| e.0 == cookie).map(|i| all.remove(i))
                };
                // Let go of only now: it may call back here.
                drop(gone);
                unsafe { self.mine.theirs.Unadvise(cookie) }
            }
            fn SetDefaultFolder(&self, item: Ref<IShellItem>) -> Result<()> {
                self.mine.default.replace(item.as_ref().and_then(path_of));
                unsafe { self.mine.theirs.SetDefaultFolder(item.as_ref()) }
            }
            fn SetFolder(&self, item: Ref<IShellItem>) -> Result<()> {
                self.mine.folder.replace(item.as_ref().and_then(path_of));
                unsafe { self.mine.theirs.SetFolder(item.as_ref()) }
            }
            fn GetFolder(&self) -> Result<IShellItem> {
                match self.mine.first().as_deref().and_then(|p| std::path::Path::new(p).parent()) {
                    Some(d) => item(&d.to_string_lossy()),
                    None => unsafe { self.mine.theirs.GetFolder() },
                }
            }
            fn GetCurrentSelection(&self) -> Result<IShellItem> {
                match self.mine.first() {
                    Some(p) => item(&p),
                    None => unsafe { self.mine.theirs.GetCurrentSelection() },
                }
            }
            fn SetFileName(&self, name: &PCWSTR) -> Result<()> {
                self.mine.name.replace(text(*name));
                unsafe { self.mine.theirs.SetFileName(*name) }
            }
            fn GetFileName(&self) -> Result<PWSTR> {
                if let Some(n) = self.mine.first().as_deref().and_then(|p| std::path::Path::new(p).file_name()) {
                    unsafe { self.mine.theirs.SetFileName(&HSTRING::from(n)) }?;
                }
                unsafe { self.mine.theirs.GetFileName() }
            }
            fn SetTitle(&self, title: &PCWSTR) -> Result<()> {
                self.mine.title.replace(text(*title));
                unsafe { self.mine.theirs.SetTitle(*title) }
            }
            fn SetOkButtonLabel(&self, label: &PCWSTR) -> Result<()> {
                self.mine.button.replace(text(*label));
                unsafe { self.mine.theirs.SetOkButtonLabel(*label) }
            }
            fn GetResult(&self) -> Result<IShellItem> {
                match self.mine.first() {
                    Some(p) => item(&p).or_else(|_| fresh(&p)),
                    None => unsafe { self.mine.theirs.GetResult() },
                }
            }
            fn AddPlace(&self, item: Ref<IShellItem>, at: FDAP) -> Result<()> {
                unsafe { self.mine.theirs.AddPlace(item.as_ref(), at) }
            }
            fn SetDefaultExtension(&self, ending: &PCWSTR) -> Result<()> {
                self.mine.ending.replace(text(*ending));
                unsafe { self.mine.theirs.SetDefaultExtension(*ending) }
            }
            fn Close(&self, hr: HRESULT) -> Result<()> {
                self.mine.closed.set(Some(hr));
                // Theirs may not be on the screen, and then has nothing to close.
                let _ = unsafe { self.mine.theirs.Close(hr) };
                Ok(())
            }
            fn SetFilter(&self, filter: Ref<IShellItemFilter>) -> Result<()> {
                self.mine.only_theirs.set(true);
                unsafe { self.mine.theirs.SetFilter(filter.as_ref()) }
            }
            fn SetOptions(&self, fos: FILEOPENDIALOGOPTIONS) -> Result<()> {
                unsafe { self.mine.theirs.SetOptions(fos) }
            }
            fn GetOptions(&self) -> Result<FILEOPENDIALOGOPTIONS> {
                unsafe { self.mine.theirs.GetOptions() }
            }
            fn SetFileNameLabel(&self, pszlabel: &PCWSTR) -> Result<()> {
                unsafe { self.mine.theirs.SetFileNameLabel(*pszlabel) }
            }
            fn SetClientGuid(&self, guid: *const GUID) -> Result<()> {
                unsafe { self.mine.theirs.SetClientGuid(guid) }
            }
            fn ClearClientData(&self) -> Result<()> {
                unsafe { self.mine.theirs.ClearClientData() }
            }
        }

        impl IOleWindow_Impl for $class {
            /// WPF asks which window this is as soon as something is chosen, and puts its messages
            /// over it. Ours is another program's and is gone by then: the one that asked will do.
            fn GetWindow(&self) -> Result<HWND> {
                match self.mine.answer.borrow().is_some() {
                    true => Ok(self.mine.owner.get()),
                    false => unsafe { self.mine.theirs.cast::<IOleWindow>()?.GetWindow() },
                }
            }
            fn ContextSensitiveHelp(&self, _: BOOL) -> Result<()> {
                Err(E_NOTIMPL.into())
            }
        }

        impl IFileDialogCustomize_Impl for $class {
            fn EnableOpenDropDown(&self, dwidctl: u32) -> Result<()> {
                unsafe { self.mine.extra()?.EnableOpenDropDown(dwidctl) }
            }
            fn AddMenu(&self, dwidctl: u32, pszlabel: &PCWSTR) -> Result<()> {
                unsafe { self.mine.extra()?.AddMenu(dwidctl, *pszlabel) }
            }
            fn AddPushButton(&self, dwidctl: u32, pszlabel: &PCWSTR) -> Result<()> {
                unsafe { self.mine.extra()?.AddPushButton(dwidctl, *pszlabel) }
            }
            fn AddComboBox(&self, dwidctl: u32) -> Result<()> {
                unsafe { self.mine.extra()?.AddComboBox(dwidctl) }
            }
            fn AddRadioButtonList(&self, dwidctl: u32) -> Result<()> {
                unsafe { self.mine.extra()?.AddRadioButtonList(dwidctl) }
            }
            fn AddCheckButton(&self, dwidctl: u32, pszlabel: &PCWSTR, bchecked: BOOL) -> Result<()> {
                unsafe { self.mine.extra()?.AddCheckButton(dwidctl, *pszlabel, bchecked.as_bool()) }
            }
            fn AddEditBox(&self, dwidctl: u32, psztext: &PCWSTR) -> Result<()> {
                unsafe { self.mine.extra()?.AddEditBox(dwidctl, *psztext) }
            }
            fn AddSeparator(&self, dwidctl: u32) -> Result<()> {
                unsafe { self.mine.extra()?.AddSeparator(dwidctl) }
            }
            fn AddText(&self, dwidctl: u32, psztext: &PCWSTR) -> Result<()> {
                unsafe { self.mine.extra()?.AddText(dwidctl, *psztext) }
            }
            fn SetControlLabel(&self, dwidctl: u32, pszlabel: &PCWSTR) -> Result<()> {
                unsafe { self.mine.extra()?.SetControlLabel(dwidctl, *pszlabel) }
            }
            fn GetControlState(&self, dwidctl: u32) -> Result<CDCONTROLSTATEF> {
                unsafe { self.mine.extra()?.GetControlState(dwidctl) }
            }
            fn SetControlState(&self, dwidctl: u32, dwstate: CDCONTROLSTATEF) -> Result<()> {
                unsafe { self.mine.extra()?.SetControlState(dwidctl, dwstate) }
            }
            fn GetEditBoxText(&self, dwidctl: u32) -> Result<*mut u16> {
                unsafe { self.mine.extra()?.GetEditBoxText(dwidctl) }
            }
            fn SetEditBoxText(&self, dwidctl: u32, psztext: &PCWSTR) -> Result<()> {
                unsafe { self.mine.extra()?.SetEditBoxText(dwidctl, *psztext) }
            }
            fn GetCheckButtonState(&self, dwidctl: u32) -> Result<BOOL> {
                unsafe { self.mine.extra()?.GetCheckButtonState(dwidctl) }
            }
            fn SetCheckButtonState(&self, dwidctl: u32, bchecked: BOOL) -> Result<()> {
                unsafe { self.mine.extra()?.SetCheckButtonState(dwidctl, bchecked.as_bool()) }
            }
            fn AddControlItem(&self, dwidctl: u32, dwiditem: u32, pszlabel: &PCWSTR) -> Result<()> {
                unsafe { self.mine.extra()?.AddControlItem(dwidctl, dwiditem, *pszlabel) }
            }
            fn RemoveControlItem(&self, dwidctl: u32, dwiditem: u32) -> Result<()> {
                unsafe { self.mine.extra()?.RemoveControlItem(dwidctl, dwiditem) }
            }
            fn RemoveAllControlItems(&self, dwidctl: u32) -> Result<()> {
                unsafe { self.mine.extra()?.RemoveAllControlItems(dwidctl) }
            }
            fn GetControlItemState(&self, dwidctl: u32, dwiditem: u32) -> Result<CDCONTROLSTATEF> {
                unsafe { self.mine.extra()?.GetControlItemState(dwidctl, dwiditem) }
            }
            fn SetControlItemState(&self, dwidctl: u32, dwiditem: u32, dwstate: CDCONTROLSTATEF) -> Result<()> {
                unsafe { self.mine.extra()?.SetControlItemState(dwidctl, dwiditem, dwstate) }
            }
            fn GetSelectedControlItem(&self, dwidctl: u32) -> Result<u32> {
                unsafe { self.mine.extra()?.GetSelectedControlItem(dwidctl) }
            }
            fn SetSelectedControlItem(&self, dwidctl: u32, dwiditem: u32) -> Result<()> {
                unsafe { self.mine.extra()?.SetSelectedControlItem(dwidctl, dwiditem) }
            }
            fn StartVisualGroup(&self, dwidctl: u32, pszlabel: &PCWSTR) -> Result<()> {
                unsafe { self.mine.extra()?.StartVisualGroup(dwidctl, *pszlabel) }
            }
            fn EndVisualGroup(&self) -> Result<()> {
                unsafe { self.mine.extra()?.EndVisualGroup() }
            }
            fn MakeProminent(&self, dwidctl: u32) -> Result<()> {
                unsafe { self.mine.extra()?.MakeProminent(dwidctl) }
            }
            fn SetControlItemText(&self, dwidctl: u32, dwiditem: u32, pszlabel: &PCWSTR) -> Result<()> {
                unsafe { self.mine.extra()?.SetControlItemText(dwidctl, dwiditem, *pszlabel) }
            }
        }
    };
}

/// Tells the shell what a file is without its looking on the disk.
#[implement(IFileSystemBindData)]
struct Told;

impl IFileSystemBindData_Impl for Told_Impl {
    fn SetFindData(&self, _: *const WIN32_FIND_DATAW) -> Result<()> {
        Ok(())
    }
    fn GetFindData(&self, out: *mut WIN32_FIND_DATAW) -> Result<()> {
        if out.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *out = WIN32_FIND_DATAW { dwFileAttributes: FILE_ATTRIBUTE_NORMAL.0, ..Default::default() } };
        Ok(())
    }
}

/// A file that is about to be saved, which is not there yet.
fn fresh(path: &str) -> Result<IShellItem> {
    let told: IFileSystemBindData = Told.into();
    unsafe {
        let with = CreateBindCtx(0)?;
        with.SetBindOptions(&BIND_OPTS { cbStruct: size_of::<BIND_OPTS>() as u32, grfMode: STGM_CREATE.0, ..Default::default() })?;
        with.RegisterObjectParam(w!("File System Bind Data"), &told)?;
        SHCreateItemFromParsingName(&HSTRING::from(path), &with)
    }
}

#[implement(IFileOpenDialog, IFileDialogCustomize, IOleWindow, Agile = false)]
struct Open {
    real: IFileOpenDialog,
    mine: Mine,
}
dialog!(Open_Impl, IFileOpenDialog);

impl IFileOpenDialog_Impl for Open_Impl {
    fn GetResults(&self) -> Result<IShellItemArray> {
        let chosen = self.mine.answer.borrow().clone();
        match chosen {
            Some(a) => items(&a),
            None => unsafe { self.real.GetResults() },
        }
    }
    fn GetSelectedItems(&self) -> Result<IShellItemArray> {
        let chosen = self.mine.answer.borrow().clone();
        match chosen {
            Some(a) => items(&a),
            None => unsafe { self.real.GetSelectedItems() },
        }
    }
}

#[implement(IFileSaveDialog, IFileDialogCustomize, IOleWindow, Agile = false)]
struct Save {
    real: IFileSaveDialog,
    mine: Mine,
}
dialog!(Save_Impl, IFileSaveDialog);

impl IFileSaveDialog_Impl for Save_Impl {
    fn SetSaveAsItem(&self, item: Ref<IShellItem>) -> Result<()> {
        // A whole path for a name: the folder and the name are taken from it.
        self.mine.name.replace(item.as_ref().and_then(path_of));
        unsafe { self.real.SetSaveAsItem(item.as_ref()) }
    }
    fn SetProperties(&self, pstore: Ref<IPropertyStore>) -> Result<()> {
        unsafe { self.real.SetProperties(pstore.as_ref()) }
    }
    fn SetCollectedProperties(&self, plist: Ref<IPropertyDescriptionList>, fappenddefault: BOOL) -> Result<()> {
        unsafe { self.real.SetCollectedProperties(plist.as_ref(), fappenddefault.as_bool()) }
    }
    fn GetProperties(&self) -> Result<IPropertyStore> {
        unsafe { self.real.GetProperties() }
    }
    fn ApplyProperties(&self, psi: Ref<IShellItem>, pstore: Ref<IPropertyStore>, hwnd: HWND, psink: Ref<IFileOperationProgressSink>) -> Result<()> {
        unsafe { self.real.ApplyProperties(psi.as_ref(), pstore.as_ref(), hwnd, psink.as_ref()) }
    }
}

// How COM gets them.

const OPEN: GUID = FileOpenDialog;
const SAVE: GUID = FileSaveDialog;

/// The class as Windows has it, straight from its library: asking COM for it would lead back here.
fn theirs(class: &GUID) -> Result<IClassFactory> {
    type Get = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
    unsafe {
        let library = LoadLibraryExW(w!("comdlg32.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
        let get = GetProcAddress(library, s!("DllGetClassObject")).ok_or(CLASS_E_CLASSNOTAVAILABLE)?;
        let get: Get = std::mem::transmute(get);
        let mut out = std::ptr::null_mut();
        get(class, &IClassFactory::IID, &mut out).ok()?;
        Ok(IClassFactory::from_raw(out))
    }
}

#[implement(IClassFactory)]
struct Factory {
    class: GUID,
}

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, iid: *const GUID, out: *mut *mut c_void) -> Result<()> {
        if out.is_null() || iid.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { *out = std::ptr::null_mut() };
        if outer.as_ref().is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let factory = theirs(&self.class)?;
        let one: IUnknown = if self.class == SAVE {
            let real: IFileSaveDialog = unsafe { factory.CreateInstance(None) }?;
            Save { mine: Mine::new(real.cast()?, true), real }.into()
        } else {
            let real: IFileOpenDialog = unsafe { factory.CreateInstance(None) }?;
            Open { mine: Mine::new(real.cast()?, false), real }.into()
        };
        unsafe { one.query(iid, out).ok() }
    }
    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

/// # Safety
/// Called by COM.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(class: *const GUID, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    if class.is_null() || iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    unsafe {
        *out = std::ptr::null_mut();
        if ![OPEN, SAVE].contains(&*class) {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        let factory: IClassFactory = Factory { class: *class }.into();
        factory.query(iid, out)
    }
}

/// Never: a window of ours may still be waited for on a thread.
#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}

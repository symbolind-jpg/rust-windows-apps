//! Asks as another program would, with the library loaded by hand: nothing is registered.
//!
//! `asks <fereastra.dll> open|many|save|folder|no|theirs [folder]`

use std::cell::Cell;
use std::ffi::c_void;

use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Says no to what is chosen first.
#[implement(IFileDialogEvents)]
struct Watch(Cell<u32>, bool);

impl IFileDialogEvents_Impl for Watch_Impl {
    fn OnFileOk(&self, d: Ref<IFileDialog>) -> Result<()> {
        self.0.set(self.0.get() + 1);
        let what = unsafe { d.ok()?.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?.to_string() }.unwrap_or_default();
        println!("agree? {what}");
        if self.1 && self.0.get() == 1 { Err(S_FALSE.into()) } else { Ok(()) }
    }
    fn OnFolderChanging(&self, _: Ref<IFileDialog>, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }
    fn OnFolderChange(&self, _: Ref<IFileDialog>) -> Result<()> {
        Ok(())
    }
    fn OnSelectionChange(&self, _: Ref<IFileDialog>) -> Result<()> {
        Ok(())
    }
    fn OnShareViolation(&self, _: Ref<IFileDialog>, _: Ref<IShellItem>) -> Result<FDE_SHAREVIOLATION_RESPONSE> {
        Ok(FDESVR_DEFAULT)
    }
    fn OnTypeChange(&self, _: Ref<IFileDialog>) -> Result<()> {
        Ok(())
    }
    fn OnOverwrite(&self, _: Ref<IFileDialog>, _: Ref<IShellItem>) -> Result<FDE_OVERWRITE_RESPONSE> {
        Ok(FDEOR_DEFAULT)
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let (dll, what, folder) = (args.next().unwrap(), args.next().unwrap(), args.next());
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let library = LoadLibraryW(&HSTRING::from(dll))?;
        type Get = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
        let get: Get = std::mem::transmute(GetProcAddress(library, s!("DllGetClassObject")).unwrap());
        let class = if what == "save" { FileSaveDialog } else { FileOpenDialog };
        let mut out = std::ptr::null_mut();
        get(&class, &IClassFactory::IID, &mut out).ok()?;
        let factory = IClassFactory::from_raw(out);
        let owner = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("Another program"), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 300, 200, 700, 500, None, None, None, None)?;
        let d: IFileDialog = factory.CreateInstance(None)?;
        assert!(d.cast::<IFileDialogCustomize>().is_ok());
        d.SetTitle(w!("Choose & attach"))?;
        let kinds = [COMDLG_FILTERSPEC { pszName: w!("Text (*.txt)"), pszSpec: w!("*.txt") }, COMDLG_FILTERSPEC { pszName: w!("All files"), pszSpec: w!("*.*") }];
        match &*what {
            "folder" => d.SetOptions(d.GetOptions()? | FOS_PICKFOLDERS)?,
            "many" => d.SetOptions(d.GetOptions()? | FOS_ALLOWMULTISELECT)?,
            "theirs" => d.cast::<IFileDialogCustomize>()?.AddCheckButton(1, w!("Read only"), false)?,
            _ => {}
        }
        if what != "folder" {
            d.SetFileTypes(&kinds)?;
        }
        if what == "save" {
            d.SetFileName(w!("report.txt"))?;
            d.SetDefaultExtension(w!("txt"))?;
        }
        if let Some(f) = folder {
            d.SetFolder(&SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(f), None)?)?;
        }
        let watch: IFileDialogEvents = Watch(Cell::new(0), what == "no").into();
        let cookie = d.Advise(&watch)?;
        let shown = d.Show(Some(owner));
        println!("show: {shown:?}");
        println!("owner on: {}, in front: {}", windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(owner).as_bool(), GetForegroundWindow() == owner);
        if shown.is_ok() {
            println!("result: {}", d.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?.to_string().unwrap());
            println!("name: {}", d.GetFileName()?.to_string().unwrap());
            println!("folder: {}", d.GetFolder()?.GetDisplayName(SIGDN_FILESYSPATH)?.to_string().unwrap());
            println!("kind: {}", d.GetFileTypeIndex().unwrap_or(0));
            if let Ok(o) = d.cast::<IFileOpenDialog>() {
                let all = o.GetResults()?;
                for i in 0..all.GetCount()? {
                    println!("one: {}", all.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?.to_string().unwrap());
                }
            }
        }
        d.Unadvise(cookie)?;
        let _ = DestroyWindow(owner);
    }
    Ok(())
}

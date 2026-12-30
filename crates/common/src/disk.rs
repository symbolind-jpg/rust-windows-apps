//! Changing files without losing any.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::E_ABORT;
use windows::Win32::Storage::FileSystem::{REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_WANTNUKEWARNING, FOFX_RECYCLEONDELETE, FOF_NOERRORUI, FOF_SILENT, FILEOPERATION_FLAGS, FileOperation, IFileOperation, IShellItem, SHCreateItemFromParsingName};
use windows::core::{HSTRING, Result};

/// Gives a file new contents in one step: a power cut leaves the old or the new, never half.
pub fn replace(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if !path.exists() {
        return std::fs::write(path, contents);
    }
    let mut aside = path.as_os_str().to_owned();
    aside.push(format!(".{}.tmp", std::process::id()));
    let aside = Path::new(&aside);
    std::fs::write(aside, contents)?;
    // SAFETY: both strings outlive the call.
    let done = unsafe { ReplaceFileW(&HSTRING::from(path), &HSTRING::from(aside), None, REPLACEFILE_IGNORE_MERGE_ERRORS, None, None) };
    if let Err(e) = done {
        let _ = std::fs::remove_file(aside);
        return Err(std::io::Error::other(e));
    }
    Ok(())
}

/// Moves a file to the Recycle Bin. Where there is none (some sticks and network folders)
/// Windows asks before it deletes for good.
pub fn recycle(path: &Path) -> Result<()> {
    recycle_with(path, FILEOPERATION_FLAGS(0))
}

/// The same with nothing on the screen when it cannot be done, such as a file in use.
pub fn recycle_quietly(path: &Path) -> Result<()> {
    recycle_with(path, FOF_NOERRORUI | FOF_SILENT)
}

fn recycle_with(path: &Path, more: FILEOPERATION_FLAGS) -> Result<()> {
    // SAFETY: COM is started and ended on this thread, which is made for this.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let done = (|| {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            op.SetOperationFlags(FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOFX_RECYCLEONDELETE | more)?;
            let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
            op.DeleteItem(&item, None)?;
            op.PerformOperations()?;
            if op.GetAnyOperationsAborted()?.as_bool() { Err(E_ABORT.into()) } else { Ok(()) }
        })();
        CoUninitialize();
        done
    }
}

fn known(id: &windows::core::GUID, or: &str) -> PathBuf {
    // SAFETY: the string is ours once returned, and freed after it is copied.
    let found = unsafe {
        SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok().and_then(|p| {
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0.cast()));
            s
        })
    };
    found.map_or_else(|| PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(or), PathBuf::from)
}

/// A folder of ours: the one already there, whichever language it was named in, or a new name.
pub fn ours(dir: &Path, ro: &'static str) -> PathBuf {
    [ro, crate::lang::english(ro)].into_iter().map(|n| dir.join(n)).find(|p| p.is_dir()).unwrap_or_else(|| dir.join(crate::t(ro)))
}

/// The user's folders, wherever they moved them.
pub fn pictures() -> PathBuf {
    known(&FOLDERID_Pictures, "Pictures")
}
pub fn videos() -> PathBuf {
    known(&FOLDERID_Videos, "Videos")
}
pub fn documents() -> PathBuf {
    known(&FOLDERID_Documents, "Documents")
}
pub fn desktop() -> PathBuf {
    known(&FOLDERID_Desktop, "Desktop")
}
pub fn downloads() -> PathBuf {
    known(&FOLDERID_Downloads, "Downloads")
}
pub fn music() -> PathBuf {
    known(&FOLDERID_Music, "Music")
}

/// `name.ext` in the folder, or the next free number of it.
pub fn free(dir: &Path, name: &str, ext: &str) -> PathBuf {
    (1..).map(|i| dir.join(if i == 1 { format!("{name}.{ext}") } else { format!("{name} ({i}).{ext}") })).find(|p| !p.exists()).unwrap_or_default()
}

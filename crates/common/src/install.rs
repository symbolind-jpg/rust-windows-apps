//! `--instaleaza`: copies the program to its place, puts it in Start and tells Windows which files
//! it can open. `--dezinstaleaza` takes those away and shows the folder that is left to delete.

use std::path::{Path, PathBuf};

use smooth_platform::util::{reg_set_text, reveal};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteKeyValueW, RegDeleteTreeW};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, SetCurrentProcessExplicitAppUserModelID, ShellLink};
use windows::core::{HSTRING, Interface, Result};

/// The files a program opens.
#[derive(Clone, Copy)]
pub struct Opens {
    /// What Windows calls such a file.
    pub kind: &'static str,
    /// Without the dot.
    pub extensions: &'static [&'static str],
}

#[derive(Clone, Copy)]
pub struct Program {
    /// The name Windows and the taskbar know the program by.
    pub id: &'static str,
    pub title: &'static str,
    /// What it is, in a plain word: in Start it stands after the name, so a search finds it.
    pub word: &'static str,
    /// The name it had before, whose entries go away.
    pub was: Option<&'static str>,
    pub folder: &'static str,
    pub file: &'static str,
    pub about: &'static str,
    pub opens: Option<Opens>,
}

const REGISTERED: &str = r"Software\RegisteredApplications";

/// Copies over a program that may be open: the open one keeps running from its old file, set aside.
fn put(from: &Path, to: &Path) -> std::io::Result<u64> {
    let aside = to.with_extension("vechi");
    let _ = std::fs::remove_file(&aside);
    std::fs::copy(from, to).or_else(|_| {
        std::fs::rename(to, &aside)?;
        std::fs::copy(from, to)
    })
}

impl Program {
    /// Does what `--instaleaza` and `--dezinstaleaza` ask. `false`: a normal start; its windows
    /// then belong to the entry in Start, so the taskbar shows one button.
    pub fn started_for_setup(&self) -> bool {
        match std::env::args().nth(1).as_deref() {
            Some("--instaleaza") => std::process::exit(i32::from(!self.install())),
            Some("--dezinstaleaza") => {
                self.uninstall();
                true
            }
            _ => {
                // SAFETY: the string outlives the call.
                let _ = unsafe { SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(self.id)) };
                false
            }
        }
    }

    fn exe(&self) -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs").join(self.folder).join(self.file))
    }

    fn shortcut(&self) -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("APPDATA")?).join(r"Microsoft\Windows\Start Menu\Programs").join(format!("{} - {}.lnk", self.title, self.word)))
    }

    /// Takes away what was put under the old name.
    fn forget_old(&self, at: &Path) {
        let Some(was) = self.was else { return };
        let _ = std::fs::remove_file(at.with_file_name(format!("{was}.lnk")));
        // SAFETY: one value this program wrote, by its full name.
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(REGISTERED), &HSTRING::from(was)) };
    }

    fn link(&self, exe: &Path, at: &Path) -> Result<()> {
        // SAFETY: COM on this thread, every string outlives its call.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            l.SetPath(&HSTRING::from(exe))?;
            l.SetDescription(&HSTRING::from(self.about))?;
            let store: IPropertyStore = l.cast()?;
            store.SetValue(&PKEY_AppUserModel_ID, &PROPVARIANT::from(self.id))?;
            store.Commit()?;
            l.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)
        }
    }

    /// Lists the program under "Open with" and in Windows' default apps. Which program opens a
    /// file by itself stays the user's choice, made there.
    fn register(&self, exe: &Path) -> Result<()> {
        let Some(opens) = self.opens else { return Ok(()) };
        let set = |path: String, name: &str, text: &str| reg_set_text(HKEY_CURRENT_USER, &path, name, text);
        let (id, exe) = (self.id, exe.to_string_lossy());
        let class = format!(r"Software\Classes\{id}.Fisier");
        set(class.clone(), "", opens.kind)?;
        set(format!(r"{class}\DefaultIcon"), "", &format!("{exe},0"))?;
        set(format!(r"{class}\shell\open\command"), "", &format!("\"{exe}\" \"%1\""))?;
        set(format!(r"{class}\Application"), "ApplicationName", self.title)?;
        set(format!(r"{class}\Application"), "AppUserModelID", id)?;
        let able = format!(r"Software\{id}\Capabilities");
        set(able.clone(), "ApplicationName", self.title)?;
        set(able.clone(), "ApplicationDescription", self.about)?;
        for e in opens.extensions {
            set(format!(r"{able}\FileAssociations"), &format!(".{e}"), &format!("{id}.Fisier"))?;
            set(format!(r"Software\Classes\.{e}\OpenWithProgids"), &format!("{id}.Fisier"), "")?;
        }
        set(REGISTERED.to_owned(), self.title, &able)?;
        // SAFETY: no pointers are passed.
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
        Ok(())
    }

    fn install(&self) -> bool {
        let (Some(exe), Some(at), Ok(me)) = (self.exe(), self.shortcut(), std::env::current_exe()) else { return false };
        let Some(dir) = exe.parent() else { return false };
        let copied = me == exe || std::fs::create_dir_all(dir).and_then(|()| put(&me, &exe)).is_ok();
        let done = copied && self.link(&exe, &at).is_ok() && self.register(&exe).is_ok();
        if done {
            self.forget_old(&at);
        }
        done
    }

    fn uninstall(&self) {
        if let Some(at) = self.shortcut() {
            let _ = std::fs::remove_file(at);
        }
        if let Some(opens) = self.opens {
            // SAFETY: only keys and values this program wrote, by their full names.
            unsafe {
                let of = |s: String| HSTRING::from(s);
                for e in opens.extensions {
                    let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &of(format!(r"Software\Classes\.{e}\OpenWithProgids")), &of(format!("{}.Fisier", self.id)));
                }
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &of(format!(r"Software\Classes\{}.Fisier", self.id)));
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &of(format!(r"Software\{}\Capabilities", self.id)));
                let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &of(REGISTERED.into()), &of(self.title.into()));
                SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
            }
        }
        if let Some(exe) = self.exe() {
            reveal(&exe.to_string_lossy());
        }
    }
}

//! Where a picture goes: a file, or the clipboard.

use std::path::PathBuf;

use smooth_platform::image::{self, Pixels};
use windows::Win32::Foundation::{E_OUTOFMEMORY, GlobalFree, HANDLE, HWND};
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_DIB;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE};
use windows::core::{Error, Result, w};

/// `Captură 2026-12-30 16.45.10`, as files may be called.
pub fn new_name() -> String {
    comun::f("Captură {}", &[&moment()])
}

/// The date and time, as files may be called.
pub fn moment() -> String {
    // SAFETY: takes and returns plain data.
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}.{:02}.{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// A name that is still free, so nothing is written over.
fn free(dir: &std::path::Path, name: &str) -> PathBuf {
    (1..).map(|i| dir.join(if i == 1 { format!("{name}.png") } else { format!("{name} ({i}).png") })).find(|p| !p.exists()).unwrap_or_default()
}

pub fn save(p: &Pixels, dir: Option<PathBuf>, name: &str) -> std::io::Result<PathBuf> {
    let dir = dir.unwrap_or_else(|| comun::disk::ours(&comun::disk::pictures(), "Capturi"));
    std::fs::create_dir_all(&dir)?;
    let path = free(&dir, name);
    image::save_png(&path, p).map_err(std::io::Error::other)?;
    Ok(path)
}

/// Hands bytes to the open clipboard.
unsafe fn put(format: u32, parts: &[&[u8]]) -> Result<()> {
    // SAFETY: the block is as long as the parts together; once the clipboard took it, it is its.
    unsafe {
        let g = GlobalAlloc(GMEM_MOVEABLE, parts.iter().map(|p| p.len()).sum())?;
        let mut to = GlobalLock(g).cast::<u8>();
        if to.is_null() {
            let _ = GlobalFree(Some(g));
            return Err(Error::from(E_OUTOFMEMORY));
        }
        for p in parts {
            std::ptr::copy_nonoverlapping(p.as_ptr(), to, p.len());
            to = to.add(p.len());
        }
        let _ = GlobalUnlock(g);
        if let Err(e) = SetClipboardData(format, Some(HANDLE(g.0))) {
            let _ = GlobalFree(Some(g));
            return Err(e);
        }
    }
    Ok(())
}

/// As a PNG for browsers and chats, and as a plain bitmap for everything older.
pub fn copy(owner: isize, p: &Pixels) -> Result<()> {
    let line = p.w as usize * 4;
    let mut rows = Vec::with_capacity(p.bgra.len());
    for row in p.bgra.chunks_exact(line).rev() {
        for c in row.as_chunks::<4>().0 {
            let on = |v: u8| v.saturating_add(255 - c[3]);
            rows.extend([on(c[0]), on(c[1]), on(c[2]), 255]);
        }
    }
    let head = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: p.w as i32, biHeight: p.h as i32, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() };
    let file = std::env::temp_dir().join(format!("capturi-{}.png", std::process::id()));
    let png = image::save_png(&file, p).ok().and_then(|()| std::fs::read(&file).ok());
    let _ = std::fs::remove_file(&file);
    // SAFETY: the header is plain data; the clipboard is closed on every way out.
    unsafe {
        let head = std::slice::from_raw_parts((&raw const head).cast::<u8>(), size_of::<BITMAPINFOHEADER>());
        // Another program may hold the clipboard for a moment.
        let mut opened = OpenClipboard(Some(HWND(owner as *mut _)));
        for _ in 0..10 {
            if opened.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            opened = OpenClipboard(Some(HWND(owner as *mut _)));
        }
        opened?;
        let done = EmptyClipboard().and_then(|()| put(u32::from(CF_DIB.0), &[head, &rows]));
        if let (Ok(()), Some(png)) = (&done, png) {
            let _ = put(RegisterClipboardFormatW(w!("PNG")), &[&png]);
        }
        let _ = CloseClipboard();
        done
    }
}

/// Text, without a window of ours on the screen.
pub fn copy_words(t: &str) -> bool {
    // SAFETY: as in `copy_alone`.
    unsafe {
        let Ok(h) = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) else { return false };
        let done = smooth_platform::clipboard::write(h.0 as isize, &smooth_platform::clipboard::Clip::Text(t.to_owned()));
        let _ = DestroyWindow(h);
        done
    }
}

/// The same without a window of ours on the screen: the clipboard still wants one that owns it.
pub fn copy_alone(p: &Pixels) -> Result<()> {
    // SAFETY: a hidden window of a class Windows has, gone again before returning.
    unsafe {
        let h = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)?;
        let done = copy(h.0 as isize, p);
        let _ = DestroyWindow(h);
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_written_over() {
        let dir = std::env::temp_dir().join(format!("capturi-proba-{}", std::process::id()));
        let p = Pixels { w: 1, h: 1, bgra: vec![1, 2, 3, 255] };
        // The picture reader needs COM on its thread.
        let _ = smooth_platform::util::thread("t", || {});
        // SAFETY: COM for this test's thread.
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let a = save(&p, Some(dir.clone()), "x").unwrap();
        let b = save(&p, Some(dir.clone()), "x").unwrap();
        assert_eq!((a.file_name().unwrap(), b.file_name().unwrap()), ("x.png".as_ref(), "x (2).png".as_ref()));
        let _ = std::fs::remove_file(a);
        let _ = std::fs::remove_file(b);
        let _ = std::fs::remove_dir(dir);
    }
}

//! The picture shown now, kept as a file and copied.

use std::path::PathBuf;

use smooth_platform::image::{self, Pixels};
use windows::Win32::Foundation::{E_OUTOFMEMORY, GlobalFree, HANDLE};
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_DIB;
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE};
use windows::core::{Error, Result, w};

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
fn copy(p: &Pixels, png: &[u8]) -> Result<()> {
    let rows: Vec<u8> = p.bgra.chunks_exact(p.w as usize * 4).rev().flatten().copied().collect();
    let head = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: p.w as i32, biHeight: p.h as i32, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() };
    // SAFETY: the header is plain data; the clipboard wants a window that owns it, a hidden one
    // of a class Windows has, gone again before returning; it is closed on every way out.
    unsafe {
        let head = std::slice::from_raw_parts((&raw const head).cast::<u8>(), size_of::<BITMAPINFOHEADER>());
        let h = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)?;
        // Another program may hold the clipboard for a moment.
        let mut opened = OpenClipboard(Some(h));
        for _ in 0..10 {
            if opened.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            opened = OpenClipboard(Some(h));
        }
        let done = opened.and_then(|()| {
            let done = EmptyClipboard().and_then(|()| put(u32::from(CF_DIB.0), &[head, &rows]));
            if done.is_ok() {
                let _ = put(RegisterClipboardFormatW(w!("PNG")), &[png]);
            }
            let _ = CloseClipboard();
            done
        });
        let _ = DestroyWindow(h);
        done
    }
}

/// Saves it and copies it. For a thread of its own.
pub fn keep(p: &Pixels, name: &str) -> std::io::Result<PathBuf> {
    // SAFETY: the picture writer needs COM, which ends with this thread.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    // Tests keep theirs to themselves, and leave the clipboard as it is.
    let test = if cfg!(feature = "proba") { std::env::var_os("PROBA_CAPTURI").map(PathBuf::from) } else { None };
    let dir = test.clone().unwrap_or_else(|| comun::disk::ours(&comun::disk::pictures(), "Capturi"));
    std::fs::create_dir_all(&dir)?;
    // A film's address may hold what the name of a file can't.
    let name: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    let path = comun::disk::free(&dir, name.trim(), "png");
    image::save_png(&path, p).map_err(std::io::Error::other)?;
    if test.is_none()
        && let Err(e) = std::fs::read(&path).map_err(Error::from).and_then(|png| copy(p, &png))
    {
        log::info!("copying the picture: {e}");
    }
    Ok(path)
}

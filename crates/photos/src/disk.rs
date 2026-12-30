//! What changes something outside the window: keeping a turn, the Recycle Bin, the clipboard.

use std::os::windows::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{E_FAIL, HANDLE, HWND};
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP};
use windows::Win32::UI::Shell::DROPFILES;
use windows::core::Result;

use crate::file::Picture;

/// A picture's turn is one number inside a JPEG. Writes it, leaving the picture itself untouched;
/// `None` when the file is not one we surely understand.
fn with_orientation(jpeg: &[u8], o: u16) -> Option<Vec<u8>> {
    let short = |b: &[u8], at: usize, big: bool| -> Option<u16> {
        let b: [u8; 2] = b.get(at..at + 2)?.try_into().ok()?;
        Some(if big { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) })
    };
    let long = |b: &[u8], at: usize, big: bool| -> Option<u32> {
        let b: [u8; 4] = b.get(at..at + 4)?.try_into().ok()?;
        Some(if big { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) })
    };
    if jpeg.get(..2)? != [0xff, 0xd8] {
        return None;
    }
    let (mut at, mut insert) = (2, 2);
    loop {
        if *jpeg.get(at)? != 0xff {
            return None;
        }
        let marker = *jpeg.get(at + 1)?;
        // The picture's own data starts: there was no EXIF part.
        if marker == 0xda || (0xc0..=0xcf).contains(&marker) || marker == 0xdb {
            break;
        }
        let len = usize::from(short(jpeg, at + 2, true)?);
        if len < 2 {
            return None;
        }
        let body = at + 4;
        if marker == 0xe1 && jpeg.get(body..body + 6)? == b"Exif\0\0" {
            let tiff = body + 6;
            let big = match jpeg.get(tiff..tiff + 2)? {
                b"MM" => true,
                b"II" => false,
                _ => return None,
            };
            let ifd = tiff + long(jpeg, tiff + 4, big)? as usize;
            for i in 0..usize::from(short(jpeg, ifd, big)?) {
                let entry = ifd + 2 + i * 12;
                if short(jpeg, entry, big)? == 0x0112 {
                    if short(jpeg, entry + 2, big)? != 3 || entry + 10 > at + 2 + len {
                        return None;
                    }
                    let mut out = jpeg.to_vec();
                    out[entry + 8..entry + 10].copy_from_slice(&if big { o.to_be_bytes() } else { o.to_le_bytes() });
                    return Some(out);
                }
            }
            // It has facts about the picture, only not this one: making room would move the rest.
            return None;
        }
        at += 2 + len;
        if marker == 0xe0 {
            insert = at;
        }
    }
    let mut part = vec![0xff, 0xe1, 0, 34];
    part.extend(b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01");
    part.extend(o.to_be_bytes());
    part.extend([0; 6]);
    let mut out = jpeg[..insert].to_vec();
    out.extend(part);
    out.extend(&jpeg[insert..]);
    Some(out)
}

/// A name nobody has yet: "poza (rotită).png", "poza (rotită 2).png".
fn free_name(path: &Path) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    (1..)
        .map(|i| path.with_file_name(if i == 1 { comun::f("{} (rotită).png", &[&stem]) } else { comun::f("{} (rotită {}).png", &[&stem, &i]) }))
        .find(|p| !p.exists())
        .unwrap_or_else(|| path.with_extension("rotit.png"))
}

/// Keeps the turn in the JPEG itself, without a new compression. `false`: a copy is the way.
pub fn keep_turn(path: &Path, o: u16) -> std::io::Result<bool> {
    let Some(new) = with_orientation(&std::fs::read(path)?, o) else { return Ok(false) };
    comun::disk::replace(path, &new)?;
    Ok(true)
}

/// Saves what is shown beside the original, which stays as it is.
pub fn save_copy(path: &Path, p: &Picture) -> std::io::Result<PathBuf> {
    let level = p.levels.first().ok_or(std::io::ErrorKind::InvalidData)?;
    let mut rgba = level.as_bytes(0).ok_or(std::io::ErrorKind::InvalidData)?.to_vec();
    for p in rgba.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    let s = level.size(0);
    let to = free_name(path);
    image::save_buffer(&to, &rgba, s.width.0 as u32, s.height.0 as u32, image::ColorType::Rgba8).map_err(std::io::Error::other)?;
    Ok(to)
}

fn put(format: u16, bytes: &[&[u8]]) -> Result<()> {
    // SAFETY: the block is as large as everything copied into it; Windows owns it once set.
    unsafe {
        let g = GlobalAlloc(GMEM_MOVEABLE, bytes.iter().map(|b| b.len()).sum())?;
        let mut to = GlobalLock(g).cast::<u8>();
        if to.is_null() {
            return Err(E_FAIL.into());
        }
        for b in bytes {
            std::ptr::copy_nonoverlapping(b.as_ptr(), to, b.len());
            to = to.add(b.len());
        }
        let _ = GlobalUnlock(g);
        SetClipboardData(u32::from(format), Some(HANDLE(g.0)))?;
    }
    Ok(())
}

/// Copies the file (for folders and chats) and the picture (for documents and drawing programs).
pub fn copy(owner: isize, path: &Path, p: &Picture) -> Result<()> {
    let level = p.levels.first().ok_or(E_FAIL)?;
    let (s, bgra) = (level.size(0), level.as_bytes(0).ok_or(E_FAIL)?);
    let line = s.width.0 as usize * 4;
    let mut rows = Vec::with_capacity(bgra.len());
    for row in bgra.chunks_exact(line).rev() {
        for p in row.as_chunks::<4>().0 {
            // On white where it is see-through: this kind of picture has no holes.
            let a = u32::from(p[3]);
            let on = |c: u8| ((u32::from(c) * a + 255 * (255 - a)) / 255) as u8;
            rows.extend([on(p[0]), on(p[1]), on(p[2]), 255]);
        }
    }
    let head = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: s.width.0, biHeight: s.height.0, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() };
    let drop = DROPFILES { pFiles: size_of::<DROPFILES>() as u32, fWide: true.into(), ..Default::default() };
    let names: Vec<u8> = path.as_os_str().encode_wide().chain([0, 0]).flat_map(u16::to_le_bytes).collect();
    // SAFETY: both structures are plain data; the clipboard is closed on every way out.
    unsafe {
        let head = std::slice::from_raw_parts((&raw const head).cast::<u8>(), size_of::<BITMAPINFOHEADER>());
        let drop = std::slice::from_raw_parts((&raw const drop).cast::<u8>(), size_of::<DROPFILES>());
        OpenClipboard(Some(HWND(owner as *mut _)))?;
        let done = EmptyClipboard().and_then(|()| put(CF_HDROP.0, &[drop, &names])).and_then(|()| put(CF_DIB.0, &[head, &rows]));
        let _ = CloseClipboard();
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: &[u8] = &[0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 2, 0xff, 0xdb, 0, 3, 9, 0xff, 0xd9];

    #[test]
    fn the_turn_is_put_in_and_then_only_changed() {
        let first = with_orientation(PLAIN, 6).unwrap();
        // The 34 bytes and their marker, after the JFIF part; everything else as it was.
        assert_eq!(first.len(), PLAIN.len() + 36);
        assert_eq!(first[..8], PLAIN[..8]);
        assert_eq!(first[44..], PLAIN[8..]);
        let second = with_orientation(&first, 3).unwrap();
        assert_eq!(second.len(), first.len());
        let changed: Vec<usize> = (0..first.len()).filter(|&i| first[i] != second[i]).collect();
        assert_eq!(changed.len(), 1);
        assert_eq!((first[changed[0]], second[changed[0]]), (6, 3));
    }

    /// In a window station of its own, whose clipboard is not the user's.
    #[test]
    fn copying_puts_the_file_and_the_picture() {
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::System::DataExchange::GetClipboardData;
        use windows::Win32::System::Memory::GlobalSize;
        use windows::Win32::System::StationsAndDesktops::{CreateWindowStationW, GetProcessWindowStation, SetProcessWindowStation};
        let frame = image::Frame::new(image::RgbaImage::from_raw(2, 1, vec![10, 20, 30, 255, 0, 0, 0, 0]).unwrap());
        let p = Picture { w: 2, h: 1, levels: vec![std::sync::Arc::new(gpui::RenderImage::new(vec![frame]))], drawing: false, orientation: 1, ink: None, facts: crate::file::Facts::default() };
        // SAFETY: the station is left again at the end; what is read is as long as Windows says.
        unsafe {
            let ours = GetProcessWindowStation().unwrap();
            let apart = CreateWindowStationW(None, 0, 0x0002_0000 | 0x37f, None).unwrap();
            SetProcessWindowStation(apart).unwrap();
            let done = copy(0, Path::new(r"C:\ș\a.png"), &p);
            let read = |f: u16| {
                let g = HGLOBAL(GetClipboardData(u32::from(f)).unwrap().0);
                std::slice::from_raw_parts(GlobalLock(g).cast::<u8>(), GlobalSize(g)).to_vec()
            };
            OpenClipboard(None).unwrap();
            let (dib, files) = (read(CF_DIB.0), read(CF_HDROP.0));
            let _ = CloseClipboard();
            SetProcessWindowStation(ours).unwrap();
            done.unwrap();
            assert_eq!(dib[40..48], [10, 20, 30, 255, 255, 255, 255, 255]);
            let name: Vec<u16> = files[20..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|c| *c != 0).collect();
            assert_eq!(String::from_utf16(&name).unwrap(), r"C:\ș\a.png");
        }
    }

    #[test]
    fn what_is_not_a_jpeg_is_left_alone() {
        assert_eq!(with_orientation(b"\x89PNG....", 6), None);
        assert_eq!(with_orientation(&[0xff, 0xd8, 0xff], 6), None);
        assert_eq!(with_orientation(&[], 6), None);
    }
}

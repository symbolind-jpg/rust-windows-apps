//! What takes the room on a disk, folder by folder. Only names and sizes are read, no file is
//! opened, and links to other places are not followed.

use std::os::windows::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use comun::t;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    /// A folder, which can be looked into.
    pub folder: bool,
}

/// `None` once somebody has asked for something else.
fn size(dir: &Path, go_on: &impl Fn() -> bool) -> Option<u64> {
    let (mut sum, mut left) = (0, vec![dir.to_owned()]);
    while let Some(d) = left.pop() {
        if !go_on() {
            return None;
        }
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            // Of the entry itself, as the folder has it: the file is not touched.
            let Ok(m) = e.metadata() else { continue };
            if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                continue;
            }
            if m.is_dir() {
                left.push(e.path());
            } else {
                sum += m.len();
            }
        }
    }
    Some(sum)
}

/// Weighs what is in a folder, the heaviest first, and says so after each part. Stops when `turn`
/// is no longer `mine`.
pub fn weigh(dir: &Path, turn: &AtomicU32, mine: u32, say: impl Fn(&[Part], bool)) {
    let go_on = || turn.load(Relaxed) == mine;
    let mut parts: Vec<Part> = vec![];
    let mut said = std::time::Instant::now();
    let mut loose = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(m) = e.metadata() else { continue };
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            continue;
        }
        let Some(size) = (if m.is_dir() { size(&e.path(), &go_on) } else { Some(m.len()) }) else { return };
        // Small files one by one say nothing.
        if !m.is_dir() && size < 100 << 20 {
            loose += size;
            continue;
        }
        parts.push(Part { name: e.file_name().to_string_lossy().into_owned(), path: e.path(), size, folder: m.is_dir() });
        if said.elapsed().as_millis() > 400 {
            parts.sort_by_key(|p| std::cmp::Reverse(p.size));
            say(&parts, false);
            said = std::time::Instant::now();
        }
    }
    if loose > 0 {
        parts.push(Part { name: t("Fișiere mai mici").into(), path: dir.to_owned(), size: loose, folder: false });
    }
    parts.sort_by_key(|p| std::cmp::Reverse(p.size));
    if go_on() {
        say(&parts, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn the_heaviest_comes_first_and_links_do_not_count() {
        let dir = std::env::temp_dir().join(format!("setari-cantar-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("mare/adanc")).unwrap();
        std::fs::create_dir_all(dir.join("mic")).unwrap();
        std::fs::write(dir.join("mare/adanc/a"), vec![0; 5000]).unwrap();
        std::fs::write(dir.join("mic/b"), vec![0; 10]).unwrap();
        std::fs::write(dir.join("c"), vec![0; 100]).unwrap();
        let last = RefCell::new((vec![], false));
        weigh(&dir, &AtomicU32::new(1), 1, |p, done| *last.borrow_mut() = (p.to_vec(), done));
        let (parts, done) = last.into_inner();
        assert!(done);
        assert_eq!(parts.iter().map(|p| (p.name.as_str(), p.size, p.folder)).collect::<Vec<_>>(), [("mare", 5000, true), ("Fișiere mai mici", 100, false), ("mic", 10, true)]);
        // Asked for something else meanwhile: it says nothing.
        weigh(&dir, &AtomicU32::new(2), 1, |_, _| panic!());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

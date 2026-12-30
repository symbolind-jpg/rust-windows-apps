//! Copies folders to another disk. A file is never deleted here: what was changed or taken away
//! since goes to the folder of older versions, under the day it was replaced.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::io;
use std::os::windows::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::SystemTime;

/// A junction, a link, or a file that is only in the cloud.
const REPARSE: u32 = 0x400;
const OFFLINE: u32 = 0x1000 | 0x0004_0000 | 0x0040_0000;
/// Written under this ending until it is whole.
const HALF: &str = "~copie";
/// This much stays free on the disk of the copies.
const KEEP_FREE: u64 = 500 << 20;

/// What the window shows while it works.
#[derive(Default)]
pub struct Meter {
    pub stop: AtomicBool,
    pub seen: AtomicU64,
    pub copied: AtomicU64,
    pub bytes: AtomicU64,
    pub now: Mutex<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Done {
    pub seen: u64,
    pub copied: u64,
    pub bytes: u64,
    /// Files put among the older versions.
    pub aside: u64,
    /// Files only in the cloud, and links: not copied.
    pub skipped: u64,
    /// What could not be copied, the first ones by name.
    pub failed: u64,
    pub names: Vec<PathBuf>,
    pub full: bool,
    pub stopped: bool,
}

/// Paths longer than 260 letters work too, written this way.
fn long(p: &Path) -> PathBuf {
    let s = p.as_os_str().to_string_lossy();
    if s.starts_with(r"\\?\") {
        p.to_owned()
    } else if let Some(net) = s.strip_prefix(r"\\") {
        PathBuf::from(format!(r"\\?\UNC\{net}"))
    } else {
        let mut l = OsString::from(r"\\?\");
        l.push(p);
        l.into()
    }
}

/// `C:\Users\Ana` is copied to `C\Users\Ana`.
pub fn place(p: &Path) -> PathBuf {
    p.components()
        .filter_map(|c| match c {
            Component::Prefix(p) => Some(match p.kind() {
                Prefix::Disk(l) | Prefix::VerbatimDisk(l) => OsString::from(char::from(l).to_string()),
                Prefix::UNC(a, b) | Prefix::VerbatimUNC(a, b) => {
                    let mut n = a.to_owned();
                    n.push(" ");
                    n.push(b);
                    n
                }
                _ => OsString::from("Altele"),
            }),
            Component::Normal(n) => Some(n.to_owned()),
            _ => None,
        })
        .collect()
}

fn lower(p: &Path) -> String {
    let mut s = p.to_string_lossy().to_lowercase().trim_end_matches('\\').to_owned();
    s.push('\\');
    s
}

/// Whether one of the folders is, or is inside, the other.
pub fn overlap(a: &Path, b: &Path) -> bool {
    let (a, b) = (lower(a), lower(b));
    a.starts_with(&b) || b.starts_with(&a)
}

/// Folders that programs make again by themselves, and that would fill the disk.
fn can_be_made_again(dir: &Path, name: &str) -> bool {
    match name {
        "node_modules" | "$RECYCLE.BIN" | "System Volume Information" | "__pycache__" => true,
        // Only the one that says so itself: anyone may have a folder named target.
        _ => dir.join("CACHEDIR.TAG").exists(),
    }
}

/// The same size and time; some disks keep the time only to two seconds.
fn same(a: &Metadata, b: &Metadata) -> bool {
    let secs = |m: &Metadata| m.last_write_time() / 10_000_000;
    a.len() == b.len() && (secs(a).abs_diff(secs(b)) <= 2 || secs(a).abs_diff(secs(b)) == 3600)
}

pub struct Job<'a> {
    pub folders: &'a [PathBuf],
    /// The folder of the copies.
    pub to: &'a Path,
    /// What the folders of now and of older versions are called.
    pub names: (&'a str, &'a str),
    /// The day, as the older versions of today are named.
    pub day: &'a str,
    /// Bytes free on the disk of the copies.
    pub free: &'a dyn Fn() -> Option<u64>,
}

struct Work<'a> {
    job: &'a Job<'a>,
    meter: &'a Meter,
    done: Done,
    now: PathBuf,
    old: PathBuf,
}

pub fn run(job: &Job, meter: &Meter) -> io::Result<Done> {
    let mut w = Work { job, meter, done: Done::default(), now: long(&job.to.join(job.names.0)), old: long(&job.to.join(job.names.1).join(job.day)) };
    fs::create_dir_all(&w.now)?;
    // A folder inside another one of them is copied with it.
    let mut roots: Vec<&PathBuf> = vec![];
    for f in job.folders {
        if !job.folders.iter().any(|o| o != f && lower(f).starts_with(&lower(o)) && lower(f) != lower(o)) && !roots.iter().any(|r| lower(r) == lower(f)) {
            roots.push(f);
        }
    }
    for f in roots {
        // One that cannot be seen now is not one that was emptied: its copy stays as it is.
        if overlap(f, job.to) || fs::read_dir(long(f)).is_err() {
            w.fail(f);
            continue;
        }
        let place = place(f);
        w.folder(&long(f), &place, 0);
        if w.done.full || w.done.stopped {
            break;
        }
    }
    Ok(w.done)
}

impl Work<'_> {
    fn fail(&mut self, p: &Path) {
        self.done.failed += 1;
        if self.done.names.len() < 50 {
            self.done.names.push(PathBuf::from(p.to_string_lossy().replace(r"\\?\UNC\", r"\\").replace(r"\\?\", "")));
        }
    }

    /// Moves a copy among the older versions.
    fn aside(&mut self, rel: &Path) -> io::Result<()> {
        let from = self.now.join(rel);
        let to = self.old.join(rel);
        if let Some(d) = to.parent() {
            fs::create_dir_all(d)?;
        }
        // The first one of the day is the one that was there yesterday; later ones get a number.
        let mut free = to.clone();
        for i in 2..10_000 {
            if fs::symlink_metadata(&free).is_err() {
                break;
            }
            let mut n = to.file_stem().unwrap_or_default().to_owned();
            n.push(format!(" ({i})"));
            if let Some(e) = to.extension() {
                n.push(".");
                n.push(e);
            }
            free = to.with_file_name(n);
        }
        fs::rename(from, free)?;
        self.done.aside += 1;
        Ok(())
    }

    fn file(&mut self, from: &Path, rel: &Path, m: &Metadata) -> io::Result<()> {
        let to = self.now.join(rel);
        let there = fs::symlink_metadata(&to).ok();
        if there.as_ref().is_some_and(|t| t.is_file() && same(m, t)) {
            return Ok(());
        }
        if (self.job.free)().is_some_and(|f| f < m.len().saturating_add(KEEP_FREE)) {
            self.done.full = true;
            return Ok(());
        }
        let mut half = to.as_os_str().to_owned();
        half.push(HALF);
        let half = PathBuf::from(half);
        let copied = fs::copy(from, &half).and_then(|n| {
            // One that was being written meanwhile is copied the next time.
            let (now, copy) = (fs::metadata(from)?, fs::metadata(&half)?);
            if n == now.len() && same(&now, m) && copy.len() == n { Ok(n) } else { Err(io::Error::other("changed")) }
        });
        let n = match copied {
            Ok(n) => n,
            Err(e) => {
                Self::drop_half(&half);
                return Err(e);
            }
        };
        let put = if there.is_some() { self.aside(rel) } else { Ok(()) }.and_then(|()| fs::rename(&half, &to));
        if let Err(e) = put {
            Self::drop_half(&half);
            return Err(e);
        }
        self.done.copied += 1;
        self.done.bytes += n;
        self.meter.copied.fetch_add(1, Relaxed);
        self.meter.bytes.fetch_add(n, Relaxed);
        Ok(())
    }

    /// Ours alone, never finished. A copy of a read-only file is read-only too.
    fn drop_half(half: &Path) {
        if let Ok(m) = fs::symlink_metadata(half) {
            let mut p = m.permissions();
            #[expect(clippy::permissions_set_readonly_false, reason = "on Windows it only lets the file be deleted")]
            p.set_readonly(false);
            let _ = fs::set_permissions(half, p);
            let _ = fs::remove_file(half);
        }
    }

    fn folder(&mut self, from: &Path, rel: &Path, deep: usize) {
        if let Ok(mut n) = self.meter.now.lock() {
            *n = from.to_string_lossy().replace(r"\\?\UNC\", r"\\").replace(r"\\?\", "");
        }
        let to = self.now.join(rel);
        let Ok(list) = fs::read_dir(from) else { return self.fail(from) };
        // A file that is a folder now.
        if fs::symlink_metadata(&to).is_ok_and(|m| m.is_file()) && self.aside(rel).is_err() {
            return self.fail(from);
        }
        if deep > 200 || fs::create_dir_all(&to).is_err() {
            return self.fail(from);
        }
        let mut names = HashSet::new();
        // Whether all that is there was seen; if not, nothing is taken for gone.
        let mut whole = true;
        for e in list {
            if self.meter.stop.load(Relaxed) {
                self.done.stopped = true;
            }
            if self.done.stopped || self.done.full {
                return;
            }
            let Ok(e) = e else {
                whole = false;
                continue;
            };
            let (name, path) = (e.file_name(), e.path());
            names.insert(name.to_string_lossy().to_lowercase());
            let Ok(m) = e.metadata() else {
                self.fail(&path);
                continue;
            };
            let bits = m.file_attributes();
            let rel = rel.join(&name);
            if m.is_dir() {
                if bits & REPARSE != 0 && bits & OFFLINE == 0 && fs::read_link(&path).is_ok() {
                    self.done.skipped += 1;
                } else if !can_be_made_again(&path, &name.to_string_lossy()) {
                    self.folder(&path, &rel, deep + 1);
                }
                continue;
            }
            self.done.seen += 1;
            self.meter.seen.fetch_add(1, Relaxed);
            if bits & OFFLINE != 0 || m.is_symlink() {
                self.done.skipped += 1;
            } else if self.file(&path, &rel, &m).is_err() {
                self.fail(&path);
            }
        }
        if whole {
            self.gone(&to, rel, &names);
        }
    }

    /// What the folder does not have any more leaves the copy too, for the older versions.
    fn gone(&mut self, to: &Path, rel: &Path, names: &HashSet<String>) {
        for e in fs::read_dir(to).into_iter().flatten().flatten() {
            let name = e.file_name();
            let text = name.to_string_lossy().to_lowercase();
            if names.contains(&text) {
                continue;
            }
            // Left by a copy that a power cut ended.
            if text.strip_suffix(HALF).is_some() && e.file_type().is_ok_and(|t| t.is_file()) {
                Self::drop_half(&e.path());
            } else if self.aside(&rel.join(&name)).is_err() {
                self.fail(&e.path());
            }
        }
    }
}

/// The day a copy was last finished, for a file's time.
pub fn unix(t: SystemTime) -> i64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Room(PathBuf);
    impl Room {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("copii-proba-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(d.join("de/a/b")).unwrap();
            Self(d)
        }
        fn write(&self, name: &str, text: &str) {
            let p = self.0.join("de").join(name);
            fs::write(&p, text).unwrap();
        }
        fn go(&self, day: &str) -> Done {
            let folders = [self.0.join("de")];
            run(&Job { folders: &folders, to: &self.0.join("la"), names: ("Acum", "Vechi"), day, free: &|| None }, &Meter::default()).unwrap()
        }
        fn read(&self, side: &str, name: &str) -> Option<String> {
            fs::read_to_string(self.0.join("la").join(side).join(place(&self.0.join("de"))).join(name)).ok()
        }
    }
    impl Drop for Room {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn nothing_is_ever_lost() {
        let r = Room::new("tot");
        r.write("a/unu.txt", "unu");
        r.write("a/b/doi.txt", "doi");
        r.write("țară.txt", "x");
        let d = r.go("z1");
        assert_eq!((d.seen, d.copied, d.aside, d.failed), (3, 3, 0, 0));
        assert_eq!(r.go("z1").copied, 0);
        // One changed, one deleted, a whole folder deleted.
        r.write("a/unu.txt", "altfel");
        fs::remove_file(r.0.join("de/țară.txt")).unwrap();
        fs::remove_dir_all(r.0.join("de/a/b")).unwrap();
        let d = r.go("z2");
        assert_eq!((d.copied, d.aside, d.failed), (1, 3, 0));
        assert_eq!(r.read("Acum", "a/unu.txt").as_deref(), Some("altfel"));
        assert_eq!(r.read("Acum", "țară.txt"), None);
        assert_eq!(["a/unu.txt", "a/b/doi.txt", "țară.txt"].map(|n| r.read("Vechi/z2", n).unwrap()), ["unu", "doi", "x"]);
        // Again in the same day: both older ones are kept.
        r.write("a/unu.txt", "a treia oara");
        r.go("z2");
        assert_eq!((r.read("Vechi/z2", "a/unu.txt").as_deref(), r.read("Vechi/z2", "a/unu (2).txt").as_deref()), (Some("unu"), Some("altfel")));
    }

    #[test]
    fn a_folder_that_is_not_there_keeps_its_copy() {
        let r = Room::new("lipsa");
        r.write("a/unu.txt", "unu");
        r.go("z1");
        fs::rename(r.0.join("de"), r.0.join("altundeva")).unwrap();
        let d = r.go("z2");
        assert_eq!((d.failed, d.aside), (1, 0));
        assert_eq!(r.read("Acum", "a/unu.txt").as_deref(), Some("unu"));
    }

    #[test]
    fn read_only_files_and_what_can_be_made_again() {
        let r = Room::new("citit");
        fs::create_dir_all(r.0.join("de/node_modules")).unwrap();
        r.write("node_modules/x.js", "x");
        r.write("a/fix.txt", "1");
        let p = r.0.join("de/a/fix.txt");
        let set = |on: bool| {
            let mut m = fs::metadata(&p).unwrap().permissions();
            m.set_readonly(on);
            fs::set_permissions(&p, m).unwrap();
        };
        set(true);
        assert_eq!((r.go("z1").copied, r.read("Acum", "node_modules/x.js")), (1, None));
        set(false);
        r.write("a/fix.txt", "22");
        set(true);
        let d = r.go("z2");
        assert_eq!((d.copied, d.aside, d.failed), (1, 1, 0));
        set(false);
        // So that the room can be cleaned.
        for f in [r.0.join("la/Acum"), r.0.join("la/Vechi/z2")] {
            let f = f.join(place(&r.0.join("de"))).join("a/fix.txt");
            let mut m = fs::metadata(&f).unwrap().permissions();
            #[expect(clippy::permissions_set_readonly_false, reason = "as above")]
            m.set_readonly(false);
            fs::set_permissions(&f, m).unwrap();
        }
    }

    #[test]
    fn a_full_disk_stops_it_and_a_junction_is_not_followed() {
        let r = Room::new("plin");
        r.write("a/unu.txt", "unu");
        let folders = [r.0.join("de")];
        let full = run(&Job { folders: &folders, to: &r.0.join("la"), names: ("Acum", "Vechi"), day: "z", free: &|| Some(100) }, &Meter::default()).unwrap();
        assert!(full.full && full.copied == 0);
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(r.0.join("de").join("cerc")).arg(r.0.join("de")).output().unwrap();
        assert!(made.status.success());
        let d = r.go("z1");
        assert_eq!((d.copied, d.skipped, d.failed), (1, 1, 0));
        fs::remove_dir(r.0.join("de").join("cerc")).unwrap();
    }

    #[test]
    fn places() {
        assert_eq!(place(Path::new(r"C:\Users\Ana")), Path::new(r"C\Users\Ana"));
        assert_eq!(place(Path::new(r"\\nas\poze\2026")), Path::new(r"nas poze\2026"));
        assert!(overlap(Path::new(r"D:\Copii"), Path::new(r"d:\copii\azi")) && !overlap(Path::new(r"D:\Copii"), Path::new(r"D:\Copii 2")));
    }
}

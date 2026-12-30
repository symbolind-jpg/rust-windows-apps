//! What is done to archives, away from the window: reading, taking out, making, changing.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arke_core::archive::{self, ArchiveError, ArchiveKind, ArchiveTree, ChangeOptions, CompressOptions, ExtractOptions, ExtractProgress, NodeId, TreeOptions, ZipChange};
use comun::{day, t};
use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
use sevenz_rust2::{ArchiveEntry, ArchiveWriter, Password};
use smooth_platform::util;
use windows::Win32::Globalization::{CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};

/// The endings Windows is told about.
pub const ENDINGS: &[&str] = &["zip", "7z", "rar", "tar", "gz", "tgz", "xz", "txz", "bz2", "tbz2", "zst", "tzst"];

/// How far a piece of work is, and the way to stop it.
#[derive(Default)]
pub struct Meter {
    pub stop: AtomicBool,
    done: AtomicU64,
    total: AtomicU64,
}
impl Meter {
    fn at(&self, p: ExtractProgress) {
        self.done.store(p.done, Ordering::Relaxed);
        self.total.store(p.total, Ordering::Relaxed);
    }
    /// `None` until it is known how much there is.
    pub fn part(&self) -> Option<f32> {
        let (done, total) = (self.done.load(Ordering::Relaxed), self.total.load(Ordering::Relaxed));
        #[expect(clippy::cast_precision_loss, clippy::cast_possible_truncation, reason = "a part of a line")]
        (total > 0).then(|| (done as f64 / total as f64).min(1.) as f32)
    }
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

#[derive(Debug)]
pub enum Failed {
    Archive(ArchiveError),
    SevenZip(sevenz_rust2::Error),
    Disk(io::Error),
    Stopped,
}
impl From<ArchiveError> for Failed {
    fn from(e: ArchiveError) -> Self {
        Self::Archive(e)
    }
}
impl From<io::Error> for Failed {
    fn from(e: io::Error) -> Self {
        Self::Disk(e)
    }
}
impl From<sevenz_rust2::Error> for Failed {
    fn from(e: sevenz_rust2::Error) -> Self {
        Self::SevenZip(e)
    }
}

impl Failed {
    /// Whether a password would help, and whether the one given was wrong.
    pub fn locked(&self) -> Option<bool> {
        match self {
            Self::Archive(ArchiveError::Encrypted) => Some(false),
            Self::Archive(ArchiveError::WrongPassword) => Some(true),
            _ => None,
        }
    }
    pub fn taken(&self) -> bool {
        matches!(self, Self::Archive(ArchiveError::ItemExists { .. }))
    }
    pub fn words(&self) -> &'static str {
        const FULL: i32 = 112;
        let full = |e: &io::Error| e.raw_os_error() == Some(FULL) || e.kind() == io::ErrorKind::StorageFull;
        match self {
            Self::Stopped => t("Oprit."),
            Self::Disk(e) if full(e) => t("Nu mai e loc pe disc."),
            Self::SevenZip(sevenz_rust2::Error::Io(e, _)) if full(e) => t("Nu mai e loc pe disc."),
            Self::Disk(_) | Self::SevenZip(_) => t("Nu am putut face arhiva. Un fișier e folosit de alt program sau nu am voie să scriu acolo."),
            Self::Archive(e) => match e {
                _ if e.system_error().is_some_and(full) => t("Nu mai e loc pe disc."),
                ArchiveError::Encrypted | ArchiveError::WrongPassword => t("Parola nu e bună."),
                ArchiveError::Locked { .. } => t("Arhivele rar cu parolă nu se pot deschide aici."),
                ArchiveError::MissingPart { .. } => t("Lipsește o parte din arhivă. Pune toate părțile în același folder."),
                ArchiveError::Open { .. } => t("Nu am găsit arhiva sau e folosită de alt program."),
                ArchiveError::Create { .. } | ArchiveError::Write { .. } | ArchiveError::Replace { .. } => t("Nu am voie să scriu acolo."),
                ArchiveError::Changed { .. } => t("Arhiva s-a schimbat între timp. Deschide-o din nou."),
                ArchiveError::UnsupportedMethod { .. } | ArchiveError::SystemUnsupported { .. } | ArchiveError::Unreadable { .. } => t("Arhiva e făcută într-un fel pe care nu îl știu citi."),
                ArchiveError::ItemExists { .. } => t("Numele ăsta e deja în arhivă."),
                ArchiveError::BadName { .. } => t("Windows nu primește numele ăsta."),
                ArchiveError::Unchangeable { .. } => t("Arhiva asta nu se poate schimba, doar deschide."),
                ArchiveError::NotTar { .. } => t("Nu e o arhivă cu fișiere înăuntru."),
                _ => t("Arhiva e stricată sau nu e o arhivă."),
            },
        }
    }
}

type Done<T> = Result<T, Failed>;

/// Names in old archives are in the letters of the DOS box, not those of the window.
fn old_letters(bytes: &[u8]) -> String {
    let mut wide = vec![0u16; bytes.len() * 2 + 1];
    // SAFETY: the buffer has room for more than one letter per byte, and its length goes along.
    let n = unsafe { MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, Some(&mut wide)) };
    match usize::try_from(n) {
        Ok(n) if n > 0 => String::from_utf16_lossy(&wide[..n]),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Seconds since 1970, local time.
pub fn local(t: SystemTime) -> i64 {
    util::to_local(t.duration_since(UNIX_EPOCH).ok().and_then(|d| i64::try_from(d.as_secs()).ok()).unwrap_or(0))
}
fn parts(at: SystemTime) -> Option<[u16; 6]> {
    let l = local(at);
    let ((y, m, d), s) = (day::civil(l.div_euclid(day::DAY)), l.rem_euclid(day::DAY));
    let n = |v: i64| u16::try_from(v).ok();
    Some([n(y)?, u16::try_from(m).ok()?, u16::try_from(d).ok()?, n(s / 3600)?, n(s / 60 % 60)?, n(s % 60)?])
}

/// The kind by name, or by what is inside for a file with another ending.
pub fn kind(path: &Path) -> Option<ArchiveKind> {
    path.file_name().and_then(|n| archive::archive_kind(&n.to_string_lossy())).or_else(|| {
        let mut head = vec![];
        File::open(path).ok()?.take(archive::HEAD_LEN as u64).read_to_end(&mut head).ok()?;
        archive::kind_by_head(&head)
    })
}

pub fn read(path: &Path, password: Option<&str>, m: &Meter) -> Done<ArchiveTree> {
    let not = || Failed::Archive(ArchiveError::NotThere { name: String::new() });
    if !path.is_file() {
        return Err(Failed::Archive(ArchiveError::Open { path: path.to_owned(), source: io::ErrorKind::NotFound.into() }));
    }
    let kind = kind(path).ok_or_else(not)?;
    let opts = TreeOptions { cancel: &m.stop, progress: &|p| m.at(p), partial: &|_| {}, partial_every: Duration::from_mins(60), decode_legacy: &old_letters, local_time: &parts, password };
    let tree = archive::read_tree(path, kind, &opts)?;
    if m.stopped() { Err(Failed::Stopped) } else { Ok(tree) }
}

/// What was taken out, and where it is.
#[derive(Debug)]
pub struct Out {
    pub at: PathBuf,
    pub files: u64,
    /// Left alone because something had their name already.
    pub kept: u64,
    pub unsafe_names: u64,
}

fn take(path: &Path, tree: &ArchiveTree, items: &[NodeId], to: &Path, password: Option<&str>, m: &Meter) -> Done<Out> {
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let opts = ExtractOptions { cancel: &m.stop, progress: &|p| m.at(p), decode_legacy: &old_letters, local_time: &parts, password, workers, taken: None };
    let s = archive::extract_items(path, tree, items, to, &opts)?;
    if s.cancelled { Err(Failed::Stopped) } else { Ok(Out { at: to.to_owned(), files: s.files, kept: s.skipped_existing, unsafe_names: s.skipped_unsafe }) }
}

/// A folder that was not there before, so nothing in it is anyone else's.
fn fresh(dir: &Path, name: &str) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    for n in 1..1000 {
        let to = dir.join(if n == 1 { name.to_owned() } else { format!("{name} ({n})") });
        match std::fs::create_dir(&to) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
            Ok(()) => return Ok(to),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Everything, in a new folder with the name of the archive, inside `dir`.
pub fn take_all(path: &Path, tree: &ArchiveTree, dir: &Path, password: Option<&str>, m: &Meter) -> Done<Out> {
    let name = archive::folder_name_for(&path.file_name().unwrap_or_default().to_string_lossy());
    let to = fresh(dir, &name).map_err(|source| ArchiveError::Create { path: dir.to_owned(), source })?;
    match take(path, tree, &[NodeId::ROOT], &to, password, m) {
        Ok(out) => {
            // `name\name\...` becomes `name\...`; when that does not work it is all still there.
            let _ = archive::flatten_single_folder(&to);
            Ok(out)
        }
        Err(e) => {
            // The folder is ours, made above; half an archive in it helps nobody.
            let _ = std::fs::remove_dir_all(&to);
            Err(e)
        }
    }
}

pub fn take_some(path: &Path, tree: &ArchiveTree, items: &[NodeId], to: &Path, password: Option<&str>, m: &Meter) -> Done<Out> {
    take(path, tree, items, to, password, m)
}

fn looked_at() -> PathBuf {
    std::env::temp_dir().join("Archive-deschise")
}
/// A copy of one file, to be opened by its own program.
pub fn peek(path: &Path, tree: &ArchiveTree, item: NodeId, password: Option<&str>, m: &Meter) -> Done<PathBuf> {
    let dir = fresh(&looked_at(), &util::now().to_string())?;
    let name = tree.node(item).name.to_owned();
    take(path, tree, &[item], &dir, password, m)?;
    Ok(dir.join(name))
}
/// Copies from days ago go; one still in use stays until next time.
pub fn forget_peeked() {
    let old = util::now() - 2 * day::DAY;
    for e in std::fs::read_dir(looked_at()).into_iter().flatten().flatten() {
        let made = e.file_name().to_string_lossy().split(' ').next().and_then(|n| n.parse::<i64>().ok());
        if made.is_some_and(|t| t < old) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

pub fn change(path: &Path, tree: &ArchiveTree, changes: &[ZipChange], password: Option<&str>, m: &Meter) -> Done<()> {
    tree.changeable().map_err(|reason| ArchiveError::Unchangeable { reason })?;
    let opts = ChangeOptions { cancel: &m.stop, progress: &|p| m.at(p), decode_legacy: &old_letters, local_time: &parts, password };
    if archive::change_zip(path, tree.stamp(), changes, &opts)?.cancelled { Err(Failed::Stopped) } else { Ok(()) }
}

/// Counts what goes by, and ends the reading once it is stopped.
struct Counted<'a> {
    file: File,
    m: &'a Meter,
}
impl Read for Counted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.m.stopped() {
            return Err(io::Error::other("stopped"));
        }
        let n = self.file.read(buf)?;
        self.m.done.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// Everything under these, each with its name in the archive. Links are left out: following them
/// could go round for ever.
fn gather(from: &[PathBuf], m: &Meter) -> io::Result<Vec<(PathBuf, String, u64)>> {
    let mut todo: Vec<(PathBuf, String)> = from.iter().filter_map(|p| Some((p.clone(), p.file_name()?.to_string_lossy().into_owned()))).collect();
    let mut all = vec![];
    while let Some((path, name)) = todo.pop() {
        if m.stopped() {
            return Err(io::Error::other("stopped"));
        }
        let meta = path.symlink_metadata()?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            for e in std::fs::read_dir(&path)? {
                let e = e?;
                todo.push((e.path(), format!("{name}/{}", e.file_name().to_string_lossy())));
            }
        }
        all.push((path, name, if meta.is_dir() { 0 } else { meta.len() }));
    }
    all.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(all)
}

fn seven_zip(from: &[PathBuf], to: &Path, password: Option<&str>, m: &Meter) -> Done<()> {
    let all = gather(from, m)?;
    m.total.store(all.iter().map(|a| a.2).sum(), Ordering::Relaxed);
    let mut w = ArchiveWriter::create(to)?;
    let threads = std::thread::available_parallelism().map_or(1, |n| u32::try_from(n.get() / 2).unwrap_or(1).clamp(1, 8));
    let mut how = vec![];
    if let Some(p) = password {
        how.push(AesEncoderOptions::new(Password::from(p)).into());
    }
    how.push(Lzma2Options::from_level_mt(6, threads, 32 << 20).into());
    w.set_content_methods(how);
    // The names are hidden as well.
    w.set_encrypt_header(password.is_some());
    for (path, name, _) in all {
        if m.stopped() {
            return Err(Failed::Stopped);
        }
        let entry = ArchiveEntry::from_path(&path, name);
        let file = if entry.is_directory { None } else { Some(Counted { file: File::open(&path)?, m }) };
        w.push_archive_entry(entry, file)?;
    }
    w.finish()?;
    Ok(())
}

/// Makes `to` out of these files and folders; its ending says which kind. It is written beside and
/// put in its place when it is whole.
pub fn make(from: &[PathBuf], to: &Path, password: Option<&str>, m: &Meter) -> Done<()> {
    let seven = to.extension().is_some_and(|e| e.eq_ignore_ascii_case("7z"));
    let dir = to.parent().unwrap_or(Path::new("."));
    let half = comun::disk::free(dir, &format!("~{}", to.file_stem().unwrap_or_default().to_string_lossy()), if seven { "7z" } else { "zip" });
    let done = if seven {
        seven_zip(from, &half, password, m)
    } else {
        let opts = CompressOptions { cancel: &m.stop, progress: &|p| m.at(p), local_time: &parts };
        archive::compress(from, &half, &opts).map_err(Failed::from).and_then(|s| if s.cancelled { Err(Failed::Stopped) } else { Ok(()) })
    };
    let done = done.and_then(|()| Ok(std::fs::rename(&half, to)?));
    if done.is_err() {
        let _ = std::fs::remove_file(&half);
        if m.stopped() {
            return Err(Failed::Stopped);
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use arke_core::archive::Clash;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("arhive-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(d.join("Poze și acte/gol")).unwrap();
            std::fs::write(d.join("Poze și acte/scrisoare țară.txt"), "Bună, Ștefan!".repeat(900)).unwrap();
            std::fs::write(d.join("Poze și acte/b.bin"), (0..300_000u32).flat_map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes()).collect::<Vec<_>>()).unwrap();
            Self(d)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn round(ending: &str, password: Option<&str>) {
        let d = Dir::new(&format!("{ending}{}", password.is_some()));
        let (from, to, m) = (d.0.join("Poze și acte"), d.0.join(format!("a.{ending}")), Meter::default());
        make(std::slice::from_ref(&from), &to, password, &m).unwrap();
        let tree = read(&to, password, &m).unwrap();
        assert_eq!((tree.totals(NodeId::ROOT).files, tree.totals(NodeId::ROOT).dirs), (2, 2));
        let out = take_all(&to, &tree, &d.0.join("afară"), password, &m).unwrap();
        for f in ["scrisoare țară.txt", "b.bin"] {
            assert_eq!(std::fs::read(from.join(f)).unwrap(), std::fs::read(out.at.join(f)).unwrap(), "{f}");
        }
        assert!(out.at.join("gol").is_dir());
        // A second time it goes in a folder of its own.
        assert_ne!(take_all(&to, &tree, &d.0.join("afară"), password, &m).unwrap().at, out.at);
        let left: Vec<_> = std::fs::read_dir(&d.0).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with('~')).collect();
        assert!(left.is_empty());
    }

    #[test]
    fn what_goes_in_comes_out() {
        round("zip", None);
        round("7z", None);
        round("7z", Some("Pârlește 7!"));
    }

    #[test]
    fn a_password_is_asked_for_and_checked() {
        let (d, m) = (Dir::new("parola"), Meter::default());
        let to = d.0.join("a.7z");
        make(&[d.0.join("Poze și acte")], &to, Some("bună"), &m).unwrap();
        assert_eq!(read(&to, None, &m).unwrap_err().locked(), Some(false));
        assert_eq!(read(&to, Some("alta"), &m).unwrap_err().locked(), Some(true));
    }

    #[test]
    fn a_zip_is_changed_in_place() {
        let (d, m) = (Dir::new("schimb"), Meter::default());
        let to = d.0.join("a.zip");
        make(&[d.0.join("Poze și acte")], &to, None, &m).unwrap();
        let tree = read(&to, None, &m).unwrap();
        let add = |clash| ZipChange::Add { from: d.0.join("Poze și acte/b.bin"), to: "Poze și acte/b.bin".into(), clash };
        assert!(change(&to, &tree, &[add(Clash::Fail)], None, &m).unwrap_err().taken());
        change(&to, &tree, &[add(Clash::Replace), ZipChange::Delete { path: "Poze și acte/gol".into() }], None, &m).unwrap();
        let tree = read(&to, None, &m).unwrap();
        assert_eq!((tree.totals(NodeId::ROOT).files, tree.totals(NodeId::ROOT).dirs), (2, 1));
    }

    #[test]
    fn stopped_leaves_nothing_behind() {
        let d = Dir::new("oprit");
        for e in ["zip", "7z"] {
            let m = Meter::default();
            m.stop.store(true, Ordering::Relaxed);
            let to = d.0.join(format!("a.{e}"));
            assert!(matches!(make(&[d.0.join("Poze și acte")], &to, None, &m), Err(Failed::Stopped)));
            assert_eq!(std::fs::read_dir(&d.0).unwrap().count(), 1);
        }
    }

    /// Archives made by other programs, in the folder named by PROBA_ARHIVE; those with a password
    /// have it in their name, after `parola-`.
    #[test]
    #[ignore = "needs the files"]
    fn made_by_others() {
        for e in std::fs::read_dir(std::env::var_os("PROBA_ARHIVE").unwrap()).unwrap().flatten() {
            let (p, m) = (e.path(), Meter::default());
            let name = e.file_name().to_string_lossy().into_owned();
            let password = name.split_once("parola-").map(|(_, r)| r.split('.').next().unwrap().to_owned());
            let d = Dir::new("altii");
            match read(&p, password.as_deref(), &m).and_then(|t| take_all(&p, &t, &d.0.join("x"), password.as_deref(), &m)) {
                Ok(o) => println!("{name}: {} files, {} odd", o.files, o.unsafe_names),
                Err(e) => println!("{name}: {} {e:?}", e.words()),
            }
        }
    }
}

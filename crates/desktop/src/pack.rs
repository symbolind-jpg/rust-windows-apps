//! Files and folders into a zip.

use std::fs::File;
use std::io::{BufWriter, Error, ErrorKind, Read as _, Result, Write as _};
use std::path::{Path, PathBuf};

use smooth_platform::util;
use zip::write::SimpleFileOptions;

/// What goes in: where it is, its name inside, and its size. `None` for a folder.
struct Entry {
    from: PathBuf,
    name: String,
    size: Option<u64>,
}

fn gather(from: &Path, name: String, all: &mut Vec<Entry>) -> Result<()> {
    let about = from.symlink_metadata()?;
    // Links to other folders stay out: what they lead to is elsewhere, and may lead back here.
    if about.file_type().is_symlink() {
        return Ok(());
    }
    if about.is_dir() {
        all.push(Entry { from: from.to_owned(), name: name.clone(), size: None });
        for e in std::fs::read_dir(from)? {
            let e = e?;
            gather(&e.path(), format!("{name}/{}", e.file_name().to_string_lossy()), all)?;
        }
    } else {
        all.push(Entry { from: from.to_owned(), name, size: Some(about.len()) });
    }
    Ok(())
}

/// When the file was last changed, as a zip writes it: in local time, to two seconds.
fn moment(path: &Path) -> Option<zip::DateTime> {
    let at = path.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
    let local = util::to_local(at);
    let (y, m, d) = comun::day::civil(local.div_euclid(86_400));
    let s = local.rem_euclid(86_400);
    zip::DateTime::from_date_and_time(y as u16, m as u8, d as u8, (s / 3600) as u8, (s / 60 % 60) as u8, (s % 60) as u8).ok()
}

/// Makes the archive, telling how far it is. `told` answers whether to go on. A half made one is
/// taken away.
pub fn pack(files: &[PathBuf], to: &Path, mut told: impl FnMut(u64, u64) -> bool) -> Result<()> {
    let half = to.with_extension(format!("{}.tmp", std::process::id()));
    let done = write(files, &half, &mut told).and_then(|()| std::fs::rename(&half, to));
    if done.is_err() {
        let _ = std::fs::remove_file(&half);
    }
    done
}

fn write(files: &[PathBuf], to: &Path, told: &mut impl FnMut(u64, u64) -> bool) -> Result<()> {
    let mut all = vec![];
    for f in files {
        gather(f, f.file_name().unwrap_or_default().to_string_lossy().into_owned(), &mut all)?;
    }
    let whole: u64 = all.iter().filter_map(|e| e.size).sum();
    let mut zip = zip::ZipWriter::new(BufWriter::new(File::create_new(to)?));
    let (mut so_far, mut piece) = (0, vec![0u8; 256 * 1024]);
    let stopped = || Error::new(ErrorKind::Interrupted, "stopped");
    for e in all {
        let mut how = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        if let Some(at) = moment(&e.from) {
            how = how.last_modified_time(at);
        }
        let Some(size) = e.size else {
            zip.add_directory(e.name, how)?;
            continue;
        };
        zip.start_file(e.name, how.large_file(size > 0xf000_0000))?;
        let mut file = File::open(&e.from)?;
        loop {
            let n = file.read(&mut piece)?;
            if n == 0 {
                break;
            }
            zip.write_all(&piece[..n])?;
            so_far += n as u64;
            if !told(so_far, whole) {
                return Err(stopped());
            }
        }
    }
    zip.finish()?.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_in_comes_out() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path();
        std::fs::create_dir_all(at.join("dosar").join("gol")).unwrap();
        std::fs::write(at.join("dosar").join("ț.txt"), "conținut").unwrap();
        let big: Vec<u8> = (0..700_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(at.join("mare.bin"), &big).unwrap();
        let to = at.join("a.zip");
        let mut last = (0, 0);
        pack(&[at.join("dosar"), at.join("mare.bin")], &to, |a, b| {
            last = (a, b);
            true
        })
        .unwrap();
        assert_eq!(last.0, last.1);
        let mut z = zip::ZipArchive::new(File::open(&to).unwrap()).unwrap();
        let names: Vec<String> = z.file_names().map(|n| n.unwrap().into_owned()).collect();
        assert!(names.contains(&"dosar/gol/".to_owned()) && names.contains(&"dosar/ț.txt".to_owned()), "{names:?}");
        let mut back = vec![];
        let mut f = z.by_name("mare.bin").unwrap();
        assert!(f.last_modified().is_some_and(|t| t.year() > 2020));
        f.read_to_end(&mut back).unwrap();
        assert_eq!(back, big);
        assert_eq!(std::fs::read_dir(at).unwrap().count(), 3, "nothing is left beside it");
    }

    #[test]
    fn a_stopped_one_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("a.bin");
        std::fs::write(&from, vec![7u8; 600_000]).unwrap();
        let to = dir.path().join("a.zip");
        assert!(pack(&[from], &to, |_, _| false).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}

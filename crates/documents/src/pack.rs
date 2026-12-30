//! The zip a Word, Excel or PowerPoint file is.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, Write};
use std::path::Path;

use comun::t;

use crate::xml::{El, Part};

/// Larger than any document people make; more is a file meant to fill the memory.
const MOST: u64 = 300 * 1024 * 1024;

#[derive(Debug)]
pub enum Failed {
    Protected,
    Old,
    Broken,
    Big,
    Disk(io::Error),
}

impl From<io::Error> for Failed {
    fn from(e: io::Error) -> Self {
        Self::Disk(e)
    }
}

impl Failed {
    pub fn words(&self) -> &'static str {
        match self {
            Self::Protected => t("Fișierul are parolă sau e într-un format vechi. Aici nu se poate deschide."),
            Self::Old => t("Formatul ăsta vechi nu se poate deschide aici. Salvează-l ca docx, xlsx sau pptx."),
            Self::Broken => t("Fișierul e stricat sau nu e ce spune numele lui."),
            Self::Big => t("Fișierul e prea mare ca să fie deschis aici."),
            Self::Disk(e) if e.kind() == io::ErrorKind::NotFound => t("Nu am găsit fișierul."),
            Self::Disk(e) if e.kind() == io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(32) => t("Fișierul e deschis în alt program sau e doar de citit."),
            Self::Disk(e) if e.kind() == io::ErrorKind::StorageFull => t("Nu mai e loc pe disc."),
            Self::Disk(_) => t("Nu am putut citi sau scrie fișierul."),
        }
    }
}

pub struct Rel {
    pub kind: String,
    pub target: String,
}

#[derive(Default)]
pub struct Pack {
    /// The file as it was read: what is not changed is copied from here.
    bytes: Vec<u8>,
    parts: HashMap<String, Vec<u8>>,
    /// Parts that change: `None` takes one out.
    pub changed: HashMap<String, Option<Vec<u8>>>,
}

impl Pack {
    pub fn read(bytes: Vec<u8>) -> Result<Self, Failed> {
        if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
            return Err(Failed::Protected);
        }
        let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).map_err(|_| Failed::Broken)?;
        let (mut parts, mut all) = (HashMap::new(), 0);
        for i in 0..zip.len() {
            let file = zip.by_index(i).map_err(|_| Failed::Broken)?;
            let name = file.name().map_err(|_| Failed::Broken)?.trim_start_matches('/').to_owned();
            let mut part = vec![];
            file.take(MOST - all + 1).read_to_end(&mut part).map_err(|_| Failed::Broken)?;
            all += part.len() as u64;
            if all > MOST {
                return Err(Failed::Big);
            }
            parts.insert(name, part);
        }
        Ok(Self { bytes, parts, changed: HashMap::new() })
    }

    /// Part names are the same in small and capital letters.
    fn real<'a>(&'a self, name: &'a str) -> &'a str {
        if self.parts.contains_key(name) { name } else { self.parts.keys().find(|k| k.eq_ignore_ascii_case(name)).map_or(name, String::as_str) }
    }

    pub fn part(&self, name: &str) -> Option<&[u8]> {
        self.parts.get(self.real(name)).map(Vec::as_slice)
    }

    pub fn xml(&self, name: &str) -> Option<El> {
        Part::read(self.part(name)?).map(|p| p.root)
    }

    /// What `part` points to, by id (`""` for the whole file).
    pub fn rels(&self, part: &str) -> HashMap<String, Rel> {
        let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
        let at = if dir.is_empty() { format!("_rels/{file}.rels") } else { format!("{dir}/_rels/{file}.rels") };
        let Some(root) = self.xml(&at) else { return HashMap::new() };
        root.els()
            .filter(|e| e.attr("TargetMode").is_none_or(|m| m != "External"))
            .filter_map(|e| Some((e.attr("Id")?, Rel { kind: e.attr("Type")?.rsplit('/').next()?.to_owned(), target: resolve(dir, &e.attr("Target")?) })))
            .collect()
    }

    pub fn rel_of(&self, part: &str, kind: &str) -> Option<String> {
        self.rels(part).into_values().find(|r| r.kind == kind).map(|r| r.target)
    }

    /// Takes a part out, with every mention of it.
    pub fn drop_part(&mut self, name: &str, from: &str) {
        let (dir, file) = from.rsplit_once('/').unwrap_or(("", from));
        let rels = format!("{dir}/_rels/{file}.rels");
        let end = format!("/{name}");
        for (list, key) in [("[Content_Types].xml", "PartName"), (rels.as_str(), "Target")] {
            let Some(mut p) = self.part(list).and_then(Part::read) else { continue };
            let dir = if key == "Target" { dir } else { "" };
            p.root.kids.retain(|k| k.el().and_then(|e| e.attr(key)).is_none_or(|v| !format!("/{}", resolve(dir, &v)).eq_ignore_ascii_case(&end)));
            self.changed.insert(self.real(list).to_owned(), Some(p.bytes()));
        }
        self.changed.insert(self.real(name).to_owned(), None);
    }

    /// The whole file, with what was changed in it.
    pub fn write(&self) -> Result<Vec<u8>, Failed> {
        let bad = |_| Failed::Broken;
        let mut from = zip::ZipArchive::new(Cursor::new(&self.bytes)).map_err(bad)?;
        let mut to = zip::ZipWriter::new(Cursor::new(vec![]));
        for i in 0..from.len() {
            let file = from.by_index_raw(i).map_err(bad)?;
            let name = file.name().map_err(|_| Failed::Broken)?.trim_start_matches('/').to_owned();
            match self.changed.get(&name) {
                None => to.raw_copy_file(file).map_err(bad)?,
                Some(None) => {}
                Some(Some(part)) => {
                    drop(file);
                    to.start_file(name, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)).map_err(bad)?;
                    to.write_all(part)?;
                }
            }
        }
        Ok(to.finish().map_err(bad)?.into_inner())
    }

    /// What was changed becomes what was read, once it is on the disk.
    pub fn written(&mut self, bytes: Vec<u8>) {
        self.bytes = bytes;
        for (name, part) in self.changed.drain() {
            match part {
                Some(p) => drop(self.parts.insert(name, p)),
                None => drop(self.parts.remove(&name)),
            }
        }
    }

    /// A new file out of these parts.
    pub fn new(parts: &[(&str, &str)]) -> Self {
        let mut to = zip::ZipWriter::new(Cursor::new(vec![]));
        for (name, text) in parts {
            let _ = to.start_file(*name, zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated));
            let _ = to.write_all(text.as_bytes());
        }
        let bytes = to.finish().map(Cursor::into_inner).unwrap_or_default();
        Self::read(bytes).unwrap_or_default()
    }
}

/// `../media/a.png` seen from `ppt/slides` is `ppt/media/a.png`.
fn resolve(dir: &str, target: &str) -> String {
    let mut all: Vec<&str> = if target.starts_with('/') { vec![] } else { dir.split('/').collect() };
    for part in target.split('/') {
        match part {
            "" | "." => {}
            ".." => drop(all.pop()),
            p => all.push(p),
        }
    }
    all.retain(|p| !p.is_empty());
    all.join("/")
}

pub fn read_file(path: &Path) -> Result<Vec<u8>, Failed> {
    let mut f = File::open(path)?;
    if f.seek(io::SeekFrom::End(0))? > MOST {
        return Err(Failed::Big);
    }
    f.rewind()?;
    let mut bytes = vec![];
    f.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Writes beside the file, then takes its place: a cut in power leaves the old one whole.
pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), Failed> {
    let mut near = path.file_name().unwrap_or_default().to_owned();
    near.push(".~nou");
    let near = path.with_file_name(near);
    let done = (|| {
        if std::fs::metadata(path).is_ok_and(|m| m.permissions().readonly()) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mut f = File::create(&near)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&near, path)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&near);
    }
    Ok(done?)
}

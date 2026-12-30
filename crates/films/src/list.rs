//! What plays one after another: the order, by chance, again; and lists kept in `.m3u8` files.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    One,
    All,
}

impl Repeat {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

#[derive(Default)]
pub struct List {
    files: Vec<PathBuf>,
    at: Option<usize>,
    /// Made by hand (several files, a folder, a list from a file), not the folder of one file.
    pub own: bool,
    pub repeat: Repeat,
    shuffle: bool,
    /// By chance: what played already, the last one last.
    before: Vec<PathBuf>,
    seed: u64,
}

impl List {
    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }
    pub fn at(&self) -> Option<usize> {
        self.at
    }
    pub fn now(&self) -> Option<&PathBuf> {
        self.files.get(self.at?)
    }
    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    /// Another list; `now` is the one that plays, when it is in it.
    pub fn set(&mut self, files: Vec<PathBuf>, now: Option<&PathBuf>) {
        self.at = now.and_then(|n| files.iter().position(|f| f == n));
        self.files = files;
        self.before.clear();
    }
    pub fn add(&mut self, more: Vec<PathBuf>) {
        self.files.extend(more);
        self.own = true;
    }
    pub fn go(&mut self, to: usize) -> Option<PathBuf> {
        let file = self.files.get(to)?.clone();
        if let Some(now) = self.now().cloned()
            && self.at != Some(to)
        {
            self.before.push(now);
        }
        self.at = Some(to);
        Some(file)
    }
    pub fn remove(&mut self, i: usize) {
        if i >= self.files.len() {
            return;
        }
        let gone = self.files.remove(i);
        self.before.retain(|b| *b != gone);
        self.own = true;
        self.at = match self.at {
            Some(at) if at == i => None,
            Some(at) if at > i => Some(at - 1),
            at => at,
        };
    }
    /// Takes one from its place and puts it at another, counted as they are now.
    pub fn shift(&mut self, from: usize, to: usize) {
        if from >= self.files.len() || to >= self.files.len() || from == to {
            return;
        }
        let f = self.files.remove(from);
        self.files.insert(to, f);
        self.own = true;
        self.at = self.at.map(|at| match at {
            at if at == from => to,
            at if from < at && at <= to => at - 1,
            at if to <= at && at < from => at + 1,
            at => at,
        });
    }

    pub fn set_shuffle(&mut self, on: bool, seed: u64) {
        self.shuffle = on;
        self.seed = seed | 1;
        self.before.clear();
    }

    /// Which one comes next; `None`: that was the last.
    pub fn after(&mut self) -> Option<usize> {
        let n = self.files.len();
        if n == 0 {
            return None;
        }
        if !self.shuffle {
            return match self.at {
                None => Some(0),
                Some(at) if at + 1 < n => Some(at + 1),
                Some(_) => (self.repeat == Repeat::All).then_some(0),
            };
        }
        let mut left: Vec<usize> = (0..n).filter(|i| Some(*i) != self.at && !self.before.contains(&self.files[*i])).collect();
        if left.is_empty() && self.repeat == Repeat::All {
            self.before.clear();
            left = (0..n).filter(|i| Some(*i) != self.at || n == 1).collect();
        }
        if left.is_empty() {
            return None;
        }
        // A short run of chance is enough to mix a list.
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        Some(left[(self.seed % left.len() as u64) as usize])
    }

    /// Goes to the one that played before.
    pub fn back(&mut self) -> Option<PathBuf> {
        if self.shuffle {
            let last = self.before.pop()?;
            self.at = Some(self.files.iter().position(|f| *f == last)?);
            return Some(last);
        }
        let to = match self.at? {
            0 if self.repeat == Repeat::All => self.files.len() - 1,
            0 => return None,
            at => at - 1,
        };
        self.at = Some(to);
        self.files.get(to).cloned()
    }

    pub fn has_before(&self) -> bool {
        if self.shuffle { !self.before.is_empty() } else { self.at.is_some_and(|at| at > 0) || self.repeat == Repeat::All && self.files.len() > 1 }
    }
    pub fn has_after(&self) -> bool {
        let n = self.files.len();
        n > 1 && (self.shuffle || self.repeat == Repeat::All || self.at.is_none_or(|at| at + 1 < n))
    }
}

pub fn is_address(path: &Path) -> bool {
    let p = path.to_string_lossy();
    ["http://", "https://"].iter().any(|s| p.get(..s.len()).is_some_and(|h| h.eq_ignore_ascii_case(s)))
}

pub fn is_list(path: &Path) -> bool {
    !is_address(path) && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("m3u8") || e.eq_ignore_ascii_case("m3u"))
}

/// The files of a list, relative ones counted from its folder. `None`: it is not a list of films
/// but one film cut in pieces, which plays as a whole.
pub fn read(text: &str, dir: &Path) -> Option<Vec<PathBuf>> {
    if text.contains("#EXT-X-") {
        return None;
    }
    let one = |l: &str| {
        let l = l.trim().trim_start_matches('\u{feff}');
        if l.is_empty() || l.starts_with('#') {
            return None;
        }
        let p = PathBuf::from(l);
        Some(if is_address(&p) { p } else { dir.join(p) })
    };
    Some(text.lines().filter_map(one).collect())
}

/// A list as other players read it too. Files in the folder of the list are written without it,
/// so the folder can be moved.
pub fn write(files: &[PathBuf], dir: &Path) -> String {
    let mut out = String::from("#EXTM3U\r\n");
    for f in files {
        out.push_str(&format!("#EXTINF:-1,{}\r\n{}\r\n", crate::stem(f), f.strip_prefix(dir).unwrap_or(f).display()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(names: &str) -> List {
        let mut l = List::default();
        l.set(names.chars().map(|c| PathBuf::from(c.to_string())).collect(), None);
        l
    }
    fn names(l: &List) -> String {
        l.files().iter().map(|f| f.display().to_string()).collect()
    }

    #[test]
    fn they_play_one_after_another() {
        let mut l = list("abc");
        l.go(1);
        assert_eq!((l.after(), l.has_before(), l.has_after()), (Some(2), true, true));
        l.go(2);
        assert_eq!((l.after(), l.has_after()), (None, false));
        l.repeat = Repeat::All;
        assert_eq!((l.after(), l.has_after()), (Some(0), true));
        l.go(0);
        assert_eq!(l.back(), Some("c".into()));
        assert_eq!(l.at(), Some(2));
    }

    #[test]
    fn moving_and_removing_keeps_the_one_that_plays() {
        let mut l = list("abcd");
        l.go(1);
        l.shift(1, 3);
        assert_eq!((names(&l).as_str(), l.at()), ("acdb", Some(3)));
        l.shift(0, 3);
        assert_eq!((names(&l).as_str(), l.at()), ("cdba", Some(2)));
        l.shift(3, 0);
        assert_eq!((names(&l).as_str(), l.at()), ("acdb", Some(3)));
        l.remove(0);
        assert_eq!((names(&l).as_str(), l.at()), ("cdb", Some(2)));
        l.remove(2);
        assert_eq!((names(&l).as_str(), l.at()), ("cd", None));
        l.remove(9);
        l.shift(0, 9);
        assert_eq!(names(&l), "cd");
    }

    #[test]
    fn by_chance_each_plays_once() {
        let mut l = list("abcdef");
        l.go(2);
        l.set_shuffle(true, 12345);
        let mut played = vec![2];
        while let Some(i) = l.after() {
            l.go(i);
            played.push(i);
        }
        let last = played.clone();
        played.sort_unstable();
        assert_eq!(played, [0, 1, 2, 3, 4, 5]);
        l.back();
        assert_eq!(l.at(), Some(last[4]));
        l.go(last[5]);
        l.repeat = Repeat::All;
        assert!(l.after().is_some_and(|i| i != last[5]));
    }

    #[test]
    fn lists_are_written_and_read() {
        let dir = Path::new(r"C:\Filme");
        let files = vec![dir.join(r"Serial\Întâi.mkv"), PathBuf::from(r"D:\altul.mp4"), PathBuf::from("https://a.ro/b.mp4")];
        let text = write(&files, dir);
        assert!(text.contains("#EXTINF:-1,Întâi\r\nSerial\\Întâi.mkv\r\n"));
        assert_eq!(read(&text, dir), Some(files));
        assert_eq!(read("#EXTM3U\n#EXT-X-TARGETDURATION:2\na.ts", dir), None);
        assert!(is_list(Path::new("a.M3U8")) && !is_list(Path::new("https://a.ro/x.m3u8")));
    }
}

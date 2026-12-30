//! Subtitles from a `.srt` beside the film.

use std::path::{Path, PathBuf};

use windows::Win32::Globalization::{MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub from: f64,
    pub to: f64,
    pub text: String,
}

/// The subtitles that go with a film: named as it is, a Romanian one first.
pub fn beside(film: &Path) -> Option<PathBuf> {
    let stem = film.file_stem()?.to_string_lossy().to_lowercase();
    let mut all: Vec<PathBuf> = std::fs::read_dir(film.parent()?)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("srt")))
        .filter(|p| p.file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase().strip_prefix(&stem).is_some_and(|r| r.is_empty() || r.starts_with(['.', '-', '_', ' ']))))
        .collect();
    all.sort_by_key(|p| {
        let name = p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        let rest = &name[stem.len()..];
        let romanian = rest.split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "ro" | "rum" | "ron" | "rom" | "romana" | "română" | "romanian"));
        (!romanian, rest.len())
    });
    all.into_iter().next()
}

/// Old subtitles have one byte a letter, as Central European Windows wrote them.
fn letters(bytes: &[u8]) -> String {
    let text = if let Some(b) = bytes.strip_prefix(&[0xff, 0xfe]) {
        String::from_utf16_lossy(&b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>())
    } else if let Some(b) = bytes.strip_prefix(&[0xfe, 0xff]) {
        String::from_utf16_lossy(&b.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect::<Vec<_>>())
    } else if let Ok(t) = std::str::from_utf8(bytes) {
        t.trim_start_matches('\u{feff}').to_owned()
    } else {
        let mut wide = vec![0u16; bytes.len()];
        // SAFETY: one byte is at most one unit here, so everything fits.
        let n = unsafe { MultiByteToWideChar(1250, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, Some(&mut wide)) };
        String::from_utf16_lossy(&wide[..usize::try_from(n).unwrap_or(0)])
    };
    // The letters with a cedilla of old files, as they are written today.
    text.chars().map(|c| match c { 'ş' => 'ș', 'Ş' => 'Ș', 'ţ' => 'ț', 'Ţ' => 'Ț', c => c }).collect()
}

fn time(t: &str) -> Option<f64> {
    // What follows the time says where the words go.
    let t = t.split_whitespace().next()?.replace(',', ".");
    let mut parts = t.split(':').rev();
    let s: f64 = parts.next()?.parse().ok()?;
    let m: f64 = parts.next()?.parse().ok()?;
    let h: f64 = parts.next().map_or(Some(0.), |h| h.parse().ok())?;
    Some(h * 3600. + m * 60. + s)
}

/// Without `<i>` and `{\an8}`.
fn bare(line: &str) -> String {
    let (mut out, mut skip) = (String::new(), None);
    for (i, c) in line.char_indices() {
        match (skip, c) {
            (None, '<') if line[i..].contains('>') => skip = Some('>'),
            (None, '{') if line[i..].starts_with("{\\") && line[i..].contains('}') => skip = Some('}'),
            (None, c) => out.push(c),
            (Some(end), c) if c == end => skip = None,
            _ => {}
        }
    }
    out.trim().to_owned()
}

pub fn parse(bytes: &[u8]) -> Vec<Line> {
    let text = letters(bytes);
    let lines: Vec<&str> = text.lines().collect();
    let mut all: Vec<Line> = vec![];
    for (i, l) in lines.iter().enumerate() {
        let Some((from, to)) = l.split_once("-->") else { continue };
        let (Some(from), Some(to)) = (time(from), time(to)) else { continue };
        let words: Vec<String> = lines[i + 1..].iter().take_while(|l| !l.trim().is_empty() && !l.contains("-->")).map(|l| bare(l)).filter(|l| !l.is_empty()).collect();
        if !words.is_empty() {
            all.push(Line { from, to, text: words.join("\n") });
        }
    }
    all.sort_by(|a, b| a.from.total_cmp(&b.from));
    all
}

pub fn at(all: &[Line], t: f64) -> Option<&Line> {
    let i = all.partition_point(|l| l.from <= t);
    all[..i].iter().rev().take(4).find(|l| t < l.to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_subtitle_file_is_read() {
        let all = parse("\u{feff}1\r\n00:00:01,500 --> 00:00:03,000\r\n<i>Bună</i> ziua\r\n{\\an8}ce faci?\r\n\r\n2\r\n01:00:00,000 --> 01:00:02,000 X1:1\r\na < b\r\n".as_bytes());
        assert_eq!(all.len(), 2);
        assert_eq!(all[0], Line { from: 1.5, to: 3., text: "Bună ziua\nce faci?".into() });
        assert_eq!(all[1].text, "a < b");
        assert!(at(&all, 1.).is_none());
        assert_eq!(at(&all, 2.).map(|l| l.from), Some(1.5));
        assert!(at(&all, 3.).is_none());
    }

    #[test]
    fn old_romanian_letters_are_read() {
        // "aşa ţi" as Windows wrote it in 2003.
        let all = parse(b"1\n00:00:01,000 --> 00:00:02,000\na\xbaa \xfei \xe3\n");
        assert_eq!(all[0].text, "așa ți ă");
    }

    #[test]
    fn the_romanian_one_goes_first() {
        let d = std::env::temp_dir().join(format!("filme-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for f in ["Film.srt", "Film.en.srt", "Film.ro.srt", "Filmul doi.srt"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        assert_eq!(beside(&d.join("film.mkv")), Some(d.join("Film.ro.srt")));
        assert_eq!(beside(&d.join("Filmul doi.mp4")), Some(d.join("Filmul doi.srt")));
        assert_eq!(beside(&d.join("Alt.mp4")), None);
        std::fs::remove_dir_all(&d).unwrap();
    }
}

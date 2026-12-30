//! Subtitles: the files beside a film or chosen by hand, and the words of those inside it.

use std::path::{Path, PathBuf};

use windows::Win32::Globalization::{MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub from: f64,
    pub to: f64,
    pub text: String,
}

/// The files subtitles come in.
pub const FILES: &[&str] = &["srt", "vtt", "ass", "ssa", "sub"];

pub fn is_subs(path: &Path) -> bool {
    path.extension().is_some_and(|e| FILES.iter().any(|f| e.eq_ignore_ascii_case(f)))
}

/// The subtitles that go with a film: named as it is, the Romanian ones first.
pub fn beside(film: &Path) -> Vec<PathBuf> {
    let Some(stem) = film.file_stem().map(|s| s.to_string_lossy().to_lowercase()) else { return vec![] };
    let mut all: Vec<PathBuf> = film
        .parent()
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_subs(p) && !is_pictures(p))
        .filter(|p| p.file_stem().is_some_and(|s| s.to_string_lossy().to_lowercase().strip_prefix(&stem).is_some_and(|r| r.is_empty() || r.starts_with(['.', '-', '_', ' ']))))
        .collect();
    all.sort_by_key(|p| {
        let name = p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        (!is_romanian(p), name.len(), name)
    });
    all
}

/// Whether the name of a file says its words are Romanian.
pub fn is_romanian(file: &Path) -> bool {
    let name = file.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
    let words = name.rsplit(|c: char| !c.is_alphanumeric());
    // The language is said at the end: `Film.ro.srt`, `Film.ro.forced.srt`.
    words.take(2).any(|w| matches!(w, "ro" | "rum" | "ron" | "rom" | "romana" | "română" | "romanian"))
}

/// A `.sub` that holds pictures of the words, as copied from a DVD.
fn is_pictures(path: &Path) -> bool {
    use std::io::Read as _;
    let mut head = [0; 4];
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("sub")) && std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == [0, 0, 1, 0xba]
}

/// Old subtitles have one byte a letter, as Central European Windows wrote them.
pub fn letters(bytes: &[u8]) -> String {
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
    let out = if out.contains('&') { out.replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ").replace("&amp;", "&") } else { out };
    out.trim().to_owned()
}

fn joined<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    lines.map(bare).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

/// The words of a line of an `.ass` file, without where and how they are written.
fn styled(text: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some((before, more)) = rest.split_once('{') {
        let Some((how, after)) = more.split_once('}') else { break };
        out.push_str(before);
        // From here on it is a drawing, not words.
        if how.split('\\').any(|h| h.strip_prefix('p').is_some_and(|n| n.parse::<u32>().is_ok_and(|n| n > 0))) {
            return out.trim().to_owned();
        }
        rest = after;
    }
    out.push_str(rest);
    let out = out.replace("\\N", "\n").replace("\\n", "\n").replace("\\h", " ");
    out.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

/// The words of a line kept inside a film.
pub fn embedded(codec: &str, said: &str) -> String {
    if codec.contains("ASS") || codec.contains("SSA") {
        // Its number, its layer, style, name, three margins and an effect are before it.
        styled(said.splitn(9, ',').nth(8).unwrap_or_default())
    } else if codec.starts_with("D_WEBVTT") {
        joined(said.lines().skip(2))
    } else {
        joined(said.lines())
    }
}

/// `frames`: how many pictures the film has in a second, for the files that count them.
pub fn parse(bytes: &[u8], frames: Option<f64>) -> Vec<Line> {
    let text = letters(bytes);
    let mut all = if text.lines().any(|l| l.starts_with("Dialogue:")) {
        dialogue(&text)
    } else if text.lines().find(|l| !l.trim().is_empty()).is_some_and(|l| counted(l).is_some()) {
        by_frames(&text, frames)
    } else {
        by_arrows(&text)
    };
    all.sort_by(|a, b| a.from.total_cmp(&b.from));
    all
}

fn by_arrows(text: &str) -> Vec<Line> {
    let lines: Vec<&str> = text.lines().collect();
    let mut all: Vec<Line> = vec![];
    for (i, l) in lines.iter().enumerate() {
        // The older `.sub` has the two times with a comma between.
        let Some((from, to)) = l.split_once("-->").or_else(|| l.split_once(',').filter(|p| p.0.len() == 11 && p.1.trim().len() == 11)) else { continue };
        let (Some(from), Some(to)) = (time(from), time(to)) else { continue };
        let words = joined(lines[i + 1..].iter().take_while(|l| !l.trim().is_empty() && !l.contains("-->")).flat_map(|l| l.split("[br]")));
        if !words.is_empty() {
            all.push(Line { from, to, text: words });
        }
    }
    all
}

/// `.ass` and `.ssa`: a line for each, its parts in the order said at the top.
fn dialogue(text: &str) -> Vec<Line> {
    let mut order: Vec<String> = ["layer", "start", "end", "style", "name", "marginl", "marginr", "marginv", "effect", "text"].map(str::to_owned).to_vec();
    let mut all = vec![];
    let mut events = false;
    for l in text.lines() {
        if l.starts_with('[') {
            events = l.trim().eq_ignore_ascii_case("[events]");
        } else if let Some(f) = l.strip_prefix("Format:").filter(|_| events) {
            order = f.split(',').map(|p| p.trim().to_lowercase()).collect();
        } else if let Some(d) = l.strip_prefix("Dialogue:") {
            let parts: Vec<&str> = d.splitn(order.len(), ',').collect();
            let get = |name: &str| order.iter().position(|o| o == name).and_then(|i| parts.get(i)).copied();
            let line = || Some(Line { from: time(get("start")?)?, to: time(get("end")?)?, text: styled(get("text")?) });
            all.extend(line().filter(|l| !l.text.is_empty()));
        }
    }
    all
}

/// `{25}{75}words`: from picture 25 to picture 75.
fn counted(line: &str) -> Option<(f64, f64, &str)> {
    let (from, rest) = line.trim().strip_prefix('{')?.split_once('}')?;
    let (to, text) = rest.strip_prefix('{')?.split_once('}')?;
    let from: f64 = from.parse().ok()?;
    Some((from, to.parse().unwrap_or(from + 75.), text))
}

fn by_frames(text: &str, frames: Option<f64>) -> Vec<Line> {
    let mut rate = frames.filter(|f| *f > 1.).unwrap_or(23.976);
    let mut all = vec![];
    for (from, to, text) in text.lines().filter_map(counted) {
        // The first line may say how many there are in a second.
        if from <= 1.
            && to <= 1.
            && let Ok(said) = text.trim().replace(',', ".").parse::<f64>()
        {
            if said > 1. {
                rate = said;
            }
            continue;
        }
        let words = text.split('|').map(|w| if w.starts_with('{') { w.split_once('}').map_or(w, |w| w.1) } else { w }.trim_start_matches('/')).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("\n");
        if !words.is_empty() {
            all.push(Line { from: from / rate, to: to / rate, text: words });
        }
    }
    all
}

/// The lines to be seen at a time, the ones that started first on top.
pub fn at(all: &[Line], t: f64) -> impl Iterator<Item = &Line> {
    let i = all.partition_point(|l| l.from <= t);
    // More than this many are never on the screen together.
    all[i.saturating_sub(24)..i].iter().filter(move |l| t < l.to)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(all: &[Line], t: f64) -> Vec<&str> {
        at(all, t).map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn a_subtitle_file_is_read() {
        let all = parse("\u{feff}1\r\n00:00:01,500 --> 00:00:03,000\r\n<i>Bună</i> ziua\r\n{\\an8}ce faci?\r\n\r\n2\r\n01:00:00,000 --> 01:00:02,000 X1:1\r\na < b\r\n".as_bytes(), None);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0], Line { from: 1.5, to: 3., text: "Bună ziua\nce faci?".into() });
        assert_eq!(all[1].text, "a < b");
        assert!(seen(&all, 1.).is_empty());
        assert_eq!(seen(&all, 2.), ["Bună ziua\nce faci?"]);
        assert!(seen(&all, 3.).is_empty());
    }

    #[test]
    fn a_web_subtitle_file_is_read() {
        let all = parse(b"WEBVTT\n\nNOTE one\n\n00:01.000 --> 00:02.500 align:start\n<v Ana>Da &amp; nu</v>\n", None);
        assert_eq!(all, [Line { from: 1., to: 2.5, text: "Da & nu".into() }]);
    }

    #[test]
    fn a_styled_subtitle_file_is_read() {
        let file = "[Script Info]\nTitle: x\n[V4+ Styles]\nFormat: Name, Fontname\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:05.00,0:00:07.00,D,,0,0,0,,Al doilea\nDialogue: 0,0:00:01.50,0:00:06.00,D,,0,0,0,,{\\i1}Da{\\i0}, sigur\\Ncum să nu\nDialogue: 0,0:00:01.50,0:00:06.00,D,,0,0,0,,{\\p1}m 0 0 l 1 1{\\p0}\nComment: 0,0:00:01.50,0:00:06.00,D,,0,0,0,,nu\n";
        let all = parse(file.as_bytes(), None);
        assert_eq!(all[0], Line { from: 1.5, to: 6., text: "Da, sigur\ncum să nu".into() });
        assert_eq!(all.len(), 2);
        assert_eq!(seen(&all, 5.5), ["Da, sigur\ncum să nu", "Al doilea"]);
    }

    #[test]
    fn subtitles_that_count_pictures_are_read() {
        assert_eq!(parse(b"{25}{50}{y:i}unu|/doi\n{100}{150}trei", Some(25.)), [Line { from: 1., to: 2., text: "unu\ndoi".into() }, Line { from: 4., to: 6., text: "trei".into() }]);
        assert_eq!(parse(b"{1}{1}10\n{25}{50}unu", Some(25.))[0].from, 2.5);
        assert_eq!(parse(b"[INFORMATION]\n00:00:01.00,00:00:03.50\nunu[br]doi\n", None), [Line { from: 1., to: 3.5, text: "unu\ndoi".into() }]);
    }

    #[test]
    fn lines_inside_a_film_are_read() {
        assert_eq!(embedded("S_TEXT/ASS", "12,0,Default,,0,0,0,,{\\b1}Unu, doi{\\b0}\\Ntrei"), "Unu, doi\ntrei");
        assert_eq!(embedded("S_TEXT/UTF8", "<b>Unu</b>\ndoi"), "Unu\ndoi");
        assert_eq!(embedded("D_WEBVTT/SUBTITLES", "id\nalign:start\nUnu"), "Unu");
    }

    #[test]
    fn old_romanian_letters_are_read() {
        // "aşa ţi" as Windows wrote it in 2003.
        let all = parse(b"1\n00:00:01,000 --> 00:00:02,000\na\xbaa \xfei \xe3\n", None);
        assert_eq!(all[0].text, "așa ți ă");
    }

    #[test]
    fn the_romanian_one_goes_first() {
        let d = std::env::temp_dir().join(format!("filme-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for f in ["Film.srt", "Film.en.srt", "Film.ro.ass", "Filmul doi.srt"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        std::fs::write(d.join("Film.sub"), [0, 0, 1, 0xba, 0]).unwrap();
        assert_eq!(beside(&d.join("film.mkv")), [d.join("Film.ro.ass"), d.join("Film.srt"), d.join("Film.en.srt")]);
        assert_eq!(beside(&d.join("Filmul doi.mp4")), [d.join("Filmul doi.srt")]);
        assert!(beside(&d.join("Alt.mp4")).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }
}

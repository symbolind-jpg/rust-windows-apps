//! What a film's file says is inside it: picture, sound tracks, subtitles and chapters. Reads the
//! containers themselves (Matroska and WebM, MP4 and MOV, AVI), because Windows plays them but
//! doesn't tell about their subtitles, chapters, or what it couldn't play.

use std::fs::File;
use std::os::windows::fs::FileExt as _;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::subs::{self, Line};
use crate::veiled::Changes;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Sound,
    Words,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: u64,
    pub kind: Kind,
    /// As the file names it: `V_MPEGH/ISO/HEVC`, `mp4a`.
    pub codec: String,
    pub name: String,
    /// `ro`, `rum`, `eng`; empty when the file doesn't say.
    pub language: String,
    pub default: bool,
    /// Only the lines a film needs in every language (signs, another tongue).
    pub forced: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    pub at: f64,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inside {
    pub tracks: Vec<Track>,
    pub chapters: Vec<Chapter>,
    pub frames: Option<f64>,
    pub size: Option<(u32, u32)>,
    /// What to change in the file so that its sound tracks are not seen.
    pub silence: Changes,
}

impl Inside {
    pub fn of(&self, kind: Kind) -> impl Iterator<Item = &Track> {
        self.tracks.iter().filter(move |t| t.kind == kind)
    }
}

impl Track {
    /// Subtitles made of letters; the others are pictures.
    pub fn is_text(&self) -> bool {
        self.kind == Kind::Words && (self.codec.starts_with("S_TEXT/") || self.codec.starts_with("D_WEBVTT") || matches!(self.codec.as_str(), "S_ASS" | "S_SSA" | "tx3g" | "text"))
    }

    /// The codec as people call it.
    pub fn said(&self) -> String {
        let c = self.codec.trim();
        let starts = |all: &[&str]| all.iter().any(|s| c.starts_with(s));
        let name = match c {
            _ if starts(&["V_MPEG4/ISO/AVC", "avc1", "avc3", "H264", "h264", "X264", "x264"]) => "H.264",
            _ if starts(&["V_MPEGH", "hvc1", "hev1", "HEVC", "hevc", "H265", "h265", "dvh1", "dvhe"]) => "HEVC (H.265)",
            _ if starts(&["V_MPEGI", "vvc1", "vvi1"]) => "VVC (H.266)",
            _ if starts(&["V_AV1", "av01", "AV01"]) => "AV1",
            _ if starts(&["V_VP9", "vp09", "VP90"]) => "VP9",
            _ if starts(&["V_VP8", "vp08", "VP80"]) => "VP8",
            _ if starts(&["V_THEORA", "theo"]) => "Theora",
            _ if starts(&["V_FFV1", "FFV1"]) => "FFV1",
            _ if starts(&["V_PRORES", "apch", "apcn", "apcs", "apco", "ap4h", "ap4x"]) => "ProRes",
            _ if starts(&["AVdn", "AVdh"]) => "DNxHD",
            _ if starts(&["V_MPEG2", "mp2v", "mpg2", "MPG2"]) => "MPEG-2",
            _ if starts(&["V_MPEG1", "mpg1", "MPG1"]) => "MPEG-1",
            _ if starts(&["V_MPEG4", "mp4v", "XVID", "xvid", "DIVX", "divx", "DX50", "FMP4"]) => "MPEG-4 (DivX, Xvid)",
            _ if starts(&["DIV3", "div3", "MP43"]) => "DivX 3",
            _ if starts(&["V_REAL"]) => "RealVideo",
            _ if starts(&["MJPG", "mjpg", "mjpa", "jpeg", "V_MJPEG"]) => "Motion JPEG",
            _ if starts(&["mp4a.a9"]) => "DTS",
            _ if starts(&["mp4a.a5"]) => "Dolby Digital (AC-3)",
            _ if starts(&["mp4a.a6"]) => "Dolby Digital Plus (E-AC-3)",
            _ if starts(&["mp4a.69", "mp4a.6b"]) => "MP3",
            _ if starts(&["mp4a.dd"]) => "Vorbis",
            _ if starts(&["A_AAC", "mp4a"]) => "AAC",
            _ if starts(&["A_MPEG/L3", ".mp3", "0x0055"]) => "MP3",
            _ if starts(&["A_MPEG/L2", "0x0050"]) => "MP2",
            _ if starts(&["A_AC3", "ac-3", "0x2000"]) => "Dolby Digital (AC-3)",
            _ if starts(&["A_EAC3", "ec-3"]) => "Dolby Digital Plus (E-AC-3)",
            _ if starts(&["ac-4"]) => "Dolby AC-4",
            _ if starts(&["A_TRUEHD", "mlpa"]) => "Dolby TrueHD",
            _ if starts(&["A_DTS", "dtsc", "dtsh", "dtsl", "dtse", "0x2001"]) => "DTS",
            _ if starts(&["A_FLAC", "fLaC"]) => "FLAC",
            _ if starts(&["A_ALAC", "alac"]) => "ALAC",
            _ if starts(&["A_VORBIS"]) => "Vorbis",
            _ if starts(&["A_OPUS", "Opus"]) => "Opus",
            _ if starts(&["A_PCM", "sowt", "twos", "lpcm", "in24", "ipcm", "fpcm", "0x0001"]) => "PCM",
            _ if starts(&["S_HDMV/PGS"]) => "PGS",
            _ if starts(&["S_VOBSUB", "mp4s"]) => "VobSub",
            _ if starts(&["S_DVBSUB"]) => "DVB",
            _ if starts(&["S_TEXT/ASS", "S_TEXT/SSA", "S_ASS", "S_SSA"]) => "ASS",
            _ if starts(&["S_TEXT/UTF8", "S_TEXT/ASCII"]) => "SRT",
            _ if starts(&["S_TEXT/WEBVTT", "D_WEBVTT", "wvtt"]) => "WebVTT",
            _ if starts(&["tx3g", "text"]) => "MP4 Text",
            _ => c,
        };
        name.to_owned()
    }
}

/// The name of a language, for the codes films usually have. Kept as it is in the registry; shown
/// through `comun::t`.
pub fn language(code: &str) -> Option<&'static str> {
    Some(match code.split(['-', '_']).next()?.to_ascii_lowercase().as_str() {
        "ro" | "rum" | "ron" | "mol" => "Română",
        "en" | "eng" => "Engleză",
        "fr" | "fre" | "fra" => "Franceză",
        "de" | "ger" | "deu" => "Germană",
        "es" | "spa" => "Spaniolă",
        "it" | "ita" => "Italiană",
        "pt" | "por" => "Portugheză",
        "hu" | "hun" => "Maghiară",
        "ru" | "rus" => "Rusă",
        "uk" | "ukr" => "Ucraineană",
        "bg" | "bul" => "Bulgară",
        "sr" | "srp" => "Sârbă",
        "hr" | "hrv" => "Croată",
        "pl" | "pol" => "Poloneză",
        "cs" | "cze" | "ces" => "Cehă",
        "sk" | "slo" | "slk" => "Slovacă",
        "el" | "gre" | "ell" => "Greacă",
        "tr" | "tur" => "Turcă",
        "nl" | "dut" | "nld" => "Olandeză",
        "sv" | "swe" => "Suedeză",
        "no" | "nor" | "nob" | "nb" => "Norvegiană",
        "da" | "dan" => "Daneză",
        "fi" | "fin" => "Finlandeză",
        "ja" | "jpn" => "Japoneză",
        "ko" | "kor" => "Coreeană",
        "zh" | "chi" | "zho" => "Chineză",
        "ar" | "ara" => "Arabă",
        "he" | "heb" => "Ebraică",
        "hi" | "hin" => "Hindi",
        _ => return None,
    })
}
pub fn is_romanian(code: &str) -> bool {
    language(code) == Some("Română")
}

/// Parts of a file, read a piece at a time.
struct Source {
    file: File,
    len: u64,
    piece: usize,
    held: Vec<u8>,
    from: u64,
}

impl Source {
    fn open(path: &Path) -> Option<Self> {
        let file = File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        Some(Self { file, len, piece: 1 << 16, held: vec![], from: 0 })
    }

    fn get(&mut self, at: u64, n: usize) -> Option<&[u8]> {
        let end = at.checked_add(n as u64)?;
        if end > self.len {
            return None;
        }
        if at < self.from || end > self.from + self.held.len() as u64 {
            let want = n.max(self.piece).min((self.len - at) as usize);
            self.held.resize(want, 0);
            self.from = at;
            let mut got = 0;
            while got < want {
                match self.file.seek_read(&mut self.held[got..], at + got as u64) {
                    Ok(0) | Err(_) => break,
                    Ok(k) => got += k,
                }
            }
            self.held.truncate(got);
        }
        let i = (at - self.from) as usize;
        self.held.get(i..i + n)
    }
}

/// Everything known about a file, or nothing when it is of another kind.
pub fn look(path: &Path) -> Option<Inside> {
    let mut s = Source::open(path)?;
    let head = s.get(0, 12)?.to_vec();
    if head.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        return Some(mkv::look(&mut s)?.1);
    }
    if &head[..4] == b"RIFF" && &head[8..12] == b"AVI " {
        return Some(avi(&mut s));
    }
    if matches!(&head[4..8], b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip") {
        let (at, moov) = mp4::moov(&mut s)?;
        return Some(mp4::look(&moov, at));
    }
    None
}

/// Reads the lines of a text track and hands them over as they are found, those after `from`
/// first. `more` says whether to go on.
pub fn words(path: &Path, id: u64, from: f64, more: &mut dyn FnMut(Vec<Line>) -> bool) {
    let Some(mut s) = Source::open(path) else { return };
    let Some(head) = s.get(0, 4).map(<[u8]>::to_vec) else { return };
    if head == [0x1a, 0x45, 0xdf, 0xa3] {
        mkv::words(&mut s, id, from, more);
    } else if let Some((_, moov)) = mp4::moov(&mut s) {
        more(mp4::words(&mut s, &moov, id));
    }
}

fn be(b: &[u8]) -> u64 {
    b.iter().take(8).fold(0, |n, b| n << 8 | u64::from(*b))
}

fn avi(s: &mut Source) -> Inside {
    let mut inside = Inside::default();
    let n = s.len.min(1 << 16) as usize;
    let Some(b) = s.get(0, n) else { return inside };
    let le = |at: usize| b.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let mut at = 12;
    let mut kind = None;
    while at + 8 <= b.len() {
        let (name, size) = (&b[at..at + 4], le(at + 4) as usize);
        match name {
            // The lists of headers are gone into; the one with the film itself ends the search.
            b"LIST" if b.get(at + 8..at + 12) == Some(b"movi") => break,
            b"LIST" => {
                at += 12;
                continue;
            }
            b"strh" => {
                kind = match b.get(at + 8..at + 12) {
                    Some(b"vids") => Some(Kind::Picture),
                    Some(b"auds") => Some(Kind::Sound),
                    _ => None,
                };
                if kind == Some(Kind::Picture) && le(at + 28) > 0 {
                    inside.frames = Some(f64::from(le(at + 32)) / f64::from(le(at + 28)));
                }
            }
            b"strf" => {
                let codec = match kind {
                    Some(Kind::Picture) => {
                        inside.size = Some((le(at + 12), le(at + 16)));
                        b.get(at + 24..at + 28).map(|c| String::from_utf8_lossy(c).into_owned())
                    }
                    Some(Kind::Sound) => b.get(at + 8..at + 10).map(|c| format!("0x{:04x}", u16::from_le_bytes([c[0], c[1]]))),
                    _ => None,
                };
                if let (Some(kind), Some(codec)) = (kind, codec) {
                    let id = inside.tracks.len() as u64;
                    inside.tracks.push(Track { id, kind, codec, name: String::new(), language: String::new(), default: true, forced: false });
                }
            }
            _ => {}
        }
        at = at.saturating_add(8 + size + size % 2);
    }
    inside
}

mod mkv {
    use super::*;

    const SEGMENT: u32 = 0x1853_8067;
    const CLUSTER: u32 = 0x1f43_b675;
    const TRACKS: u32 = 0x1654_ae6b;
    const CHAPTERS: u32 = 0x1043_a770;
    const CUES: u32 = 0x1c53_bb6b;
    const INFO: u32 = 0x1549_a966;
    const SEEK: u32 = 0x114d_9b74;
    /// No list of tracks or places is longer than this.
    const MOST: u64 = 64 << 20;

    /// How the lines of a track are kept.
    #[derive(Clone, Debug, Default, PartialEq)]
    enum Packed {
        #[default]
        Plain,
        Zlib,
        /// The first bytes, the same in each, are kept once.
        Head(Vec<u8>),
        Unknown,
    }

    /// Where a line of subtitles is: the time, the group it is in, and its place in it.
    struct Cue {
        time: u64,
        track: u64,
        cluster: u64,
        within: Option<u64>,
    }

    pub struct Rest {
        /// A step of time, in seconds.
        step: f64,
        packed: Vec<(u64, Packed)>,
        cues: Vec<Cue>,
        first: u64,
    }

    struct El {
        id: u32,
        body: u64,
        /// Up to where; `None`: the file was still being written.
        end: Option<u64>,
    }

    fn element(s: &mut Source, at: u64) -> Option<El> {
        let n = s.len.saturating_sub(at).min(12) as usize;
        let b = s.get(at, n)?;
        let wide = b.first()?.leading_zeros() as usize + 1;
        if wide > 4 {
            return None;
        }
        let id = be(b.get(..wide)?) as u32;
        let (size, more) = number(b.get(wide..)?)?;
        let body = at + (wide + more) as u64;
        Some(El { id, body, end: size.and_then(|n| body.checked_add(n)) })
    }

    /// A number with its own length in front; `None` inside: not known.
    pub(super) fn number(b: &[u8]) -> Option<(Option<u64>, usize)> {
        let wide = b.first()?.leading_zeros() as usize + 1;
        if wide > 8 {
            return None;
        }
        let v = be(b.get(..wide)?) & ((1 << (7 * wide)) - 1);
        Some(((v != (1 << (7 * wide)) - 1).then_some(v), wide))
    }

    /// The parts of something already read.
    fn parts(b: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
        let mut at = 0;
        std::iter::from_fn(move || {
            let rest = b.get(at..)?;
            let wide = rest.first()?.leading_zeros() as usize + 1;
            if wide > 4 {
                return None;
            }
            let id = be(rest.get(..wide)?) as u32;
            let (size, more) = number(rest.get(wide..)?)?;
            let from = wide + more;
            let to = size.map_or(rest.len(), |n| from.saturating_add(n as usize)).min(rest.len());
            at += to.max(1);
            Some((id, rest.get(from..to)?))
        })
    }

    fn text(b: &[u8]) -> String {
        String::from_utf8_lossy(b).trim_end_matches('\0').to_owned()
    }

    fn whole(s: &mut Source, e: &El) -> Option<Vec<u8>> {
        let n = e.end?.checked_sub(e.body)?;
        if n > MOST { None } else { s.get(e.body, n as usize).map(<[u8]>::to_vec) }
    }

    pub fn look(s: &mut Source) -> Option<(Rest, Inside)> {
        let head = element(s, 0)?;
        let segment = element(s, head.end?)?;
        if segment.id != SEGMENT {
            return None;
        }
        let mut inside = Inside::default();
        let mut rest = Rest { step: 0.001, packed: vec![], cues: vec![], first: segment.body };
        let mut seen: Vec<u32> = vec![];
        let mut later: Vec<(u32, u64)> = vec![];
        let mut at = segment.body;
        while let Some(e) = element(s, at) {
            if e.id == CLUSTER {
                rest.first = at;
                break;
            }
            if e.id == SEEK {
                for (_, seek) in parts(&whole(s, &e)?).filter(|p| p.0 == 0x4dbb) {
                    let find = |id| parts(seek).find(|p| p.0 == id).map(|p| be(p.1));
                    if let (Some(id), Some(place)) = (find(0x53ab), find(0x53ac)) {
                        later.push((id as u32, segment.body.saturating_add(place)));
                    }
                }
            } else {
                seen.push(e.id);
                part(s, &e, &mut inside, &mut rest);
            }
            let Some(end) = e.end else { break };
            at = end;
        }
        for (id, at) in later {
            if !seen.contains(&id)
                && let Some(e) = element(s, at).filter(|e| e.id == id)
            {
                seen.push(id);
                part(s, &e, &mut inside, &mut rest);
            }
        }
        Some((rest, inside))
    }

    fn part(s: &mut Source, e: &El, inside: &mut Inside, rest: &mut Rest) {
        if !matches!(e.id, INFO | TRACKS | CHAPTERS | CUES) {
            return;
        }
        let Some(b) = whole(s, e) else { return };
        match e.id {
            INFO => {
                if let Some((_, n)) = parts(&b).find(|p| p.0 == 0x2a_d7b1) {
                    rest.step = be(n).max(1) as f64 / 1e9;
                }
            }
            TRACKS => {
                let mut start = 0;
                for (id, t) in parts(&b) {
                    let at = start;
                    start = (t.as_ptr().addr() - b.as_ptr().addr()) + t.len();
                    if id != 0xae {
                        continue;
                    }
                    let n = inside.tracks.len();
                    track(t, inside, rest);
                    if inside.tracks.get(n).is_some_and(|t| t.kind == Kind::Sound) {
                        // The name of room left empty.
                        inside.silence.push((e.body + at as u64, vec![0xec]));
                    }
                }
            }
            CHAPTERS => {
                let mut all = vec![];
                for (_, edition) in parts(&b).filter(|p| p.0 == 0x45b9) {
                    for (_, atom) in parts(edition).filter(|p| p.0 == 0xb6) {
                        let find = |id| parts(atom).find(|p| p.0 == id).map(|p| p.1);
                        if find(0x98).is_some_and(|h| be(h) == 1) {
                            continue;
                        }
                        let name = find(0x80).and_then(|d| parts(d).find(|p| p.0 == 0x85)).map(|p| text(p.1)).unwrap_or_default();
                        all.push(Chapter { at: find(0x91).map_or(0, be) as f64 / 1e9, name });
                    }
                    if !all.is_empty() {
                        break;
                    }
                }
                all.sort_by(|a, b| a.at.total_cmp(&b.at));
                inside.chapters = all;
            }
            _ => {
                for (_, point) in parts(&b).filter(|p| p.0 == 0xbb) {
                    let time = parts(point).find(|p| p.0 == 0xb3).map_or(0, |p| be(p.1));
                    for (_, place) in parts(point).filter(|p| p.0 == 0xb7) {
                        let find = |id| parts(place).find(|p| p.0 == id).map(|p| be(p.1));
                        if let (Some(track), Some(cluster)) = (find(0xf7), find(0xf1)) {
                            rest.cues.push(Cue { time, track, cluster, within: find(0xf0) });
                        }
                    }
                }
            }
        }
    }

    fn track(b: &[u8], inside: &mut Inside, rest: &mut Rest) {
        // A track that says nothing of its language is in English, by the format's own rule.
        let mut t = Track { id: 0, kind: Kind::Picture, codec: String::new(), name: String::new(), language: "eng".into(), default: true, forced: false };
        let (mut known, mut packed, mut extra, mut better) = (false, Packed::Plain, &[][..], None);
        for (id, v) in parts(b) {
            match id {
                0xd7 => t.id = be(v),
                0x83 => {
                    known = matches!(be(v), 1 | 2 | 0x11);
                    t.kind = match be(v) {
                        2 => Kind::Sound,
                        0x11 => Kind::Words,
                        _ => Kind::Picture,
                    };
                }
                0x86 => t.codec = text(v),
                0x22_b59c => t.language = text(v),
                0x22_b59d => better = Some(text(v)),
                0x536e => t.name = text(v),
                0x88 => t.default = be(v) == 1,
                0x55aa => t.forced = be(v) == 1,
                0x63a2 => extra = v,
                0x23_e383 if be(v) > 0 => {
                    if t.kind == Kind::Picture && inside.frames.is_none() {
                        inside.frames = Some(1e9 / be(v) as f64);
                    }
                }
                0xe0 => {
                    let find = |id| parts(v).find(|p| p.0 == id).map(|p| be(p.1) as u32);
                    if let (Some(w), Some(h), None) = (find(0xb0), find(0xba), inside.size) {
                        inside.size = Some((w, h));
                    }
                }
                0x6d80 => {
                    for (_, one) in parts(v).filter(|p| p.0 == 0x6240) {
                        let find = |id| parts(one).find(|p| p.0 == id).map(|p| p.1);
                        packed = match find(0x5034) {
                            Some(c) => match parts(c).find(|p| p.0 == 0x4254).map_or(0, |p| be(p.1)) {
                                0 => Packed::Zlib,
                                3 => Packed::Head(parts(c).find(|p| p.0 == 0x4255).map(|p| p.1.to_vec()).unwrap_or_default()),
                                _ => Packed::Unknown,
                            },
                            None => Packed::Unknown,
                        };
                    }
                }
                _ => {}
            }
        }
        if !known {
            return;
        }
        if let Some(l) = better {
            t.language = l;
        }
        if t.language == "und" {
            t.language.clear();
        }
        // Old films in this container name their codec the way AVI does.
        if t.codec == "V_MS/VFW/FOURCC"
            && let Some(c) = extra.get(16..20)
        {
            t.codec = String::from_utf8_lossy(c).into_owned();
        }
        rest.packed.push((t.id, packed));
        inside.tracks.push(t);
    }

    /// What is needed to read the lines of one track.
    struct Reading<'a> {
        track: u64,
        codec: &'a str,
        packed: Packed,
        step: f64,
    }

    impl Reading<'_> {
        /// The line in a block that is of this track.
        fn line(&self, block: &[u8], cluster: u64, lasts: Option<u64>) -> Option<Line> {
            let (track, wide) = number(block)?;
            if track? != self.track {
                return None;
            }
            let b = block.get(wide..)?;
            let within = i16::from_be_bytes([*b.first()?, *b.get(1)?]);
            let raw = b.get(3..)?;
            let from = cluster.saturating_add_signed(i64::from(within)) as f64 * self.step;
            let opened = match &self.packed {
                Packed::Plain => raw.to_vec(),
                Packed::Head(h) => [h, raw].concat(),
                Packed::Zlib => {
                    use std::io::Read as _;
                    let mut out = vec![];
                    flate2::read::ZlibDecoder::new(raw).take(1 << 20).read_to_end(&mut out).ok()?;
                    out
                }
                Packed::Unknown => return None,
            };
            let said = String::from_utf8_lossy(&opened);
            let text = subs::embedded(self.codec, said.trim_end_matches('\0'));
            // A line that doesn't say how long it stays is given the time to be read.
            let to = from + lasts.map_or(4., |n| n as f64 * self.step);
            (!text.is_empty()).then_some(Line { from, to, text })
        }

        /// The line in a group: the block, and how long it lasts.
        fn group(&self, b: &[u8], cluster: u64) -> Option<Line> {
            let lasts = parts(b).find(|p| p.0 == 0x9b).map(|p| be(p.1));
            self.line(parts(b).find(|p| p.0 == 0xa1)?.1, cluster, lasts)
        }
    }

    /// A line of subtitles is no longer than this; a picture's group is, and is stepped over.
    const LONGEST: u64 = 1 << 20;

    pub fn words(s: &mut Source, id: u64, from: f64, more: &mut dyn FnMut(Vec<Line>) -> bool) {
        let Some((rest, inside)) = look(s) else { return };
        let Some(t) = inside.tracks.iter().find(|t| t.id == id) else { return };
        let packed = rest.packed.iter().find(|p| p.0 == id).map(|p| p.1.clone()).unwrap_or_default();
        let r = Reading { track: id, codec: &t.codec, packed, step: rest.step };
        let mine: Vec<&Cue> = rest.cues.iter().filter(|c| c.track == id).collect();
        s.piece = 4096;
        let segment = rest.first;
        // Where the positions in the file are counted from.
        let Some(base) = element(s, 0).and_then(|h| h.end).and_then(|e| element(s, e)).map(|e| e.body) else { return };
        if !mine.is_empty() && mine.iter().all(|c| c.within.is_some()) {
            // The file has a list of where each line is.
            let mut found = vec![];
            for c in mine {
                let group = || -> Option<(u64, u64)> { Some((base.checked_add(c.cluster)?, c.within?)) };
                let Some((cluster, within)) = group() else { continue };
                let line = (|| {
                    let e = element(s, cluster).filter(|e| e.id == CLUSTER)?;
                    let block = element(s, e.body.checked_add(within)?)?;
                    let time = cluster_time(s, e.body)?;
                    one(s, &r, &block, time)
                })();
                found.extend(line);
            }
            more(found);
            return;
        }
        // Otherwise every group is stepped through, from the place being watched to the end and
        // then what is before it.
        let middle = rest.cues.iter().take_while(|c| c.time as f64 * rest.step <= from).last().and_then(|c| base.checked_add(c.cluster)).filter(|m| *m > segment);
        let end = s.len;
        if walk(s, &r, middle.unwrap_or(segment), end, more)
            && let Some(m) = middle
        {
            walk(s, &r, segment, m, more);
        }
    }

    fn cluster_time(s: &mut Source, body: u64) -> Option<u64> {
        let mut at = body;
        for _ in 0..8 {
            let e = element(s, at)?;
            if e.id == 0xe7 {
                return s.get(e.body, (e.end? - e.body).min(8) as usize).map(be);
            }
            at = e.end?;
        }
        None
    }

    fn one(s: &mut Source, r: &Reading<'_>, e: &El, time: u64) -> Option<Line> {
        let n = e.end?.checked_sub(e.body).filter(|n| *n < LONGEST)?;
        // The number of the track is at the start of the block; only a block of ours is read whole.
        match e.id {
            0xa3 => {
                let head = s.get(e.body, n.min(8) as usize)?;
                if number(head)?.0? != r.track {
                    return None;
                }
                r.line(s.get(e.body, n as usize)?, time, None)
            }
            0xa0 => {
                let first = element(s, e.body)?;
                if first.id == 0xa1 && number(s.get(first.body, 8.min(s.len.saturating_sub(first.body)) as usize)?)?.0? != r.track {
                    return None;
                }
                r.group(s.get(e.body, n as usize)?, time)
            }
            _ => None,
        }
    }

    fn walk(s: &mut Source, r: &Reading<'_>, from: u64, to: u64, more: &mut dyn FnMut(Vec<Line>) -> bool) -> bool {
        let (mut at, mut time) = (from, 0);
        let mut found = vec![];
        let mut told = Instant::now();
        while at < to
            && let Some(e) = element(s, at)
        {
            if told.elapsed() > Duration::from_millis(300) {
                told = Instant::now();
                if !more(std::mem::take(&mut found)) {
                    return false;
                }
            }
            match e.id {
                // Gone into: what is in it follows.
                CLUSTER | SEGMENT => {
                    at = e.body;
                    continue;
                }
                0xe7 => time = e.end.and_then(|end| s.get(e.body, (end - e.body).min(8) as usize)).map_or(time, be),
                0xa0 | 0xa3 => found.extend(one(s, r, &e, time)),
                _ => {}
            }
            let Some(end) = e.end else { break };
            at = end;
        }
        more(found)
    }
}

mod mp4 {
    use super::*;

    fn boxes(b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
        let mut at = 0;
        std::iter::from_fn(move || {
            let rest = b.get(at..)?;
            let mut head = 8;
            let size = match be(rest.get(..4)?) {
                0 => rest.len(),
                1 => {
                    head = 16;
                    be(rest.get(8..16)?) as usize
                }
                n => n as usize,
            };
            let body = rest.get(head..size.min(rest.len()))?;
            at = at.checked_add(size.max(8))?;
            Some((&rest[4..8], body))
        })
    }
    fn find<'a>(b: &'a [u8], path: &[&[u8]]) -> Option<&'a [u8]> {
        path.iter().try_fold(b, |b, name| boxes(b).find(|x| x.0 == *name).map(|x| x.1))
    }
    fn n32(b: &[u8], at: usize) -> Option<u32> {
        b.get(at..at + 4).map(|b| be(b) as u32)
    }

    /// The part of the file that tells about the rest, and where it starts.
    pub fn moov(s: &mut Source) -> Option<(u64, Vec<u8>)> {
        let mut at = 0;
        for _ in 0..1000 {
            let head = s.get(at, 8)?.to_vec();
            let (size, skip) = match be(&head[..4]) {
                0 => (s.len - at, 8),
                1 => (be(s.get(at + 8, 8)?), 16),
                n => (n, 8),
            };
            if &head[4..8] == b"moov" {
                let n = size.checked_sub(skip).filter(|n| *n < 256 << 20)?;
                return Some((at + skip, s.get(at + skip, n as usize)?.to_vec()));
            }
            at = at.checked_add(size.max(8))?;
        }
        None
    }

    struct Trak<'a> {
        id: u32,
        /// Steps of time in a second.
        rate: f64,
        table: &'a [u8],
        body: &'a [u8],
    }

    fn traks(moov: &[u8]) -> impl Iterator<Item = Trak<'_>> {
        boxes(moov).filter(|b| b.0 == b"trak").filter_map(|(_, body)| {
            let head = find(body, &[b"tkhd"])?;
            let id = n32(head, if head.first() == Some(&1) { 20 } else { 12 })?;
            let mdhd = find(body, &[b"mdia", b"mdhd"])?;
            let rate = n32(mdhd, if mdhd.first() == Some(&1) { 20 } else { 12 })?;
            Some(Trak { id, rate: f64::from(rate.max(1)), table: find(body, &[b"mdia", b"minf", b"stbl"])?, body })
        })
    }

    fn language(mdhd: &[u8]) -> Option<String> {
        let at = if mdhd.first() == Some(&1) { 32 } else { 20 };
        let n = u16::from_be_bytes([*mdhd.get(at)?, *mdhd.get(at + 1)?]);
        let l: String = [n >> 10 & 31, n >> 5 & 31, n & 31].iter().map(|c| char::from(*c as u8 + 0x60)).collect();
        (l != "und" && l.chars().all(|c| c.is_ascii_lowercase())).then_some(l)
    }

    pub fn look(moov: &[u8], start: u64) -> Inside {
        let mut inside = Inside::default();
        // A track of names that another one points at holds the chapters.
        let pointed: Vec<u32> = traks(moov).filter_map(|t| find(t.body, &[b"tref", b"chap"])).flat_map(|b| b.as_chunks::<4>().0.iter().map(|c| u32::from_be_bytes(*c))).collect();
        for t in traks(moov) {
            let (Some(mdhd), Some(hdlr)) = (find(t.body, &[b"mdia", b"mdhd"]), find(t.body, &[b"mdia", b"hdlr"])) else { continue };
            let kind = match hdlr.get(8..12) {
                Some(b"vide") => Kind::Picture,
                Some(b"soun") => Kind::Sound,
                Some(b"sbtl" | b"text" | b"subt" | b"subp") => Kind::Words,
                _ => continue,
            };
            if pointed.contains(&t.id) {
                continue;
            }
            let stsd = find(t.table, &[b"stsd"]).unwrap_or_default();
            let mut codec = stsd.get(12..16).map(|c| String::from_utf8_lossy(c).into_owned()).unwrap_or_default();
            if codec == "mp4a"
                && let Some(kind) = said_inside(stsd)
            {
                codec = format!("mp4a.{kind:02x}");
            }
            let tkhd = find(t.body, &[b"tkhd"]).unwrap_or_default();
            let after = if tkhd.first() == Some(&1) { 52 } else { 40 };
            if kind == Kind::Picture && inside.size.is_none() {
                let side = |at| n32(tkhd, at).map_or(0, |n| n >> 16);
                inside.size = Some((side(after + 36), side(after + 40))).filter(|s| s.0 > 0 && s.1 > 0);
                inside.frames = find(t.table, &[b"stts"]).and_then(|b| n32(b, 12)).filter(|n| *n > 0).map(|n| t.rate / f64::from(n));
            }
            if kind == Kind::Sound {
                // Its name is the last thing before what is in it.
                let at = t.body.as_ptr().addr() - moov.as_ptr().addr() - 4;
                inside.silence.push((start + at as u64, b"free".to_vec()));
            }
            let on = tkhd.get(3).is_some_and(|f| f & 1 == 1);
            inside.tracks.push(Track { id: u64::from(t.id), kind, codec, name: String::new(), language: language(mdhd).unwrap_or_default(), default: on, forced: false });
        }
        // The short list some programs write beside it: a time and a name for each.
        if let Some(b) = find(moov, &[b"udta", b"chpl"]) {
            let mut at = 9;
            while let Some(time) = b.get(at..at + 8) {
                let Some(name) = b.get(at + 8).and_then(|n| b.get(at + 9..at + 9 + usize::from(*n))) else { break };
                inside.chapters.push(Chapter { at: be(time) as f64 / 1e7, name: String::from_utf8_lossy(name).into_owned() });
                at += 9 + name.len();
            }
        }
        inside
    }

    /// `mp4a` is a name for many kinds of sound; which one is said in the `esds` part.
    pub fn said_inside(stsd: &[u8]) -> Option<u8> {
        let at = stsd.windows(4).position(|w| w == b"esds")?;
        // Past the version; each part is a letter and a length written on one to four bytes.
        let mut b = stsd.get(at + 8..)?;
        let mut part = |want: u8, skip: usize| {
            let (tag, rest) = b.split_first()?;
            let long = rest.iter().take(4).position(|x| x & 0x80 == 0)? + 1;
            b = rest.get(long + skip..)?;
            (*tag == want).then_some(())
        };
        part(3, 3)?;
        part(4, 0)?;
        b.first().copied()
    }

    /// Where each piece of a track is, and when: from, to, place, length.
    fn samples(t: &Trak<'_>) -> Option<Vec<(f64, f64, u64, usize)>> {
        let get = |name: &[u8]| find(t.table, &[name]);
        let (times, runs, sizes) = (get(b"stts")?, get(b"stsc")?, get(b"stsz")?);
        let places: Vec<u64> = match get(b"stco") {
            Some(b) => b.get(8..)?.as_chunks::<4>().0.iter().map(|c| be(c)).collect(),
            None => get(b"co64")?.get(8..)?.as_chunks::<8>().0.iter().map(|c| be(c)).collect(),
        };
        let (same, count) = (n32(sizes, 4)?, n32(sizes, 8)? as usize);
        let count = count.min(1 << 20);
        let size = |i: usize| if same > 0 { Some(same as usize) } else { n32(sizes, 12 + i * 4).map(|n| n as usize) };
        let runs: Vec<[u8; 12]> = runs.get(8..)?.as_chunks::<12>().0.to_vec();
        let mut long = times.get(8..)?.as_chunks::<8>().0.iter().flat_map(|c| std::iter::repeat_n(be(&c[4..]), (be(&c[..4]) as usize).min(1 << 20)));
        let (mut all, mut clock) = (vec![], 0u64);
        for (chunk, place) in places.iter().enumerate() {
            let run = runs.iter().rev().find(|r| be(&r[..4]) as usize <= chunk + 1)?;
            let mut at = *place;
            for _ in 0..be(&run[4..8]) {
                let i = all.len();
                if i >= count {
                    return Some(all);
                }
                let (n, lasts) = (size(i)?, long.next().unwrap_or(0));
                all.push((clock as f64 / t.rate, (clock + lasts) as f64 / t.rate, at, n));
                clock += lasts;
                at += n as u64;
            }
        }
        Some(all)
    }

    pub fn words(s: &mut Source, moov: &[u8], id: u64) -> Vec<Line> {
        let Some(all) = traks(moov).find(|t| u64::from(t.id) == id).and_then(|t| samples(&t)) else { return vec![] };
        all.into_iter()
            .filter(|p| p.3 > 2 && p.3 < 1 << 20)
            .filter_map(|(from, to, at, n)| {
                let b = s.get(at, n)?;
                let long = usize::from(u16::from_be_bytes([b[0], b[1]]));
                let text = String::from_utf8_lossy(b.get(2..2 + long)?).replace('\r', "\n").trim().to_owned();
                (!text.is_empty()).then_some(Line { from, to, text })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An element: its name, its length, what is in it.
    fn el(id: u32, body: &[u8]) -> Vec<u8> {
        let name: Vec<u8> = id.to_be_bytes().into_iter().skip_while(|b| *b == 0).collect();
        [name, (0x1000_0000 | body.len() as u32).to_be_bytes().to_vec(), body.to_vec()].concat()
    }
    fn file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("filme-{}-{name}", std::process::id()));
        std::fs::write(&p, bytes).unwrap();
        p
    }
    fn block(track: u8, at: i16, said: &[u8]) -> Vec<u8> {
        [&[0x80 | track][..], &at.to_be_bytes(), &[0], said].concat()
    }

    fn film() -> Vec<u8> {
        let track = |n: u8, kind: u8, codec: &str, more: &[Vec<u8>]| el(0xae, &[vec![el(0xd7, &[n]), el(0x83, &[kind]), el(0x86, codec.as_bytes())], more.to_vec()].concat().concat());
        let packed = el(0x6d80, &el(0x6240, &el(0x5034, &[el(0x4254, &[3]), el(0x4255, b"A")].concat())));
        let tracks = [
            track(1, 1, "V_MPEGH/ISO/HEVC", &[el(0x23_e383, &40_000_000u32.to_be_bytes()), el(0xe0, &[el(0xb0, &[7, 0x80]), el(0xba, &[4, 0x38])].concat())]),
            track(2, 2, "A_DTS", &[el(0x22_b59c, b"und")]),
            track(3, 17, "S_TEXT/UTF8", &[el(0x22_b59c, b"rum"), el(0x536e, "Întreg".as_bytes()), el(0x88, &[0]), packed]),
            track(4, 17, "S_HDMV/PGS", &[]),
        ]
        .concat();
        let atom = |s: u64, name: &str| el(0xb6, &[el(0x91, &(s * 1_000_000_000).to_be_bytes()), el(0x80, &el(0x85, name.as_bytes()))].concat());
        let chapters = el(0x45b9, &[atom(60, "Doi"), atom(0, "Unu")].concat());
        let group = el(0xa0, &[el(0xa1, &block(3, 500, b"<i>poi</i>")), el(0x9b, &[7, 0xd0])].concat());
        let first = el(0x1f43_b675, &[el(0xe7, &[3, 0xe8]), el(0xa3, &block(1, 0, &[9; 5000])), group].concat());
        let second = el(0x1f43_b675, &[el(0xe7, &[0x13, 0x88]), el(0xa3, &block(3, -100, b" doua"))].concat());
        // The group of everything has no length, as when the file is written while it is recorded.
        [el(0x1a45_dfa3, b""), vec![0x18, 0x53, 0x80, 0x67, 0xff], el(0x1549_a966, &el(0x2a_d7b1, &1_000_000u32.to_be_bytes())), el(0x1654_ae6b, &tracks), el(0x1043_a770, &chapters), first, second].concat()
    }

    #[test]
    fn a_matroska_film_tells_what_is_inside() {
        let p = file("a.mkv", &film());
        let i = look(&p).unwrap();
        assert_eq!(i.tracks.len(), 4);
        assert_eq!((i.frames, i.size), (Some(25.), Some((1920, 1080))));
        assert_eq!((i.tracks[0].said().as_str(), i.tracks[1].said().as_str()), ("HEVC (H.265)", "DTS"));
        assert_eq!((i.tracks[0].language.as_str(), i.tracks[1].language.as_str(), i.tracks[2].language.as_str()), ("eng", "", "rum"));
        assert_eq!((i.tracks[2].name.as_str(), i.tracks[2].default, i.tracks[2].is_text(), i.tracks[3].is_text()), ("Întreg", false, true, false));
        let (at, name) = &i.silence[0];
        assert_eq!((i.silence.len(), film()[*at as usize], name.as_slice()), (1, 0xae, &[0xec][..]));
        assert_eq!(film()[*at as usize + 5..][..6], el(0xd7, &[2])[..6]);
        assert_eq!(i.chapters, [Chapter { at: 0., name: "Unu".into() }, Chapter { at: 60., name: "Doi".into() }]);
        let mut lines = vec![];
        words(&p, 3, 0., &mut |l| {
            lines.extend(l);
            true
        });
        // Each line is missing its first letter in the file: it is the same in all of them.
        assert_eq!(lines, [Line { from: 1.5, to: 3.5, text: "Apoi".into() }, Line { from: 4.9, to: 8.9, text: "A doua".into() }]);
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn broken_files_are_left_alone() {
        let whole = film();
        for cut in (0..whole.len()).step_by(7) {
            let p = file("b.mkv", &whole[..cut]);
            let _ = look(&p);
            words(&p, 3, 0., &mut |_| true);
            std::fs::remove_file(p).unwrap();
        }
        for i in (0..400).step_by(3) {
            let mut b = whole.clone();
            b[i] = !b[i];
            let p = file("c.mkv", &b);
            let _ = look(&p);
            words(&p, 3, 0., &mut |_| true);
            std::fs::remove_file(p).unwrap();
        }
    }

    #[test]
    fn numbers_carry_their_length() {
        assert_eq!(mkv::number(&[0x81]), Some((Some(1), 1)));
        assert_eq!(mkv::number(&[0x40, 0x02]), Some((Some(2), 2)));
        assert_eq!(mkv::number(&[0xff]), Some((None, 1)));
        assert_eq!(mkv::number(&[0]), None);
        assert_eq!(mkv::number(&[]), None);
    }

    fn bx(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&(8 + body.len() as u32).to_be_bytes()[..], name, body].concat()
    }
    fn n(all: &[u32]) -> Vec<u8> {
        all.iter().flat_map(|n| n.to_be_bytes()).collect()
    }

    #[test]
    fn an_mp4_film_tells_what_is_inside() {
        // Two lines, one after a second of nothing, in one piece at the end of the file.
        let said = [&[0u8, 0][..], &[0, 5], "Bună".as_bytes()].concat();
        let make = |place: u32| {
            let table = [bx(b"stsd", &[&n(&[0, 1, 16])[..], b"tx3g", &[0; 8]].concat()), bx(b"stts", &n(&[0, 2, 1, 1000, 1, 2000])), bx(b"stsc", &n(&[0, 1, 1, 2, 1])), bx(b"stsz", &n(&[0, 0, 2, 2, 7])), bx(b"stco", &n(&[0, 1, place]))].concat();
            let mdhd = [&n(&[0, 0, 0, 1000, 3000])[..], &((18u16 << 10 | 15 << 5 | 14).to_be_bytes()), &[0, 0]].concat();
            let mut tkhd = n(&[1, 0, 0, 7, 0, 3000]);
            tkhd.extend([0; 60]);
            let trak = bx(b"trak", &[bx(b"tkhd", &tkhd), bx(b"mdia", &[bx(b"mdhd", &mdhd), bx(b"hdlr", &[&n(&[0, 0])[..], b"sbtl", &[0; 13]].concat()), bx(b"minf", &bx(b"stbl", &table))].concat())].concat());
            [bx(b"ftyp", b"isom0000"), bx(b"moov", &trak)].concat()
        };
        let head = make(0).len() as u32;
        let p = file("a.mp4", &[make(head + 8), bx(b"mdat", &said)].concat());
        let i = look(&p).unwrap();
        assert_eq!(i.tracks, [Track { id: 7, kind: Kind::Words, codec: "tx3g".into(), name: String::new(), language: "ron".into(), default: true, forced: false }]);
        let mut lines = vec![];
        words(&p, 7, 0., &mut |l| {
            lines.extend(l);
            true
        });
        assert_eq!(lines, [Line { from: 1., to: 3., text: "Bună".into() }]);
        let whole = std::fs::read(&p).unwrap();
        for cut in 0..whole.len() {
            std::fs::write(&p, &whole[..cut]).unwrap();
            let _ = look(&p);
            words(&p, 7, 0., &mut |_| true);
        }
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn the_sound_of_an_mp4_is_named_by_what_is_in_it() {
        let made = |kind: u8| [&[0; 16][..], b"esds", &[0; 4], &[3, 0x80, 0x80, 0x80, 34, 0, 1, 0], &[4, 20, kind, 0x15]].concat();
        assert_eq!([mp4::said_inside(&made(0x40)), mp4::said_inside(&made(0xa9)), mp4::said_inside(b"esds"), mp4::said_inside(&[])], [Some(0x40), Some(0xa9), None, None]);
        let said = |c: &str| Track { id: 1, kind: Kind::Sound, codec: c.into(), name: String::new(), language: String::new(), default: true, forced: false }.said();
        assert_eq!([said("mp4a.a9"), said("mp4a.40"), said("mp4a")], ["DTS", "AAC", "AAC"].map(str::to_owned));
    }

    #[test]
    fn languages_are_named() {
        assert_eq!([language("ro-RO"), language("rum"), language("eng"), language("xx")], [Some("Română"), Some("Română"), Some("Engleză"), None]);
        assert!(is_romanian("ron") && !is_romanian(""));
    }
}

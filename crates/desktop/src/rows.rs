//! What stands in the menu, from what was pressed.

use arke_ui::assets::Icon;
use comun::t;

use crate::desk;
use crate::shell::{Item, Seen, Sort};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    New,
    View,
    Sort,
    With,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Do {
    Open,
    /// One of the programs of the file, by its number.
    With(usize),
    OtherProgram,
    Admin,
    Show,
    Cut,
    Copy,
    CopyPath,
    Rename,
    Shortcut,
    Zip,
    Bin,
    Properties,
    NewFolder,
    NewText,
    NewNote,
    Paste,
    Undo,
    Size(i32),
    Arrange,
    Grid,
    Icons,
    Sort(Sort),
    Refresh,
    Arke,
    Terminal,
    Capture,
    Screens,
    Wallpaper,
    Windows,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Do { text: String, icon: Option<Icon>, keys: &'static str, on: bool, can: bool, act: Do },
    More { text: &'static str, icon: Icon, part: Part },
    Line,
}

impl Row {
    fn icon(mut self, i: Icon) -> Self {
        if let Self::Do { icon, .. } = &mut self {
            *icon = Some(i);
        }
        self
    }
    fn keys(mut self, k: &'static str) -> Self {
        if let Self::Do { keys, .. } = &mut self {
            *keys = k;
        }
        self
    }
    fn on(mut self, yes: bool) -> Self {
        if let Self::Do { on, .. } = &mut self {
            *on = yes;
        }
        self
    }
    fn can(mut self, yes: bool) -> Self {
        if let Self::Do { can, .. } = &mut self {
            *can = yes;
        }
        self
    }
    /// Whether the arrow keys stop on it.
    pub const fn stops(&self) -> bool {
        matches!(self, Self::Do { can: true, .. } | Self::More { .. })
    }
    pub fn text(&self) -> &str {
        match self {
            Self::Do { text, .. } => text,
            Self::More { text, .. } => text,
            Self::Line => "",
        }
    }
}

fn row(text: impl Into<String>, act: Do) -> Row {
    Row::Do { text: text.into(), icon: None, keys: "", on: false, can: true, act }
}

/// Which of our other programs are installed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ours {
    pub arke: bool,
    pub terminal: bool,
    pub capture: bool,
    pub settings: bool,
    pub notes: bool,
}

pub const ARKE: (&str, &str) = ("Arke", "arke.exe");
pub const TERMINAL: (&str, &str) = ("Forja", "forja.exe");
pub const CAPTURE: (&str, &str) = ("CapturileMele", "capturi.exe");
pub const SETTINGS: (&str, &str) = ("SetarileMele", "setari.exe");
pub const NOTES: (&str, &str) = ("NotiteleMele", "notite.exe");

impl Ours {
    pub fn here() -> Self {
        let has = |p: (&str, &str)| desk::program(p.0, p.1).is_some();
        Self { arke: has(ARKE), terminal: has(TERMINAL), capture: has(CAPTURE), settings: has(SETTINGS), notes: has(NOTES) }
    }
}

/// Files that Windows can start as an administrator.
fn is_program(it: &Item) -> bool {
    let to = it.leads_to.as_deref().or(it.path.as_deref());
    to.and_then(|p| p.extension()).is_some_and(|e| ["exe", "bat", "cmd", "msi", "msc"].iter().any(|k| e.eq_ignore_ascii_case(k)))
}

/// The menu itself.
pub fn first(seen: &Seen, ours: Ours) -> Vec<Row> {
    // Two lines never stand together, nor one at an end.
    let mut all = if seen.items.is_empty() { empty(seen, ours) } else { icons(&seen.items, ours) };
    all.dedup_by(|a, b| *a == Row::Line && *b == Row::Line);
    all
}

fn icons(items: &[Item], ours: Ours) -> Vec<Row> {
    let one = (items.len() == 1).then(|| &items[0]);
    let every = |f: fn(&Item) -> bool| items.iter().all(f);
    let files = every(|i| i.path.is_some());
    let mut all = vec![row(t("Deschide"), Do::Open).icon(Icon::Open).keys("Enter")];
    if let Some(it) = one {
        if it.path.is_some() && !it.folder && !is_program(it) {
            all.push(Row::More { text: t("Deschide cu"), icon: Icon::OpenWith, part: Part::With });
        }
        if is_program(it) {
            all.push(row(t("Pornește ca administrator"), Do::Admin).icon(Icon::UacShieldBase));
        }
        if ours.arke && it.leads_to.is_some() {
            all.push(row(t("Arată în Arke"), Do::Show).icon(Icon::Folder));
        }
    }
    all.push(Row::Line);
    if every(|i| i.can_move) {
        all.push(row(t("Taie"), Do::Cut).icon(Icon::Cut).keys("Ctrl+X"));
    }
    if every(|i| i.can_copy) {
        all.push(row(t("Copiază"), Do::Copy).icon(Icon::Copy).keys("Ctrl+C"));
    }
    if files {
        all.push(row(t("Copiază calea"), Do::CopyPath).icon(Icon::CopyPath));
    }
    all.push(Row::Line);
    if one.is_some_and(|i| i.can_rename) {
        all.push(row(t("Redenumește"), Do::Rename).icon(Icon::Rename).keys("F2"));
    }
    all.push(row(t("Fă o comandă rapidă"), Do::Shortcut).icon(Icon::Link));
    if files {
        all.push(row(t("Fă o arhivă zip"), Do::Zip).icon(Icon::Zip));
    }
    if every(|i| i.can_delete) {
        all.push(row(t("Mută la coșul de gunoi"), Do::Bin).icon(Icon::Trash).keys("Delete"));
    }
    all.push(Row::Line);
    if every(|i| i.has_properties) {
        all.push(row(t("Proprietăți"), Do::Properties).icon(Icon::Info).keys("Alt+Enter"));
    }
    all.push(row(t("Meniul Windows"), Do::Windows).icon(Icon::More).keys("Shift"));
    all
}

fn empty(seen: &Seen, ours: Ours) -> Vec<Row> {
    let mut all = vec![
        Row::More { text: t("Nou"), icon: Icon::Plus, part: Part::New },
        row(t("Lipește"), Do::Paste).icon(Icon::Paste).keys("Ctrl+V").can(seen.can_paste),
        row(t("Anulează ultima schimbare"), Do::Undo).icon(Icon::Undo).keys("Ctrl+Z"),
        Row::Line,
        Row::More { text: t("Aranjare"), icon: Icon::ViewGrid, part: Part::View },
        Row::More { text: t("Sortează după"), icon: Icon::Sort, part: Part::Sort },
        row(t("Reîmprospătează"), Do::Refresh).icon(Icon::Refresh).keys("F5"),
        Row::Line,
    ];
    if ours.arke {
        all.push(row(t("Deschide în Arke"), Do::Arke).icon(Icon::Folder));
    }
    if ours.terminal {
        all.push(row(t("Terminal aici"), Do::Terminal).icon(Icon::Terminal));
    }
    if ours.capture {
        all.push(row(t("Captură de ecran"), Do::Capture).icon(Icon::Camera));
    }
    all.push(Row::Line);
    if ours.settings {
        all.push(row(t("Setări ecran"), Do::Screens).icon(Icon::Monitor));
        all.push(row(t("Schimbă fundalul"), Do::Wallpaper).icon(Icon::Image));
    }
    all.push(row(t("Meniul Windows"), Do::Windows).icon(Icon::More).keys("Shift"));
    all
}

/// What a row with an arrow opens. `programs`: `None` while they are still looked for.
pub fn part(part: Part, seen: &Seen, programs: Option<&[String]>, ours: Ours) -> Vec<Row> {
    let s = &seen.shown;
    match part {
        Part::New => {
            let mut all = vec![row(t("Folder"), Do::NewFolder).icon(Icon::FolderPlus), row(t("Fișier text"), Do::NewText).icon(Icon::FileExt)];
            if ours.notes {
                all.push(row(t("Notiță"), Do::NewNote).icon(Icon::Note));
            }
            all
        }
        Part::View => vec![
            row(t("Pictograme mari"), Do::Size(96)).on(s.size > 64),
            row(t("Pictograme medii"), Do::Size(48)).on(s.size > 40 && s.size <= 64),
            row(t("Pictograme mici"), Do::Size(32)).on(s.size <= 40),
            Row::Line,
            row(t("Se aranjează singure"), Do::Arrange).on(s.arranged).can(s.icons),
            row(t("Aliniate la grilă"), Do::Grid).on(s.grid).can(s.icons),
            Row::Line,
            row(t("Arată pictogramele"), Do::Icons).on(s.icons),
        ],
        Part::Sort => {
            let by = |text, k| row(text, Do::Sort(k)).on(s.sort == Some(k));
            vec![by(t("Nume"), Sort::Name), by(t("Mărime"), Sort::Size), by(t("Tip"), Sort::Kind), by(t("Data schimbării"), Sort::Date)]
        }
        Part::With => {
            let mut all: Vec<Row> = programs.map_or_else(|| vec![row(t("Caut programele…"), Do::OtherProgram).can(false)], |p| p.iter().enumerate().map(|(i, n)| row(n.clone(), Do::With(i))).collect());
            if !all.is_empty() {
                all.push(Row::Line);
            }
            all.push(row(t("Alt program…"), Do::OtherProgram));
            all
        }
    }
}

/// The next row the keys stop on, going round; `from` is where they are.
pub fn next(all: &[Row], from: Option<usize>, back: bool) -> Option<usize> {
    let n = all.len();
    let start = from.unwrap_or(if back { 0 } else { n.wrapping_sub(1) });
    (1..=n).map(|k| if back { (start + n * 2 - k) % n } else { (start + k) % n }).find(|&i| all[i].stops())
}

/// The next row that starts with this letter, with or without its marks.
pub fn by_letter(all: &[Row], from: Option<usize>, letter: char) -> Option<usize> {
    let plain = |c: char| match c.to_lowercase().next().unwrap_or(c) {
        'ă' | 'â' => 'a',
        'î' => 'i',
        'ș' | 'ş' => 's',
        'ț' | 'ţ' => 't',
        c => c,
    };
    let n = all.len();
    let start = from.map_or(0, |f| f + 1);
    (0..n).map(|k| (start + k) % n).find(|&i| all[i].stops() && all[i].text().chars().next().is_some_and(|c| plain(c) == plain(letter)))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    const ALL: Ours = Ours { arke: true, terminal: true, capture: true, settings: true, notes: true };

    fn acts(all: &[Row]) -> Vec<Do> {
        all.iter().filter_map(|r| if let Row::Do { act, can: true, .. } = r { Some(*act) } else { None }).collect()
    }
    fn file(name: &str) -> Item {
        let path = PathBuf::from(r"C:\Birou").join(name);
        Item { name: name.into(), path: Some(path.clone()), leads_to: Some(path), can_copy: true, can_move: true, can_rename: true, can_delete: true, has_properties: true, ..Item::default() }
    }
    fn whole(all: &[Row]) {
        assert!(all.first() != Some(&Row::Line) && all.last() != Some(&Row::Line));
        assert!(!all.windows(2).any(|w| w[0] == Row::Line && w[1] == Row::Line));
    }

    #[test]
    fn a_file_opens_with_other_programs_and_a_program_as_administrator() {
        let doc = first(&Seen { items: vec![file("a.pdf")], ..Seen::default() }, ALL);
        whole(&doc);
        assert!(doc.iter().any(|r| matches!(r, Row::More { part: Part::With, .. })));
        assert!(!acts(&doc).contains(&Do::Admin));
        let mut link = file("Joc.lnk");
        link.leads_to = Some(r"C:\Jocuri\joc.EXE".into());
        let link = first(&Seen { items: vec![link], ..Seen::default() }, ALL);
        assert!(acts(&link).contains(&Do::Admin) && acts(&link).contains(&Do::Show));
        assert!(!link.iter().any(|r| matches!(r, Row::More { .. })));
    }

    #[test]
    fn the_recycle_bin_cannot_be_cut_deleted_or_zipped() {
        let bin = Item { name: "Coș".into(), has_properties: true, can_rename: true, folder: true, ..Item::default() };
        let all = first(&Seen { items: vec![bin], ..Seen::default() }, ALL);
        whole(&all);
        for no in [Do::Cut, Do::Copy, Do::CopyPath, Do::Bin, Do::Zip, Do::Show, Do::Admin] {
            assert!(!acts(&all).contains(&no), "{no:?}");
        }
        assert!(acts(&all).contains(&Do::Open) && acts(&all).contains(&Do::Properties));
    }

    #[test]
    fn several_have_no_rename_and_no_single_file_rows() {
        let all = first(&Seen { items: vec![file("a.pdf"), file("b.exe")], ..Seen::default() }, ALL);
        whole(&all);
        assert!(!acts(&all).contains(&Do::Rename) && !acts(&all).contains(&Do::Admin));
        assert!(acts(&all).contains(&Do::Zip) && acts(&all).contains(&Do::Bin));
    }

    #[test]
    fn the_empty_place_pastes_only_when_there_is_something() {
        let mut seen = Seen::default();
        assert!(!acts(&first(&seen, ALL)).contains(&Do::Paste));
        seen.can_paste = true;
        assert!(acts(&first(&seen, ALL)).contains(&Do::Paste));
        // Without our other programs their rows are gone, and nothing is left double.
        let bare = first(&seen, Ours::default());
        whole(&bare);
        assert!(!acts(&bare).contains(&Do::Terminal));
    }

    #[test]
    fn the_keys_go_round_over_lines_and_grey_rows() {
        let all = [row("Unu", Do::Open), Row::Line, row("Doi", Do::Cut).can(false), row("Șase", Do::Copy)];
        assert_eq!(next(&all, None, false), Some(0));
        assert_eq!(next(&all, Some(0), false), Some(3));
        assert_eq!(next(&all, Some(3), false), Some(0));
        assert_eq!(next(&all, None, true), Some(3));
        assert_eq!(next(&all, Some(0), true), Some(3));
        assert_eq!(by_letter(&all, None, 's'), Some(3));
        assert_eq!(by_letter(&all, None, 'd'), None);
        assert_eq!(next(&[Row::Line], None, false), None);
    }
}

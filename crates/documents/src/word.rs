//! Word files: what is on the page, and simple changes to it. Only what is changed is written
//! again, so the rest of the file stays as Word made it.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use gpui::{Image, ImageFormat};

use crate::pack::{Failed, Pack};
use crate::xml::{El, Node, Part};

const BODY: &str = "word/document.xml";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// How a run of letters looks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub caps: bool,
    hidden: bool,
    /// Pixels at 100%.
    pub size: f32,
    pub color: Option<u32>,
    pub back: Option<u32>,
    pub font: Option<String>,
}

/// How a paragraph sits; all in pixels at 100%.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    pub align: Align,
    pub left: f32,
    pub right: f32,
    /// The first line, seen from `left`.
    pub first: f32,
    pub before: f32,
    pub after: f32,
    /// How many times the height of the letters.
    pub line: f32,
    list: Option<(String, usize)>,
    new_page: bool,
}

#[derive(Clone)]
pub struct Picture {
    /// `None`: of a kind that cannot be drawn.
    pub image: Option<Arc<Image>>,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone)]
pub struct Par {
    path: Vec<usize>,
    /// Headers and text boxes are only shown.
    pub fixed: bool,
    pub shape: Shape,
    pub marker: Option<String>,
    pub text: String,
    pub runs: Vec<(Range<usize>, Look)>,
    pub pictures: Vec<Picture>,
    /// What typing in an empty paragraph looks like.
    pub look: Look,
}

pub struct Cell {
    pub blocks: Vec<Block>,
    pub width: f32,
    pub back: Option<u32>,
    /// Goes on from the cell above.
    pub under: bool,
}

pub enum Block {
    /// An index into `Word::pars`.
    Par(usize),
    Table { rows: Vec<Vec<Cell>>, lines: bool },
    NewPage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Bold,
    Italic,
    Underline,
}

pub type Place = (usize, usize);

/// Nodes that took the place of others, and how to put them back.
struct Splice {
    at: Vec<usize>,
    from: usize,
    remove: usize,
    put: Vec<Node>,
}

struct Step {
    back: Vec<Splice>,
    caret: Place,
    /// Letters typed one after another are taken back together.
    typed: Option<Place>,
}

#[derive(Default)]
struct Style {
    based: Option<String>,
    next: Option<String>,
    el: Option<El>,
}

#[derive(Default)]
struct Styles {
    all: HashMap<String, Style>,
    normal: Option<String>,
    defaults: (Option<El>, Option<El>),
}

struct Level {
    format: String,
    text: String,
    start: usize,
    ppr: Option<El>,
}

pub struct Word {
    pack: Pack,
    body: Part,
    main: String,
    styles: Styles,
    lists: HashMap<String, Vec<Level>>,
    pub pars: Vec<Par>,
    pub blocks: Vec<Block>,
    pub page: f32,
    pub margins: (f32, f32),
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// How many steps there were when it was last saved.
    saved: Option<usize>,
}

fn px(twips: &str) -> Option<f32> {
    twips.parse::<f32>().ok().map(|t| t / 15.)
}

fn color(v: &str) -> Option<u32> {
    (v.len() == 6).then(|| u32::from_str_radix(v, 16).ok()).flatten()
}

fn on(el: &El, name: &str) -> Option<bool> {
    el.kid(name).map(|e| e.attr("val").is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off" | "none")))
}

fn named(v: &str) -> Option<u32> {
    Some(match v {
        "yellow" => 0xFFFF00,
        "green" => 0x00FF00,
        "cyan" => 0x00FFFF,
        "magenta" => 0xFF00FF,
        "blue" => 0x0000FF,
        "red" => 0xFF0000,
        "darkBlue" => 0x000080,
        "darkCyan" => 0x008080,
        "darkGreen" => 0x008000,
        "darkMagenta" => 0x800080,
        "darkRed" => 0x800000,
        "darkYellow" => 0x808000,
        "darkGray" => 0x808080,
        "lightGray" => 0xC0C0C0,
        "black" => 0,
        _ => return None,
    })
}

impl Look {
    fn take(&mut self, r: &El) {
        for (name, to) in [("b", &mut self.bold), ("i", &mut self.italic), ("u", &mut self.underline), ("strike", &mut self.strike), ("caps", &mut self.caps), ("vanish", &mut self.hidden)] {
            if let Some(v) = on(r, name) {
                *to = v;
            }
        }
        if let Some(s) = r.val("sz").and_then(|v| v.parse::<f32>().ok()) {
            self.size = (s * 2. / 3.).clamp(4., 400.);
        }
        if let Some(c) = r.val("color") {
            self.color = color(&c);
        }
        if let Some(h) = r.val("highlight") {
            self.back = named(&h);
        } else if let Some(f) = r.kid("shd").and_then(|s| s.attr("fill")) {
            self.back = color(&f);
        }
        if let Some(f) = r.kid("rFonts").and_then(|f| f.attr("ascii")) {
            self.font = Some(f);
        }
    }
}

impl Shape {
    fn take(&mut self, p: &El) {
        if let Some(j) = p.val("jc") {
            self.align = match j.as_str() {
                "center" => Align::Center,
                "right" | "end" => Align::Right,
                _ => Align::Left,
            };
        }
        if let Some(i) = p.kid("ind") {
            let get = |a: &str, b: &str| i.attr(a).or_else(|| i.attr(b)).as_deref().and_then(px);
            if let Some(v) = get("left", "start") {
                self.left = v.max(0.);
            }
            if let Some(v) = get("right", "end") {
                self.right = v.max(0.);
            }
            if let Some(v) = get("hanging", "hanging") {
                self.first = -v;
            } else if let Some(v) = get("firstLine", "firstLine") {
                self.first = v;
            }
        }
        if let Some(s) = p.kid("spacing") {
            if let Some(v) = s.attr("before").as_deref().and_then(px) {
                self.before = v;
            }
            if let Some(v) = s.attr("after").as_deref().and_then(px) {
                self.after = v;
            }
            if let Some(v) = s.attr("line").and_then(|v| v.parse::<f32>().ok())
                && s.attr("lineRule").is_none_or(|r| r == "auto")
            {
                self.line = (v / 240.).clamp(0.7, 4.);
            }
        }
        if let Some(n) = p.kid("numPr") {
            let old = self.list.take();
            let id = n.val("numId").or(old.map(|o| o.0));
            let level = n.val("ilvl").and_then(|v| v.parse().ok()).unwrap_or(0);
            self.list = id.filter(|i| i != "0").map(|i| (i, level));
        }
        if let Some(b) = on(p, "pageBreakBefore") {
            self.new_page = b;
        }
    }
}

impl Styles {
    fn read(root: &El) -> Self {
        let mut me = Self::default();
        if let Some(d) = root.kid("docDefaults") {
            me.defaults = (d.kid("pPrDefault").and_then(|e| e.kid("pPr")).cloned(), d.kid("rPrDefault").and_then(|e| e.kid("rPr")).cloned());
        }
        for s in root.els().filter(|e| e.name() == "style") {
            let Some(id) = s.attr("styleId") else { continue };
            if s.attr("type").as_deref() == Some("paragraph") && s.attr("default").is_some_and(|d| d != "0") {
                me.normal = Some(id.clone());
            }
            me.all.insert(id, Style { based: s.val("basedOn"), next: s.val("next"), el: Some(s.clone()) });
        }
        me
    }

    /// The style and those it is based on, from the furthest.
    fn chain(&self, id: Option<&str>) -> Vec<&El> {
        let mut out = vec![];
        let mut at = id.and_then(|i| self.all.get(i));
        while let Some(s) = at {
            out.extend(s.el.as_ref());
            if out.len() > 20 {
                break;
            }
            at = s.based.as_deref().and_then(|i| self.all.get(i));
        }
        out.reverse();
        out
    }
}

/// `iv`, `XII`.
fn roman(mut n: usize) -> String {
    let mut out = String::new();
    for (v, s) in [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")] {
        while n >= v && out.len() < 30 {
            out.push_str(s);
            n -= v;
        }
    }
    out
}

fn numbered(n: usize, format: &str) -> String {
    let letter = |n: usize| {
        let c = char::from(b'a' + u8::try_from(n.saturating_sub(1) % 26).unwrap_or(0));
        c.to_string().repeat((n.saturating_sub(1) / 26 + 1).min(5))
    };
    match format {
        "lowerLetter" => letter(n),
        "upperLetter" => letter(n).to_uppercase(),
        "lowerRoman" => roman(n),
        "upperRoman" => roman(n).to_uppercase(),
        "decimalZero" => format!("{n:02}"),
        "none" => String::new(),
        _ => n.to_string(),
    }
}

fn read_lists(root: &El) -> HashMap<String, Vec<Level>> {
    let shapes: HashMap<String, &El> = root.els().filter(|e| e.name() == "abstractNum").filter_map(|e| Some((e.attr("abstractNumId")?, e))).collect();
    root.els()
        .filter(|e| e.name() == "num")
        .filter_map(|e| {
            let of = shapes.get(&e.val("abstractNumId")?)?;
            let levels = of
                .els()
                .filter(|l| l.name() == "lvl")
                .map(|l| Level { format: l.val("numFmt").unwrap_or_default(), text: l.val("lvlText").unwrap_or_default(), start: l.val("start").and_then(|s| s.parse().ok()).unwrap_or(1), ppr: l.kid("pPr").cloned() })
                .collect();
            Some((e.attr("numId")?, levels))
        })
        .collect()
}

/// The letter a piece of a run stands for, other than its text.
fn sign(e: &El) -> Option<&'static str> {
    Some(match e.name() {
        "tab" | "ptab" => "\t",
        "br" if e.attr("type").is_none_or(|t| t == "textWrapping") => "\n",
        "cr" => "\n",
        "noBreakHyphen" => "\u{2011}",
        "sym" => "•",
        _ => return None,
    })
}

/// What holds runs without being one.
fn holds_runs(e: &El) -> bool {
    matches!(e.name(), "hyperlink" | "ins" | "moveTo" | "smartTag" | "sdt" | "sdtContent" | "fldSimple" | "customXml" | "bdo" | "dir")
}

/// Takes `cut` out of the text under `el` and puts `add` where it began.
fn change_text(el: &mut El, at: &mut usize, cut: &Range<usize>, add: &mut Option<String>) {
    let mut n = 0;
    while n < el.kids.len() {
        let Some(e) = el.kids[n].el_mut() else {
            n += 1;
            continue;
        };
        if e.name() == "r" {
            let mut kids = Vec::with_capacity(e.kids.len());
            for k in std::mem::take(&mut e.kids) {
                let Some(k_el) = k.el() else {
                    kids.push(k);
                    continue;
                };
                let text = if k_el.name() == "t" { Some(k_el.text()) } else { sign(k_el).map(str::to_owned) };
                let Some(text) = text else {
                    kids.push(k);
                    continue;
                };
                let (from, to) = (*at, *at + text.len());
                *at = to;
                let here = |x: usize| x.clamp(from, to) - from;
                if k_el.name() == "t" {
                    let mut new = text.clone();
                    new.replace_range(here(cut.start)..here(cut.end), "");
                    if (from..=to).contains(&cut.start)
                        && let Some(a) = add.take()
                    {
                        new.insert_str(here(cut.start), &a);
                    }
                    if new == text {
                        kids.push(k);
                    } else {
                        kids.extend(written(k_el.full_name(), &new));
                    }
                } else if !(cut.start <= from && to <= cut.end) {
                    kids.push(k);
                }
            }
            e.kids = kids;
        } else if holds_runs(e) {
            change_text(e, at, cut, add);
        }
        n += 1;
    }
}

/// Text as the pieces of a run: tabs and new lines are pieces of their own.
fn written(name: &str, text: &str) -> Vec<Node> {
    let before = name.strip_suffix('t').unwrap_or("w:");
    let mut out = vec![];
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push(Node::El(El::new(format!("{before}br"), vec![])));
        }
        for (j, part) in line.split('\t').enumerate() {
            if j > 0 {
                out.push(Node::El(El::new(format!("{before}tab"), vec![])));
            }
            if !part.is_empty() {
                out.push(Node::El(El::text_of(format!("{name} xml:space=\"preserve\""), part)));
            }
        }
    }
    out
}

fn replace_text(p: &mut El, cut: Range<usize>, add: &str) {
    let mut left = (!add.is_empty()).then(|| add.to_owned());
    change_text(p, &mut 0, &cut, &mut left);
    // An empty paragraph has no text to add to.
    if let Some(add) = left {
        let mut kids: Vec<Node> = p.kid("pPr").and_then(|e| e.kid("rPr")).cloned().map(Node::El).into_iter().collect();
        kids.extend(written("w:t", &add));
        // Text goes beside the run before it, not after what closes the paragraph.
        p.kids.push(Node::El(El::new("w:r", kids)));
    }
}

/// Names of things there may be only one of in a file, which a copied paragraph may not keep.
fn without_names(p: &mut El, pictures: bool) {
    p.set_attr("w14:paraId", None);
    p.set_attr("w14:textId", None);
    drop_kids(p, &|e| matches!(e.name(), "bookmarkStart" | "bookmarkEnd" | "commentRangeStart" | "commentRangeEnd" | "commentReference") || pictures && matches!(e.name(), "drawing" | "pict" | "object" | "AlternateContent" | "footnoteReference" | "endnoteReference"));
}

fn drop_kids(e: &mut El, what: &impl Fn(&El) -> bool) {
    e.kids.retain(|k| !k.el().is_some_and(what));
    for k in e.kids.iter_mut().filter_map(Node::el_mut) {
        drop_kids(k, what);
    }
}

/// Order Word wants inside `rPr`, up to the ones set here.
const BEFORE: &[&str] = &["rStyle", "rFonts", "b", "bCs", "i", "iCs", "caps", "smallCaps", "strike", "dstrike", "outline", "shadow", "emboss", "imprint", "noProof", "snapToGrid", "vanish", "webHidden", "color", "spacing", "w", "kern", "position", "sz", "szCs", "highlight", "u"];

fn set_mark(r: &mut El, mark: Mark, yes: bool) {
    if r.kid("rPr").is_none() {
        r.kids.insert(0, Node::El(El::new("w:rPr", vec![])));
    }
    let Some(pr) = r.kid_mut("rPr") else { return };
    let name = match mark {
        Mark::Bold => "b",
        Mark::Italic => "i",
        Mark::Underline => "u",
    };
    pr.kids.retain(|k| k.el().is_none_or(|e| e.name() != name));
    let val = match (mark, yes) {
        (Mark::Underline, true) => " w:val=\"single\"",
        (Mark::Underline, false) => " w:val=\"none\"",
        (_, true) => "",
        (_, false) => " w:val=\"0\"",
    };
    let rank = |n: &str| BEFORE.iter().position(|b| *b == n).unwrap_or(BEFORE.len());
    let at = pr.kids.iter().position(|k| k.el().is_some_and(|e| rank(e.name()) > rank(name))).unwrap_or(pr.kids.len());
    pr.kids.insert(at, Node::El(El::new(format!("w:{name}{val}"), vec![])));
}

fn text_len(r: &El) -> usize {
    r.els().map(|k| if k.name() == "t" { k.text().len() } else { sign(k).map_or(0, str::len) }).sum()
}

/// Splits the runs at both ends of `range` and marks what is between.
fn mark_runs(el: &mut El, at: &mut usize, range: &Range<usize>, mark: Mark, yes: bool) {
    let mut out = Vec::with_capacity(el.kids.len());
    for mut k in std::mem::take(&mut el.kids) {
        match k.el_mut() {
            Some(r) if r.name() == "r" => {
                let len = text_len(r);
                let (from, to) = (*at, *at + len);
                *at = to;
                let (a, b) = (range.start.clamp(from, to) - from, range.end.clamp(from, to) - from);
                if a >= b {
                    out.push(k);
                    continue;
                }
                for (piece, on) in [(0..a, false), (a..b, true), (b..len, false)] {
                    if piece.is_empty() {
                        continue;
                    }
                    let mut one = El::new("w:p", vec![Node::El(r.clone())]);
                    change_text(&mut one, &mut 0, &(piece.end..len), &mut None);
                    change_text(&mut one, &mut 0, &(0..piece.start), &mut None);
                    // Pictures among the letters stay once, with the first piece.
                    if piece.start > 0 {
                        drop_kids(&mut one, &|e| matches!(e.name(), "drawing" | "pict" | "object" | "AlternateContent" | "fldChar" | "footnoteReference" | "endnoteReference" | "commentReference"));
                    }
                    if on && let Some(r) = one.kid_mut("r") {
                        set_mark(r, mark, yes);
                    }
                    out.append(&mut one.kids);
                }
            }
            Some(h) if holds_runs(h) => {
                mark_runs(h, at, range, mark, yes);
                out.push(k);
            }
            _ => out.push(k),
        }
    }
    el.kids = out;
}

/// What is known while a part of the file is gone through.
struct Walk<'a> {
    word: &'a Word,
    pictures: HashMap<String, Arc<Image>>,
    counts: HashMap<(String, usize), usize>,
    pars: Vec<Par>,
    fixed: bool,
}

fn picture_kind(name: &str) -> Option<ImageFormat> {
    Some(match name.rsplit('.').next()?.to_ascii_lowercase().as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" | "jfif" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "bmp" => ImageFormat::Bmp,
        "tif" | "tiff" => ImageFormat::Tiff,
        "webp" => ImageFormat::Webp,
        "svg" => ImageFormat::Svg,
        _ => return None,
    })
}

/// The pictures a part points to, by id.
pub fn pictures(pack: &Pack, part: &str) -> HashMap<String, Arc<Image>> {
    pack.rels(part)
        .into_iter()
        .filter(|(_, r)| r.kind == "image")
        .filter_map(|(id, r)| Some((id, Arc::new(Image::from_bytes(picture_kind(&r.target)?, pack.part(&r.target)?.to_vec())))))
        .collect()
}

impl Walk<'_> {
    fn blocks(&mut self, el: &El, path: &mut Vec<usize>, out: &mut Vec<Block>) {
        for (i, k) in el.kids.iter().enumerate() {
            let Some(e) = k.el() else { continue };
            path.push(i);
            match e.name() {
                "p" => self.par(e, path, out),
                "tbl" => self.table(e, path, out),
                "sdt" | "sdtContent" | "ins" | "moveTo" | "customXml" => self.blocks(e, path, out),
                _ => {}
            }
            path.pop();
        }
    }

    fn par(&mut self, p: &El, path: &[usize], out: &mut Vec<Block>) {
        let (mut par, breaks, boxes) = self.word.see(p, path, &self.pictures);
        par.fixed |= self.fixed;
        if par.shape.new_page && !out.is_empty() {
            out.push(Block::NewPage);
        }
        if let Some((id, level)) = &par.shape.list
            && let Some(levels) = self.word.lists.get(id)
            && let Some(l) = levels.get(*level)
        {
            for deeper in level + 1..levels.len() {
                self.counts.remove(&(id.clone(), deeper));
            }
            *self.counts.entry((id.clone(), *level)).or_insert(l.start.saturating_sub(1)) += 1;
            par.marker = Some(if l.format == "bullet" {
                // Word's bullets come from fonts of signs, which mean nothing elsewhere.
                match l.text.chars().next() {
                    Some('o') => "◦".into(),
                    Some('\u{f0a7}') => "▪".into(),
                    Some('-' | '–') => "–".into(),
                    _ => "•".into(),
                }
            } else {
                let mut text = l.text.clone();
                for (n, of) in levels.iter().enumerate() {
                    if text.contains(&format!("%{}", n + 1)) {
                        let count = self.counts.get(&(id.clone(), n)).copied().unwrap_or(of.start);
                        text = text.replace(&format!("%{}", n + 1), &numbered(count, &of.format));
                    }
                }
                text
            });
        }
        out.push(Block::Par(self.pars.len()));
        self.pars.push(par);
        for b in boxes {
            let was = std::mem::replace(&mut self.fixed, true);
            self.blocks(b, &mut vec![], out);
            self.fixed = was;
        }
        if breaks {
            out.push(Block::NewPage);
        }
    }

    fn table(&mut self, t: &El, path: &mut Vec<usize>, out: &mut Vec<Block>) {
        let grid: Vec<f32> = t.kid("tblGrid").map(|g| g.els().map(|c| c.attr("w").as_deref().and_then(px).unwrap_or(60.)).collect()).unwrap_or_default();
        let pr = t.kid("tblPr");
        let shown = |b: &El| b.els().any(|l| l.attr("val").is_some_and(|v| v != "none" && v != "nil"));
        let lines = pr
            .and_then(|p| p.kid("tblBorders"))
            .map(shown)
            .unwrap_or_else(|| self.word.styles.chain(pr.and_then(|p| p.val("tblStyle")).as_deref()).iter().filter_map(|s| s.kid("tblPr")?.kid("tblBorders")).next_back().is_some_and(shown));
        let mut rows = vec![];
        self.rows(t, path, &grid, &mut rows);
        out.push(Block::Table { rows, lines });
    }

    fn rows(&mut self, t: &El, path: &mut Vec<usize>, grid: &[f32], rows: &mut Vec<Vec<Cell>>) {
        for (i, k) in t.kids.iter().enumerate() {
            let Some(r) = k.el() else { continue };
            path.push(i);
            match r.name() {
                "tr" => {
                    let mut row = vec![];
                    let mut col = 0;
                    self.cells(r, path, grid, &mut col, &mut row);
                    rows.push(row);
                }
                "sdt" | "sdtContent" | "ins" | "customXml" => self.rows(r, path, grid, rows),
                _ => {}
            }
            path.pop();
        }
    }

    fn cells(&mut self, r: &El, path: &mut Vec<usize>, grid: &[f32], col: &mut usize, row: &mut Vec<Cell>) {
        for (i, k) in r.kids.iter().enumerate() {
            let Some(c) = k.el() else { continue };
            path.push(i);
            match c.name() {
                "tc" => {
                    let pr = c.kid("tcPr");
                    let span = pr.and_then(|p| p.val("gridSpan")).and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 100);
                    let width: f32 = grid.iter().skip(*col).take(span).sum();
                    let own = pr.and_then(|p| p.kid("tcW")).filter(|w| w.attr("type").as_deref() == Some("dxa")).and_then(|w| w.attr("w")).as_deref().and_then(px);
                    *col += span;
                    let mut blocks = vec![];
                    self.blocks(c, path, &mut blocks);
                    row.push(Cell {
                        blocks,
                        width: if width > 0. { width } else { own.unwrap_or(120.) },
                        back: pr.and_then(|p| p.kid("shd")).and_then(|s| s.attr("fill")).as_deref().and_then(color),
                        under: pr.and_then(|p| p.kid("vMerge")).is_some_and(|m| m.attr("val").is_none_or(|v| v == "continue")),
                    });
                }
                "sdt" | "sdtContent" | "customXml" => self.cells(c, path, grid, col, row),
                _ => {}
            }
            path.pop();
        }
    }
}

/// What is found inside a paragraph.
struct Found<'a> {
    text: String,
    runs: Vec<(Range<usize>, Look)>,
    pictures: Vec<Picture>,
    boxes: Vec<&'a El>,
    page: bool,
}

impl Word {
    pub fn read(bytes: Vec<u8>) -> Result<Self, Failed> {
        let pack = Pack::read(bytes)?;
        let main = pack.rel_of("", "officeDocument").unwrap_or_else(|| BODY.into());
        let body = pack.part(&main).and_then(Part::read).ok_or(Failed::Broken)?;
        if body.root.kid("body").is_none() {
            return Err(Failed::Broken);
        }
        let other = |kind: &str| pack.rel_of(&main, kind).and_then(|p| pack.xml(&p));
        let styles = other("styles").as_ref().map(Styles::read).unwrap_or_default();
        let lists = other("numbering").as_ref().map(read_lists).unwrap_or_default();
        let mut me = Self { pack, body, main, styles, lists, pars: vec![], blocks: vec![], page: 794., margins: (96., 96.), undo: vec![], redo: vec![], saved: Some(0) };
        if let Some(s) = me.section() {
            let size = |kid: &str, a: &str| s.kid(kid).and_then(|e| e.attr(a)).as_deref().and_then(px);
            let page = size("pgSz", "w").unwrap_or(794.).clamp(200., 3000.);
            let margins = (size("pgMar", "left").unwrap_or(96.).clamp(0., page * 0.4), size("pgMar", "right").unwrap_or(96.).clamp(0., page * 0.4));
            (me.page, me.margins) = (page, margins);
        }
        me.see_all();
        Ok(me)
    }

    /// An empty document.
    pub fn new() -> Self {
        const NS: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";
        let doc = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:document {NS}><w:body><w:p/><w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>");
        let styles = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:styles {NS}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:cs=\"Calibri\"/><w:sz w:val=\"22\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"160\" w:line=\"259\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/></w:style></w:styles>");
        const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
        let pack = Pack::new(&[
            ("[Content_Types].xml", &format!("{HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/><Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/></Types>")),
            ("_rels/.rels", &format!("{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/></Relationships>")),
            (BODY, &doc),
            ("word/_rels/document.xml.rels", &format!("{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/></Relationships>")),
            ("word/styles.xml", &styles),
        ]);
        let bytes = pack.write().unwrap_or_default();
        Self::read(bytes).unwrap_or_else(|_| unreachable!("the empty document is whole"))
    }

    fn section(&self) -> Option<&El> {
        self.body.root.kid("body")?.els().filter(|e| e.name() == "sectPr").last()
    }

    /// Goes through the whole file again.
    fn see_all(&mut self) {
        let mut pars = vec![];
        let mut blocks = vec![];
        let refs = self.pack.rels(&self.main);
        // The letterhead comes first, what is under the pages last.
        for (kind, last) in [("headerReference", false), ("body", true), ("footerReference", false)] {
            let mut walk = Walk { word: self, pictures: HashMap::new(), counts: HashMap::new(), pars: std::mem::take(&mut pars), fixed: !last };
            if last {
                walk.pictures = pictures(&self.pack, &self.main);
                if let Some(i) = self.body.root.kids.iter().position(|k| k.el().is_some_and(|e| e.name() == "body"))
                    && let Some(body) = self.body.root.at(&[i])
                {
                    walk.blocks(body, &mut vec![i], &mut blocks);
                }
            } else if let Some(s) = self.section() {
                let first = on(s, "titlePg") == Some(true);
                let of = |t: &str| s.els().find(|e| e.name() == kind && e.attr("type").as_deref() == Some(t));
                let one = first.then(|| of("first")).flatten().or_else(|| of("default"));
                if let Some(part) = one.and_then(|e| e.attr("id")).and_then(|id| refs.get(&id))
                    && let Some(root) = self.pack.xml(&part.target)
                {
                    walk.pictures = pictures(&self.pack, &part.target);
                    walk.blocks(&root, &mut vec![], &mut blocks);
                }
            }
            pars = walk.pars;
        }
        (self.pars, self.blocks) = (pars, blocks);
    }

    fn see<'a>(&self, p: &'a El, path: &[usize], pictures: &HashMap<String, Arc<Image>>) -> (Par, bool, Vec<&'a El>) {
        let ppr = p.kid("pPr");
        let id = ppr.and_then(|e| e.val("pStyle")).or_else(|| self.styles.normal.clone());
        let chain = self.styles.chain(id.as_deref());
        let mut shape = Shape { line: 1., ..Shape::default() };
        let mut look = Look { size: 20. * 2. / 3., ..Look::default() };
        if let Some(d) = &self.styles.defaults.0 {
            shape.take(d);
        }
        if let Some(d) = &self.styles.defaults.1 {
            look.take(d);
        }
        let mut list = None;
        for s in &chain {
            if let Some(e) = s.kid("pPr") {
                shape.take(e);
                // The list says how far in its text is, unless the paragraph does.
                if shape.list != list {
                    list.clone_from(&shape.list);
                    self.list_shape(&mut shape);
                    shape.take(e);
                }
            }
            if let Some(e) = s.kid("rPr") {
                look.take(e);
            }
        }
        if let Some(e) = ppr {
            shape.take(e);
            if shape.list != list {
                self.list_shape(&mut shape);
                shape.take(e);
            }
        }
        let mut found = Found { text: String::new(), runs: vec![], pictures: vec![], boxes: vec![], page: false };
        self.runs(p, &look, pictures, &mut found);
        let ends = ppr.and_then(|e| e.kid("sectPr")).is_some_and(|s| s.val("type").as_deref() != Some("continuous"));
        let mut empty = look.clone();
        if let Some(e) = ppr.and_then(|e| e.kid("rPr")) {
            empty.take(e);
        }
        let par = Par { path: path.to_vec(), fixed: false, shape, marker: None, text: found.text, runs: found.runs, pictures: found.pictures, look: if p.find("r").is_some() { look } else { empty } };
        (par, found.page || ends, found.boxes)
    }

    fn list_shape(&self, shape: &mut Shape) {
        if let Some((id, level)) = shape.list.clone()
            && let Some(p) = self.lists.get(&id).and_then(|l| l.get(level)).and_then(|l| l.ppr.as_ref())
        {
            shape.take(p);
            shape.list = Some((id, level));
        }
    }

    fn runs<'a>(&self, e: &'a El, base: &Look, pictures: &HashMap<String, Arc<Image>>, out: &mut Found<'a>) {
        for k in e.els() {
            if holds_runs(k) {
                self.runs(k, base, pictures, out);
            }
            if k.name() != "r" {
                continue;
            }
            let mut look = base.clone();
            if let Some(pr) = k.kid("rPr") {
                for s in self.styles.chain(pr.val("rStyle").as_deref()) {
                    if let Some(e) = s.kid("rPr") {
                        look.take(e);
                    }
                }
                look.take(pr);
            }
            let from = out.text.len();
            for piece in k.els() {
                if piece.name() == "t" {
                    out.text.push_str(&piece.text());
                } else if let Some(s) = sign(piece) {
                    out.text.push_str(s);
                } else {
                    match piece.name() {
                        "br" if piece.attr("type").as_deref() == Some("page") => out.page = true,
                        "drawing" | "pict" | "object" | "AlternateContent" => Self::drawn(piece, pictures, out),
                        _ => {}
                    }
                }
            }
            if out.text.len() > from {
                match out.runs.last_mut() {
                    Some((r, l)) if *l == look => r.end = out.text.len(),
                    _ => out.runs.push((from..out.text.len(), look)),
                }
            }
        }
    }

    fn drawn<'a>(e: &'a El, pictures: &HashMap<String, Arc<Image>>, out: &mut Found<'a>) {
        // The same thing written twice, for new programs and for old ones.
        if e.name() == "AlternateContent" {
            if let Some(c) = e.kid("Choice") {
                c.els().for_each(|k| Self::drawn(k, pictures, out));
            }
            return;
        }
        if let Some(b) = e.find("txbxContent") {
            out.boxes.push(b);
            return;
        }
        let id = e.find("blip").and_then(|b| b.attr("embed")).or_else(|| e.find("imagedata").and_then(|b| b.attr("id")));
        let Some(id) = id else { return };
        let points = |key: &str| {
            let style = e.find("shape")?.attr("style")?;
            let v = style.split(';').find_map(|p| p.trim().strip_prefix(key)?.strip_prefix(':').map(str::to_owned))?;
            v.trim().strip_suffix("pt")?.parse::<f32>().ok().map(|p| p * 4. / 3.)
        };
        let ext = |a: &str| e.find("extent").and_then(|x| x.attr(a)).and_then(|v| v.parse::<f32>().ok()).map(|v| v / 9525.);
        out.pictures.push(Picture { image: pictures.get(&id).cloned(), width: ext("cx").or_else(|| points("width")).unwrap_or(200.).clamp(1., 4000.), height: ext("cy").or_else(|| points("height")).unwrap_or(150.).clamp(1., 4000.) });
    }

    // ---- Changes ----

    fn swap(&mut self, s: Splice) -> Option<Splice> {
        let el = self.body.root.at_mut(&s.at)?;
        let end = s.from + s.remove;
        if end > el.kids.len() {
            return None;
        }
        let n = s.put.len();
        let old = el.kids.splice(s.from..end, s.put).collect();
        Some(Splice { at: s.at, from: s.from, remove: n, put: old })
    }

    fn step(&mut self, all: Vec<Splice>, caret: Place, typed: Option<Place>) {
        let mut back: Vec<Splice> = all.into_iter().filter_map(|s| self.swap(s)).collect();
        back.reverse();
        self.redo.clear();
        if self.saved.is_some_and(|s| s > self.undo.len()) {
            self.saved = None;
        }
        // Goes on from the last letter: they are one step.
        if typed.is_some()
            && self.saved != Some(self.undo.len())
            && let Some(last) = self.undo.last_mut()
            && last.typed == Some(caret)
        {
            last.typed = typed;
            return;
        }
        self.undo.push(Step { back, caret, typed });
    }

    pub fn changed(&self) -> bool {
        self.saved != Some(self.undo.len())
    }

    /// Goes one step back, or forward again; says where the caret was.
    /// `now` is where the caret is; the way back leads there.
    pub fn undo(&mut self, forward: bool, now: Place) -> Option<Place> {
        let step = if forward { self.redo.pop() } else { self.undo.pop() }?;
        let mut back: Vec<Splice> = step.back.into_iter().filter_map(|s| self.swap(s)).collect();
        back.reverse();
        let to = if forward { &mut self.undo } else { &mut self.redo };
        to.push(Step { back, caret: now, typed: None });
        self.see_all();
        let par = step.caret.0.min(self.pars.len().saturating_sub(1));
        Some((par, step.caret.1.min(self.pars.get(par).map_or(0, |p| p.text.len()))))
    }

    /// `text` takes the place of what is between `a` and `b`; the caret after it. New lines
    /// in it start new paragraphs.
    pub fn put(&mut self, a: Place, b: Place, text: &str) -> Option<Place> {
        let (first, last) = (self.pars.get(a.0)?.clone(), self.pars.get(b.0)?.clone());
        if self.pars[a.0..=b.0].iter().any(|p| p.fixed) {
            return None;
        }
        let one = self.body.root.at(&first.path)?.clone();
        if a.0 == b.0 && !text.contains('\n') {
            let mut p = one;
            replace_text(&mut p, a.1..b.1, text);
            let (at, up) = first.path.split_last()?;
            let caret = (a.0, a.1 + text.len());
            let typed = (a == b && text.chars().count() == 1 && text != " ").then_some(caret);
            self.step(vec![Splice { at: up.to_vec(), from: *at, remove: 1, put: vec![Node::El(p)] }], a, typed);
            self.see_one(a.0);
            return Some(caret);
        }
        let (at, up) = first.path.split_last()?;
        let (end, up_end) = last.path.split_last()?;
        // Enter on an empty line of a list ends the list.
        if text == "\n" && a == b && first.text.is_empty() && first.marker.is_some() {
            let mut p = one;
            if p.kid("pPr").is_none() {
                p.kids.insert(0, Node::El(El::new("w:pPr", vec![])));
            }
            let pr = p.kid_mut("pPr")?;
            pr.kids.retain(|k| k.el().is_none_or(|e| !matches!(e.name(), "numPr" | "ind")));
            let after = pr.kids.iter().position(|k| k.el().is_some_and(|e| !matches!(e.name(), "pStyle" | "keepNext" | "keepLines" | "pageBreakBefore" | "framePr" | "widowControl"))).unwrap_or(pr.kids.len());
            pr.kids.insert(after, Node::El(El::new("w:numPr", vec![Node::El(El::new("w:ilvl w:val=\"0\"", vec![])), Node::El(El::new("w:numId w:val=\"0\"", vec![]))])));
            pr.kids.push(Node::El(El::new("w:ind w:left=\"0\" w:firstLine=\"0\"", vec![])));
            self.step(vec![Splice { at: up.to_vec(), from: *at, remove: 1, put: vec![Node::El(p)] }], a, None);
            self.see_all();
            return Some(a);
        }
        if up != up_end {
            // Across cells: each loses what was chosen of it, and stays.
            let mut all = vec![];
            for n in a.0..=b.0 {
                let p = &self.pars[n];
                let cut = if n == a.0 { a.1 } else { 0 }..if n == b.0 { b.1 } else { p.text.len() };
                let mut el = self.body.root.at(&p.path)?.clone();
                replace_text(&mut el, cut, if n == a.0 { text } else { "" });
                let (at, up) = p.path.split_last()?;
                all.push(Splice { at: up.to_vec(), from: *at, remove: 1, put: vec![Node::El(el)] });
            }
            self.step(all, a, None);
            self.see_all();
            return Some((a.0, a.1 + text.len()));
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let mut tail = self.body.root.at(&last.path)?.clone();
        replace_text(&mut tail, 0..b.1, "");
        let mut head = one;
        replace_text(&mut head, a.1..first.text.len(), lines[0]);
        let mut put = vec![];
        if lines.len() == 1 {
            if a.0 != b.0 || a.1 < first.text.len() {
                let rest = tail.kids.into_iter().filter(|k| k.el().is_none_or(|e| e.name() != "pPr"));
                head.kids.extend(rest);
            }
            put.push(Node::El(head));
        } else {
            let mut shell = self.body.root.at(&first.path)?.clone();
            without_names(&mut shell, true);
            replace_text(&mut shell, 0..first.text.len(), "");
            // After a title comes plain text.
            let style = shell.kid("pPr").and_then(|e| e.val("pStyle"));
            let next = style.as_ref().and_then(|s| self.styles.all.get(s)?.next.clone()).filter(|n| Some(n) != style.as_ref());
            if let Some(next) = next.filter(|_| a == b && a.1 == first.text.len()) {
                shell = El::new("w:p", vec![Node::El(El::new("w:pPr", vec![Node::El(El::new(format!("w:pStyle w:val=\"{}\"", crate::xml::escape(&next)), vec![]))]))]);
                if tail.name() == "p" && b.1 == last.text.len() {
                    tail = shell.clone();
                }
            }
            for e in [&mut head, &mut shell] {
                if let Some(pr) = e.kid_mut("pPr") {
                    pr.kids.retain(|k| k.el().is_none_or(|e| e.name() != "sectPr"));
                }
            }
            if a.0 == b.0 {
                without_names(&mut tail, true);
            }
            replace_text(&mut tail, 0..0, lines[lines.len() - 1]);
            put.push(Node::El(head));
            for l in &lines[1..lines.len() - 1] {
                let mut p = shell.clone();
                replace_text(&mut p, 0..0, l);
                put.push(Node::El(p));
            }
            put.push(Node::El(tail));
        }
        self.step(vec![Splice { at: up.to_vec(), from: *at, remove: end - at + 1, put }], a, None);
        self.see_all();
        Some(if lines.len() == 1 { (a.0, a.1 + text.len()) } else { (a.0 + lines.len() - 1, lines[lines.len() - 1].len()) })
    }

    /// Whether everything between `a` and `b` is marked so.
    pub fn is_marked(&self, a: Place, b: Place, mark: Mark) -> bool {
        let has = |l: &Look| match mark {
            Mark::Bold => l.bold,
            Mark::Italic => l.italic,
            Mark::Underline => l.underline,
        };
        self.parts(a, b).iter().all(|(n, r)| self.pars[*n].runs.iter().filter(|(x, _)| x.start < r.end && r.start < x.end).all(|(_, l)| has(l)))
    }

    /// The piece of each paragraph between `a` and `b`.
    pub fn parts(&self, a: Place, b: Place) -> Vec<(usize, Range<usize>)> {
        (a.0..=b.0.min(self.pars.len().saturating_sub(1))).map(|n| (n, if n == a.0 { a.1 } else { 0 }..if n == b.0 { b.1 } else { self.pars[n].text.len() })).filter(|(_, r)| !r.is_empty()).collect()
    }

    pub fn mark(&mut self, a: Place, b: Place, mark: Mark) {
        let yes = !self.is_marked(a, b, mark);
        let mut all = vec![];
        let mut seen = vec![];
        for (n, r) in self.parts(a, b) {
            let p = &self.pars[n];
            let (Some(el), Some((at, up)), false) = (self.body.root.at(&p.path), p.path.split_last(), p.fixed) else { continue };
            let mut el = el.clone();
            mark_runs(&mut el, &mut 0, &r, mark, yes);
            all.push(Splice { at: up.to_vec(), from: *at, remove: 1, put: vec![Node::El(el)] });
            seen.push(n);
        }
        if !all.is_empty() {
            self.step(all, a, None);
            seen.into_iter().for_each(|n| self.see_one(n));
        }
    }

    fn see_one(&mut self, n: usize) {
        let (path, marker) = (self.pars[n].path.clone(), self.pars[n].marker.clone());
        let old = std::mem::take(&mut self.pars[n].pictures);
        let Some(p) = self.body.root.at(&path) else { return };
        let (mut par, ..) = self.see(p, &path, &HashMap::new());
        par.marker = marker;
        // The pictures of the paragraph are the ones it had.
        par.pictures = old;
        self.pars[n] = par;
    }

    /// Whether two paragraphs are in the same cell, or both on the page.
    pub fn beside(&self, a: usize, b: usize) -> bool {
        let up = |n: usize| self.pars.get(n).and_then(|p| p.path.split_last()).map(|p| p.1);
        up(a) == up(b)
    }

    pub fn bytes(&mut self) -> Result<Vec<u8>, Failed> {
        self.pack.changed.insert(self.main.clone(), Some(self.body.bytes()));
        self.pack.write()
    }

    /// The file on the disk is what is on the screen.
    pub fn saved(&mut self, bytes: Vec<u8>) {
        self.pack.written(bytes);
        self.saved = Some(self.undo.len());
    }

    pub fn text(&self, a: Place, b: Place) -> String {
        (a.0..=b.0).filter_map(|n| self.pars.get(n).map(|p| &p.text[if n == a.0 { a.1 } else { 0 }..if n == b.0 { b.1 } else { p.text.len() }])).collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(body: &str) -> Word {
        let mut w = Word::new();
        let whole = String::from_utf8(w.body.bytes()).unwrap().replace("<w:p/>", body);
        w.body = Part::read(whole.as_bytes()).unwrap();
        w.see_all();
        w
    }

    fn texts(w: &Word) -> Vec<&str> {
        w.pars.iter().map(|p| p.text.as_str()).collect()
    }

    const TWO: &str = "<w:p w14:paraId=\"1\"><w:r><w:t>Bună </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>ziua</w:t></w:r><w:r><w:t>!</w:t></w:r></w:p><w:p><w:pPr><w:jc w:val=\"center\"/></w:pPr><w:hyperlink><w:r><w:t>Doi</w:t><w:tab/><w:t>trei</w:t></w:r></w:hyperlink></w:p>";

    #[test]
    fn typing_keeps_the_look_of_what_is_around() {
        let mut w = with(TWO);
        assert_eq!(texts(&w), ["Bună ziua!", "Doi\ttrei"]);
        let at = "Bună zi".len();
        assert_eq!(w.put((0, at), (0, at), "X"), Some((0, at + 1)));
        assert_eq!(w.pars[0].text, "Bună ziXua!");
        assert_eq!(w.pars[0].runs.iter().map(|(r, l)| (&w.pars[0].text[r.clone()], l.bold)).collect::<Vec<_>>(), [("Bună ", false), ("ziXua", true), ("!", false)]);
        w.put((1, 2), (1, 5), "");
        assert_eq!(w.pars[1].text, "Dorei");
        assert_eq!(w.pars[1].shape.align, Align::Center);
        let bytes = w.bytes().unwrap();
        w.saved(bytes.clone());
        assert!(!w.changed());
        assert_eq!(texts(&Word::read(bytes).unwrap()), ["Bună ziXua!", "Dorei"]);
    }

    #[test]
    fn redo_puts_the_caret_back_where_it_was() {
        let mut w = Word::new();
        let mut at = (0, 0);
        for part in ["unu", " ", "doi"] {
            at = w.put(at, at, part).unwrap();
        }
        assert_eq!(w.undo(false, at), Some((0, 4)));
        assert_eq!(w.undo(true, (0, 4)), Some((0, 7)));
        assert_eq!(w.undo(false, (0, 7)), Some((0, 4)));
    }

    #[test]
    fn paragraphs_split_and_join_and_come_back() {
        let mut w = with(TWO);
        let was = w.body.bytes();
        let at = "Bună ".len();
        assert_eq!(w.put((0, at), (0, at), "\n"), Some((1, 0)));
        assert_eq!(texts(&w), ["Bună ", "ziua!", "Doi\ttrei"]);
        assert!(w.pars[1].runs[0].1.bold);
        assert_eq!(w.put((0, at), (1, 0), ""), Some((0, at)));
        assert_eq!(texts(&w), ["Bună ziua!", "Doi\ttrei"]);
        assert_eq!(w.put((0, 1), (1, 1), "a\nb\nc"), Some((2, 1)));
        assert_eq!(texts(&w), ["Ba", "b", "coi\ttrei"]);
        while w.undo(false, (0, 0)).is_some() {}
        assert_eq!(w.body.bytes(), was);
        assert!(!w.changed());
        while w.undo(true, (0, 0)).is_some() {}
        assert_eq!(texts(&w), ["Ba", "b", "coi\ttrei"]);
    }

    #[test]
    fn letters_typed_one_after_another_are_one_step() {
        let mut w = Word::new();
        let mut at = (0, 0);
        for c in ["a", "ț", "b", " ", "c"] {
            at = w.put(at, at, c).unwrap();
        }
        assert_eq!(texts(&w), ["ațb c"]);
        w.undo(false, (0, 0));
        w.undo(false, (0, 0));
        assert_eq!(texts(&w), ["ațb"]);
        w.undo(false, (0, 0));
        assert_eq!(texts(&w), [""]);
    }

    #[test]
    fn marking_splits_only_where_it_must() {
        let mut w = with(TWO);
        w.mark((0, 2), (1, 2), Mark::Italic);
        assert!(w.is_marked((0, 2), (1, 2), Mark::Italic) && !w.is_marked((0, 0), (0, 2), Mark::Italic));
        assert_eq!(texts(&w), ["Bună ziua!", "Doi\ttrei"]);
        assert!(w.pars[0].runs.iter().any(|(_, l)| l.bold && l.italic));
        w.mark((0, 2), (1, 2), Mark::Italic);
        assert!(w.pars.iter().all(|p| p.runs.iter().all(|(_, l)| !l.italic)));
    }

    #[test]
    fn cells_stay_when_their_text_goes() {
        let mut w = with("<w:tbl><w:tblGrid><w:gridCol w:w=\"1500\"/><w:gridCol w:w=\"3000\"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>unu</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>doi</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:p/>");
        assert!(matches!(&w.blocks[0], Block::Table { rows, .. } if rows[0].len() == 2 && rows[0][1].width == 200.));
        w.put((0, 1), (1, 1), "X");
        assert_eq!(texts(&w), ["uX", "oi", ""]);
    }

    #[test]
    fn lists_count() {
        assert_eq!([1, 4, 9, 14].map(roman), ["i", "iv", "ix", "xiv"]);
        assert_eq!((numbered(27, "upperLetter"), numbered(3, "decimalZero")), ("AA".into(), "03".into()));
    }
}

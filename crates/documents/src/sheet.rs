//! Excel and CSV files: the cells, what is typed in them, and the formulas that follow.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::Cursor;

use arke_formats::office::{self, Formats, Sheet};
use comun::t;
use notite::store::{self, Form};

use crate::calc::{self, Area, At, Calc, Cells, Expr, Unknown, Val};
use crate::pack::{Failed, Pack};
use crate::xml::{El, Node, Part};

struct Formula {
    text: String,
    expr: Option<Expr>,
    areas: Vec<Area>,
    /// Other cells lean on this one's formula.
    shared: bool,
}

struct One {
    style: usize,
    val: Val,
    formula: Option<Formula>,
}

pub struct Page {
    pub name: String,
    hidden: bool,
    part: String,
    tree: Option<Part>,
    /// Where each row is among the rows of the tree.
    rows: HashMap<u32, usize>,
    cells: HashMap<At, One>,
    end: At,
    pub view: Sheet,
    formats: Formats,
    /// Formulas only Excel can work out again.
    pub waiting: HashSet<At>,
    /// The first row of each table, whose names are kept in another part too.
    heads: Vec<Area>,
    changed: bool,
}

enum Old {
    Node(Option<Node>),
    Text(String),
}

struct Csv {
    sep: char,
    form: Form,
}

pub struct Book {
    pack: Pack,
    main: String,
    pub pages: Vec<Page>,
    csv: Option<Csv>,
    strings: Vec<String>,
    undo: Vec<Vec<(usize, At, Old)>>,
    redo: Vec<Vec<(usize, At, Old)>>,
    saved: Option<usize>,
}

/// A number as people here read it: `1.234,5` where English has `1,234.5`, and days first.
fn local(text: &str) -> String {
    let b = text.as_bytes();
    let day = |b: &[u8]| b.len() >= 10 && b[4] == b'-' && b[7] == b'-' && [0, 1, 2, 3, 5, 6, 8, 9].iter().all(|i| b[*i].is_ascii_digit());
    if day(b) {
        return format!("{}.{}.{}{}", &text[8..10], &text[5..7], &text[..4], &text[10..]);
    }
    if !comun::lang::romanian() || !text.bytes().any(|c| c.is_ascii_digit()) {
        return text.to_owned();
    }
    text.chars()
        .map(|c| match c {
            '.' => ',',
            ',' => '.',
            c => c,
        })
        .collect()
}

/// What someone typed.
#[derive(Debug, PartialEq)]
enum Typed {
    Nothing,
    Num(f64),
    Bool(bool),
    Text(String),
    Formula(String),
}

fn day(s: &str) -> Option<i64> {
    let p: Vec<&str> = s.split(['.', '/', '-']).collect();
    let [a, b, c] = p.as_slice() else { return None };
    let (y, m, d): (i64, i64, i64) = if a.len() == 4 { (a.parse().ok()?, b.parse().ok()?, c.parse().ok()?) } else { (c.parse().ok()?, b.parse().ok()?, a.parse().ok()?) };
    let y = if c.len() == 2 { y + 2000 } else { y };
    let n = calc::days(y, m, d);
    ((1901..=9999).contains(&y) && calc::date(n) == (y, m, d)).then_some(n - calc::ZERO)
}

fn typed(text: &str, english: bool, date: bool) -> Typed {
    if text.is_empty() {
        return Typed::Nothing;
    }
    if let Some(f) = text.strip_prefix('=').filter(|f| !f.trim().is_empty()) {
        return Typed::Formula(foreign(f));
    }
    if let Some(t) = text.strip_prefix('\'') {
        return Typed::Text(t.into());
    }
    let s = text.trim();
    match s {
        "TRUE" => return Typed::Bool(true),
        "FALSE" => return Typed::Bool(false),
        _ => {}
    }
    if date && let Some(d) = day(s) {
        return Typed::Num(d as f64);
    }
    let (body, hundred) = s.strip_suffix('%').map_or((s, 1.), |b| (b.trim_end(), 100.));
    let body: String = body.chars().filter(|c| !matches!(c, ' ' | '\u{a0}' | '\u{202f}')).collect();
    let digits = body.strip_prefix('-').unwrap_or(&body);
    let (thousand, point) = if english { (',', '.') } else { ('.', ',') };
    let (whole, part) = digits.split_once(point).map_or((digits, None), |(w, p)| (w, Some(p)));
    let groups: Vec<&str> = whole.split(thousand).collect();
    let all = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let grouped = groups.len() > 1 && (1..=3).contains(&groups[0].len()) && groups[1..].iter().all(|g| g.len() == 3);
    let clean = if (grouped || groups.len() == 1) && groups.iter().all(|g| all(g)) && part.is_none_or(all) {
        Some(format!("{}.{}", groups.concat(), part.unwrap_or("0")))
    } else if part.is_none() && groups.len() == 2 && groups.iter().all(|g| all(g)) {
        // The other kind of point, where it cannot be anything else.
        Some(groups.join("."))
    } else {
        None
    };
    // Phone numbers and long codes are not numbers, whatever they look like.
    let code = whole.len() > 1 && whole.starts_with('0') || groups.concat().len() > 15;
    match clean.filter(|_| !code).and_then(|c| c.parse::<f64>().ok()) {
        Some(n) => Typed::Num(if body.starts_with('-') { -n } else { n } / hundred),
        None => Typed::Text(text.into()),
    }
}

/// `SUM(A1;2,5)` as files keep it: `SUM(A1,2.5)`.
fn foreign(f: &str) -> String {
    let mut quoted = false;
    let mut semi = false;
    for c in f.chars() {
        quoted ^= c == '"';
        semi |= !quoted && c == ';';
    }
    if !semi {
        return f.to_owned();
    }
    quoted = false;
    f.chars()
        .map(|c| {
            quoted ^= c == '"';
            match c {
                ';' if !quoted => ',',
                ',' if !quoted => '.',
                c => c,
            }
        })
        .collect()
}

pub fn name_of(at: At) -> String {
    format!("{}{}", office::column_name(at.1), at.0 + 1)
}

fn letters(si: &El) -> String {
    si.els()
        .map(|e| match e.name() {
            "t" => e.text(),
            "r" => e.kid("t").map(El::text).unwrap_or_default(),
            _ => String::new(),
        })
        .collect()
}

fn area(s: &str) -> Option<Area> {
    match calc::parse(s)? {
        Expr::Area(a) => Some(a),
        _ => None,
    }
}

impl Page {
    fn data(&self) -> Option<&El> {
        self.tree.as_ref()?.root.kid("sheetData")
    }

    fn read_cell(&self, c: &El, strings: &[String]) -> One {
        let v = c.kid("v").map(El::text);
        let val = match (c.attr("t").as_deref(), v) {
            (Some("s"), Some(v)) => v.trim().parse::<usize>().ok().and_then(|i| strings.get(i)).cloned().map_or(Val::Empty, Val::Text),
            (Some("inlineStr"), _) => c.kid("is").map_or(Val::Empty, |i| Val::Text(letters(i))),
            (Some("b"), Some(v)) => Val::Bool(v.trim() == "1"),
            (Some("e"), Some(v)) => Val::Error(v),
            (Some("str" | "d"), Some(v)) => Val::Text(v),
            (_, Some(v)) => v.trim().parse().map_or(Val::Empty, Val::Num),
            (_, None) => Val::Empty,
        };
        let formula = c.kid("f").filter(|f| !f.kids.is_empty()).map(|f| {
            let text = f.text();
            let more = f.attr("t").is_some_and(|t| t != "normal") && f.attr("ref").is_some_and(|r| r.contains(':'));
            let expr = calc::parse(&text).filter(|_| f.attr("t").is_none_or(|t| matches!(t.as_str(), "normal" | "shared")));
            let mut areas = vec![];
            if let Some(e) = &expr {
                e.areas(&mut areas);
            }
            Formula { text, expr, areas, shared: more }
        });
        One { style: c.attr("s").and_then(|s| s.parse().ok()).unwrap_or(0), val, formula }
    }

    /// Gives every row and cell its name, where the file leaves them to be counted.
    fn number(&mut self, strings: &[String]) {
        let Some(data) = self.tree.as_mut().and_then(|t| t.root.kid_mut("sheetData")) else { return };
        let mut next = 1_u32;
        for row in data.kids.iter_mut().filter_map(Node::el_mut).filter(|e| e.name() == "row") {
            let r = row.attr("r").and_then(|r| r.parse().ok()).unwrap_or(next);
            row.set_attr("r", Some(&r.to_string()));
            next = r.saturating_add(1);
            let mut col = 0;
            for c in row.kids.iter_mut().filter_map(Node::el_mut).filter(|e| e.name() == "c") {
                match c.attr("r").and_then(|r| calc::cell_at(&r)) {
                    Some(at) => col = at.1,
                    None => c.set_attr("r", Some(&format!("{}{r}", office::column_name(col)))),
                }
                col += 1;
            }
        }
        self.find_rows();
        let mut cells = HashMap::new();
        let mut masters: HashMap<String, (At, String)> = HashMap::new();
        let mut led = vec![];
        let mut end = self.end;
        for row in self.data().into_iter().flat_map(El::els) {
            for c in row.els().filter(|e| e.name() == "c") {
                let Some(at) = c.attr("r").and_then(|r| calc::cell_at(&r)) else { continue };
                let one = self.read_cell(c, strings);
                if let Some(f) = c.kid("f").filter(|f| f.attr("t").as_deref() == Some("shared"))
                    && let Some(si) = f.attr("si")
                {
                    match &one.formula {
                        Some(f) => drop(masters.insert(si, (at, f.text.clone()))),
                        None => led.push((at, si)),
                    }
                }
                end = (end.0.max(at.0), end.1.max(at.1));
                cells.insert(at, one);
            }
        }
        self.end = end;
        for (at, si) in led {
            if let (Some((from, text)), Some(one)) = (masters.get(&si), cells.get_mut(&at)) {
                let text = calc::moved(text, (i64::from(at.0) - i64::from(from.0), i64::from(at.1) - i64::from(from.1)));
                let expr = calc::parse(&text);
                let mut areas = vec![];
                if let Some(e) = &expr {
                    e.areas(&mut areas);
                }
                one.formula = Some(Formula { text, expr, areas, shared: false });
            }
        }
        self.cells = cells;
    }

    fn find_rows(&mut self) {
        self.rows = self.data().map(|d| d.kids.iter().enumerate().filter_map(|(i, k)| Some((k.el()?.attr("r")?.parse::<u32>().ok()? - 1, i))).collect()).unwrap_or_default();
    }

    fn node(&self, at: At) -> Option<&El> {
        let row = self.data()?.kids.get(*self.rows.get(&at.0)?)?.el()?;
        let name = name_of(at);
        row.els().find(|c| c.attr("r").as_deref() == Some(&name))
    }

    /// Puts `new` where the cell is, and gives back what was there.
    fn put(&mut self, at: At, new: Option<Node>) -> Option<Node> {
        let made = self.rows.get(&at.0).copied();
        let data = self.tree.as_mut()?.root.kid_mut("sheetData")?;
        let number = |n: &Node| n.el().and_then(|e| e.attr("r")).and_then(|r| r.parse::<u32>().ok());
        let i = match made {
            Some(i) => i,
            None => {
                let i = data.kids.iter().position(|k| number(k).is_some_and(|r| r > at.0 + 1)).unwrap_or(data.kids.len());
                data.kids.insert(i, Node::El(El::new(format!("row r=\"{}\"", at.0 + 1), vec![])));
                i
            }
        };
        let row = data.kids[i].el_mut()?;
        // A hint of how wide the row is, no longer true.
        row.set_attr("spans", None);
        let name = name_of(at);
        let old = row.kids.iter().position(|k| k.el().is_some_and(|e| e.attr("r").as_deref() == Some(&name)));
        let was = old.map(|i| row.kids.remove(i));
        if let Some(new) = new {
            let col = |n: &Node| n.el().and_then(|e| e.attr("r")).and_then(|r| calc::cell_at(&r)).map(|a| a.1);
            let to = row.kids.iter().position(|k| col(k).is_some_and(|c| c > at.1)).unwrap_or(row.kids.len());
            row.kids.insert(to, new);
        }
        if made.is_none() {
            self.find_rows();
        }
        self.changed = true;
        self.end = (self.end.0.max(at.0), self.end.1.max(at.1));
        was
    }

    /// The style an empty place has from its row or its column.
    fn style(&self, at: At) -> usize {
        let get = |e: &El, a: &str| e.attr(a).and_then(|s| s.parse::<usize>().ok());
        if let Some(c) = self.cells.get(&at) {
            return c.style;
        }
        let row = self.rows.get(&at.0).and_then(|i| self.data()?.kids.get(*i)?.el()).filter(|r| r.attr("customFormat").is_some_and(|c| c != "0")).and_then(|r| get(r, "s"));
        let col = || {
            let n = at.1 as usize + 1;
            self.tree.as_ref()?.root.kid("cols")?.els().find(|c| get(c, "min").is_some_and(|m| m <= n) && get(c, "max").is_some_and(|m| n <= m)).and_then(|c| get(c, "style"))
        };
        row.or_else(col).unwrap_or(0)
    }

    fn view_cell(&mut self, at: At, text: String, numeric: bool, look: u16) {
        let (r, c) = (at.0 as usize, at.1 as usize);
        if r >= office::SHEET_ROWS as usize || c >= office::SHEET_COLS as usize {
            return;
        }
        let width = self.view.columns().max(c + 1);
        while self.view.rows.len() <= r {
            self.view.rows.push(vec![]);
        }
        let row = &mut self.view.rows[r];
        if row.len() < width {
            row.resize(width, office::Cell::default());
        }
        row[c] = office::Cell { text, numeric, look };
    }

    /// The cell as it is shown, after a change.
    fn show(&mut self, at: At) {
        let Some(one) = self.cells.get(&at) else { return self.view_cell(at, String::new(), false, 0) };
        let numeric = matches!(one.val, Val::Num(_));
        let text = if self.waiting.contains(&at) {
            "…".into()
        } else if let Val::Num(n) = &one.val {
            local(&self.formats.show(one.style, &calc::plain(*n)))
        } else {
            calc::words(&one.val)
        };
        let look = self.formats.look(one.style);
        self.view_cell(at, text, numeric, look);
    }

    /// The top left cell of the merged ones `at` is among.
    pub fn whole(&self, at: At) -> At {
        self.view.merges.iter().find(|m| (m.row..m.row + m.rows).contains(&at.0) && (m.col..m.col + m.cols).contains(&at.1)).map_or(at, |m| (m.row, m.col))
    }
}

/// The values of every page, while formulas are worked out.
struct Values<'a> {
    pages: &'a [Page],
    here: usize,
    /// Formulas whose value is no longer the one kept: worked out when they are needed.
    old: &'a HashSet<(usize, At)>,
    done: RefCell<HashMap<(usize, At), Result<Val, ()>>>,
    left: &'a Cell<usize>,
    deep: Cell<usize>,
}

impl Values<'_> {
    fn page(&self, sheet: Option<&str>) -> Result<usize, Unknown> {
        sheet.map_or(Ok(self.here), |s| self.pages.iter().position(|p| p.name.to_lowercase() == s.to_lowercase()).ok_or(Unknown))
    }

    fn of(&self, page: usize, at: At) -> Result<Val, Unknown> {
        let Some(one) = self.pages[page].cells.get(&at) else { return Ok(Val::Empty) };
        if !self.old.contains(&(page, at)) {
            return if self.pages[page].waiting.contains(&at) { Err(Unknown) } else { Ok(one.val.clone()) };
        }
        if let Some(v) = self.done.borrow().get(&(page, at)) {
            return v.clone().map_err(|()| Unknown);
        }
        // One that leans on itself, or on too many others in a row.
        if self.deep.get() > 150 {
            return Err(Unknown);
        }
        self.done.borrow_mut().insert((page, at), Err(()));
        self.deep.set(self.deep.get() + 1);
        let there = Values { pages: self.pages, here: page, old: self.old, done: RefCell::new(self.done.take()), left: self.left, deep: Cell::new(self.deep.get()) };
        let v = one.formula.as_ref().and_then(|f| f.expr.as_ref()).ok_or(Unknown).and_then(|e| {
            let calc = Calc { cells: &there, left: Cell::new(self.left.get()) };
            let v = calc.work(e);
            self.left.set(calc.left.get());
            v
        });
        self.done.replace(there.done.take());
        self.deep.set(self.deep.get() - 1);
        self.done.borrow_mut().insert((page, at), v.as_ref().map(Val::clone).map_err(|_| ()));
        v
    }
}

impl Cells for Values<'_> {
    fn value(&self, sheet: Option<&str>, at: At) -> Result<Val, Unknown> {
        self.of(self.page(sheet)?, at)
    }

    fn end(&self, sheet: Option<&str>) -> Result<At, Unknown> {
        Ok(self.pages[self.page(sheet)?].end)
    }
}

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

impl Book {
    pub fn read(bytes: Vec<u8>) -> Result<Self, Failed> {
        let pack = Pack::read(bytes.clone())?;
        let main = pack.rel_of("", "officeDocument").unwrap_or_else(|| "xl/workbook.xml".into());
        let root = pack.xml(&main).ok_or(Failed::Broken)?;
        let rels = pack.rels(&main);
        let strings: Vec<String> = pack.rel_of(&main, "sharedStrings").and_then(|p| pack.xml(&p)).map(|s| s.els().filter(|e| e.name() == "si").map(letters).collect()).unwrap_or_default();
        let mut pages = vec![];
        for s in root.kid("sheets").into_iter().flat_map(El::els) {
            let Some(rel) = s.attr("id").and_then(|id| rels.get(&id)) else { continue };
            // Charts on a page of their own have no cells.
            let tree = (rel.kind == "worksheet").then(|| pack.part(&rel.target).and_then(Part::read).ok_or(Failed::Broken)).transpose()?;
            let heads = pack.rels(&rel.target).into_values().filter(|r| r.kind == "table").filter_map(|r| pack.xml(&r.target)).filter(|t| t.attr("headerRowCount").as_deref() != Some("0")).filter_map(|t| area(&t.attr("ref")?)).map(|a| Area { to: (a.from.0, a.to.1), ..a }).collect();
            let mut page = Page { name: s.attr("name").unwrap_or_default(), hidden: s.attr("state").is_some_and(|s| s != "visible"), part: rel.target.clone(), tree, rows: HashMap::new(), cells: HashMap::new(), end: (0, 0), view: Sheet::default(), formats: Formats::default(), waiting: HashSet::new(), heads, changed: false };
            page.number(&strings);
            pages.push(page);
        }
        if pages.iter().all(|p| p.hidden) {
            pages.iter_mut().for_each(|p| p.hidden = false);
        }
        for (n, page) in pages.iter_mut().filter(|p| !p.hidden).enumerate() {
            let (book, formats) = office::read_workbook_and_formats(Cursor::new(&bytes), n).map_err(|_| Failed::Broken)?;
            (page.view, page.formats) = (book.sheet, formats);
            for (r, row) in page.view.rows.iter_mut().enumerate() {
                for (c, cell) in row.iter_mut().enumerate().filter(|(_, c)| c.numeric) {
                    // A number kept with all its digits is shown as Excel shows it.
                    let at = (u32::try_from(r).unwrap_or(0), u32::try_from(c).unwrap_or(0));
                    if let Some(One { style, val: Val::Num(n), .. }) = page.cells.get(&at) {
                        cell.text = page.formats.show(*style, &calc::plain(*n));
                    }
                    cell.text = local(&cell.text);
                }
            }
        }
        if pages.is_empty() {
            return Err(Failed::Broken);
        }
        let mut book = Self { pack, main, pages, csv: None, strings, undo: vec![], redo: vec![], saved: Some(0) };
        // Files not made by Excel may hold formulas whose result was never worked out.
        let blank: Vec<(usize, At)> = book.pages.iter().enumerate().flat_map(|(n, p)| p.cells.iter().filter(|(_, c)| c.formula.is_some() && matches!(c.val, Val::Empty)).map(move |(at, _)| (n, *at))).collect();
        if !blank.is_empty() {
            book.follow(&blank);
        }
        Ok(book)
    }

    /// An empty workbook with pages of these names.
    pub fn new(names: &[String]) -> Self {
        const CT: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";
        const NS: &str = "http://schemas.openxmlformats.org";
        let each = |f: &dyn Fn(usize, &str) -> String| names.iter().enumerate().map(|(i, n)| f(i + 1, n)).collect::<String>();
        let types = format!("{HEAD}<Types xmlns=\"{NS}/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"{CT}.sheet.main+xml\"/><Override PartName=\"/xl/styles.xml\" ContentType=\"{CT}.styles+xml\"/>{}</Types>", each(&|i, _| format!("<Override PartName=\"/xl/worksheets/sheet{i}.xml\" ContentType=\"{CT}.worksheet+xml\"/>")));
        let book = format!("{HEAD}<workbook xmlns=\"{NS}/spreadsheetml/2006/main\" xmlns:r=\"{NS}/officeDocument/2006/relationships\"><sheets>{}</sheets></workbook>", each(&|i, n| format!("<sheet name=\"{}\" sheetId=\"{i}\" r:id=\"rId{i}\"/>", crate::xml::escape(n))));
        let rels = format!("{HEAD}<Relationships xmlns=\"{NS}/package/2006/relationships\">{}<Relationship Id=\"rIdS\" Type=\"{NS}/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/></Relationships>", each(&|i, _| format!("<Relationship Id=\"rId{i}\" Type=\"{NS}/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{i}.xml\"/>")));
        let top = format!("{HEAD}<Relationships xmlns=\"{NS}/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{NS}/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>");
        let styles = format!("{HEAD}<styleSheet xmlns=\"{NS}/spreadsheetml/2006/main\"><fonts count=\"1\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts><fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills><borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs><cellXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/></cellXfs></styleSheet>");
        let sheet = format!("{HEAD}<worksheet xmlns=\"{NS}/spreadsheetml/2006/main\"><sheetData/></worksheet>");
        let sheets: Vec<String> = (1..=names.len()).map(|i| format!("xl/worksheets/sheet{i}.xml")).collect();
        let mut parts = vec![("[Content_Types].xml", types.as_str()), ("_rels/.rels", &top), ("xl/workbook.xml", &book), ("xl/_rels/workbook.xml.rels", &rels), ("xl/styles.xml", &styles)];
        parts.extend(sheets.iter().map(|s| (s.as_str(), sheet.as_str())));
        let bytes = Pack::new(&parts).write().unwrap_or_default();
        Self::read(bytes).unwrap_or_else(|_| unreachable!("the empty workbook is whole"))
    }

    /// Old Excel files and those of LibreOffice: their values, in a new workbook.
    pub fn read_old(bytes: Vec<u8>) -> Result<Self, Failed> {
        use calamine::{Data, Reader as _};
        let mut from = calamine::open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|e| if format!("{e:?}").contains("Password") { Failed::Protected } else { Failed::Broken })?;
        let names = from.sheet_names();
        if names.is_empty() {
            return Err(Failed::Broken);
        }
        let mut me = Self::new(&names);
        for (n, name) in names.iter().enumerate() {
            let Ok(range) = from.worksheet_range(name) else { continue };
            let (r0, c0) = range.start().unwrap_or((0, 0));
            let page = &mut me.pages[n];
            for (r, c, v) in range.used_cells() {
                let at = (r0 + u32::try_from(r).unwrap_or(0), c0 + u32::try_from(c).unwrap_or(0));
                let v = match v {
                    Data::Empty => continue,
                    Data::Int(n) => Typed::Num(*n as f64),
                    Data::Float(n) => Typed::Num(*n),
                    Data::Bool(b) => Typed::Bool(*b),
                    Data::DateTime(d) => {
                        let n = d.as_f64();
                        let (y, m, day) = calc::date(n.floor() as i64 + calc::ZERO);
                        let minutes = (n.fract() * 1440.).round() as i64;
                        let time = format!("{:02}:{:02}", minutes / 60, minutes % 60);
                        Typed::Text(if n < 1. {
                            time
                        } else if minutes == 0 {
                            format!("{day:02}.{m:02}.{y}")
                        } else {
                            format!("{day:02}.{m:02}.{y} {time}")
                        })
                    }
                    other => Typed::Text(other.to_string()),
                };
                let new = Self::cell(at, 0, &v, &Val::Empty);
                page.put(at, Some(new));
            }
            page.number(&[]);
            let all: Vec<At> = page.cells.keys().copied().collect();
            all.into_iter().for_each(|at| page.show(at));
        }
        // Nothing of the old file is written over: it is kept as a new one.
        me.saved = None;
        Ok(me)
    }

    pub fn read_csv(bytes: &[u8]) -> Result<Self, Failed> {
        let (text, form) = store::decode(bytes).ok_or(Failed::Broken)?;
        let line = text.lines().next().unwrap_or("");
        let sep = [';', '\t', ',', '|'].into_iter().max_by_key(|s| line.matches(*s).count()).unwrap_or(',');
        let mut rows = vec![vec![String::new()]];
        let mut quoted = false;
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            let row = rows.last_mut().unwrap_or_else(|| unreachable!("there is always a row"));
            let cell = row.last_mut().unwrap_or_else(|| unreachable!("there is always a cell"));
            match c {
                '"' if quoted && chars.next_if_eq(&'"').is_some() => cell.push('"'),
                '"' if quoted => quoted = false,
                c if quoted => cell.push(c),
                '"' if cell.is_empty() => quoted = true,
                '\n' => rows.push(vec![String::new()]),
                c if c == sep => row.push(String::new()),
                c => cell.push(c),
            }
        }
        if rows.last().is_some_and(|r| r.len() == 1 && r[0].is_empty()) && rows.len() > 1 {
            rows.pop();
        }
        let wide = rows.iter().map(Vec::len).max().unwrap_or(1);
        let mut me = Self::new(&["CSV".into()]);
        me.pages[0].view.rows = rows
            .into_iter()
            .map(|r| {
                let mut r: Vec<office::Cell> = r.into_iter().map(Self::csv_cell).collect();
                r.resize(wide, office::Cell::default());
                r
            })
            .collect();
        me.csv = Some(Csv { sep, form });
        Ok(me)
    }

    fn csv_cell(text: String) -> office::Cell {
        let numeric = matches!(typed(&text, true, false), Typed::Num(_)) || matches!(typed(&text, false, false), Typed::Num(_));
        office::Cell { text, numeric, look: 0 }
    }

    pub fn tabs(&self) -> impl Iterator<Item = (usize, &str)> {
        self.pages.iter().enumerate().filter(|(_, p)| !p.hidden).map(|(i, p)| (i, p.name.as_str()))
    }

    pub fn is_csv(&self) -> bool {
        self.csv.is_some()
    }

    /// What is typed in the cell: its formula, or its value with all its digits.
    pub fn written(&self, page: usize, at: At) -> String {
        let p = &self.pages[page];
        if self.csv.is_some() {
            return p.view.rows.get(at.0 as usize).and_then(|r| r.get(at.1 as usize)).map(|c| c.text.clone()).unwrap_or_default();
        }
        let Some(one) = p.cells.get(&at) else { return String::new() };
        if let Some(f) = &one.formula {
            return format!("={}", f.text);
        }
        match &one.val {
            Val::Num(n) if p.formats.is_date(one.style) && n.fract() == 0. && *n >= 61. => local(&p.formats.show(one.style, &calc::plain(*n))),
            Val::Num(n) => local(&calc::plain(*n)),
            Val::Text(s) if typed(s, !comun::lang::romanian(), false) != Typed::Text(s.clone()) => format!("'{s}"),
            v => calc::words(v),
        }
    }

    pub fn shown(&self, page: usize, at: At) -> &str {
        self.pages[page].view.rows.get(at.0 as usize).and_then(|r| r.get(at.1 as usize)).map_or("", |c| c.text.as_str())
    }

    /// The number in the cell, if it is one.
    pub fn number(&self, page: usize, at: At) -> Option<f64> {
        if self.csv.is_some() {
            let text = self.shown(page, at);
            return [false, true].into_iter().find_map(|en| if let Typed::Num(n) = typed(text, en, false) { Some(n) } else { None });
        }
        match self.pages[page].cells.get(&at)?.val {
            Val::Num(n) if !self.pages[page].waiting.contains(&at) => Some(n),
            _ => None,
        }
    }

    fn cell(at: At, style: usize, new: &Typed, value: &Val) -> Node {
        let mut tag = format!("c r=\"{}\"", name_of(at));
        if style > 0 {
            tag.push_str(&format!(" s=\"{style}\""));
        }
        let mut kids = vec![];
        let v = |text: &str| Node::El(El::text_of("v", text));
        match new {
            Typed::Nothing => {}
            Typed::Num(n) => kids.push(v(&calc::plain(*n))),
            Typed::Bool(b) => {
                tag.push_str(" t=\"b\"");
                kids.push(v(if *b { "1" } else { "0" }));
            }
            Typed::Text(t) => {
                tag.push_str(" t=\"inlineStr\"");
                kids.push(Node::El(El::new("is", vec![Node::El(El::text_of("t xml:space=\"preserve\"", t))])));
            }
            Typed::Formula(f) => {
                kids.push(Node::El(El::text_of("f", f)));
                let mut c = El::new(tag, kids);
                Self::set_value(&mut c, value);
                return Node::El(c);
            }
        }
        Node::El(El::new(tag, kids))
    }

    /// Writes what a formula came to beside it.
    fn set_value(c: &mut El, value: &Val) {
        c.kids.retain(|k| k.el().is_none_or(|e| !matches!(e.name(), "v" | "is")));
        let (kind, text) = match value {
            Val::Empty => (None, None),
            Val::Num(n) => (None, Some(calc::plain(*n))),
            Val::Bool(b) => (Some("b"), Some(if *b { "1" } else { "0" }.into())),
            Val::Text(t) => (Some("str"), Some(t.clone())),
            Val::Error(e) => (Some("e"), Some(e.clone())),
        };
        c.set_attr("t", kind);
        if let Some(t) = text {
            c.kids.push(Node::El(El::text_of("v", &t)));
        }
    }

    /// Writes in cells; the words say why it cannot be done.
    pub fn set(&mut self, page: usize, all: &[(At, String)]) -> Result<(), &'static str> {
        let p = &self.pages[page];
        if self.csv.is_none() {
            if p.tree.is_none() {
                return Err(t("Pagina asta are doar un grafic."));
            }
            for (at, text) in all {
                if at.0 >= office::SHEET_ROWS || at.1 >= office::SHEET_COLS {
                    return Err(t("E prea departe ca să se vadă aici."));
                }
                if p.cells.get(at).and_then(|c| c.formula.as_ref()).is_some_and(|f| f.shared) {
                    return Err(t("De formula asta țin mai multe celule. Se schimbă doar în Excel."));
                }
                if p.heads.iter().any(|h| h.from.0 == at.0 && (h.from.1..=h.to.1).contains(&at.1)) {
                    return Err(t("Capul acestui tabel se schimbă doar în Excel."));
                }
                if text.chars().count() > 32_000 {
                    return Err(t("E prea mult text pentru o celulă."));
                }
            }
        }
        let mut old = vec![];
        for (at, text) in all {
            if self.written(page, *at) == *text {
                continue;
            }
            if self.csv.is_some() {
                old.push((page, *at, Old::Text(self.written(page, *at))));
                self.change(page, *at, Old::Text(text.clone()));
                continue;
            }
            let p = &mut self.pages[page];
            let style = p.style(*at);
            let new = Self::cell(*at, style, &typed(text, !comun::lang::romanian(), p.formats.is_date(style) && !p.formats.from_1904()), &Val::Empty);
            let was = p.put(*at, Some(new));
            old.push((page, *at, Old::Node(was)));
            self.look_again(page, *at);
        }
        if old.is_empty() {
            return Ok(());
        }
        let ats: Vec<(usize, At)> = old.iter().map(|o| (o.0, o.1)).collect();
        self.follow(&ats);
        if self.saved.is_some_and(|s| s > self.undo.len()) {
            self.saved = None;
        }
        self.redo.clear();
        self.undo.push(old);
        Ok(())
    }

    fn change(&mut self, page: usize, at: At, to: Old) -> Old {
        match to {
            Old::Text(text) => {
                let was = self.written(page, at);
                let cell = Self::csv_cell(text);
                self.pages[page].view_cell(at, cell.text, cell.numeric, 0);
                Old::Text(was)
            }
            Old::Node(n) => {
                let was = self.pages[page].put(at, n);
                self.look_again(page, at);
                Old::Node(was)
            }
        }
    }

    fn look_again(&mut self, page: usize, at: At) {
        let p = &mut self.pages[page];
        match p.node(at).map(|n| p.read_cell(n, &self.strings)) {
            Some(one) => drop(p.cells.insert(at, one)),
            None => drop(p.cells.remove(&at)),
        }
        p.waiting.remove(&at);
        p.show(at);
    }

    /// Works out again every formula that leans on these cells.
    fn follow(&mut self, from: &[(usize, At)]) {
        let mut old: HashSet<(usize, At)> = HashSet::new();
        let mut fresh = from.to_vec();
        old.extend(from.iter().filter(|(p, at)| self.pages[*p].cells.get(at).is_some_and(|c| c.formula.is_some())));
        while !fresh.is_empty() {
            let mut next = vec![];
            for (n, page) in self.pages.iter().enumerate() {
                for (at, one) in &page.cells {
                    let Some(f) = &one.formula else { continue };
                    if old.contains(&(n, *at)) {
                        continue;
                    }
                    let hit = |a: &Area| {
                        let on = a.sheet.as_ref().map_or(Some(n), |s| self.pages.iter().position(|p| p.name.to_lowercase() == s.to_lowercase()));
                        fresh.iter().any(|(p, c)| Some(*p) == on && (a.from.0..=a.to.0).contains(&c.0) && (a.from.1..=a.to.1).contains(&c.1))
                    };
                    // One that is not understood may lean on anything.
                    if f.expr.is_none() || f.areas.iter().any(hit) {
                        next.push((n, *at));
                    }
                }
            }
            old.extend(next.iter().copied());
            fresh = next;
        }
        let left = Cell::new(20_000_000);
        let values = Values { pages: &self.pages, here: 0, old: &old, done: RefCell::default(), left: &left, deep: Cell::new(0) };
        let done: Vec<_> = old.iter().map(|(p, at)| (*p, *at, values.of(*p, *at))).collect();
        for (p, at, v) in done {
            let page = &mut self.pages[p];
            let known = v.is_ok();
            let v = v.unwrap_or(Val::Empty);
            if let Some(i) = page.rows.get(&at.0).copied()
                && let Some(c) = page.tree.as_mut().and_then(|t| t.root.kid_mut("sheetData")).and_then(|d| d.kids.get_mut(i)).and_then(Node::el_mut).and_then(|r| r.kids.iter_mut().filter_map(Node::el_mut).find(|c| c.attr("r").as_deref() == Some(&name_of(at))))
            {
                Self::set_value(c, &v);
                page.changed = true;
            }
            if let Some(one) = page.cells.get_mut(&at) {
                one.val = v;
            }
            if known {
                page.waiting.remove(&at);
            } else {
                page.waiting.insert(at);
            }
            page.show(at);
        }
    }

    pub fn undo(&mut self, forward: bool) -> Option<(usize, At)> {
        let step = if forward { self.redo.pop() } else { self.undo.pop() }?;
        let place = step.first().map(|s| (s.0, s.1));
        let back: Vec<_> = step.into_iter().rev().map(|(p, at, old)| (p, at, self.change(p, at, old))).collect();
        let ats: Vec<(usize, At)> = back.iter().map(|o| (o.0, o.1)).collect();
        self.follow(&ats);
        if forward { &mut self.undo } else { &mut self.redo }.push(back);
        place
    }

    pub fn changed(&self) -> bool {
        self.saved != Some(self.undo.len())
    }

    pub fn bytes(&mut self) -> Result<Vec<u8>, Failed> {
        if let Some(csv) = &self.csv {
            let mut out = String::new();
            for row in &self.pages[0].view.rows {
                for (i, c) in row.iter().enumerate() {
                    if i > 0 {
                        out.push(csv.sep);
                    }
                    if c.text.contains([csv.sep, '"', '\n', '\r']) {
                        out.push_str(&format!("\"{}\"", c.text.replace('"', "\"\"")));
                    } else {
                        out.push_str(&c.text);
                    }
                }
                out.push('\n');
            }
            return Ok(store::encode(&out, csv.form));
        }
        let mut any = false;
        for p in self.pages.iter_mut().filter(|p| p.changed) {
            let Some(tree) = &mut p.tree else { continue };
            tree.root.kids.retain(|k| k.el().is_none_or(|e| e.name() != "dimension"));
            self.pack.changed.insert(p.part.clone(), Some(tree.bytes()));
            any = true;
        }
        if any {
            // Excel works everything out again when it opens the file.
            if let Some(mut book) = self.pack.part(&self.main).and_then(Part::read) {
                let root = &mut book.root;
                if root.kid("calcPr").is_none() {
                    let after = root.kids.iter().rposition(|k| k.el().is_some_and(|e| matches!(e.name(), "sheets" | "functionGroups" | "externalReferences" | "definedNames"))).map_or(0, |i| i + 1);
                    let name = root.full_name().replace("workbook", "calcPr");
                    root.kids.insert(after, Node::El(El::new(name, vec![])));
                }
                if let Some(c) = root.kid_mut("calcPr") {
                    c.set_attr("fullCalcOnLoad", Some("1"));
                }
                self.pack.changed.insert(self.main.clone(), Some(book.bytes()));
            }
            if let Some(chain) = self.pack.rel_of(&self.main, "calcChain") {
                self.pack.drop_part(&chain, &self.main);
            }
        }
        self.pack.write()
    }

    pub fn saved(&mut self, bytes: Vec<u8>) {
        if self.csv.is_none() {
            self.pack.written(bytes);
        }
        self.saved = Some(self.undo.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> At {
        calc::cell_at(s).unwrap()
    }

    fn shown(b: &Book, page: usize, s: &str) -> String {
        let a = at(s);
        b.pages[page].view.rows.get(a.0 as usize).and_then(|r| r.get(a.1 as usize)).map(|c| c.text.clone()).unwrap_or_default()
    }

    fn set(b: &mut Book, s: &str, text: &str) {
        b.set(0, &[(at(s), text.into())]).unwrap();
    }

    #[test]
    fn what_is_typed_is_understood() {
        for (s, en, want) in [
            ("12,5", false, Typed::Num(12.5)),
            ("12.5", true, Typed::Num(12.5)),
            ("12.5", false, Typed::Num(12.5)),
            ("1.234,50", false, Typed::Num(1234.5)),
            ("1.234", false, Typed::Num(1234.)),
            ("1,234", true, Typed::Num(1234.)),
            ("-3", false, Typed::Num(-3.)),
            ("19%", false, Typed::Num(0.19)),
            ("0722123456", false, Typed::Text("0722123456".into())),
            ("0,5", false, Typed::Num(0.5)),
            ("1.2.3", false, Typed::Text("1.2.3".into())),
            ("'12", false, Typed::Text("12".into())),
            ("=SUM(A1;2,5)", false, Typed::Formula("SUM(A1,2.5)".into())),
            ("Ana", false, Typed::Text("Ana".into())),
            ("", false, Typed::Nothing),
        ] {
            assert_eq!(typed(s, en, false), want, "{s}");
        }
        assert_eq!(typed("30.12.2026", false, true), Typed::Num(46386.));
        assert!(matches!(typed("31.02.2026", false, true), Typed::Text(_)));
    }

    #[test]
    fn formulas_follow_what_is_typed_and_the_file_keeps_it() {
        let mut b = Book::new(&["Foaie".into(), "Alta".into()]);
        set(&mut b, "A1", "2");
        set(&mut b, "B3", "=SUM(A1:A2)*10");
        set(&mut b, "C1", "=B3+1");
        set(&mut b, "A2", "3");
        set(&mut b, "D1", "=TODAY()");
        set(&mut b, "D2", "=B3+D1");
        assert_eq!(["B3", "C1", "D1", "D2"].map(|c| shown(&b, 0, c)), ["50", "51", "…", "…"]);
        set(&mut b, "E1", "Țară & <co>");
        let bytes = b.bytes().unwrap();
        b.saved(bytes.clone());
        assert!(!b.changed());
        let c = Book::read(bytes).unwrap();
        assert_eq!(["A2", "B3", "C1", "D1", "D2", "E1"].map(|x| shown(&c, 0, x)), ["3", "50", "51", "…", "…", "Țară & <co>"]);
        assert_eq!(c.written(0, at("B3")), "=SUM(A1:A2)*10");
        b.undo(false);
        b.undo(false);
        b.undo(false);
        b.undo(false);
        assert_eq!(["A2", "B3", "C1", "E1"].map(|x| shown(&b, 0, x)), ["", "20", "21", ""]);
        b.undo(true);
        assert_eq!(shown(&b, 0, "C1"), "51");
        assert!(b.changed());
    }

    #[test]
    fn a_formula_that_leans_on_itself_is_left_alone() {
        let mut b = Book::new(&["F".into()]);
        set(&mut b, "A1", "=B1");
        set(&mut b, "B1", "=A1");
        assert_eq!(shown(&b, 0, "A1"), "…");
    }

    #[test]
    fn csv_goes_back_as_it_came() {
        let text = "Nume;Suma\r\n\"Pop; Ion\";12,5\r\n\"a \"\"b\"\"\";\r\n";
        let mut b = Book::read_csv(text.as_bytes()).unwrap();
        assert_eq!(shown(&b, 0, "A2"), "Pop; Ion");
        assert!(b.pages[0].view.rows[1][1].numeric);
        assert_eq!(String::from_utf8(b.bytes().unwrap()).unwrap(), text);
        set(&mut b, "B3", "7");
        assert!(String::from_utf8(b.bytes().unwrap()).unwrap().ends_with("\"\"\";7\r\n"));
        b.undo(false);
        assert_eq!(shown(&b, 0, "B3"), "");
    }
}

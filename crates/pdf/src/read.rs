//! What a PDF holds besides its drawing: links, contents, notes, fields to fill in.

use std::collections::HashSet;

pub use lopdf::ObjectId;
use lopdf::{Dictionary, Document, Object};

use crate::geom::{Point, Rect};

#[derive(Clone, PartialEq, Debug)]
pub enum To {
    /// A page of this file, and how high on it when said.
    Page(usize, Option<f64>),
    Web(String),
}

#[derive(Clone)]
pub struct Link {
    pub at: Rect,
    pub to: To,
}

/// A mark that was in the file already.
#[derive(Clone)]
pub struct Old {
    pub id: ObjectId,
    pub at: Rect,
    pub text: String,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Ask {
    Text { lines: bool, most: Option<usize> },
    /// The names of the looks for on; a group of round ones shares its field.
    Tick(Vec<u8>),
    Round(Vec<u8>),
    Choice(Vec<String>),
}

#[derive(Clone)]
pub struct Field {
    /// What is drawn, and what holds the value.
    pub id: ObjectId,
    pub holds: ObjectId,
    pub page: usize,
    pub at: Rect,
    pub ask: Ask,
    pub value: String,
    pub size: f64,
    pub label: String,
}

#[derive(Clone, Default)]
pub struct Page {
    pub crop: Rect,
    pub turned: i32,
    pub links: Vec<Link>,
    pub old: Vec<Old>,
}

pub struct Item {
    pub title: String,
    pub deep: usize,
    pub to: Option<To>,
}

#[derive(Default)]
pub struct Info {
    pub pages: Vec<Page>,
    pub items: Vec<Item>,
    pub fields: Vec<Field>,
    pub title: String,
    pub author: String,
    pub made_with: String,
    /// Carries somebody's electronic signature, which a changed file loses.
    pub signed: bool,
    pub locked: bool,
}

pub fn deref<'a>(doc: &'a Document, o: &'a Object) -> &'a Object {
    doc.dereference(o).map_or(o, |d| d.1)
}
pub fn dict<'a>(doc: &'a Document, o: &'a Object) -> Option<&'a Dictionary> {
    match deref(doc, o) {
        Object::Dictionary(d) => Some(d),
        Object::Stream(s) => Some(&s.dict),
        _ => None,
    }
}
pub fn get<'a>(doc: &'a Document, d: &'a Dictionary, key: &str) -> Option<&'a Object> {
    d.get(key.as_bytes()).ok().map(|o| deref(doc, o)).filter(|o| !o.is_null())
}
pub fn sub<'a>(doc: &'a Document, d: &'a Dictionary, key: &str) -> Option<&'a Dictionary> {
    d.get(key.as_bytes()).ok().and_then(|o| dict(doc, o))
}
pub fn list<'a>(doc: &'a Document, d: &'a Dictionary, key: &str) -> &'a [Object] {
    get(doc, d, key).and_then(|o| o.as_array().ok()).map_or(&[], Vec::as_slice)
}
pub fn number(doc: &Document, o: &Object) -> Option<f64> {
    deref(doc, o).as_float_f64().ok().filter(|v| v.is_finite())
}
pub fn rect(doc: &Document, o: &Object) -> Option<Rect> {
    let a = deref(doc, o).as_array().ok()?;
    let n: Vec<f64> = a.iter().filter_map(|o| number(doc, o)).collect();
    (n.len() == 4).then(|| Rect::from_points(Point::new(n[0], n[1]), Point::new(n[2], n[3])))
}
pub fn text(o: &Object) -> String {
    let s = match o {
        Object::Name(n) => String::from_utf8_lossy(n).into_owned(),
        o => lopdf::decode_text_string(o).unwrap_or_default(),
    };
    s.replace("\r\n", "\n").replace('\r', "\n").trim_end_matches('\0').to_owned()
}
fn said(doc: &Document, d: &Dictionary, key: &str) -> String {
    get(doc, d, key).map(text).unwrap_or_default()
}

/// What a page takes from the tree above it when it does not say it itself.
pub fn inherited(doc: &Document, page: &Dictionary, key: &str) -> Option<Object> {
    let mut d = page;
    for _ in 0..64 {
        if let Some(o) = d.get(key.as_bytes()).ok().filter(|o| !deref(doc, o).is_null()) {
            return Some(o.clone());
        }
        d = sub(doc, d, "Parent")?;
    }
    None
}

/// The part of the page that is seen, and its turn.
pub fn look(doc: &Document, page: &Dictionary) -> (Rect, i32) {
    let of = |key| inherited(doc, page, key).and_then(|o| rect(doc, &o)).filter(|r| r.width() > 0. && r.height() > 0.);
    let whole = of("MediaBox").unwrap_or(Rect::new(0., 0., 612., 792.));
    let crop = of("CropBox").map(|c| c.intersect(whole)).filter(|c| c.width() > 0. && c.height() > 0.).unwrap_or(whole);
    let turned = inherited(doc, page, "Rotate").and_then(|o| number(doc, &o)).map_or(0, |r| r as i32);
    (crop, turned.rem_euclid(360) / 90 * 90)
}

struct Finder<'a> {
    doc: &'a Document,
    ids: Vec<ObjectId>,
}

impl Finder<'_> {
    fn place(&self, o: &Object, deep: usize) -> Option<To> {
        let doc = self.doc;
        if deep > 8 {
            return None;
        }
        match deref(doc, o) {
            Object::Array(a) => {
                let page = match a.first()? {
                    Object::Reference(id) => self.ids.iter().position(|p| p == id)?,
                    o => usize::try_from(o.as_i64().ok()?).ok()?,
                };
                let high = match a.get(1).and_then(|o| deref(doc, o).as_name().ok()) {
                    Some(b"XYZ") => a.get(3).and_then(|o| number(doc, o)),
                    Some(b"FitH" | b"FitBH") => a.get(2).and_then(|o| number(doc, o)),
                    _ => None,
                };
                (page < self.ids.len()).then_some(To::Page(page, high))
            }
            Object::Dictionary(d) => self.place(d.get(b"D").ok()?, deep + 1),
            o @ (Object::Name(_) | Object::String(..)) => {
                let name = o.as_name().or_else(|_| o.as_str()).ok()?;
                let root = doc.catalog().ok()?;
                let old = sub(doc, root, "Dests").and_then(|d| d.get(name).ok());
                let found = old.or_else(|| named(doc, sub(doc, sub(doc, root, "Names")?, "Dests")?, name, 0))?;
                self.place(found, deep + 1)
            }
            _ => None,
        }
    }

    /// Where a link or a line of the contents leads. Only pages and the web: a file never starts
    /// a program from here.
    fn to(&self, d: &Dictionary) -> Option<To> {
        if let Ok(o) = d.get(b"Dest") {
            return self.place(o, 0);
        }
        let a = sub(self.doc, d, "A")?;
        match get(self.doc, a, "S")?.as_name().ok()? {
            b"GoTo" => self.place(a.get(b"D").ok()?, 0),
            b"URI" => {
                let at = said(self.doc, a, "URI");
                let low = at.to_ascii_lowercase();
                let at = if low.starts_with("www.") { format!("https://{at}") } else { at };
                ["http://", "https://", "mailto:", "www."].iter().any(|k| low.starts_with(k)).then_some(To::Web(at))
            }
            _ => None,
        }
    }

    fn items(&self, first: &Object, deep: usize, seen: &mut HashSet<ObjectId>, out: &mut Vec<Item>) {
        let mut next = Some(first);
        while let Some(o) = next {
            if deep > 12 || out.len() > 5000 || o.as_reference().is_ok_and(|id| !seen.insert(id)) {
                return;
            }
            let Some(d) = dict(self.doc, o) else { return };
            out.push(Item { title: said(self.doc, d, "Title").trim().to_owned(), deep, to: self.to(d) });
            if let Ok(f) = d.get(b"First") {
                self.items(f, deep + 1, seen, out);
            }
            next = d.get(b"Next").ok().filter(|o| o.as_reference().is_ok());
        }
    }
}

fn named<'a>(doc: &'a Document, node: &'a Dictionary, name: &[u8], deep: usize) -> Option<&'a Object> {
    if deep > 32 {
        return None;
    }
    for pair in list(doc, node, "Names").chunks_exact(2) {
        if deref(doc, &pair[0]).as_str().is_ok_and(|s| s == name) {
            return Some(&pair[1]);
        }
    }
    list(doc, node, "Kids").iter().filter_map(|k| dict(doc, k)).find_map(|k| {
        let ends = list(doc, k, "Limits");
        let within = ends.len() < 2 || (deref(doc, &ends[0]).as_str().is_ok_and(|a| a <= name) && deref(doc, &ends[1]).as_str().is_ok_and(|b| b >= name));
        within.then(|| named(doc, k, name, deep + 1)).flatten()
    })
}

/// What a widget or the fields above it say.
fn above(doc: &Document, widget: &Dictionary, key: &str) -> Option<Object> {
    let mut d = widget;
    for _ in 0..32 {
        if let Some(o) = get(doc, d, key) {
            return Some(o.clone());
        }
        d = sub(doc, d, "Parent")?;
    }
    None
}

fn field(doc: &Document, id: ObjectId, w: &Dictionary, page: usize, da: Option<&Object>) -> Option<Field> {
    let at = rect(doc, w.get(b"Rect").ok()?)?;
    let kind = above(doc, w, "FT")?;
    let flags = above(doc, w, "Ff").and_then(|o| o.as_i64().ok()).unwrap_or(0);
    // Read only, or hidden.
    if flags & 1 != 0 || w.get(b"F").and_then(Object::as_i64).is_ok_and(|f| f & 0b11 != 0) {
        return None;
    }
    // The value is held where the kind is said.
    let (mut holds, mut d) = (id, w);
    while !d.has(b"FT") {
        holds = d.get(b"Parent").ok()?.as_reference().ok()?;
        d = doc.get_dictionary(holds).ok()?;
    }
    let ask = match kind.as_name().ok()? {
        b"Tx" => Ask::Text { lines: flags & (1 << 12) != 0, most: above(doc, w, "MaxLen").and_then(|o| o.as_i64().ok()).and_then(|v| usize::try_from(v).ok()).filter(|v| *v > 0) },
        b"Btn" if flags & (1 << 16) != 0 => return None,
        b"Btn" => {
            let looks = sub(doc, sub(doc, w, "AP")?, "N")?;
            let on = looks.iter().map(|(k, _)| k.clone()).find(|k| k != b"Off")?;
            if flags & (1 << 15) != 0 { Ask::Round(on) } else { Ask::Tick(on) }
        }
        b"Ch" => Ask::Choice(above(doc, w, "Opt")?.as_array().ok()?.iter().map(|o| match deref(doc, o) {
            Object::Array(a) => a.get(1).or_else(|| a.first()).map(|o| text(deref(doc, o))).unwrap_or_default(),
            o => text(o),
        }).collect()),
        _ => return None,
    };
    let value = match &ask {
        Ask::Tick(_) | Ask::Round(_) => get(doc, w, "AS").map(text).unwrap_or_default(),
        _ => above(doc, w, "V").map(|o| text(&o)).unwrap_or_default(),
    };
    let da = above(doc, w, "DA").or_else(|| da.cloned()).map(|o| text(&o)).unwrap_or_default();
    let words: Vec<&str> = da.split_whitespace().collect();
    let size = words.iter().position(|w| *w == "Tf").and_then(|i| words.get(i.checked_sub(1)?)?.parse().ok()).unwrap_or(0.);
    let label = above(doc, w, "TU").or_else(|| above(doc, w, "T")).map(|o| text(&o)).unwrap_or_default();
    Some(Field { id, holds, page, at, ask, value, size, label })
}

pub fn info(doc: &Document) -> Info {
    let ids: Vec<ObjectId> = doc.page_iter().collect();
    let f = Finder { doc, ids };
    let mut out = Info { locked: doc.is_encrypted() || doc.was_encrypted(), ..Info::default() };
    let form = doc.catalog().ok().and_then(|c| sub(doc, c, "AcroForm"));
    let da = form.and_then(|d| get(doc, d, "DA"));
    out.signed = form.and_then(|d| get(doc, d, "SigFlags")).and_then(|o| o.as_i64().ok()).is_some_and(|v| v & 1 != 0);
    for (n, id) in f.ids.iter().enumerate() {
        let mut page = Page::default();
        if let Ok(d) = doc.get_dictionary(*id) {
            (page.crop, page.turned) = look(doc, d);
            for o in list(doc, d, "Annots") {
                let Some(a) = dict(doc, o) else { continue };
                let kind = get(doc, a, "Subtype").and_then(|o| o.as_name().ok()).unwrap_or_default();
                let id = o.as_reference().ok();
                match (kind, id) {
                    (b"Link", _) => {
                        if let (Some(at), Some(to)) = (a.get(b"Rect").ok().and_then(|r| rect(doc, r)), f.to(a)) {
                            page.links.push(Link { at, to });
                        }
                    }
                    (b"Widget", Some(id)) => out.fields.extend(field(doc, id, a, n, da)),
                    (b"Popup" | b"Widget", _) | (_, None) => {}
                    (_, Some(id)) => {
                        if let Some(at) = a.get(b"Rect").ok().and_then(|r| rect(doc, r)) {
                            page.old.push(Old { id, at, text: said(doc, a, "Contents") });
                        }
                    }
                }
            }
        }
        out.pages.push(page);
    }
    if let Some(first) = doc.catalog().ok().and_then(|c| sub(doc, c, "Outlines")).and_then(|o| o.get(b"First").ok()) {
        f.items(first, 0, &mut HashSet::new(), &mut out.items);
    }
    if let Some(d) = doc.trailer.get(b"Info").ok().and_then(|o| dict(doc, o)) {
        (out.title, out.author, out.made_with) = (said(doc, d, "Title"), said(doc, d, "Author"), said(doc, d, "Creator"));
    }
    out
}

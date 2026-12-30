//! Puts the changes on a PDF. They are added after the file as it was, the way the format means
//! it; only when pages or marks were taken away is the file written again whole, so that what was
//! taken away is truly gone.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Cursor;
use std::sync::Arc;

use lopdf::{Dictionary, Document, IncrementalDocument, LoadOptions, Object, ObjectId, Stream, StringFormat, dictionary};

use crate::edit::{Filled, How, Kind, Mark, NOTE, Picture, Rgb, State};
use crate::geom::{Affine, Point, Rect};
use crate::letters::{self, Hand, Step};
use crate::read::{self, Ask, deref, dict, inherited, list};

pub type Failed = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, Failed>;

pub fn load(bytes: &[u8], password: Option<&str>) -> Result<Document> {
    let options = LoadOptions { password: password.map(str::to_owned), ..LoadOptions::default() };
    Ok(Document::load_mem_with_options(bytes, options)?)
}

/// A locked file without its lock; `Err`: the password is not the right one. Nothing when the file
/// is not locked, or cannot be read.
pub fn unlocked(bytes: &[u8], password: Option<&str>) -> Option<std::result::Result<Vec<u8>, ()>> {
    let options = LoadOptions { password: password.map(str::to_owned), ..LoadOptions::default() };
    match Document::load_mem_with_options(bytes, options) {
        Err(lopdf::Error::InvalidPassword) => Some(Err(())),
        Ok(d) if d.is_encrypted() => Some(Err(())),
        Ok(mut d) if d.was_encrypted() => {
            d.encryption_state = None;
            whole(d).ok().map(Ok)
        }
        _ => None,
    }
}

/// Another file whose pages are used.
pub struct Added {
    pub bytes: Arc<Vec<u8>>,
    pub doc: Document,
    pub info: read::Info,
}

pub struct Base {
    file: IncrementalDocument,
    pages: Vec<ObjectId>,
}

fn real(v: f64) -> Object {
    Object::Real((v * 1000.).round() / 1000.)
}
fn reals(all: impl IntoIterator<Item = f64>) -> Object {
    Object::Array(all.into_iter().map(real).collect())
}
fn boxed(r: Rect) -> Object {
    reals([r.x0, r.y0, r.x1, r.y1])
}
fn name(n: &[u8]) -> Object {
    Object::Name(n.to_vec())
}
/// Text as a PDF keeps it, whatever the letters.
fn words(s: &str) -> Object {
    if s.is_ascii() {
        return Object::string_literal(s);
    }
    let bytes = [0xfe, 0xff].into_iter().chain(s.encode_utf16().flat_map(u16::to_be_bytes)).collect();
    Object::String(bytes, StringFormat::Hexadecimal)
}
fn color([r, g, b]: Rgb) -> Object {
    reals([r, g, b].map(|v| f64::from(v) / 255.))
}
fn paint([r, g, b]: Rgb) -> String {
    let [r, g, b] = [r, g, b].map(|v| f64::from(v) / 255.);
    format!("{r:.3} {g:.3} {b:.3}")
}
fn at(p: Point) -> String {
    format!("{:.2} {:.2}", p.x, p.y)
}

fn drawn(text: &str, size: f64, hand: Hand, ink: Rgb) -> String {
    let mut out = format!("{} rg\n", paint(ink));
    for s in letters::outlines(text, size, hand) {
        let _ = match s {
            Step::Move(p) => writeln!(out, "{} m", at(p)),
            Step::Line(p) => writeln!(out, "{} l", at(p)),
            Step::Curve(a, b, c) => writeln!(out, "{} {} {} c", at(a), at(b), at(c)),
            Step::Close => writeln!(out, "h"),
        };
    }
    out + "f\n"
}

fn look(doc: &mut Document, room: Rect, to: Affine, inside: String, resources: Dictionary) -> ObjectId {
    let mut s = Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => boxed(room), "Matrix" => reals(to.as_coeffs()), "Resources" => resources },
        inside.into_bytes(),
    );
    let _ = s.compress();
    doc.add_object(s)
}

fn picture(doc: &mut Document, p: &Picture) -> ObjectId {
    let of = |space: &str, bytes: Vec<u8>, filter: Option<&str>| {
        let mut d = dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => i64::from(p.wide), "Height" => i64::from(p.high), "ColorSpace" => space, "BitsPerComponent" => 8 };
        if let Some(f) = filter {
            d.set("Filter", f);
        }
        let mut s = Stream::new(d, bytes);
        if filter.is_none() {
            let _ = s.compress();
        }
        s
    };
    let alpha = (!p.alpha.is_empty()).then(|| doc.add_object(of("DeviceGray", p.alpha.clone(), None)));
    let mut main = match &p.jpeg {
        Some(j) => of("DeviceRGB", j.clone(), Some("DCTDecode")),
        None => of("DeviceRGB", p.rgb.clone(), None),
    };
    if let Some(a) = alpha {
        main.dict.set("SMask", a);
    }
    doc.add_object(main)
}

/// The mark as the format has it, with its look drawn for every program to show the same.
fn mark(doc: &mut Document, m: &Mark, page: ObjectId, pictures: &mut HashMap<usize, ObjectId>) -> ObjectId {
    let room = m.room();
    let mut resources = Dictionary::new();
    let mut d = dictionary! { "Type" => "Annot", "F" => 4, "P" => page, "C" => color(m.color), "Rect" => boxed(m.on_page()), "NM" => Object::string_literal(format!("rust-{}", m.id)) };
    let ink = paint(m.color);
    let inside = match &m.kind {
        Kind::Strips(how, all) => {
            d.set("Subtype", name(match how { How::Over => b"Highlight", How::Under => b"Underline", How::Through => b"StrikeOut" }));
            // The format wants them top left, top right, bottom left, bottom right.
            d.set("QuadPoints", reals(all.iter().flat_map(|q| [q[3], q[2], q[0], q[1]]).flat_map(|p| [p.x, p.y])));
            let mut s = String::new();
            if *how == How::Over {
                resources.set("ExtGState", dictionary! { "G" => dictionary! { "Type" => "ExtGState", "BM" => "Multiply" } });
                let _ = writeln!(s, "/G gs {ink} rg");
                for q in all {
                    let _ = writeln!(s, "{} m {} l {} l {} l h f", at(q[0]), at(q[1]), at(q[2]), at(q[3]));
                }
            } else {
                let part = if *how == How::Under { 0.1 } else { 0.48 };
                for q in all {
                    let _ = writeln!(s, "{ink} RG {:.2} w {} m {} l S", (q[3] - q[0]).hypot() * 0.055, at(q[0].lerp(q[3], part)), at(q[1].lerp(q[2], part)));
                }
            }
            s
        }
        Kind::Ink(lines, wide) => {
            d.set("Subtype", "Ink");
            d.set("InkList", Object::Array(lines.iter().map(|l| reals(l.iter().map(|p| m.at * *p).flat_map(|p| [p.x, p.y]))).collect()));
            d.set("BS", dictionary! { "W" => real(*wide) });
            let mut s = format!("{ink} RG {wide:.2} w 1 J 1 j\n");
            for l in lines.iter().filter(|l| !l.is_empty()) {
                let _ = write!(s, "{} m", at(l[0]));
                for p in l.iter().skip(1).chain((l.len() == 1).then(|| &l[0])) {
                    let _ = write!(s, " {} l", at(*p));
                }
                s += " S\n";
            }
            s
        }
        Kind::Words(text, size, hand) => {
            d.set("Subtype", "FreeText");
            d.set("Contents", words(text));
            d.set("DA", Object::string_literal(format!("/Helv {size:.1} Tf {ink} rg")));
            drawn(text, *size, *hand, m.color)
        }
        Kind::Note(text) => {
            d.set("Subtype", "Text");
            d.set("Contents", words(text));
            d.set("Name", "Comment");
            let n = NOTE;
            format!("{ink} rg 0.3 0.3 0.3 RG 0.6 w 1 1 {0:.1} {0:.1} re B 0.2 0.2 0.2 RG 1.2 w 5 14 m 15 14 l S 5 10 m 15 10 l S 5 6 m 11 6 l S\n", n - 2.)
        }
        Kind::Picture(p) => {
            d.set("Subtype", "Stamp");
            let id = *pictures.entry(Arc::as_ptr(p) as usize).or_insert_with(|| picture(doc, p));
            resources.set("XObject", dictionary! { "P" => id });
            "/P Do\n".to_owned()
        }
    };
    let n = look(doc, room, m.at, inside, resources);
    d.set("AP", dictionary! { "N" => n });
    doc.add_object(d)
}

/// The words of a field, drawn in its box.
fn filled(doc: &mut Document, f: &read::Field, text: &str) -> ObjectId {
    let (w, h) = (f.at.width(), f.at.height());
    let many = matches!(f.ask, Ask::Text { lines: true, .. });
    let size = match f.size {
        s if s > 1. => s,
        _ if many => 10.,
        _ => {
            let s = (h * 0.62).clamp(4., 12.);
            let wide = letters::size(text, s, Hand::Print).0;
            if wide > w - 4. { (s * (w - 4.) / wide).max(4.) } else { s }
        }
    };
    let text = if many { wrapped(text, size, w - 4.) } else { text.replace('\n', " ") };
    let tall = size * letters::LINE;
    let top = if many { h - 2. } else { f64::midpoint(h, tall) };
    let inside = format!("/Tx BMC q 1 1 {:.2} {:.2} re W n 1 0 0 1 2 {top:.2} cm\n{}Q EMC\n", w - 2., h - 2., drawn(&text, size, Hand::Print, [0, 0, 0]));
    look(doc, Rect::new(0., 0., w, h), Affine::IDENTITY, inside, Dictionary::new())
}

fn wrapped(text: &str, size: f64, wide: f64) -> String {
    let mut out: Vec<String> = vec![];
    for l in text.split('\n') {
        let mut line = String::new();
        for w in l.split(' ') {
            let with = if line.is_empty() { w.to_owned() } else { format!("{line} {w}") };
            if !line.is_empty() && letters::size(&with, size, Hand::Print).0 > wide {
                out.push(std::mem::replace(&mut line, w.to_owned()));
            } else {
                line = with;
            }
        }
        out.push(line);
    }
    out.join("\n")
}

/// Written whole, protected the same way as before when it was.
fn whole(mut doc: Document) -> Result<Vec<u8>> {
    doc.prune_objects();
    doc.trailer.remove(b"Prev");
    doc.trailer.remove(b"XRefStm");
    if let Some(state) = doc.encryption_state.clone() {
        doc.trailer.remove(b"Encrypt");
        doc.encrypt(&state)?;
    }
    let mut out = vec![];
    doc.save_to(&mut Cursor::new(&mut out))?;
    Ok(out)
}

impl Base {
    pub fn new(bytes: Vec<u8>, doc: Document) -> Self {
        let pages = doc.page_iter().collect();
        Self { file: IncrementalDocument::create_from(bytes, doc), pages }
    }
    pub fn doc(&self) -> &Document {
        self.file.get_prev_documents()
    }

    /// The file with the changes. `clean`: what was taken away is left out for good.
    pub fn with(&mut self, state: &State, added: &[Arc<Added>], info: &read::Info, clean: bool) -> Result<Vec<u8>> {
        if state.turn == 0 {
            return Ok(self.file.get_prev_documents_bytes().to_vec());
        }
        self.file.new_document = Document::new_from_prev(self.doc());
        let pages = self.bring(state, added)?;
        let untouched = state.leaves.len() == self.pages.len() && state.leaves.iter().enumerate().all(|(i, l)| l.file == 0 && l.index == i);
        if !untouched {
            self.arrange(&pages)?;
        }
        for (l, id) in state.leaves.iter().zip(&pages).filter(|(l, _)| l.turn != 0) {
            let turned = if l.file == 0 { info.pages.get(l.index).map_or(0, |p| p.turned) } else { added.get(l.file - 1).and_then(|a| a.info.pages.get(l.index)).map_or(0, |p| p.turned) };
            self.page(*id)?.set("Rotate", i64::from((turned + l.turn).rem_euclid(360)));
        }
        let mut pictures = HashMap::new();
        for (l, id) in state.leaves.iter().zip(&pages) {
            let gone = l.file == 0 && info.pages.get(l.index).is_some_and(|p| p.old.iter().any(|o| state.gone.contains(&o.id)));
            let ours: Vec<&Mark> = state.marks.iter().filter(|m| m.leaf == l.id).collect();
            if !gone && ours.is_empty() {
                continue;
            }
            let mut all = self.annots(*id);
            all.retain(|o| {
                let gone = |o: &Object| o.as_reference().is_ok_and(|id| state.gone.contains(&id));
                // A note's window goes with it.
                !gone(o) && !dict(self.doc(), o).is_some_and(|d| d.get(b"Parent").is_ok_and(gone))
            });
            for m in ours {
                all.push(mark(&mut self.file.new_document, m, *id, &mut pictures).into());
            }
            self.page(*id)?.set("Annots", all);
        }
        self.fill(state, info)?;
        if clean || self.doc().xref_start == 0 || self.doc().xref_recovery.is_some() {
            let mut doc = self.doc().clone();
            let new = &self.file.new_document;
            doc.objects.extend(new.objects.iter().map(|(k, v)| (*k, v.clone())));
            doc.max_id = new.max_id;
            for i in state.dropped(self.pages.len()) {
                doc.objects.insert(self.pages[i], Object::Null);
            }
            for id in state.gone.iter() {
                doc.objects.insert(*id, Object::Null);
            }
            return whole(doc);
        }
        let mut out = vec![];
        self.file.save_to(&mut out)?;
        Ok(out)
    }

    fn edit(&mut self, id: ObjectId) -> Result<&mut Object> {
        self.file.opt_clone_object_to_new_document(id)?;
        Ok(self.file.new_document.get_object_mut(id)?)
    }
    fn page(&mut self, id: ObjectId) -> Result<&mut Dictionary> {
        Ok(self.edit(id)?.as_dict_mut()?)
    }
    fn annots(&self, page: ObjectId) -> Vec<Object> {
        let new = &self.file.new_document;
        let doc = if new.has_object(page) && !self.doc().has_object(page) { new } else { self.doc() };
        doc.get_dictionary(page).map(|d| list(doc, d, "Annots").to_vec()).unwrap_or_default()
    }

    /// The pages in their order, those of other files brought in.
    fn bring(&mut self, state: &State, added: &[Arc<Added>]) -> Result<Vec<ObjectId>> {
        let mut theirs: HashMap<usize, Vec<ObjectId>> = HashMap::new();
        for l in state.leaves.iter().filter(|l| l.file > 0) {
            if theirs.contains_key(&l.file) {
                continue;
            }
            let from = added.get(l.file - 1).ok_or("no such file")?;
            let mut doc = from.doc.clone();
            for id in doc.page_iter().collect::<Vec<_>>() {
                let Ok(d) = doc.get_dictionary(id) else { continue };
                let up: Vec<_> = INHERITED.iter().filter_map(|k| Some((*k, inherited(&doc, d, k)?))).collect();
                if let Ok(d) = doc.get_dictionary_mut(id) {
                    up.into_iter().for_each(|(k, v)| d.set(k, v));
                }
            }
            let new = &mut self.file.new_document;
            doc.renumber_objects_with(new.max_id + 1);
            theirs.insert(l.file, doc.page_iter().collect());
            new.max_id = new.max_id.max(doc.max_id);
            // Its own tree and forms stay behind; only the pages and what they use come.
            new.objects.extend(doc.objects.into_iter().filter(|(_, o)| !o.as_dict().is_ok_and(|d| d.has_type(b"Catalog") || d.has_type(b"Pages"))));
        }
        state
            .leaves
            .iter()
            .map(|l| if l.file == 0 { self.pages.get(l.index) } else { theirs[&l.file].get(l.index) }.copied().ok_or_else(|| "no such page".into()))
            .collect()
    }

    /// One flat list of pages in the place of the tree.
    fn arrange(&mut self, pages: &[ObjectId]) -> Result<()> {
        let root = self.doc().catalog()?.get(b"Pages")?.as_reference()?;
        for id in pages {
            let up: Vec<_> = match self.doc().get_dictionary(*id) {
                Ok(d) => INHERITED.iter().filter_map(|k| Some((*k, inherited(self.doc(), d, k)?))).collect(),
                Err(_) => vec![],
            };
            let d = self.page(*id)?;
            up.into_iter().for_each(|(k, v)| d.set(k, v));
            d.set("Parent", root);
        }
        self.file.new_document.set_object(root, dictionary! { "Type" => "Pages", "Count" => pages.len() as i64, "Kids" => pages.iter().map(|p| Object::Reference(*p)).collect::<Vec<_>>() });
        Ok(())
    }

    fn fill(&mut self, state: &State, info: &read::Info) -> Result<()> {
        for (holds, v) in state.fields.iter() {
            for f in info.fields.iter().filter(|f| f.holds == *holds) {
                match v {
                    Filled::Text(t) => {
                        let look = filled(&mut self.file.new_document, f, t);
                        self.page(f.id)?.set("AP", dictionary! { "N" => look });
                    }
                    Filled::On(on) => {
                        let is = matches!(&f.ask, Ask::Tick(n) | Ask::Round(n) if n == on);
                        self.page(f.id)?.set("AS", name(if is { on } else { b"Off" }));
                    }
                }
            }
            let d = self.page(*holds)?;
            d.set("V", match v {
                Filled::Text(t) => words(t),
                Filled::On(on) => name(on),
            });
            d.remove(b"RV");
        }
        Ok(())
    }

    /// Only these pages, as a file of their own.
    pub fn part(&mut self, state: &State, added: &[Arc<Added>], info: &read::Info, only: &[u32]) -> Result<Vec<u8>> {
        let mut s = state.clone();
        s.leaves = Arc::new(state.leaves.iter().filter(|l| only.contains(&l.id)).copied().collect());
        s.turn += 1;
        let bytes = self.with(&s, added, info, true)?;
        // The contents and named places speak of pages that are not here.
        let mut doc = Document::load_mem_with_options(&bytes, LoadOptions { password: None, ..LoadOptions::default() })?;
        if doc.is_encrypted() {
            return Ok(bytes);
        }
        let root = doc.catalog_mut()?;
        for k in ["Outlines", "Names", "Dests", "OpenAction", "PageLabels", "StructTreeRoot"] {
            root.remove(k.as_bytes());
        }
        whole(doc)
    }
}

const INHERITED: [&str; 4] = ["Resources", "MediaBox", "CropBox", "Rotate"];

pub fn image(bytes: &[u8]) -> Option<Picture> {
    use image::{DynamicImage, ImageDecoder as _, ImageReader};
    let r = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let jpeg = r.format() == Some(image::ImageFormat::Jpeg);
    let mut dec = r.into_decoder().ok()?;
    let turned = dec.orientation().ok()?;
    let plain = dec.color_type() == image::ColorType::Rgb8;
    let mut p = DynamicImage::from_decoder(dec).ok()?;
    let keep = jpeg && plain && turned == image::metadata::Orientation::NoTransforms;
    p.apply_orientation(turned);
    if !keep && p.width().max(p.height()) > 4000 {
        p = p.thumbnail(4000, 4000);
    }
    let (wide, high) = (p.width(), p.height());
    if keep {
        return Some(Picture { wide, high, jpeg: Some(bytes.to_vec()), rgb: vec![], alpha: vec![] });
    }
    let alpha = if p.color().has_alpha() { p.to_rgba8().pixels().map(|p| p.0[3]).collect() } else { vec![] };
    let alpha: Vec<u8> = if alpha.iter().all(|a| *a == 255) { vec![] } else { alpha };
    // A photo is many times smaller as JPEG; drawings with see-through parts stay as they are.
    let jpeg = (jpeg && alpha.is_empty()).then(|| shrunk(&p.to_rgb8(), 88)).flatten();
    let rgb = if jpeg.is_some() { vec![] } else { p.to_rgb8().into_raw() };
    Some(Picture { wide, high, jpeg, rgb, alpha })
}

fn shrunk(p: &image::RgbImage, quality: u8) -> Option<Vec<u8>> {
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode_image(p).ok()?;
    Some(out)
}

/// A file of one page holding a picture, for putting pictures among the pages.
pub fn page_of(p: &Picture) -> Result<Vec<u8>> {
    let mut doc = Document::with_version("1.5");
    let (w, h) = (f64::from(p.wide), f64::from(p.high));
    // As large as an A4, lying down when the picture does.
    let (pw, ph) = if w > h { (842., 595.) } else { (595., 842.) };
    let k = (pw / w).min(ph / h);
    let x = picture(&mut doc, p);
    let root = doc.new_object_id();
    let inside = format!("{:.2} 0 0 {:.2} {:.2} {:.2} cm /P Do", w * k, h * k, (pw - w * k) / 2., (ph - h * k) / 2.);
    let inside = doc.add_object(Stream::new(Dictionary::new(), inside.into_bytes()));
    let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => root, "MediaBox" => boxed(Rect::new(0., 0., pw, ph)), "Contents" => inside, "Resources" => dictionary! { "XObject" => dictionary! { "P" => x } } });
    doc.set_object(root, dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![Object::Reference(page)] });
    let cat = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    doc.trailer.set("Root", cat);
    whole(doc)
}

/// Photos made smaller, so the file can be sent. Gives back nothing when it would not help.
pub fn smaller(bytes: &[u8]) -> Result<Option<Vec<u8>>> {
    const MOST: u32 = 1700;
    let mut doc = load(bytes, None)?;
    let all: Vec<ObjectId> = doc.objects.iter().filter(|(_, o)| o.as_stream().is_ok_and(|s| s.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Image"))).map(|(k, _)| *k).collect();
    for id in all {
        let Some(new) = lighter(&doc, id, MOST) else { continue };
        doc.objects.insert(id, new.into());
    }
    doc.compress();
    let out = whole(doc)?;
    Ok((out.len() * 100 < bytes.len() * 95).then_some(out))
}

fn lighter(doc: &Document, id: ObjectId, most: u32) -> Option<Stream> {
    let s = doc.get_object(id).ok()?.as_stream().ok()?;
    if s.dict.has(b"Mask") || s.dict.has(b"Decode") || s.dict.get(b"ImageMask").and_then(Object::as_bool).unwrap_or(false) {
        return None;
    }
    let (w, h) = (read::number(doc, s.dict.get(b"Width").ok()?)? as u32, read::number(doc, s.dict.get(b"Height").ok()?)? as u32);
    if w < 64 || h < 64 {
        return None;
    }
    let space = match s.dict.get(b"ColorSpace").ok().map(|o| deref(doc, o)) {
        Some(Object::Name(n)) if n == b"DeviceRGB" => 3,
        Some(Object::Name(n)) if n == b"DeviceGray" => 1,
        Some(Object::Array(a)) if a.first().and_then(|o| o.as_name().ok()) == Some(b"ICCBased") => read::number(doc, dict(doc, a.get(1)?)?.get(b"N").ok()?)? as usize,
        _ => return None,
    };
    let jpeg = s.filters().is_ok_and(|f| f == [b"DCTDecode".as_slice()]);
    let p = if jpeg {
        image::load_from_memory_with_format(&s.content, image::ImageFormat::Jpeg).ok()?
    } else if read::number(doc, s.dict.get(b"BitsPerComponent").ok()?)? as i32 == 8 {
        let raw = s.decompressed_content().ok()?;
        match space {
            3 => image::RgbImage::from_raw(w, h, raw)?.into(),
            1 => image::GrayImage::from_raw(w, h, raw)?.into(),
            _ => return None,
        }
    } else {
        return None;
    };
    // Four inks need care that is not worth it here.
    if !matches!((p.color().channel_count(), space), (3, 3) | (1, 1)) {
        return None;
    }
    let p = if w.max(h) > most { p.resize(most, most, image::imageops::FilterType::Triangle) } else { p };
    let mut out = vec![];
    let mut e = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 72);
    if space == 1 { e.encode_image(&p.to_luma8()) } else { e.encode_image(&p.to_rgb8()) }.ok()?;
    if out.len() >= s.content.len() {
        return None;
    }
    let mut d = s.dict.clone();
    d.remove(b"DecodeParms");
    d.set("Filter", "DCTDecode");
    d.set("BitsPerComponent", 8);
    d.set("Width", i64::from(p.width()));
    d.set("Height", i64::from(p.height()));
    Some(Stream::new(d, out).with_compression(false))
}

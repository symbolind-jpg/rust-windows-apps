//! PowerPoint files: what is on each slide and where. They are only shown.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::Image;

use crate::pack::{Failed, Pack};
use crate::word::{Align, pictures};
use crate::xml::El;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub color: Option<u32>,
    /// Pixels on a slide of its own size.
    pub size: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Line {
    pub align: Align,
    pub left: f32,
    pub before: f32,
    pub bullet: Option<String>,
    pub runs: Vec<(String, Look)>,
    pub look: Look,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone)]
pub enum What {
    Text(Vec<Line>),
    Picture(Option<Arc<Image>>),
    /// Rows of cells: how wide, the fill and the text.
    Table(Vec<Vec<(f32, Option<u32>, Vec<Line>)>>),
    /// A chart or a drawing kept in a way that is not read here.
    Other,
}

#[derive(Clone)]
pub struct Item {
    pub at: Rect,
    pub what: What,
    pub fill: Option<u32>,
    pub line: Option<(f32, u32)>,
    /// How round the corners are, up to half of the smaller side.
    pub round: f32,
    /// 0 top, 1 middle, 2 bottom.
    pub anchor: u8,
    pub inset: [f32; 4],
}

#[derive(Default)]
pub struct Slide {
    pub back: Option<u32>,
    pub picture: Option<Arc<Image>>,
    pub items: Vec<Item>,
    pub words: String,
}

pub struct Deck {
    pub width: f32,
    pub height: f32,
    pub slides: Vec<Slide>,
}

const EMU: f32 = 9525.;

fn emu(e: &El, a: &str) -> Option<f32> {
    e.attr(a)?.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| (v / EMU).clamp(-20_000., 20_000.))
}

/// What a slide takes from those under it.
struct Sheet {
    root: El,
    pictures: HashMap<String, Arc<Image>>,
}

struct Theme {
    colors: HashMap<String, u32>,
    map: HashMap<String, String>,
}

impl Theme {
    fn read(theme: Option<&El>, master: Option<&El>) -> Self {
        let mut colors = HashMap::new();
        for c in theme.and_then(|t| t.find("clrScheme")).into_iter().flat_map(El::els) {
            let v = c.els().next().and_then(|v| v.attr("lastClr").or_else(|| v.attr("val"))).and_then(|v| u32::from_str_radix(&v, 16).ok());
            if let Some(v) = v {
                colors.insert(c.name().to_owned(), v);
            }
        }
        let mut map = HashMap::new();
        if let Some(m) = master.and_then(|m| m.kid("clrMap")) {
            for k in ["bg1", "tx1", "bg2", "tx2"] {
                if let Some(v) = m.attr(k) {
                    map.insert(k.to_owned(), v);
                }
            }
        }
        Self { colors, map }
    }

    /// The color inside `solidFill`, `fillRef` and the like; `own` is what `phClr` stands for.
    fn color(&self, e: &El) -> Option<u32> {
        let c = e.els().find(|c| matches!(c.name(), "srgbClr" | "schemeClr" | "sysClr" | "prstClr"))?;
        let base = match c.name() {
            "srgbClr" => u32::from_str_radix(&c.attr("val")?, 16).ok()?,
            "sysClr" => u32::from_str_radix(&c.attr("lastClr")?, 16).ok()?,
            "prstClr" => match c.attr("val")?.as_str() {
                "white" => 0xFFFFFF,
                "red" => 0xFF0000,
                "green" => 0x008000,
                "blue" => 0x0000FF,
                "yellow" => 0xFFFF00,
                _ => 0,
            },
            _ => {
                let name = c.attr("val")?;
                let name = self.map.get(&name).cloned().unwrap_or_else(|| {
                    match name.as_str() {
                        "bg1" => "lt1",
                        "tx1" => "dk1",
                        "bg2" => "lt2",
                        "tx2" => "dk2",
                        n => n,
                    }
                    .to_owned()
                });
                *self.colors.get(&name)?
            }
        };
        let share = |n: &str| c.val(n).and_then(|v| v.parse::<f32>().ok()).map(|v| v / 100_000.);
        let mut rgb = [16, 8, 0].map(|s| ((base >> s) & 255) as f32 / 255.);
        if let Some(m) = share("lumMod") {
            rgb = rgb.map(|v| v * m);
        }
        if let Some(o) = share("lumOff") {
            rgb = rgb.map(|v| v + o);
        }
        if let Some(s) = share("shade") {
            rgb = rgb.map(|v| v * s);
        }
        if let Some(t) = share("tint") {
            rgb = rgb.map(|v| v * t + 1. - t);
        }
        // Seen through onto white, which is what is under most of them.
        if let Some(a) = share("alpha") {
            rgb = rgb.map(|v| v * a + 1. - a);
        }
        Some(rgb.iter().fold(0, |n, v| n << 8 | (v.clamp(0., 1.) * 255.).round() as u32))
    }

    /// `Some(None)`: said to have none.
    #[expect(clippy::option_option, reason = "not said, said to have none, and the color are three things")]
    fn fill(&self, pr: &El) -> Option<Option<u32>> {
        pr.els().find_map(|e| match e.name() {
            "noFill" => Some(None),
            "solidFill" => Some(self.color(e)),
            "gradFill" => Some(e.kid("gsLst").and_then(|g| g.els().next()).and_then(|g| self.color(g))),
            _ => None,
        })
    }
}

fn take(look: &mut Look, pr: &El, theme: &Theme) {
    let yes = |a: &str| pr.attr(a).map(|v| v == "1" || v == "true");
    look.bold = yes("b").unwrap_or(look.bold);
    look.italic = yes("i").unwrap_or(look.italic);
    look.underline = pr.attr("u").map_or(look.underline, |u| u != "none");
    if let Some(s) = pr.attr("sz").and_then(|s| s.parse::<f32>().ok()) {
        look.size = (s / 75.).clamp(1., 800.);
    }
    if let Some(Some(c)) = theme.fill(pr) {
        look.color = Some(c);
    }
}

/// The place in a group, as a place on the slide.
#[derive(Clone, Copy)]
struct Space {
    x: f32,
    y: f32,
    kx: f32,
    ky: f32,
}

impl Space {
    fn put(self, r: Rect) -> Rect {
        Rect { x: r.x * self.kx + self.x, y: r.y * self.ky + self.y, w: r.w * self.kx, h: r.h * self.ky }
    }
}

fn place(pr: &El) -> Option<Rect> {
    let x = pr.kid("xfrm")?;
    let (off, ext) = (x.kid("off")?, x.kid("ext")?);
    Some(Rect { x: emu(off, "x")?, y: emu(off, "y")?, w: emu(ext, "cx")?.max(0.), h: emu(ext, "cy")?.max(0.) })
}

fn holder(sp: &El) -> Option<(String, Option<String>)> {
    let ph = sp.els().find(|e| e.name().starts_with("nv"))?.kid("nvPr")?.kid("ph")?;
    Some((ph.attr("type").unwrap_or_else(|| "body".into()), ph.attr("idx")))
}

struct Walk<'a> {
    theme: &'a Theme,
    /// The layout and the master under the slide.
    under: &'a [&'a Sheet],
    pictures: &'a HashMap<String, Arc<Image>>,
    texts: Option<&'a El>,
    /// Of a layout or a master: only what is not a place to fill.
    only_drawn: bool,
}

impl Walk<'_> {
    fn same_under(&self, sp: &El) -> Vec<El> {
        let Some((kind, idx)) = holder(sp) else { return vec![] };
        let kin = |k: &str| match k {
            "ctrTitle" => "title".to_owned(),
            "subTitle" | "obj" => "body".to_owned(),
            k => k.to_owned(),
        };
        self.under
            .iter()
            .filter_map(|s| {
                let tree = s.root.find("spTree")?;
                let all: Vec<(&El, String, Option<String>)> = tree.els().filter_map(|e| holder(e).map(|(k, i)| (e, k, i))).collect();
                all.iter().find(|(_, _, i)| idx.is_some() && *i == idx).or_else(|| all.iter().find(|(_, k, _)| kin(k) == kin(&kind))).map(|(e, ..)| (*e).clone())
            })
            .collect()
    }

    fn tree(&self, tree: &El, space: Space, deep: usize, out: &mut Vec<Item>) {
        if deep > 20 {
            return;
        }
        for e in tree.els() {
            match e.name() {
                "sp" => out.extend(self.shape(e, space)),
                "cxnSp" => out.extend(self.shape(e, space)),
                "pic" => {
                    let at = e.kid("spPr").and_then(place).or_else(|| self.same_under(e).iter().find_map(|u| place(u.kid("spPr")?)));
                    let id = e.find("blip").and_then(|b| b.attr("embed"));
                    if let Some(at) = at {
                        out.push(Item { at: space.put(at), what: What::Picture(id.and_then(|i| self.pictures.get(&i).cloned())), fill: None, line: None, round: 0., anchor: 0, inset: [0.; 4] });
                    }
                }
                "grpSp" => {
                    let Some(x) = e.kid("grpSpPr").and_then(|p| p.kid("xfrm")) else {
                        self.tree(e, space, deep + 1, out);
                        continue;
                    };
                    let of = |k: &str, a: &str| x.kid(k).and_then(|e| emu(e, a)).unwrap_or(0.);
                    let k = |a: f32, b: f32| if b.abs() < 0.01 { 1. } else { a / b };
                    let (kx, ky) = (k(of("ext", "cx"), of("chExt", "cx")), k(of("ext", "cy"), of("chExt", "cy")));
                    let inner = Space { kx: space.kx * kx, ky: space.ky * ky, x: space.x + space.kx * (of("off", "x") - of("chOff", "x") * kx), y: space.y + space.ky * (of("off", "y") - of("chOff", "y") * ky) };
                    self.tree(e, inner, deep + 1, out);
                }
                "graphicFrame" => {
                    let at = place(e).or_else(|| self.same_under(e).iter().find_map(|u| place(u.kid("spPr")?)));
                    let Some(at) = at else { continue };
                    let what = e.find("tbl").map_or(What::Other, |t| self.table(t));
                    out.push(Item { at: space.put(at), what, fill: None, line: None, round: 0., anchor: 0, inset: [0.; 4] });
                }
                "AlternateContent" => {
                    if let Some(c) = e.kid("Fallback").filter(|f| !f.kids.is_empty()).or_else(|| e.kid("Choice")) {
                        self.tree(c, space, deep + 1, out);
                    }
                }
                _ => {}
            }
        }
    }

    fn table(&self, t: &El) -> What {
        let widths: Vec<f32> = t.kid("tblGrid").into_iter().flat_map(El::els).filter_map(|c| emu(c, "w")).collect();
        let look = Look { size: 24., color: self.theme.colors.get("dk1").copied(), ..Look::default() };
        let rows = t.els().filter(|r| r.name() == "tr").map(|r| {
            r.els()
                .filter(|c| c.name() == "tc")
                .enumerate()
                .filter(|(_, c)| c.attr("hMerge").is_none())
                .map(|(i, c)| {
                    let span = c.attr("gridSpan").and_then(|s| s.parse::<usize>().ok()).unwrap_or(1).clamp(1, 100);
                    let lines = c.kid("txBody").map(|b| self.lines(b, &[], &[], &look, 1.)).unwrap_or_default();
                    (widths.iter().skip(i).take(span).sum(), c.kid("tcPr").and_then(|p| self.theme.fill(p)).flatten(), lines)
                })
                .collect()
        });
        What::Table(rows.collect())
    }

    fn shape(&self, sp: &El, space: Space) -> Option<Item> {
        let kind = holder(sp);
        if self.only_drawn && kind.is_some() {
            return None;
        }
        // Numbers and dates of the pages come from the master, not from what is typed.
        let under = self.same_under(sp);
        let own = sp.kid("spPr");
        let at = own.and_then(place).or_else(|| under.iter().find_map(|u| place(u.kid("spPr")?)))?;
        let style = sp.kid("style");
        let of_style = |k: &str| style.and_then(|s| s.kid(k)).filter(|r| r.attr("idx").is_some_and(|i| i != "0")).and_then(|r| self.theme.color(r));
        let first = |f: &dyn Fn(&El) -> Option<Option<u32>>| own.and_then(f).or_else(|| under.iter().find_map(|u| f(u.kid("spPr")?)));
        let fill = first(&|p| self.theme.fill(p)).unwrap_or_else(|| of_style("fillRef"));
        let stroke = first(&|p| self.theme.fill(p.kid("ln")?)).unwrap_or_else(|| of_style("lnRef"));
        let width = own.and_then(|p| p.kid("ln")).and_then(|l| emu(l, "w")).unwrap_or(1.);
        let at = space.put(at);
        let form = own.and_then(|p| p.kid("prstGeom")).and_then(|g| g.attr("prst")).unwrap_or_default();
        let small = at.w.min(at.h);
        let round = match form.as_str() {
            "ellipse" | "flowChartConnector" => small / 2.,
            "roundRect" | "round2SameRect" | "flowChartAlternateProcess" => small / 6.,
            _ => 0.,
        };
        // A line that is neither flat nor upright would come out as a box.
        let is_line = sp.name() == "cxnSp" || form == "line";
        if is_line && small > 2. {
            return None;
        }
        let body = sp.kid("txBody");
        let pr: Vec<&El> = body.into_iter().chain(under.iter().filter_map(|u| u.kid("txBody"))).filter_map(|b| b.kid("bodyPr")).collect();
        let attr = |a: &str| pr.iter().find_map(|p| p.attr(a));
        let anchor = match attr("anchor").as_deref() {
            Some("ctr") => 1,
            Some("b") => 2,
            _ => 0,
        };
        let inset = [("lIns", 9.6), ("tIns", 4.8), ("rIns", 9.6), ("bIns", 4.8)].map(|(a, d)| pr.iter().find_map(|p| emu(p, a)).unwrap_or(d));
        let scale = pr.first().and_then(|p| p.kid("normAutofit")).and_then(|n| n.attr("fontScale")).and_then(|s| s.trim_end_matches('%').parse::<f32>().ok()).map_or(1., |s| if s > 100. { s / 100_000. } else { s / 100. });
        let group = kind.as_ref().map(|(k, _)| match k.as_str() {
            "title" | "ctrTitle" => "titleStyle",
            "body" | "subTitle" | "obj" => "bodyStyle",
            _ => "otherStyle",
        });
        let from_master = self.texts.and_then(|t| t.kid(group.unwrap_or("otherStyle")));
        let lists: Vec<&El> = from_master.into_iter().chain(under.iter().rev().filter_map(|u| u.kid("txBody")?.kid("lstStyle"))).chain(body.and_then(|b| b.kid("lstStyle"))).collect();
        let look = Look { size: 24., color: style.and_then(|s| s.kid("fontRef")).and_then(|f| self.theme.color(f)).or_else(|| self.theme.map.get("tx1").and_then(|t| self.theme.colors.get(t)).or_else(|| self.theme.colors.get("dk1")).copied()), ..Look::default() };
        let lines = body.map(|b| self.lines(b, &lists, &pr, &look, scale)).unwrap_or_default();
        if lines.iter().all(|l| l.runs.is_empty()) && fill.is_none() && stroke.is_none() {
            return None;
        }
        Some(Item { at, what: What::Text(lines), fill: if is_line { stroke } else { fill }, line: stroke.filter(|_| !is_line).map(|c| (width.max(0.5), c)), round, anchor, inset })
    }

    fn lines(&self, body: &El, lists: &[&El], _pr: &[&El], base: &Look, scale: f32) -> Vec<Line> {
        let mut out = vec![];
        let mut count = 0;
        for p in body.els().filter(|e| e.name() == "p") {
            let own = p.kid("pPr");
            let level = own.and_then(|e| e.attr("lvl")).and_then(|l| l.parse::<usize>().ok()).unwrap_or(0).min(8);
            let name = format!("lvl{}pPr", level + 1);
            let mut line = Line { look: base.clone(), ..Line::default() };
            let mut hanging = 0.;
            let mut numbered = false;
            for pr in lists.iter().filter_map(|l| l.kid(&name)).chain(own) {
                match pr.attr("algn").as_deref() {
                    Some("ctr") => line.align = Align::Center,
                    Some("r") => line.align = Align::Right,
                    Some(_) => line.align = Align::Left,
                    None => {}
                }
                line.left = emu(pr, "marL").unwrap_or(line.left);
                hanging = emu(pr, "indent").unwrap_or(hanging);
                for e in pr.els() {
                    match e.name() {
                        "defRPr" => take(&mut line.look, e, self.theme),
                        "buNone" => (line.bullet, numbered) = (None, false),
                        "buChar" => {
                            let c = e.attr("char").unwrap_or_default();
                            // Signs of fonts that mean something else elsewhere.
                            let c = if c.chars().any(|c| ('\u{f000}'..'\u{f100}').contains(&c) || c.is_ascii_alphanumeric()) { "•".into() } else { c };
                            (line.bullet, numbered) = (Some(c), false);
                        }
                        "buAutoNum" => numbered = true,
                        "spcBef" => {
                            if let Some(v) = e.kid("spcPts").and_then(|s| s.attr("val")).and_then(|v| v.parse::<f32>().ok()) {
                                line.before = v / 75.;
                            }
                        }
                        _ => {}
                    }
                }
            }
            count = if numbered { count + 1 } else { 0 };
            if numbered {
                line.bullet = Some(format!("{count}."));
            }
            line.look.size *= scale;
            for r in p.els() {
                match r.name() {
                    "r" | "fld" => {
                        let mut look = line.look.clone();
                        if let Some(pr) = r.kid("rPr") {
                            let was = look.size;
                            take(&mut look, pr, self.theme);
                            if pr.attr("sz").is_some() {
                                look.size *= scale;
                            } else {
                                look.size = was;
                            }
                        }
                        let text = r.kid("t").map(El::text).unwrap_or_default();
                        if !text.is_empty() {
                            line.runs.push((text, look));
                        }
                    }
                    "br" => line.runs.push(("\n".into(), line.look.clone())),
                    _ => {}
                }
            }
            if line.runs.is_empty() {
                line.bullet = None;
            }
            line.left = (line.left + hanging.min(0.)).max(0.);
            out.push(line);
        }
        out
    }
}

impl Deck {
    pub fn read(bytes: Vec<u8>) -> Result<Self, Failed> {
        let pack = Pack::read(bytes)?;
        let main = pack.rel_of("", "officeDocument").unwrap_or_else(|| "ppt/presentation.xml".into());
        let root = pack.xml(&main).ok_or(Failed::Broken)?;
        let size = root.kid("sldSz");
        let of = |a: &str, d: f32| size.and_then(|s| emu(s, a)).filter(|v| *v > 10.).unwrap_or(d);
        let (width, height) = (of("cx", 960.), of("cy", 720.));
        let rels = pack.rels(&main);
        let mut kept: HashMap<String, Arc<Sheet>> = HashMap::new();
        let mut sheet = |part: &str| -> Option<Arc<Sheet>> {
            if let Some(s) = kept.get(part) {
                return Some(Arc::clone(s));
            }
            let s = Arc::new(Sheet { root: pack.xml(part)?, pictures: pictures(&pack, part) });
            kept.insert(part.to_owned(), Arc::clone(&s));
            Some(s)
        };
        let mut slides = vec![];
        for id in root.kid("sldIdLst").into_iter().flat_map(El::els).filter_map(|s| s.attrs_id()) {
            let Some(part) = rels.get(&id).map(|r| r.target.clone()) else { continue };
            let Some(me) = pack.xml(&part) else { continue };
            let mine = Sheet { pictures: pictures(&pack, &part), root: me };
            let layout_part = pack.rel_of(&part, "slideLayout");
            let layout = layout_part.as_deref().and_then(&mut sheet);
            let master_part = layout_part.as_deref().and_then(|l| pack.rel_of(l, "slideMaster"));
            let master = master_part.as_deref().and_then(&mut sheet);
            let theme = master_part.as_deref().and_then(|m| pack.rel_of(m, "theme")).and_then(|t| pack.xml(&t));
            let theme = Theme::read(theme.as_ref(), master.as_ref().map(|m| &m.root));
            let under: Vec<&Sheet> = layout.as_deref().into_iter().chain(master.as_deref()).collect();
            let all: Vec<&Sheet> = std::iter::once(&mine).chain(under.iter().copied()).collect();
            let mut slide = Slide::default();
            for s in &all {
                let Some(bg) = s.root.kid("cSld").and_then(|c| c.kid("bg")) else { continue };
                slide.back = bg.kid("bgPr").and_then(|p| theme.fill(p)).flatten().or_else(|| bg.kid("bgRef").and_then(|r| theme.color(r)));
                slide.picture = bg.find("blip").and_then(|b| b.attr("embed")).and_then(|i| s.pictures.get(&i).cloned());
                break;
            }
            let texts = master.as_ref().and_then(|m| m.root.kid("txStyles"));
            let hides = |s: &Sheet| s.root.attr("showMasterSp").as_deref() == Some("0");
            let from = Space { x: 0., y: 0., kx: 1., ky: 1. };
            for (n, s) in all.iter().enumerate().rev() {
                if n > 0 && all[..n].iter().any(|s| hides(s)) {
                    continue;
                }
                let walk = Walk { theme: &theme, under: &all[n + 1..], pictures: &s.pictures, texts, only_drawn: n > 0 };
                if let Some(tree) = s.root.find("spTree") {
                    walk.tree(tree, from, 0, &mut slide.items);
                }
            }
            for i in &slide.items {
                if let What::Text(l) = &i.what {
                    for l in l {
                        l.runs.iter().for_each(|r| slide.words.push_str(&r.0));
                        slide.words.push('\n');
                    }
                }
            }
            slides.push(slide);
        }
        if slides.is_empty() && root.kid("sldIdLst").is_some_and(|l| !l.kids.is_empty()) {
            return Err(Failed::Broken);
        }
        Ok(Self { width, height, slides })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn a_slide_keeps_its_boxes_and_words() {
        let ns = "xmlns:p='p' xmlns:a='a' xmlns:r='r'";
        let rels = |inner: &str| format!("<Relationships xmlns='x'>{inner}</Relationships>");
        let rel = |id: &str, kind: &str, to: &str| format!("<Relationship Id='{id}' Type='http://x/{kind}' Target='{to}'/>");
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        for (name, text) in [
            ("_rels/.rels", rels(&rel("a", "officeDocument", "ppt/presentation.xml"))),
            ("ppt/presentation.xml", format!("<p:presentation {ns}><p:sldIdLst><p:sldId id='1' r:id='b'/></p:sldIdLst><p:sldSz cx='9525000' cy='4762500'/></p:presentation>")),
            ("ppt/_rels/presentation.xml.rels", rels(&rel("b", "slide", "slides/s.xml"))),
            ("ppt/slides/s.xml", format!("<p:sld {ns}><p:cSld><p:spTree><p:sp><p:spPr><a:xfrm><a:off x='95250' y='190500'/><a:ext cx='952500' cy='476250'/></a:xfrm></p:spPr><p:txBody><a:bodyPr/><a:p><a:r><a:rPr sz='2400' b='1'/><a:t>Țară</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld></p:sld>")),
        ] {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        let d = Deck::read(zip.finish().unwrap().into_inner()).unwrap();
        assert_eq!((d.width, d.height, d.slides.len()), (1000., 500., 1));
        let one = &d.slides[0].items[0];
        assert_eq!(one.at, Rect { x: 10., y: 20., w: 100., h: 50. });
        let What::Text(lines) = &one.what else { panic!("not text") };
        assert_eq!((lines[0].runs[0].0.as_str(), lines[0].runs[0].1.size, lines[0].runs[0].1.bold), ("Țară", 32., true));
        assert!(d.slides[0].words.contains("Țară"));
        assert!(Deck::read(b"PK".to_vec()).is_err());
    }
}

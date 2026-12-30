//! A small tree of an XML part that writes back, byte for byte, everything that was not changed.

pub enum Node {
    El(El),
    /// Text, comments and the like, as they were written.
    Raw(String),
}

#[derive(Clone)]
pub struct El {
    /// What stands between the angle brackets: the name and its attributes, as written.
    pub tag: String,
    pub kids: Vec<Node>,
}

impl Clone for Node {
    fn clone(&self) -> Self {
        match self {
            Self::El(e) => Self::El(e.clone()),
            Self::Raw(t) => Self::Raw(t.clone()),
        }
    }
}

/// Deeper than any real document; a file made to be endless stops here.
const DEEP: usize = 200;

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|e| *e < 12);
        let c = end.and_then(|e| match &rest[1..e] {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            n => n.strip_prefix("#x").map(|h| u32::from_str_radix(h, 16).ok()).or_else(|| n.strip_prefix('#').map(|d| d.parse().ok())).flatten().and_then(char::from_u32),
        });
        match (c, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// Text as XML writes it, without the signs XML has no place for.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if c < ' ' || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

impl El {
    pub fn new(tag: impl Into<String>, kids: Vec<Node>) -> Self {
        Self { tag: tag.into(), kids }
    }

    /// With text inside.
    pub fn text_of(tag: impl Into<String>, text: &str) -> Self {
        Self::new(tag, vec![Node::Raw(escape(text))])
    }

    pub fn full_name(&self) -> &str {
        self.tag.split(|c: char| c.is_ascii_whitespace()).next().unwrap_or("")
    }

    /// The name without its prefix.
    pub fn name(&self) -> &str {
        local(self.full_name())
    }

    /// Where each attribute is: its name, and its value between the quotes.
    fn attrs(&self) -> impl Iterator<Item = (&str, std::ops::Range<usize>)> {
        let b = self.tag.as_bytes();
        let mut at = self.full_name().len();
        std::iter::from_fn(move || {
            while b.get(at).is_some_and(u8::is_ascii_whitespace) {
                at += 1;
            }
            let from = at;
            let eq = from + self.tag.get(from..)?.find('=')?;
            let open = eq + 1 + self.tag[eq + 1..].find(['"', '\''])?;
            let close = open + 1 + self.tag[open + 1..].find(char::from(b[open]))?;
            at = close + 1;
            Some((self.tag[from..eq].trim(), open + 1..close))
        })
    }

    pub fn attr(&self, name: &str) -> Option<String> {
        self.attrs().find(|(n, _)| local(n) == name).map(|(_, r)| unescape(&self.tag[r]))
    }

    /// `r:id`, where there is an `id` of its own too.
    pub fn attrs_id(&self) -> Option<String> {
        self.attrs().find(|(n, _)| n.contains(':') && local(n) == "id").map(|(_, r)| unescape(&self.tag[r]))
    }

    /// `name` with its prefix; `None` takes the attribute away.
    pub fn set_attr(&mut self, name: &str, value: Option<&str>) {
        let at = self.attrs().find(|(n, _)| *n == name).map(|(_, r)| r);
        match (at, value) {
            (Some(r), Some(v)) => self.tag.replace_range(r, &escape(v)),
            (Some(r), None) => {
                let from = self.tag[..r.start].rfind(name).unwrap_or(r.start);
                self.tag.replace_range(from..=r.end, "");
                self.tag.truncate(self.tag.trim_end().len());
            }
            (None, Some(v)) => self.tag.push_str(&format!(" {name}=\"{}\"", escape(v))),
            (None, None) => {}
        }
    }

    pub fn els(&self) -> impl Iterator<Item = &Self> {
        self.kids.iter().filter_map(Node::el)
    }

    pub fn kid(&self, name: &str) -> Option<&Self> {
        self.els().find(|e| e.name() == name)
    }

    pub fn kid_mut(&mut self, name: &str) -> Option<&mut Self> {
        self.kids.iter_mut().filter_map(Node::el_mut).find(|e| e.name() == name)
    }

    /// The `val` of a child: `<w:jc w:val="center"/>`.
    pub fn val(&self, kid: &str) -> Option<String> {
        self.kid(kid)?.attr("val")
    }

    /// The first of this name anywhere inside.
    pub fn find(&self, name: &str) -> Option<&Self> {
        self.els().find_map(|e| if e.name() == name { Some(e) } else { e.find(name) })
    }

    pub fn text(&self) -> String {
        self.kids
            .iter()
            .map(|n| match n {
                Node::Raw(t) => t.strip_prefix("<![CDATA[").and_then(|t| t.strip_suffix("]]>")).map_or_else(|| if t.starts_with('<') { String::new() } else { unescape(t) }, str::to_owned),
                Node::El(_) => String::new(),
            })
            .collect()
    }

    pub fn at(&self, path: &[usize]) -> Option<&Self> {
        path.iter().try_fold(self, |e, i| e.kids.get(*i)?.el())
    }

    pub fn at_mut(&mut self, path: &[usize]) -> Option<&mut Self> {
        path.iter().try_fold(self, |e, i| e.kids.get_mut(*i)?.el_mut())
    }

    fn write(&self, out: &mut String) {
        out.push('<');
        out.push_str(&self.tag);
        if self.kids.is_empty() {
            return out.push_str("/>");
        }
        out.push('>');
        for k in &self.kids {
            k.write(out);
        }
        out.push_str("</");
        out.push_str(self.full_name());
        out.push('>');
    }
}

impl Node {
    pub fn el(&self) -> Option<&El> {
        match self {
            Self::El(e) => Some(e),
            Self::Raw(_) => None,
        }
    }

    pub fn el_mut(&mut self) -> Option<&mut El> {
        match self {
            Self::El(e) => Some(e),
            Self::Raw(_) => None,
        }
    }

    fn write(&self, out: &mut String) {
        match self {
            Self::El(e) => e.write(out),
            Self::Raw(t) => out.push_str(t),
        }
    }
}

/// A whole part: what stands before its root, the root, and what stands after.
pub struct Part {
    before: String,
    pub root: El,
}

impl Part {
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let s = std::str::from_utf8(bytes).ok()?;
        let s = s.strip_prefix('\u{feff}').unwrap_or(s);
        let mut before = String::new();
        let mut open: Vec<El> = vec![];
        let mut at = 0;
        while at < s.len() {
            let rest = &s[at..];
            let len = if !rest.starts_with('<') {
                rest.find('<').unwrap_or(rest.len())
            } else if rest.starts_with("<!--") {
                rest.find("-->")? + 3
            } else if rest.starts_with("<![CDATA[") {
                rest.find("]]>")? + 3
            } else {
                // A `>` may stand inside quotes.
                let mut quote = None;
                rest.bytes().position(|c| match quote {
                    Some(q) => {
                        if c == q {
                            quote = None;
                        }
                        false
                    }
                    None => {
                        if matches!(c, b'"' | b'\'') {
                            quote = Some(c);
                        }
                        c == b'>'
                    }
                })? + 1
            };
            let piece = &rest[..len];
            at += len;
            let raw = !piece.starts_with('<') || piece.starts_with("<!") || piece.starts_with("<?");
            if raw {
                match open.last_mut() {
                    Some(e) => e.kids.push(Node::Raw(piece.to_owned())),
                    None => before.push_str(piece),
                }
                continue;
            }
            let done = if piece.starts_with("</") {
                let e = open.pop()?;
                if e.full_name() != piece[2..len - 1].trim() {
                    return None;
                }
                e
            } else {
                let inner = &piece[1..len - 1];
                let closed = inner.strip_suffix('/');
                let e = El::new(closed.unwrap_or(inner).trim_end(), vec![]);
                if closed.is_none() {
                    if open.len() >= DEEP {
                        return None;
                    }
                    open.push(e);
                    continue;
                }
                e
            };
            match open.last_mut() {
                Some(up) => up.kids.push(Node::El(done)),
                None => return Some(Self { before, root: done }),
            }
        }
        None
    }

    pub fn bytes(&self) -> Vec<u8> {
        let mut out = self.before.clone();
        self.root.write(&mut out);
        out.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_changed_comes_back_as_it_was() {
        let s = "<?xml version=\"1.0\"?>\r\n<w:a x=\"1 &gt; 0\" w:y='>'><!-- <no> --><b/> t&amp;&#x103;<c z=\"2\">x</c><![CDATA[<i>]]></w:a>";
        let p = Part::read(s.as_bytes()).unwrap();
        assert_eq!(String::from_utf8(p.bytes()).unwrap(), s);
        assert_eq!((p.root.name(), p.root.attr("x"), p.root.attr("y")), ("a", Some("1 > 0".into()), Some(">".into())));
        assert_eq!(p.root.text(), " t&ă<i>");
        for bad in ["<a><b></a>", "<a", "", "<a>", "text"] {
            assert!(Part::read(bad.as_bytes()).is_none(), "{bad}");
        }
        assert!(Part::read("<a>".repeat(5000).as_bytes()).is_none());
    }

    #[test]
    fn attributes_are_set_and_taken_away() {
        let mut e = El::new("c r=\"A1\" t=\"s\" s=\"4\"", vec![]);
        e.set_attr("t", None);
        e.set_attr("s", Some("5"));
        e.set_attr("x", Some("a\"b"));
        assert_eq!(e.attr("t"), None);
        assert_eq!((e.attr("r"), e.attr("s"), e.attr("x")), (Some("A1".into()), Some("5".into()), Some("a\"b".into())));
    }
}

//! The text being written and what can be done to it, apart from how it is drawn.

use std::ops::Range;
use std::time::{Duration, Instant};

use arke_ui::text_input::{next_word, previous_word, word_at};
use unicode_segmentation::UnicodeSegmentation as _;

/// A line longer than this is drawn as several, so one endless line stays quick.
const LONGEST: usize = 4000;
const UNDO: usize = 1000;
/// Typing without a pause this long is taken back in one step.
const PAUSE: Duration = Duration::from_millis(1200);

pub const TODO: &str = "☐ ";
pub const DONE: &str = "☑ ";

struct Edit {
    at: usize,
    removed: String,
    inserted: String,
    before: (usize, usize),
    when: Instant,
}

/// The text (its lines end in `\n` only), the selection and what can be undone.
pub struct Doc {
    text: String,
    lines: Vec<usize>,
    /// Where the selection was started, and the end that moves: the caret.
    pub anchor: usize,
    pub head: usize,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
}

fn starts(text: &str) -> Vec<usize> {
    let mut out = vec![0];
    let mut from = 0;
    for part in text.split_inclusive('\n') {
        let end = from + part.len();
        while end - from > LONGEST {
            let mut cut = from + LONGEST;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            if let Some(space) = text[from..cut].rfind(' ')
                && space > LONGEST / 2
            {
                cut = from + space + 1;
            }
            out.push(cut);
            from = cut;
        }
        from = end;
        if part.ends_with('\n') {
            out.push(end);
        }
    }
    out
}

impl Doc {
    pub fn new(text: String) -> Self {
        Self { lines: starts(&text), text, anchor: 0, head: 0, undo: vec![], redo: vec![] }
    }
    pub fn text(&self) -> &str {
        &self.text
    }
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }
    pub fn line_of(&self, at: usize) -> usize {
        self.lines.partition_point(|s| *s <= at) - 1
    }
    /// A line without its end.
    pub fn line(&self, i: usize) -> Range<usize> {
        let start = self.lines[i];
        match self.lines.get(i + 1) {
            Some(&next) if self.text.as_bytes()[next - 1] == b'\n' => start..next - 1,
            Some(&next) => start..next,
            None => start..self.text.len(),
        }
    }
    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
    pub fn selected(&self) -> &str {
        &self.text[self.selection()]
    }

    fn raw(&mut self, range: Range<usize>, with: &str) {
        self.text.replace_range(range, with);
        self.lines = starts(&self.text);
    }

    /// Puts `with` in place of `range`; the caret goes after it.
    pub fn replace(&mut self, range: Range<usize>, with: &str) {
        let removed = self.text[range.clone()].to_owned();
        if removed.is_empty() && with.is_empty() {
            return;
        }
        let before = (self.anchor, self.head);
        self.raw(range.clone(), with);
        self.head = range.start + with.len();
        self.anchor = self.head;
        self.redo.clear();
        let now = Instant::now();
        // One after another at the same place: one step.
        if let Some(last) = self.undo.last_mut()
            && now.duration_since(last.when) < PAUSE
        {
            if removed.is_empty() && !with.contains('\n') && last.at + last.inserted.len() == range.start && !last.inserted.is_empty() && !last.inserted.contains('\n') {
                last.inserted.push_str(with);
                last.when = now;
                return;
            }
            if with.is_empty() && last.inserted.is_empty() && (range.end == last.at || range.start == last.at) {
                if range.end == last.at {
                    last.removed.insert_str(0, &removed);
                    last.at = range.start;
                } else {
                    last.removed.push_str(&removed);
                }
                last.when = now;
                return;
            }
        }
        if self.undo.len() == UNDO {
            self.undo.remove(0);
        }
        self.undo.push(Edit { at: range.start, removed, inserted: with.to_owned(), before, when: now });
    }
    pub fn insert(&mut self, with: &str) {
        self.replace(self.selection(), with);
    }

    pub fn undo(&mut self) -> bool {
        let Some(e) = self.undo.pop() else { return false };
        self.raw(e.at..e.at + e.inserted.len(), &e.removed);
        (self.anchor, self.head) = e.before;
        self.redo.push(e);
        true
    }
    pub fn redo(&mut self) -> bool {
        let Some(mut e) = self.redo.pop() else { return false };
        self.raw(e.at..e.at + e.removed.len(), &e.inserted);
        self.head = e.at + e.inserted.len();
        self.anchor = self.head;
        // What is typed next is a step of its own.
        e.when = Instant::now().checked_sub(PAUSE).unwrap_or(e.when);
        self.undo.push(e);
        true
    }

    pub fn go(&mut self, to: usize, select: bool) {
        self.head = to.min(self.text.len());
        if !select {
            self.anchor = self.head;
        }
    }
    pub fn before(&self, at: usize) -> usize {
        self.text[..at].grapheme_indices(true).next_back().map_or(0, |g| g.0)
    }
    pub fn after(&self, at: usize) -> usize {
        self.text[at..].graphemes(true).next().map_or(at, |g| at + g.len())
    }
    pub fn word_before(&self, at: usize) -> usize {
        let line = self.line(self.line_of(at));
        if at == line.start { self.before(at) } else { line.start + previous_word(&self.text[line.clone()], at - line.start) }
    }
    pub fn word_after(&self, at: usize) -> usize {
        let line = self.line(self.line_of(at));
        if at == line.end { self.after(at) } else { line.start + next_word(&self.text[line.clone()], at - line.start) }
    }
    pub fn word(&self, at: usize) -> Range<usize> {
        let line = self.line(self.line_of(at));
        let w = word_at(&self.text[line.clone()], at - line.start);
        line.start + w.start..line.start + w.end
    }

    /// What starts a list's line: the spaces before it and its mark.
    fn mark(&self, line: &Range<usize>) -> (usize, Option<(usize, String)>) {
        let text = &self.text[line.clone()];
        let indent = text.len() - text.trim_start_matches([' ', '\t']).len();
        let rest = &text[indent..];
        for m in ["- ", "• ", "* ", TODO] {
            if rest.starts_with(m) {
                return (indent, Some((m.len(), m.to_owned())));
            }
        }
        if rest.starts_with(DONE) {
            return (indent, Some((DONE.len(), TODO.to_owned())));
        }
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if (1..=4).contains(&digits)
            && rest[digits..].starts_with(". ")
            && let Ok(n) = rest[..digits].parse::<u32>()
        {
            return (indent, Some((digits + 2, format!("{}. ", n + 1))));
        }
        (indent, None)
    }

    /// Enter: a list goes on by itself, and ends with Enter on an empty line of it.
    pub fn enter(&mut self, lists: bool) {
        let sel = self.selection();
        let line = self.line(self.line_of(sel.start));
        let (indent, mark) = self.mark(&line);
        if lists
            && let Some((len, next)) = mark
            && sel.start >= line.start + indent + len
        {
            if line.end == line.start + indent + len && sel.is_empty() {
                self.replace(line, "");
            } else {
                let with = format!("\n{}{next}", &self.text[line.start..line.start + indent]);
                self.insert(&with);
            }
            return;
        }
        self.insert("\n");
    }

    /// Whether a line is ticked: `None` when there is nothing to tick.
    pub fn ticked(&self, i: usize) -> Option<bool> {
        let t = self.text[self.line(i)].trim_start_matches([' ', '\t']);
        if t.starts_with(DONE) { Some(true) } else { t.starts_with(TODO).then_some(false) }
    }
    pub fn tick(&mut self, i: usize) {
        let Some(done) = self.ticked(i) else { return };
        let line = self.line(i);
        let at = line.start + self.mark(&line).0;
        let (a, h) = (self.anchor, self.head);
        // Both marks are as long, so the caret stays.
        self.replace(at..at + DONE.len(), if done { TODO } else { DONE });
        (self.anchor, self.head) = (a, h);
    }
    /// Makes the selected lines something to tick, or plain again.
    pub fn list(&mut self) {
        let sel = self.selection();
        let (first, last) = (self.line_of(sel.start), self.line_of(sel.end));
        let all = (first..=last).all(|i| self.ticked(i).is_some());
        let whole = self.line(first).start..self.line(last).end;
        let mut out = String::new();
        for i in first..=last {
            let line = self.line(i);
            let (indent, mark) = self.mark(&line);
            let text = &self.text[line];
            let (space, rest) = text.split_at(indent);
            let bare = &rest[mark.map_or(0, |m| m.0)..];
            if i > first {
                out.push('\n');
            }
            out.push_str(space);
            if all {
                out.push_str(bare);
            } else if self.ticked(i).is_some() {
                out.push_str(rest);
            } else {
                out.push_str(TODO);
                out.push_str(bare);
            }
        }
        self.replace(whole.clone(), &out);
        if first != last {
            self.anchor = whole.start;
        }
    }

    pub fn from_utf16(&self, at: usize) -> usize {
        let mut units = 0;
        for (i, c) in self.text.char_indices() {
            if units >= at {
                return i;
            }
            units += c.len_utf16();
        }
        self.text.len()
    }
    pub fn to_utf16(&self, at: usize) -> usize {
        self.text[..at].chars().map(char::len_utf16).sum()
    }
}

/// A letter as a search sees it: small, and without its Romanian marks.
fn plain(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'ă' | 'â' | 'á' | 'à' => 'a',
        'î' | 'í' => 'i',
        'ș' | 'ş' => 's',
        'ț' | 'ţ' => 't',
        'é' | 'è' => 'e',
        'ö' | 'ó' | 'ő' => 'o',
        'ü' | 'ú' | 'ű' => 'u',
        c => c,
    }
}

/// Every place where `what` is in `text`, without minding capitals and Romanian letters.
pub fn find(text: &str, what: &str) -> Vec<Range<usize>> {
    let what: Vec<char> = what.chars().map(plain).collect();
    let Some(&first) = what.first() else { return vec![] };
    let mut out = vec![];
    let mut from = 0;
    for (i, c) in text.char_indices() {
        if i < from || plain(c) != first {
            continue;
        }
        let mut rest = text[i..].char_indices();
        if what.iter().all(|w| rest.next().is_some_and(|(_, c)| plain(c) == *w)) {
            from = rest.next().map_or(text.len(), |(n, _)| i + n);
            out.push(i..from);
            if out.len() == 5000 {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(t: &str, at: usize) -> Doc {
        let mut d = Doc::new(t.into());
        d.go(at, false);
        d
    }

    #[test]
    fn lines_cover_the_whole_text() {
        for t in ["", "a", "a\n", "\n\n", "ș\nț\n", &"cuvânt ".repeat(3000)] {
            let d = doc(t, 0);
            let mut back = String::new();
            for i in 0..d.line_count() {
                let l = d.line(i);
                assert!(l.len() <= LONGEST);
                back.push_str(&t[l.clone()]);
                if t.as_bytes().get(l.end) == Some(&b'\n') {
                    back.push('\n');
                }
                assert_eq!(d.line_of(l.start), i);
            }
            assert_eq!(back, t);
        }
    }

    #[test]
    fn undo_and_redo_go_all_the_way() {
        let mut d = doc("", 0);
        for c in ["l", "a", "p", "t", "e"] {
            d.insert(c);
        }
        d.enter(true);
        d.insert("ouă");
        d.replace(0..5, "pâine");
        let end = d.text().to_owned();
        assert_eq!(end, "pâine\nouă");
        let mut steps = 0;
        while d.undo() {
            steps += 1;
        }
        // The letters are one step.
        assert_eq!((d.text(), steps), ("", 4));
        while d.redo() {}
        assert_eq!(d.text(), end);
    }

    #[test]
    fn erasing_is_one_step() {
        let mut d = doc("unu doi", 7);
        for _ in 0..3 {
            let at = d.before(d.head);
            d.replace(at..d.head, "");
        }
        assert_eq!(d.text(), "unu ");
        d.undo();
        assert_eq!((d.text(), d.head), ("unu doi", 7));
    }

    #[test]
    fn a_list_goes_on_and_ends() {
        let mut d = doc("☑ lapte", "☑ lapte".len());
        d.enter(true);
        assert_eq!(d.text(), "☑ lapte\n☐ ");
        d.enter(true);
        assert_eq!(d.text(), "☑ lapte\n");
        let mut d = doc("  9. nouă", "  9. nouă".len());
        d.enter(true);
        assert_eq!(d.text(), "  9. nouă\n  10. ");
        let mut d = doc("- unu", 0);
        d.enter(true);
        assert_eq!(d.text(), "\n- unu");
    }

    #[test]
    fn ticking_keeps_the_caret() {
        let mut d = doc("titlu\n☐ ouă", 14);
        d.tick(1);
        assert_eq!((d.text(), d.head), ("titlu\n☑ ouă", 14));
        d.tick(1);
        d.tick(0);
        assert_eq!(d.text(), "titlu\n☐ ouă");
    }

    #[test]
    fn lines_become_a_list_and_plain_again() {
        let mut d = doc("- unu\n☑ doi\ntrei", 0);
        d.go(d.text().len(), true);
        d.list();
        assert_eq!(d.text(), "☐ unu\n☑ doi\n☐ trei");
        d.list();
        assert_eq!(d.text(), "unu\ndoi\ntrei");
    }

    #[test]
    fn search_does_not_mind_romanian_letters() {
        let t = "Școală și scoala, ŞCOALĂ";
        let found: Vec<&str> = find(t, "scoala").into_iter().map(|r| &t[r]).collect();
        assert_eq!(found, ["Școală", "scoala", "ŞCOALĂ"]);
        assert!(find(t, "").is_empty());
        assert!(find("scoal", "scoala").is_empty());
    }

    #[test]
    fn utf16_places_are_right_past_wide_letters() {
        let d = doc("a😀șb", 0);
        for i in [0, 1, 5, 7, 8] {
            assert_eq!(d.from_utf16(d.to_utf16(i)), i);
        }
    }
}

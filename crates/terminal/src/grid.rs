//! The screen of a terminal: what a program writes, turned into rows of characters. No window here.

use std::collections::VecDeque;

use unicode_width::UnicodeWidthChar as _;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Color {
    #[default]
    Default,
    Index(u8),
    Rgb(u32),
}

pub const BOLD: u8 = 1;
pub const DIM: u8 = 2;
pub const ITALIC: u8 = 4;
pub const UNDER: u8 = 8;
pub const INVERSE: u8 = 16;
pub const HIDDEN: u8 = 32;
pub const STRUCK: u8 = 64;
/// The right half of a character two cells wide.
pub const TAIL: u8 = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Color,
    pub bg: Color,
    pub style: u8,
}
impl Default for Cell {
    fn default() -> Self {
        Self { ch: ' ', fg: Color::Default, bg: Color::Default, style: 0 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// It goes on in the next row: copied, they are one line.
    pub wrapped: bool,
}

impl Row {
    fn blank(cols: usize, with: Cell) -> Self {
        Self { cells: vec![with; cols], wrapped: false }
    }
    #[cfg(test)]
    pub fn text(&self) -> String {
        self.cells.iter().filter(|c| c.style & TAIL == 0).map(|c| c.ch).collect()
    }
}

/// Rows kept above the screen.
const PAST: usize = 10_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Pen {
    fg: Color,
    bg: Color,
    style: u8,
}

/// What programs switch on and off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    pub app_arrows: bool,
    pub paste_marks: bool,
    pub hidden_cursor: bool,
    /// Clicks are the program's.
    pub mouse: bool,
    pub mouse_drag: bool,
    pub mouse_sgr: bool,
    pub other_screen: bool,
}

#[derive(Default)]
enum State {
    #[default]
    Ground,
    Escape,
    /// After ESC and a sign such as `(`: one more byte, left out.
    Skip,
    Csi,
    Osc,
    /// A string nobody here reads.
    Other,
}

pub struct Term {
    pub cols: usize,
    pub rows: usize,
    pub screen: Vec<Row>,
    pub past: VecDeque<Row>,
    pub x: usize,
    pub y: usize,
    pub modes: Modes,
    pub title: String,
    /// What the program asked and is owed.
    pub reply: Vec<u8>,
    pub bell: bool,
    /// Rows that went to the past since the last look; a view scrolled up stays where it is.
    pub gone: usize,
    pen: Pen,
    /// The last column was written; the next character starts a row.
    full: bool,
    top: usize,
    bottom: usize,
    saved: (usize, usize, Pen),
    main: Option<(Vec<Row>, usize, usize)>,
    state: State,
    args: String,
    utf: Vec<u8>,
    escaped: bool,
    last: char,
}

impl Term {
    pub fn new(cols: usize, rows: usize) -> Self {
        let (cols, rows) = (cols.max(2), rows.max(1));
        Self {
            cols,
            rows,
            screen: vec![Row::blank(cols, Cell::default()); rows],
            past: VecDeque::new(),
            x: 0,
            y: 0,
            modes: Modes::default(),
            title: String::new(),
            reply: vec![],
            bell: false,
            gone: 0,
            pen: Pen::default(),
            full: false,
            top: 0,
            bottom: rows - 1,
            saved: (0, 0, Pen::default()),
            main: None,
            state: State::Ground,
            args: String::new(),
            utf: vec![],
            escaped: false,
            last: ' ',
        }
    }

    /// Row `i` counted from the oldest one kept.
    pub fn row(&self, i: usize) -> Option<&Row> {
        self.past.get(i).or_else(|| self.screen.get(i.checked_sub(self.past.len())?))
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let (cols, rows) = (cols.max(2), rows.max(1));
        if (cols, rows) == (self.cols, self.rows) {
            return;
        }
        let fit = |r: &mut Row| r.cells.resize(cols, Cell::default());
        if rows < self.rows {
            // Empty rows under the cursor go first, then the oldest.
            let spare = (self.rows - 1 - self.y).min(self.rows - rows);
            self.screen.truncate(self.rows - spare);
            let over = self.screen.len() - rows;
            for r in self.screen.drain(..over).collect::<Vec<_>>() {
                if self.main.is_none() {
                    self.push_past(r);
                }
            }
            self.y -= over.min(self.y);
        } else {
            self.screen.resize(rows, Row::blank(cols, Cell::default()));
        }
        self.screen.iter_mut().for_each(fit);
        if let Some((s, _, y)) = &mut self.main {
            s.resize(rows, Row::blank(cols, Cell::default()));
            s.iter_mut().for_each(fit);
            *y = (*y).min(rows - 1);
        }
        (self.cols, self.rows) = (cols, rows);
        (self.top, self.bottom, self.full) = (0, rows - 1, false);
        self.x = self.x.min(cols - 1);
        self.y = self.y.min(rows - 1);
    }

    fn push_past(&mut self, r: Row) {
        self.past.push_back(r);
        self.gone += 1;
        if self.past.len() > PAST {
            self.past.pop_front();
        }
    }

    const fn blank(&self) -> Cell {
        Cell { ch: ' ', fg: Color::Default, bg: self.pen.bg, style: 0 }
    }

    fn up(&mut self, n: usize) {
        for _ in 0..n.min(self.bottom + 1 - self.top) {
            let r = self.screen.remove(self.top);
            self.screen.insert(self.bottom, Row::blank(self.cols, self.blank()));
            if self.top == 0 && self.main.is_none() {
                self.push_past(r);
            }
        }
    }
    fn down(&mut self, n: usize) {
        for _ in 0..n.min(self.bottom + 1 - self.top) {
            self.screen.remove(self.bottom);
            self.screen.insert(self.top, Row::blank(self.cols, self.blank()));
        }
    }

    fn line_feed(&mut self) {
        self.full = false;
        if self.y == self.bottom {
            self.up(1);
        } else if self.y + 1 < self.rows {
            self.y += 1;
        }
    }

    fn put(&mut self, ch: char) {
        let wide = match ch.width() {
            Some(0) | None => return,
            Some(w) => w == 2,
        };
        if self.full || wide && self.x + 1 >= self.cols {
            self.screen[self.y].wrapped = true;
            self.x = 0;
            self.line_feed();
        }
        self.last = ch;
        let c = Cell { ch, fg: self.pen.fg, bg: self.pen.bg, style: self.pen.style };
        let row = &mut self.screen[self.y].cells;
        // Half of a wide character that is written over leaves nothing behind.
        if row[self.x].style & TAIL != 0 && self.x > 0 {
            row[self.x - 1].ch = ' ';
        }
        row[self.x] = c;
        let mut end = self.x;
        if wide {
            end += 1;
            row[end] = Cell { ch: ' ', style: c.style | TAIL, ..c };
        }
        if let Some(n) = row.get_mut(end + 1)
            && n.style & TAIL != 0
        {
            *n = Cell::default();
        }
        if end + 1 >= self.cols {
            (self.x, self.full) = (self.cols - 1, true);
        } else {
            self.x = end + 1;
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.byte(b);
        }
    }

    fn byte(&mut self, b: u8) {
        // A string ends with BEL or with ESC \.
        if matches!(self.state, State::Osc | State::Other) {
            let end = b == 7 || self.escaped && b == b'\\';
            if end {
                if matches!(self.state, State::Osc) {
                    self.osc();
                }
                (self.state, self.escaped) = (State::Ground, false);
            } else {
                self.escaped = b == 0x1b;
                if !self.escaped && matches!(self.state, State::Osc) && self.utf.len() < 4096 {
                    self.utf.push(b);
                }
            }
            return;
        }
        match b {
            0x1b => {
                self.utf.clear();
                self.state = State::Escape;
                return;
            }
            0x18 | 0x1a => {
                self.state = State::Ground;
                return;
            }
            0..0x20 => return self.control(b),
            _ => {}
        }
        match self.state {
            State::Ground => {
                if b < 0x80 {
                    self.utf.clear();
                    if b != 0x7f {
                        self.put(char::from(b));
                    }
                    return;
                }
                if b >= 0xc0 {
                    self.utf.clear();
                }
                self.utf.push(b);
                match std::str::from_utf8(&self.utf) {
                    Ok(s) => {
                        let c = s.chars().next();
                        self.utf.clear();
                        if let Some(c) = c {
                            self.put(c);
                        }
                    }
                    Err(e) if e.error_len().is_some() || self.utf.len() >= 4 => {
                        self.utf.clear();
                        self.put('\u{fffd}');
                    }
                    Err(_) => {}
                }
            }
            State::Escape => {
                self.state = State::Ground;
                match b {
                    b'[' => {
                        self.args.clear();
                        self.state = State::Csi;
                    }
                    b']' => {
                        self.utf.clear();
                        self.state = State::Osc;
                    }
                    b'P' | b'X' | b'^' | b'_' => self.state = State::Other,
                    b'(' | b')' | b'*' | b'+' | b'#' | b' ' | b'%' => self.state = State::Skip,
                    b'7' => self.saved = (self.x, self.y, self.pen),
                    b'8' => {
                        (self.x, self.y, self.pen) = self.saved;
                        self.full = false;
                        self.hold();
                    }
                    b'D' => self.line_feed(),
                    b'E' => {
                        self.x = 0;
                        self.line_feed();
                    }
                    b'M' => {
                        self.full = false;
                        if self.y == self.top { self.down(1) } else { self.y = self.y.saturating_sub(1) }
                    }
                    b'c' => {
                        let past = std::mem::take(&mut self.past);
                        *self = Self { past, title: std::mem::take(&mut self.title), ..Self::new(self.cols, self.rows) };
                    }
                    _ => {}
                }
            }
            State::Skip => self.state = State::Ground,
            State::Csi => {
                if (0x40..0x7f).contains(&b) {
                    self.state = State::Ground;
                    let args = std::mem::take(&mut self.args);
                    self.csi(b, &args);
                } else if self.args.len() < 256 {
                    self.args.push(char::from(b));
                }
            }
            State::Osc | State::Other => {}
        }
    }

    fn control(&mut self, b: u8) {
        match b {
            7 => self.bell = true,
            8 => {
                self.full = false;
                self.x = self.x.saturating_sub(1);
            }
            9 => {
                self.full = false;
                self.x = ((self.x / 8 + 1) * 8).min(self.cols - 1);
            }
            10..=12 => self.line_feed(),
            13 => (self.x, self.full) = (0, false),
            _ => {}
        }
    }

    fn osc(&mut self) {
        let s = String::from_utf8_lossy(&std::mem::take(&mut self.utf)).into_owned();
        if let Some((n, text)) = s.split_once(';')
            && matches!(n, "0" | "2")
        {
            text.trim().clone_into(&mut self.title);
        }
    }

    fn hold(&mut self) {
        self.x = self.x.min(self.cols - 1);
        self.y = self.y.min(self.rows - 1);
    }

    fn erase(&mut self, y: usize, from: usize, to: usize) {
        let b = self.blank();
        let to = to.min(self.cols);
        if from < to {
            self.screen[y].cells[from..to].fill(b);
        }
        if to == self.cols {
            self.screen[y].wrapped = false;
        }
    }

    fn csi(&mut self, end: u8, args: &str) {
        let private = args.starts_with(['?', '>', '<', '=']);
        let sign = args.chars().next().filter(|_| private);
        let body = args.trim_start_matches(['?', '>', '<', '=']);
        // Signs between the numbers and the end make it another order altogether.
        if body.bytes().any(|b| !(b.is_ascii_digit() || b == b';' || b == b':')) {
            return;
        }
        let n: Vec<usize> = body.split(';').map(|p| p.split(':').next().unwrap_or("").parse().unwrap_or(0)).collect();
        let arg = |i: usize| n.get(i).copied().unwrap_or(0);
        let one = arg(0).max(1);
        if private {
            match (sign, end) {
                (Some('?'), b'h' | b'l') => n.iter().for_each(|m| self.mode(*m, end == b'h')),
                (Some('>'), b'c') => self.reply.extend(b"\x1b[>0;10;1c"),
                _ => {}
            }
            return;
        }
        if !matches!(end, b'm' | b'b' | b'h' | b'l' | b'n' | b'c') {
            self.full = false;
        }
        match end {
            b'A' => self.y = self.y.saturating_sub(one).max(if self.y >= self.top { self.top } else { 0 }),
            b'B' | b'e' => self.y = (self.y + one).min(if self.y <= self.bottom { self.bottom } else { self.rows - 1 }),
            b'C' | b'a' => self.x = (self.x + one).min(self.cols - 1),
            b'D' => self.x = self.x.saturating_sub(one),
            b'E' => (self.x, self.y) = (0, (self.y + one).min(self.rows - 1)),
            b'F' => (self.x, self.y) = (0, self.y.saturating_sub(one)),
            b'G' | b'`' => self.x = one - 1,
            b'd' => self.y = one - 1,
            b'H' | b'f' => (self.y, self.x) = (one - 1, arg(1).max(1) - 1),
            b'J' => match arg(0) {
                0 => {
                    self.erase(self.y, self.x, self.cols);
                    (self.y + 1..self.rows).for_each(|y| self.erase(y, 0, self.cols));
                }
                1 => {
                    (0..self.y).for_each(|y| self.erase(y, 0, self.cols));
                    self.erase(self.y, 0, self.x + 1);
                }
                2 => (0..self.rows).for_each(|y| self.erase(y, 0, self.cols)),
                3 => self.past.clear(),
                _ => {}
            },
            b'K' => match arg(0) {
                0 => self.erase(self.y, self.x, self.cols),
                1 => self.erase(self.y, 0, self.x + 1),
                _ => self.erase(self.y, 0, self.cols),
            },
            b'X' => self.erase(self.y, self.x, self.x + one),
            b'P' => {
                let (b, x) = (self.blank(), self.x);
                let row = &mut self.screen[self.y].cells;
                let k = one.min(row.len() - x);
                row.drain(x..x + k);
                row.resize(self.cols, b);
            }
            b'@' => {
                let (b, x) = (self.blank(), self.x);
                let row = &mut self.screen[self.y].cells;
                let k = one.min(row.len() - x);
                row.splice(x..x, std::iter::repeat_n(b, k));
                row.truncate(self.cols);
            }
            b'L' | b'M' if (self.top..=self.bottom).contains(&self.y) => {
                let top = std::mem::replace(&mut self.top, self.y);
                // Rows taken out in the middle are not history.
                if end == b'L' {
                    self.down(one);
                } else {
                    for _ in 0..one.min(self.bottom + 1 - self.top) {
                        self.screen.remove(self.top);
                        self.screen.insert(self.bottom, Row::blank(self.cols, self.blank()));
                    }
                }
                self.top = top;
                self.x = 0;
            }
            b'S' => self.up(one),
            b'T' => self.down(one),
            b'b' => (0..one.min(self.cols * self.rows)).for_each(|_| self.put(self.last)),
            b'r' => {
                let (t, b) = (one - 1, if arg(1) == 0 { self.rows } else { arg(1).min(self.rows) });
                if t + 1 < b {
                    (self.top, self.bottom, self.x, self.y) = (t, b - 1, 0, 0);
                }
            }
            b's' => self.saved = (self.x, self.y, self.pen),
            b'u' => (self.x, self.y, self.pen) = self.saved,
            b'm' => self.paint(body),
            b'n' if arg(0) == 6 => self.reply.extend(format!("\x1b[{};{}R", self.y + 1, self.x + 1).bytes()),
            b'n' if arg(0) == 5 => self.reply.extend(b"\x1b[0n"),
            b'c' => self.reply.extend(b"\x1b[?61;6;7;22;23;24;28;32;42c"),
            _ => {}
        }
        self.hold();
    }

    fn mode(&mut self, m: usize, on: bool) {
        match m {
            1 => self.modes.app_arrows = on,
            25 => self.modes.hidden_cursor = !on,
            1000 => self.modes.mouse = on,
            1002 | 1003 => (self.modes.mouse, self.modes.mouse_drag) = (on, on),
            1006 => self.modes.mouse_sgr = on,
            2004 => self.modes.paste_marks = on,
            47 | 1047 | 1049 => {
                if on && self.main.is_none() {
                    let blank = vec![Row::blank(self.cols, Cell::default()); self.rows];
                    self.main = Some((std::mem::replace(&mut self.screen, blank), self.x, self.y));
                } else if !on && let Some((s, x, y)) = self.main.take() {
                    (self.screen, self.x, self.y) = (s, x, y);
                    self.hold();
                }
                self.modes.other_screen = self.main.is_some();
                (self.top, self.bottom, self.full) = (0, self.rows - 1, false);
            }
            _ => {}
        }
    }

    fn paint(&mut self, body: &str) {
        // 38:2::r:g:b and 38;2;r;g;b say the same.
        let parts: Vec<Vec<Option<u32>>> = body.split(';').map(|p| p.split(':').map(|v| v.parse().ok()).collect()).collect();
        let mut i = 0;
        let number = |i: usize| parts.get(i).and_then(|p| p[0]).unwrap_or(0);
        let rgb = |r: u32, g: u32, b: u32| Color::Rgb(r.min(255) << 16 | g.min(255) << 8 | b.min(255));
        while i < parts.len() {
            let p = &parts[i];
            let v = p[0].unwrap_or(0);
            match v {
                0 => self.pen = Pen::default(),
                1 => self.pen.style |= BOLD,
                2 => self.pen.style |= DIM,
                3 => self.pen.style |= ITALIC,
                4 if p.get(1) == Some(&Some(0)) => self.pen.style &= !UNDER,
                4 | 21 => self.pen.style |= UNDER,
                7 => self.pen.style |= INVERSE,
                8 => self.pen.style |= HIDDEN,
                9 => self.pen.style |= STRUCK,
                22 => self.pen.style &= !(BOLD | DIM),
                23 => self.pen.style &= !ITALIC,
                24 => self.pen.style &= !UNDER,
                27 => self.pen.style &= !INVERSE,
                28 => self.pen.style &= !HIDDEN,
                29 => self.pen.style &= !STRUCK,
                30..=37 => self.pen.fg = Color::Index((v - 30) as u8),
                39 => self.pen.fg = Color::Default,
                40..=47 => self.pen.bg = Color::Index((v - 40) as u8),
                49 => self.pen.bg = Color::Default,
                90..=97 => self.pen.fg = Color::Index((v - 82) as u8),
                100..=107 => self.pen.bg = Color::Index((v - 92) as u8),
                38 | 48 | 58 => {
                    let c = if p.len() > 1 {
                        let k: Vec<u32> = p[1..].iter().flatten().copied().collect();
                        match k[..] {
                            [5, n, ..] => Some(Color::Index(n.min(255) as u8)),
                            [2, .., r, g, b] => Some(rgb(r, g, b)),
                            _ => None,
                        }
                    } else if number(i + 1) == 5 {
                        i += 2;
                        Some(Color::Index(number(i).min(255) as u8))
                    } else if number(i + 1) == 2 {
                        i += 4;
                        Some(rgb(number(i - 2), number(i - 1), number(i)))
                    } else {
                        None
                    };
                    match (v, c) {
                        (38, Some(c)) => self.pen.fg = c,
                        (48, Some(c)) => self.pen.bg = c,
                        _ => {}
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    /// The text between two places, both counted from the oldest row; the later one is left out.
    pub fn between(&self, a: (usize, usize), b: (usize, usize)) -> String {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        let mut out = String::new();
        for y in a.0..=b.0 {
            let Some(r) = self.row(y) else { break };
            let from = if y == a.0 { a.1.min(r.cells.len()) } else { 0 };
            let to = if y == b.0 { b.1.min(r.cells.len()) } else { r.cells.len() };
            let part: String = r.cells[from..to.max(from)].iter().filter(|c| c.style & TAIL == 0).map(|c| c.ch).collect();
            if y == b.0 {
                out.push_str(if to >= r.cells.len() { part.trim_end() } else { &part });
            } else if r.wrapped {
                out.push_str(&part);
            } else {
                out.push_str(part.trim_end());
                out.push_str("\r\n");
            }
        }
        out
    }

    /// The word around a place, as one that is double clicked.
    pub fn word(&self, y: usize, x: usize) -> (usize, usize) {
        let Some(r) = self.row(y) else { return (x, x) };
        let in_word = |c: &Cell| !c.ch.is_whitespace() && !"\"'`()[]{}<>|,;".contains(c.ch) || c.style & TAIL != 0;
        if !r.cells.get(x).is_some_and(in_word) {
            return (x, x + 1);
        }
        let from = r.cells[..x].iter().rposition(|c| !in_word(c)).map_or(0, |i| i + 1);
        let to = r.cells[x..].iter().position(|c| !in_word(c)).map_or(r.cells.len(), |i| x + i);
        (from, to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(t: &Term) -> Vec<String> {
        t.screen.iter().map(|r| r.text().trim_end().to_owned()).collect()
    }
    fn after(cols: usize, rows: usize, s: &str) -> Term {
        let mut t = Term::new(cols, rows);
        t.feed(s.as_bytes());
        t
    }

    #[test]
    fn text_wraps_scrolls_and_is_copied_as_one_line() {
        let t = after(5, 2, "abcdefg\r\nx\r\ny");
        assert_eq!(shown(&t), ["x", "y"]);
        assert_eq!(t.past.len(), 2);
        assert_eq!(t.between((0, 0), (3, 5)), "abcdefg\r\nx\r\ny");
        assert_eq!(t.between((1, 1), (0, 3)), "def");
    }

    #[test]
    fn romanian_and_wide_letters_split_between_reads() {
        let mut t = Term::new(10, 1);
        "ș漢ă".bytes().for_each(|b| t.feed(&[b]));
        assert_eq!(shown(&t), ["ș漢ă"]);
        assert_eq!(t.x, 4);
        t.feed(b"\x1b[3G.");
        assert_eq!(t.screen[0].text().trim_end(), "ș .ă");
    }

    #[test]
    fn the_cursor_goes_where_it_is_told_and_never_out() {
        let mut t = after(10, 3, "\x1b[2;4Hx\x1b[Ay\x1b[99;99Hz");
        assert_eq!(shown(&t), ["    y", "   x", "         z"]);
        t.feed(b"\x1b[6n\x1b[c");
        assert!(t.reply.starts_with(b"\x1b[3;10R\x1b[?61"));
        t.feed(b"\x1b[2;1H\x1b[K\x1b[1;1H\x1b[2P");
        assert_eq!(shown(&t), ["  y", "", "         z"]);
        t.feed(b"\x1b[1;3H\x1b[2@");
        assert_eq!(shown(&t)[0], "    y");
    }

    #[test]
    fn colours_in_all_their_spellings() {
        let t = after(9, 1, "\x1b[31ma\x1b[38;5;200mb\x1b[38;2;1;2;3mc\x1b[38:2::1:2:3md\x1b[1;97;44me\x1b[mf");
        let c: Vec<_> = t.screen[0].cells.iter().map(|c| (c.fg, c.bg, c.style)).collect();
        let d = Color::Default;
        assert_eq!(c[..6], [(Color::Index(1), d, 0), (Color::Index(200), d, 0), (Color::Rgb(0x010203), d, 0), (Color::Rgb(0x010203), d, 0), (Color::Index(15), Color::Index(4), BOLD), (d, d, 0)]);
    }

    #[test]
    fn a_full_screen_program_leaves_the_old_screen_as_it_was() {
        let mut t = after(6, 2, "a\r\nb");
        t.feed(b"\x1b[?1049h\x1b[2J\x1b[Hvim\r\n1\r\n2\r\n3");
        assert_eq!(shown(&t), ["2", "3"]);
        assert!(t.past.is_empty());
        t.feed(b"\x1b[?1049l");
        assert_eq!(shown(&t), ["a", "b"]);
        assert_eq!((t.x, t.y), (1, 1));
    }

    #[test]
    fn only_the_set_part_scrolls() {
        let t = after(3, 4, "1\r\n2\r\n3\r\n4\x1b[2;3r\x1b[3;1H\nx");
        assert_eq!(shown(&t), ["1", "3", "x", "4"]);
        assert!(t.past.is_empty());
        let t = after(3, 3, "1\r\n2\r\n3\x1b[1;1H\x1b[M");
        assert_eq!(shown(&t), ["2", "3", ""]);
        assert!(t.past.is_empty());
    }

    #[test]
    fn a_smaller_window_keeps_the_last_rows_and_a_larger_one_loses_nothing() {
        let mut t = after(4, 4, "1\r\n2\r\n3");
        t.resize(4, 3);
        assert_eq!(shown(&t), ["1", "2", "3"]);
        t.resize(4, 2);
        assert_eq!((shown(&t), t.y, t.past.len()), (vec!["2".into(), "3".into()], 1, 1));
        t.resize(8, 5);
        assert_eq!(shown(&t)[..2], ["2", "3"]);
    }

    #[test]
    fn titles_are_read_and_unknown_strings_left_out() {
        let t = after(9, 1, "\x1b]0;Proiect ș\x07a\x1bPq##\x1b\\b\x1b]8;;http://x\x1b\\c\x1b(Bd");
        assert_eq!(t.title, "Proiect ș");
        assert_eq!(shown(&t), ["abcd"]);
    }

    #[test]
    fn nonsense_does_no_harm() {
        let mut t = Term::new(7, 3);
        let mut x: u32 = 7;
        let mut b = vec![];
        for i in 0..400_000 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            b.push(match x >> 29 { 0 => 0x1b, 1 => b'[', 2 => b'0' + (x >> 20) as u8 % 12, 3 => b'@' + (x >> 20) as u8 % 63, _ => (x >> 20) as u8 });
            if i % 5000 == 0 {
                t.feed(&std::mem::take(&mut b));
                t.resize(2 + (x >> 10) as usize % 30, 1 + (x >> 15) as usize % 12);
            }
        }
        assert!(t.screen.len() == t.rows && t.screen.iter().all(|r| r.cells.len() == t.cols));
        assert!(t.x < t.cols && t.y < t.rows);
    }

    #[test]
    fn a_double_click_takes_a_path_whole() {
        let t = after(40, 1, r#"dir "C:\Work\a.txt" x"#);
        assert_eq!(t.word(0, 8), (5, 18));
    }
}

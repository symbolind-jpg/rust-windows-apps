//! Works out the formulas people use most. What it does not know it says so, and the program
//! leaves that cell to Excel instead of showing a wrong number.

use std::cell::Cell;
use std::cmp::Ordering;

/// A cell: row and column from 0.
pub type At = (u32, u32);

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Empty,
    Num(f64),
    Text(String),
    Bool(bool),
    /// `#DIV/0!` and the like.
    Error(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    /// `None`: the sheet the formula is on.
    pub sheet: Option<String>,
    pub from: At,
    pub to: At,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Val(Val),
    Area(Area),
    Neg(Box<Expr>),
    Percent(Box<Expr>),
    Two(&'static str, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

const ROWS: u32 = 1_048_576;
const COLS: u32 = 16_384;

/// `AB` is 27.
pub fn column(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 3 || !s.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let n = s.bytes().fold(0, |n, b| n * 26 + u32::from(b.to_ascii_uppercase() - b'A') + 1) - 1;
    (n < COLS).then_some(n)
}

/// `$B$12` is row 11, column 1.
pub fn cell_at(s: &str) -> Option<At> {
    let s = s.strip_prefix('$').unwrap_or(s);
    let digits = s.find(|c: char| !c.is_ascii_alphabetic())?;
    let (col, row) = s.split_at(digits);
    let row = row.strip_prefix('$').unwrap_or(row);
    if !row.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let row: u32 = row.parse().ok()?;
    (1..=ROWS).contains(&row).then(|| Some((row - 1, column(col)?)))?
}

struct Parser<'a> {
    s: &'a str,
    at: usize,
    deep: usize,
}

impl Parser<'_> {
    fn rest(&self) -> &str {
        &self.s[self.at..]
    }

    fn space(&mut self) {
        self.at += self.rest().len() - self.rest().trim_start().len();
    }

    fn eat(&mut self, what: &str) -> bool {
        self.space();
        let yes = self.rest().starts_with(what);
        if yes {
            self.at += what.len();
        }
        yes
    }

    /// Operators from the loosest: comparing, `&`, `+ -`, `* /`, `^`.
    fn two(&mut self, level: usize) -> Option<Expr> {
        const LEVELS: [&[&str]; 5] = [&["<>", "<=", ">=", "=", "<", ">"], &["&"], &["+", "-"], &["*", "/"], &["^"]];
        let Some(signs) = LEVELS.get(level) else { return self.sign() };
        let mut left = self.two(level + 1)?;
        while let Some(op) = signs.iter().find(|s| self.eat(s)) {
            left = Expr::Two(op, Box::new(left), Box::new(self.two(level + 1)?));
        }
        Some(left)
    }

    fn sign(&mut self) -> Option<Expr> {
        self.deep += 1;
        if self.deep > 100 {
            return None;
        }
        let e = if self.eat("-") {
            Expr::Neg(Box::new(self.sign()?))
        } else if self.eat("+") {
            self.sign()?
        } else {
            let mut e = self.one()?;
            while self.eat("%") {
                e = Expr::Percent(Box::new(e));
            }
            e
        };
        self.deep -= 1;
        Some(e)
    }

    fn one(&mut self) -> Option<Expr> {
        if self.eat("(") {
            let e = self.two(0)?;
            return self.eat(")").then_some(e);
        }
        let rest = self.rest();
        let first = rest.chars().next()?;
        if first == '"' {
            let mut out = String::new();
            let mut chars = rest[1..].char_indices().peekable();
            while let Some((i, c)) = chars.next() {
                if c != '"' {
                    out.push(c);
                } else if chars.next_if(|(_, c)| *c == '"').is_some() {
                    out.push('"');
                } else {
                    self.at += i + 2;
                    return Some(Expr::Val(Val::Text(out)));
                }
            }
            return None;
        }
        if first.is_ascii_digit() || first == '.' {
            let mut len = rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(rest.len());
            let b = rest.as_bytes();
            if matches!(b.get(len), Some(b'e' | b'E')) {
                let sign = usize::from(matches!(b.get(len + 1), Some(b'+' | b'-')));
                let digits = rest[len + 1 + sign..].bytes().take_while(u8::is_ascii_digit).count();
                if digits > 0 {
                    len += 1 + sign + digits;
                }
            }
            // `3:5` are whole rows.
            if b.get(len) != Some(&b':') {
                let n = rest[..len].parse().ok();
                self.at += len;
                return n.map(|n| Expr::Val(Val::Num(n)));
            }
        }
        if first == '#' {
            let len = rest.find(['!', '?', 'A']).map(|i| i + 1)?;
            let word = rest[..len].to_owned();
            self.at += len;
            return Some(Expr::Val(Val::Error(word)));
        }
        let sheet = self.sheet();
        let rest = self.rest();
        let len = rest.find(|c: char| !(c.is_alphanumeric() || matches!(c, '$' | '_' | '.'))).unwrap_or(rest.len());
        let word = rest[..len].to_owned();
        self.at += len;
        if word.is_empty() {
            return None;
        }
        if sheet.is_none() && self.eat("(") {
            let mut args = vec![];
            if self.eat(")") {
                return Some(Expr::Call(word.to_uppercase(), args));
            }
            loop {
                self.space();
                // `IF(a,,b)`: nothing was given.
                args.push(if self.rest().starts_with([',', ')']) { Expr::Val(Val::Empty) } else { self.two(0)? });
                if self.eat(")") {
                    return Some(Expr::Call(word.to_uppercase(), args));
                }
                if !self.eat(",") {
                    return None;
                }
            }
        }
        if sheet.is_none() && !self.rest().starts_with(':') {
            match word.to_uppercase().as_str() {
                "TRUE" => return Some(Expr::Val(Val::Bool(true))),
                "FALSE" => return Some(Expr::Val(Val::Bool(false))),
                _ => {}
            }
        }
        let bare = |w: &str| w.replace('$', "");
        if self.eat(":") {
            let rest = self.rest();
            let len = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '$')).unwrap_or(rest.len());
            let end = rest[..len].to_owned();
            self.at += len;
            let (from, to) = match (cell_at(&word), cell_at(&end)) {
                (Some(a), Some(b)) => (a, b),
                _ => match (column(&bare(&word)), column(&bare(&end))) {
                    (Some(a), Some(b)) => ((0, a), (ROWS - 1, b)),
                    _ => {
                        let row = |w: &str| bare(w).parse::<u32>().ok().filter(|r| (1..=ROWS).contains(r)).map(|r| r - 1);
                        ((row(&word)?, 0), (row(&end)?, COLS - 1))
                    }
                },
            };
            return Some(Expr::Area(Area { sheet, from: (from.0.min(to.0), from.1.min(to.1)), to: (from.0.max(to.0), from.1.max(to.1)) }));
        }
        let at = cell_at(&word)?;
        Some(Expr::Area(Area { sheet, from: at, to: at }))
    }

    /// `Foaie!` or `'Foaia mea'!`
    fn sheet(&mut self) -> Option<String> {
        let rest = self.rest();
        if let Some(q) = rest.strip_prefix('\'') {
            let mut end = 0;
            loop {
                end += q[end..].find('\'')?;
                if !q[end + 1..].starts_with('\'') {
                    break;
                }
                end += 2;
            }
            if !q[end + 1..].starts_with('!') {
                return None;
            }
            let name = q[..end].replace("''", "'");
            self.at += end + 3;
            return Some(name);
        }
        let len = rest.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '.')))?;
        if len == 0 || !rest[len..].starts_with('!') {
            return None;
        }
        let name = rest[..len].to_owned();
        self.at += len + 1;
        Some(name)
    }
}

/// `None` for what is not understood.
pub fn parse(formula: &str) -> Option<Expr> {
    let mut p = Parser { s: formula, at: 0, deep: 0 };
    let e = p.two(0)?;
    p.space();
    p.rest().is_empty().then_some(e)
}

impl Expr {
    /// The cells it looks at.
    pub fn areas(&self, out: &mut Vec<Area>) {
        match self {
            Self::Val(_) => {}
            Self::Area(a) => out.push(a.clone()),
            Self::Neg(e) | Self::Percent(e) => e.areas(out),
            Self::Two(_, a, b) => {
                a.areas(out);
                b.areas(out);
            }
            Self::Call(_, all) => all.iter().for_each(|e| e.areas(out)),
        }
    }
}

/// A formula moved by this many rows and columns, as when it is copied: `$` stays put.
pub fn moved(formula: &str, by: (i64, i64)) -> String {
    let mut out = String::with_capacity(formula.len());
    let mut rest = formula;
    while let Some(c) = rest.chars().next() {
        if matches!(c, '"' | '\'') {
            let end = rest[1..].find(c).map_or(rest.len(), |i| i + 2);
            out.push_str(&rest[..end]);
            rest = &rest[end..];
            continue;
        }
        let len = rest.find(|c: char| !(c.is_alphanumeric() || matches!(c, '$' | '_' | '.'))).unwrap_or(rest.len());
        if len == 0 {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let word = &rest[..len];
        rest = &rest[len..];
        let name = rest.starts_with(['(', '!']);
        match cell_at(word).filter(|_| !name) {
            Some((row, col)) => {
                let fixed_col = word.starts_with('$');
                let fixed_row = word[1..].contains('$');
                let go = |n: u32, by: i64, fixed: bool| if fixed { i64::from(n) } else { i64::from(n) + by };
                match (u32::try_from(go(row, by.0, fixed_row)), u32::try_from(go(col, by.1, fixed_col))) {
                    (Ok(r), Ok(c)) => out.push_str(&format!("{}{}{}{}", if fixed_col { "$" } else { "" }, arke_formats::office::column_name(c), if fixed_row { "$" } else { "" }, r + 1)),
                    _ => out.push_str("#REF!"),
                }
            }
            None => out.push_str(word),
        }
    }
    out
}

/// It takes Excel to work this one out.
#[derive(Debug, PartialEq, Eq)]
pub struct Unknown;

type Res<T> = Result<T, Unknown>;

/// Where the values of cells come from.
pub trait Cells {
    fn value(&self, sheet: Option<&str>, at: At) -> Res<Val>;
    /// The last row and column with something in it.
    fn end(&self, sheet: Option<&str>) -> Res<At>;
}

pub struct Calc<'a> {
    pub cells: &'a dyn Cells,
    /// How many cells may still be looked at.
    pub left: Cell<usize>,
}

fn error(s: &str) -> Val {
    Val::Error(s.into())
}

fn num(v: &Val) -> Result<f64, Val> {
    match v {
        Val::Num(n) => Ok(*n),
        Val::Bool(b) => Ok(f64::from(u8::from(*b))),
        Val::Empty => Ok(0.),
        Val::Text(t) => t.trim().parse().map_err(|_| error("#VALUE!")),
        Val::Error(_) => Err(v.clone()),
    }
}

pub fn words(v: &Val) -> String {
    match v {
        Val::Empty => String::new(),
        Val::Num(n) => plain(*n),
        Val::Text(t) | Val::Error(t) => t.clone(),
        Val::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
    }
}

/// A number with the fifteen digits Excel keeps.
pub fn plain(n: f64) -> String {
    if n == 0. || !n.is_finite() {
        return if n.is_finite() { "0".into() } else { "#NUM!".into() };
    }
    let kept: f64 = format!("{n:.14e}").parse().unwrap_or(n);
    if (1e-9..1e16).contains(&kept.abs()) { kept.to_string() } else { format!("{kept:e}").replace('e', "E") }
}

fn number(n: f64) -> Val {
    if n.is_finite() { Val::Num(n) } else { error("#NUM!") }
}

fn compare(a: &Val, b: &Val) -> Ordering {
    let rank = |v: &Val| match v {
        Val::Num(_) | Val::Empty => 0,
        Val::Text(_) => 1,
        _ => 2,
    };
    match (a, b) {
        (Val::Empty, Val::Text(t)) => "".cmp(t.as_str()),
        (Val::Text(t), Val::Empty) => t.as_str().cmp(""),
        (Val::Text(a), Val::Text(b)) => a.to_lowercase().cmp(&b.to_lowercase()),
        _ if rank(a) != rank(b) => rank(a).cmp(&rank(b)),
        _ => num(a).unwrap_or(0.).total_cmp(&num(b).unwrap_or(0.)),
    }
}

/// Excel rounds halves away from zero, on what is seen.
fn round(n: f64, digits: f64, how: fn(f64) -> f64) -> f64 {
    let p = 10_f64.powf(digits.trunc().clamp(-15., 15.));
    let scaled = n * p;
    let near: f64 = format!("{scaled:.12e}").parse().unwrap_or(scaled);
    how(near) / p
}

/// `>=10`, `Popescu`, `a*`: what SUMIF and COUNTIF look for.
fn wanted(v: &Val) -> Res<Box<dyn Fn(&Val) -> bool>> {
    let Val::Text(t) = v else {
        let v = v.clone();
        return Ok(Box::new(move |x| !matches!(x, Val::Empty) && compare(x, &v) == Ordering::Equal && matches!(x, Val::Num(_)) == matches!(v, Val::Num(_))));
    };
    let op = ["<>", "<=", ">=", "=", "<", ">"].into_iter().find(|o| t.starts_with(o));
    let what = t[op.map_or(0, str::len)..].to_owned();
    let to = what.parse().map_or_else(|_| Val::Text(what.clone()), Val::Num);
    let op = op.unwrap_or("=");
    if matches!(op, "=" | "<>") && what.contains(['*', '?', '~']) {
        return Err(Unknown);
    }
    Ok(Box::new(move |x| {
        let same_kind = matches!(x, Val::Num(_)) == matches!(to, Val::Num(_)) && !matches!(x, Val::Error(_) | Val::Bool(_));
        let order = compare(x, &to);
        match op {
            "=" if what.is_empty() => matches!(x, Val::Empty),
            "=" => same_kind && !matches!(x, Val::Empty) && order.is_eq(),
            "<>" if what.is_empty() => !matches!(x, Val::Empty),
            "<>" => !(same_kind && order.is_eq()),
            _ if !same_kind || matches!(x, Val::Empty) => false,
            "<" => order.is_lt(),
            ">" => order.is_gt(),
            "<=" => order.is_le(),
            _ => order.is_ge(),
        }
    }))
}

/// Days from 1970 of a date, and back.
pub fn days(y: i64, m: i64, d: i64) -> i64 {
    let (y, m) = (y + (m - 1).div_euclid(12), (m - 1).rem_euclid(12) + 1);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy + d - 1 - 719_468
}

pub fn date(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, doy - (153 * mp + 2) / 5 + 1)
}

/// The day 30 December 1899, from which Excel counts.
pub const ZERO: i64 = -25_569;

impl Calc<'_> {
    pub fn work(&self, e: &Expr) -> Res<Val> {
        Ok(match self.eval(e)? {
            Val::Empty => Val::Num(0.),
            v => v,
        })
    }

    fn cell(&self, sheet: Option<&str>, at: At) -> Res<Val> {
        self.left.set(self.left.get().checked_sub(1).ok_or(Unknown)?);
        self.cells.value(sheet, at)
    }

    fn eval(&self, e: &Expr) -> Res<Val> {
        Ok(match e {
            Expr::Val(v) => v.clone(),
            Expr::Area(a) if a.from == a.to => self.cell(a.sheet.as_deref(), a.from)?,
            // A range where one value is wanted spills over in new Excels.
            Expr::Area(_) => return Err(Unknown),
            Expr::Neg(e) => num(&self.eval(e)?).map_or_else(|e| e, |n| number(-n)),
            Expr::Percent(e) => num(&self.eval(e)?).map_or_else(|e| e, |n| number(n / 100.)),
            Expr::Two(op, a, b) => {
                let (a, b) = (self.eval(a)?, self.eval(b)?);
                if let Val::Error(_) = a {
                    return Ok(a);
                }
                if let Val::Error(_) = b {
                    return Ok(b);
                }
                let order = compare(&a, &b);
                match *op {
                    "&" => return Ok(Val::Text(words(&a) + &words(&b))),
                    "=" => return Ok(Val::Bool(order.is_eq())),
                    "<>" => return Ok(Val::Bool(order.is_ne())),
                    "<" => return Ok(Val::Bool(order.is_lt())),
                    ">" => return Ok(Val::Bool(order.is_gt())),
                    "<=" => return Ok(Val::Bool(order.is_le())),
                    ">=" => return Ok(Val::Bool(order.is_ge())),
                    _ => {}
                }
                let (x, y) = match (num(&a), num(&b)) {
                    (Ok(x), Ok(y)) => (x, y),
                    (Err(e), _) | (_, Err(e)) => return Ok(e),
                };
                match *op {
                    "+" => number(x + y),
                    "-" => {
                        // 0.3-0.1-0.2 is nothing, as in Excel.
                        let d = x - y;
                        number(if d.abs() < x.abs() * 1e-15 { 0. } else { d })
                    }
                    "*" => number(x * y),
                    "/" if y == 0. => error("#DIV/0!"),
                    "/" => number(x / y),
                    _ => number(x.powf(y)),
                }
            }
            Expr::Call(name, args) => self.call(name.strip_prefix("_XLFN.").unwrap_or(name), args)?,
        })
    }

    /// The part of an area with something in it: `A:A` is a million cells.
    fn cut(&self, a: &Area) -> Res<Option<Area>> {
        let end = self.cells.end(a.sheet.as_deref())?;
        Ok((a.from.0 <= end.0 && a.from.1 <= end.1).then(|| Area { sheet: a.sheet.clone(), from: a.from, to: (a.to.0.min(end.0), a.to.1.min(end.1)) }))
    }

    /// Every value given; `true` with those that come from cells, whose texts are not counted.
    fn all(&self, args: &[Expr], mut each: impl FnMut(Val, bool)) -> Res<()> {
        for a in args {
            if let Expr::Area(a) = a {
                let Some(a) = self.cut(a)? else { continue };
                for r in a.from.0..=a.to.0 {
                    for c in a.from.1..=a.to.1 {
                        each(self.cell(a.sheet.as_deref(), (r, c))?, true);
                    }
                }
            } else {
                each(self.eval(a)?, false);
            }
        }
        Ok(())
    }

    fn numbers(&self, args: &[Expr]) -> Res<Result<Vec<f64>, Val>> {
        let (mut out, mut bad) = (vec![], None);
        self.all(args, |v, cell| match v {
            Val::Num(n) => out.push(n),
            Val::Error(_) => bad = bad.take().or(Some(v)),
            Val::Bool(_) | Val::Text(_) | Val::Empty if cell => {}
            v => match num(&v) {
                Ok(n) => out.push(n),
                Err(e) => bad = bad.take().or(Some(e)),
            },
        })?;
        Ok(bad.map_or(Ok(out), Err))
    }

    /// The rows for which every pair of area and wish holds, as places in the areas.
    fn matching(&self, pairs: &[Expr]) -> Res<Vec<(u32, u32)>> {
        let mut found: Option<Vec<(u32, u32)>> = None;
        for pair in pairs.chunks(2) {
            let [Expr::Area(a), what] = pair else { return Err(Unknown) };
            let is = wanted(&self.eval(what)?)?;
            let Some(cut) = self.cut(a)? else {
                // Past the end everything is empty.
                return if is(&Val::Empty) { Err(Unknown) } else { Ok(vec![]) };
            };
            if cut != *a && is(&Val::Empty) {
                return Err(Unknown);
            }
            let mut here = vec![];
            match found {
                Some(old) => {
                    for (r, c) in old {
                        if is(&self.cell(a.sheet.as_deref(), (a.from.0 + r, a.from.1 + c))?) {
                            here.push((r, c));
                        }
                    }
                }
                None => {
                    for r in 0..=cut.to.0 - cut.from.0 {
                        for c in 0..=cut.to.1 - cut.from.1 {
                            if is(&self.cell(a.sheet.as_deref(), (a.from.0 + r, a.from.1 + c))?) {
                                here.push((r, c));
                            }
                        }
                    }
                }
            }
            found = Some(here);
        }
        found.ok_or(Unknown)
    }

    fn sum_of(&self, of: &Expr, places: &[(u32, u32)]) -> Res<Result<Vec<f64>, Val>> {
        let Expr::Area(a) = of else { return Err(Unknown) };
        let mut out = vec![];
        for (r, c) in places {
            match self.cell(a.sheet.as_deref(), (a.from.0 + r, a.from.1 + c))? {
                Val::Num(n) => out.push(n),
                e @ Val::Error(_) => return Ok(Err(e)),
                _ => {}
            }
        }
        Ok(Ok(out))
    }

    #[expect(clippy::too_many_lines, reason = "one line for each function")]
    fn call(&self, name: &str, args: &[Expr]) -> Res<Val> {
        let arg = |i: usize| args.get(i).ok_or(Unknown);
        let val = |i: usize| self.eval(arg(i)?);
        macro_rules! n {
            ($v:expr) => {
                match num(&$v) {
                    Ok(n) => n,
                    Err(e) => return Ok(e),
                }
            };
        }
        macro_rules! ok {
            ($v:expr) => {
                match $v {
                    Ok(n) => n,
                    Err(e) => return Ok(e),
                }
            };
        }
        let average = |all: &[f64]| if all.is_empty() { error("#DIV/0!") } else { number(all.iter().sum::<f64>() / all.len() as f64) };
        let whole = |s: &str| s.chars().count();
        Ok(match name {
            "SUM" => number(ok!(self.numbers(args)?).iter().sum()),
            "PRODUCT" => number(ok!(self.numbers(args)?).iter().product()),
            "AVERAGE" => average(&ok!(self.numbers(args)?)),
            "MIN" => number(ok!(self.numbers(args)?).into_iter().reduce(f64::min).unwrap_or(0.)),
            "MAX" => number(ok!(self.numbers(args)?).into_iter().reduce(f64::max).unwrap_or(0.)),
            "MEDIAN" => {
                let mut all = ok!(self.numbers(args)?);
                all.sort_by(f64::total_cmp);
                match all.len() {
                    0 => error("#NUM!"),
                    l if l % 2 == 1 => Val::Num(all[l / 2]),
                    l => Val::Num(f64::midpoint(all[l / 2 - 1], all[l / 2])),
                }
            }
            "COUNT" | "COUNTA" | "COUNTBLANK" => {
                let mut n = 0_u32;
                self.all(args, |v, _| n += u32::from(if name == "COUNT" { matches!(v, Val::Num(_)) } else { matches!(v, Val::Empty) == (name == "COUNTBLANK") }))?;
                if name == "COUNTBLANK" {
                    let [Expr::Area(a)] = args else { return Err(Unknown) };
                    if self.cut(a)?.as_ref() != Some(a) {
                        return Err(Unknown);
                    }
                }
                Val::Num(f64::from(n))
            }
            "SUMIF" | "AVERAGEIF" => {
                let of = args.get(2).unwrap_or(arg(0)?);
                let all = ok!(self.sum_of(of, &self.matching(args.get(..2).ok_or(Unknown)?)?)?);
                if name == "SUMIF" { number(all.iter().sum()) } else { average(&all) }
            }
            "SUMIFS" | "AVERAGEIFS" => {
                let all = ok!(self.sum_of(arg(0)?, &self.matching(args.get(1..).ok_or(Unknown)?)?)?);
                if name == "SUMIFS" { number(all.iter().sum()) } else { average(&all) }
            }
            "COUNTIF" | "COUNTIFS" => Val::Num(self.matching(args)?.len() as f64),
            "SUMPRODUCT" => {
                let mut total: Option<Vec<f64>> = None;
                for a in args {
                    let Expr::Area(area) = a else { return Err(Unknown) };
                    if self.cut(area)?.as_ref() != Some(area) {
                        return Err(Unknown);
                    }
                    let mut all = vec![];
                    self.all(std::slice::from_ref(a), |v, _| all.push(if let Val::Num(n) = v { n } else { 0. }))?;
                    total = Some(match total {
                        None => all,
                        Some(t) if t.len() == all.len() => t.iter().zip(&all).map(|(a, b)| a * b).collect(),
                        Some(_) => return Ok(error("#VALUE!")),
                    });
                }
                number(total.unwrap_or_default().iter().sum())
            }
            "IF" => {
                let yes = match val(0)? {
                    e @ Val::Error(_) => return Ok(e),
                    v => n!(v) != 0.,
                };
                match args.get(if yes { 1 } else { 2 }) {
                    Some(e) => self.eval(e)?,
                    None => Val::Bool(yes),
                }
            }
            "IFERROR" => match val(0)? {
                Val::Error(_) => val(1)?,
                v => v,
            },
            "ISBLANK" => Val::Bool(val(0)? == Val::Empty),
            "ISNUMBER" => Val::Bool(matches!(val(0)?, Val::Num(_))),
            "ISTEXT" => Val::Bool(matches!(val(0)?, Val::Text(_))),
            "ISERROR" => Val::Bool(matches!(val(0)?, Val::Error(_))),
            "AND" | "OR" => {
                let all = ok!(self.numbers(args)?);
                Val::Bool(if name == "AND" { all.iter().all(|n| *n != 0.) } else { all.iter().any(|n| *n != 0.) })
            }
            "NOT" => Val::Bool(n!(val(0)?) == 0.),
            "ABS" => number(n!(val(0)?).abs()),
            "INT" => number(n!(val(0)?).floor()),
            "SQRT" => number(n!(val(0)?).sqrt()),
            "POWER" => number(n!(val(0)?).powf(n!(val(1)?))),
            "MOD" => {
                let (a, b) = (n!(val(0)?), n!(val(1)?));
                if b == 0. { error("#DIV/0!") } else { number(a - b * (a / b).floor()) }
            }
            "ROUND" => number(round(n!(val(0)?), n!(val(1)?), f64::round)),
            "ROUNDUP" => number(round(n!(val(0)?), n!(val(1)?), |x| x.abs().ceil().copysign(x))),
            "ROUNDDOWN" | "TRUNC" => number(round(n!(val(0)?), if args.len() > 1 { n!(val(1)?) } else { 0. }, f64::trunc)),
            "LEN" => Val::Num(whole(&words(&val(0)?)) as f64),
            "TRIM" => Val::Text(words(&val(0)?).split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")),
            "UPPER" => Val::Text(words(&val(0)?).to_uppercase()),
            "LOWER" => Val::Text(words(&val(0)?).to_lowercase()),
            "LEFT" | "RIGHT" => {
                let s = words(&val(0)?);
                let n = if args.len() > 1 { n!(val(1)?).max(0.) as usize } else { 1 };
                Val::Text(if name == "LEFT" { s.chars().take(n).collect() } else { s.chars().skip(whole(&s).saturating_sub(n)).collect() })
            }
            "MID" => {
                let (from, n) = (n!(val(1)?), n!(val(2)?));
                if from < 1. || n < 0. {
                    return Ok(error("#VALUE!"));
                }
                Val::Text(words(&val(0)?).chars().skip(from as usize - 1).take(n as usize).collect())
            }
            "CONCATENATE" | "CONCAT" => {
                let mut out = String::new();
                self.all(args, |v, _| out.push_str(&words(&v)))?;
                Val::Text(out)
            }
            "YEAR" | "MONTH" | "DAY" => {
                let n = n!(val(0)?);
                // Excel has a 29 February 1900 there never was.
                if n < 61. {
                    return Err(Unknown);
                }
                let (y, m, d) = date(n.floor() as i64 + ZERO);
                Val::Num(match name {
                    "YEAR" => y,
                    "MONTH" => m,
                    _ => d,
                } as f64)
            }
            "DATE" => {
                let n = days(n!(val(0)?) as i64, n!(val(1)?) as i64, n!(val(2)?) as i64) - ZERO;
                if n < 61 { return Err(Unknown) } else { Val::Num(n as f64) }
            }
            "MATCH" | "VLOOKUP" => {
                let what = val(0)?;
                let Expr::Area(table) = arg(1)? else { return Err(Unknown) };
                // Only looking for the same thing: the other way leans on the order of the list.
                let last = arg(if name == "MATCH" { 2 } else { 3 })?;
                if n!(self.eval(last)?) != 0. || matches!(&what, Val::Text(t) if t.contains(['*', '?', '~'])) {
                    return Err(Unknown);
                }
                let Some(cut) = self.cut(table)? else { return Ok(error("#N/A")) };
                let across = name == "MATCH" && table.from.0 == table.to.0;
                let n = if across { cut.to.1 - cut.from.1 } else { cut.to.0 - cut.from.0 };
                let mut found = None;
                for i in 0..=n {
                    let at = if across { (cut.from.0, cut.from.1 + i) } else { (cut.from.0 + i, cut.from.1) };
                    let v = self.cell(cut.sheet.as_deref(), at)?;
                    if std::mem::discriminant(&v) == std::mem::discriminant(&what) && compare(&v, &what).is_eq() {
                        found = Some(i);
                        break;
                    }
                }
                let Some(i) = found else { return Ok(error("#N/A")) };
                if name == "MATCH" {
                    return Ok(Val::Num(f64::from(i + 1)));
                }
                let col = n!(val(2)?);
                if col < 1. || col > f64::from(table.to.1 - table.from.1 + 1) {
                    return Ok(error("#REF!"));
                }
                self.cell(table.sheet.as_deref(), (table.from.0 + i, table.from.1 + col as u32 - 1))?
            }
            "INDEX" => {
                let Expr::Area(a) = arg(0)? else { return Err(Unknown) };
                let (mut r, mut c) = (n!(val(1)?), if args.len() > 2 { n!(val(2)?) } else { 1. });
                if args.len() < 3 && a.from.0 == a.to.0 {
                    (r, c) = (1., r);
                }
                if r < 1. || c < 1. {
                    return Err(Unknown);
                }
                if r > f64::from(a.to.0 - a.from.0 + 1) || c > f64::from(a.to.1 - a.from.1 + 1) {
                    return Ok(error("#REF!"));
                }
                self.cell(a.sheet.as_deref(), (a.from.0 + r as u32 - 1, a.from.1 + c as u32 - 1))?
            }
            _ => return Err(Unknown),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Few;
    impl Cells for Few {
        fn value(&self, sheet: Option<&str>, at: At) -> Res<Val> {
            if sheet.is_some_and(|s| s != "Foaia mea") {
                return Err(Unknown);
            }
            Ok(match at {
                (r @ 0..=2, 0) => Val::Num(f64::from(r + 1)),
                (0, 1) => Val::Text("Ana".into()),
                (1, 1) => Val::Text("ion".into()),
                (2, 1) => Val::Text("Ana".into()),
                _ => Val::Empty,
            })
        }
        fn end(&self, _: Option<&str>) -> Res<At> {
            Ok((2, 1))
        }
    }

    fn work(f: &str) -> String {
        let calc = Calc { cells: &Few, left: Cell::new(1000) };
        parse(f).ok_or(Unknown).and_then(|e| calc.work(&e)).map_or("?".into(), |v| words(&v))
    }

    #[test]
    fn formulas_come_out_as_in_excel() {
        for (f, want) in [
            ("1+2*3", "7"),
            ("-2^2", "4"),
            ("10%*50", "5"),
            ("0.1+0.2", "0.3"),
            ("SUM(A1:A3)*2", "12"),
            ("SUM(A:A, 4)", "10"),
            ("SUM('Foaia mea'!$A$1:A2)", "3"),
            ("AVERAGE(A1:B3)", "2"),
            ("COUNTIF(B1:B3,\"ana\")", "2"),
            ("SUMIF(B1:B3,\"Ana\",A1:A3)", "4"),
            ("SUMIF(A1:A3,\">=2\")", "5"),
            ("IF(A1>2,\"mare\",\"mic\")", "mic"),
            ("IFERROR(1/0,\"-\")", "-"),
            ("1/0", "#DIV/0!"),
            ("B1&\" \"&A2", "Ana 2"),
            ("ROUND(2.345,2)", "2.35"),
            ("ROUND(-1234.5,-2)", "-1200"),
            ("VLOOKUP(2,A1:B3,2,FALSE)", "ion"),
            ("INDEX(B1:B3,MATCH(3,A1:A3,0))", "Ana"),
            ("YEAR(DATE(2026,12,30))*100+MONTH(46386)", "202612"),
            ("MAX(A1:A3)-MIN(A1:A3)", "2"),
            ("\"a\"\"b\"", "a\"b"),
            // Left to Excel.
            ("TODAY()", "?"),
            ("Pret*2", "?"),
            ("Alta!A1", "?"),
            ("VLOOKUP(2,A1:B3,2)", "?"),
            ("1+", "?"),
            ("A1:A3", "?"),
        ] {
            assert_eq!(work(f), want, "{f}");
        }
        assert_eq!(work(&"(".repeat(9000)), "?");
    }

    #[test]
    fn a_copied_formula_moves() {
        assert_eq!(moved("SUM(A1:$B$2)+C$3*LOG10(2)&\"A1\"", (1, 2)), "SUM(C2:$B$2)+E$3*LOG10(2)&\"A1\"");
        assert_eq!(moved("A1", (-1, 0)), "#REF!");
        assert_eq!(moved("'A1 b'!A1", (1, 0)), "'A1 b'!A2");
    }
}

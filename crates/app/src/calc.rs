//! The calculator: sums as people write them, with a comma or a point, `%` as in a shop
//! ("200 + 19%" is 238).

use comun::lang::romanian;

struct Parser<'a> {
    s: &'a [u8],
    at: usize,
}

/// A value, and whether it was written as a percentage.
type Value = (f64, bool);

impl Parser<'_> {
    fn peek(&mut self) -> Option<u8> {
        while self.s.get(self.at) == Some(&b' ') {
            self.at += 1;
        }
        self.s.get(self.at).copied()
    }

    fn sum(&mut self) -> Option<f64> {
        let first = self.product()?;
        let mut total = if first.1 { first.0 / 100. } else { first.0 };
        while let Some(op @ (b'+' | b'-')) = self.peek() {
            self.at += 1;
            let (v, percent) = self.product()?;
            let v = if percent { total * v / 100. } else { v };
            total += if op == b'+' { v } else { -v };
        }
        Some(total)
    }

    fn product(&mut self) -> Option<Value> {
        let (mut total, mut percent) = self.unary()?;
        while let Some(op @ (b'*' | b'/')) = self.peek() {
            self.at += 1;
            let (v, p) = self.unary()?;
            if percent {
                (total, percent) = (total / 100., false);
            }
            let v = if p { v / 100. } else { v };
            if op == b'/' && v == 0. {
                return None;
            }
            total = if op == b'*' { total * v } else { total / v };
        }
        Some((total, percent))
    }

    fn unary(&mut self) -> Option<Value> {
        if self.peek()? == b'-' {
            self.at += 1;
            let (v, p) = self.unary()?;
            return Some((-v, p));
        }
        self.power()
    }

    fn power(&mut self) -> Option<Value> {
        let mut base = self.atom()?;
        if self.peek() == Some(b'^') {
            self.at += 1;
            base = base.powf(self.unary()?.0);
        }
        let percent = self.peek() == Some(b'%');
        if percent {
            self.at += 1;
        }
        Some((base, percent))
    }

    fn atom(&mut self) -> Option<f64> {
        if self.peek()? == b'(' {
            self.at += 1;
            let v = self.sum()?;
            // A bracket left open at the end is closed for you.
            match self.peek() {
                Some(b')') => self.at += 1,
                None => {}
                Some(_) => return None,
            }
            return Some(v);
        }
        let start = self.at;
        while self.s.get(self.at).is_some_and(|c| c.is_ascii_digit() || *c == b'.') {
            self.at += 1;
        }
        std::str::from_utf8(&self.s[start..self.at]).ok()?.parse().ok()
    }
}

/// The result of `text`, or `None` while it is not a whole sum.
pub fn solve(text: &str) -> Option<f64> {
    solve_in(text, romanian())
}

/// The comma starts the decimals in Romanian, and only parts the thousands in English.
fn solve_in(text: &str, ro: bool) -> Option<f64> {
    let plain = text.replace(',', if ro { "." } else { "" }).replace(['×', 'x', 'X'], "*").replace(['÷', ':'], "/").replace('−', "-");
    let mut p = Parser { s: plain.as_bytes(), at: 0 };
    let v = p.sum()?;
    (p.peek().is_none() && v.is_finite()).then_some(v)
}

/// A number as people write it: 1.234,5 in Romanian, 1,234.5 in English.
pub fn show(v: f64) -> String {
    show_in(v, romanian())
}

fn show_in(v: f64, ro: bool) -> String {
    let (thousands, decimals) = if ro { ('.', ',') } else { (',', '.') };
    if v.abs() >= 1e15 {
        return format!("{v:e}").replace('.', &decimals.to_string());
    }
    let s = format!("{:.8}", v.abs());
    let (whole, part) = s.split_once('.').unwrap_or((&s, ""));
    let part = part.trim_end_matches('0');
    let mut out = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(thousands);
        }
        out.push(c);
    }
    if !part.is_empty() {
        out.push(decimals);
        out.push_str(part);
    }
    if v < 0. && out != "0" { format!("-{out}") } else { out }
}

/// The result as it goes back into the box: no thousands apart, so it can be used in the next sum.
pub fn plain(v: f64) -> String {
    plain_in(v, romanian())
}
fn plain_in(v: f64, ro: bool) -> String {
    show_in(v, ro).replace(if ro { '.' } else { ',' }, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums() {
        for (s, v) in [
            ("2+2*2", 6.),
            ("(2+2)*2", 8.),
            ("7160/12", 7160. / 12.),
            ("200 + 19%", 238.),
            ("200 - 10%", 180.),
            ("50% * 80", 40.),
            ("80 × 50%", 40.),
            ("19%", 0.19),
            ("-3^2", -9.),
            ("2^-1", 0.5),
            ("1,5+1.5", 3.),
            ("(1+2", 3.),
            ("10-2-3", 5.),
        ] {
            let got = solve_in(s, true).unwrap_or(f64::NAN);
            assert!((got - v).abs() < 1e-9, "{s} = {got}, not {v}");
        }
        for s in ["", "2+", "1/0", "abc", "2)", "1.2.3"] {
            assert_eq!(solve(s), None, "{s}");
        }
    }

    #[test]
    fn shown_as_people_write() {
        assert_eq!((show_in(1234567.5, true), show_in(1234567.5, false)), ("1.234.567,5".into(), "1,234,567.5".into()));
        assert_eq!((show_in(-0.1 - 0.2, true), show_in(-0.1 - 0.2, false)), ("-0,3".into(), "-0.3".into()));
        assert_eq!(show(238.), "238");
        assert_eq!((plain_in(1234.5, true), plain_in(1234.5, false)), ("1234,5".into(), "1234.5".into()));
        assert_eq!(solve(&plain(1234567.25)), Some(1234567.25));
        assert_eq!(solve_in("1,234.5 + 1", false), Some(1235.5));
    }
}

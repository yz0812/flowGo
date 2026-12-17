//! Bounded arithmetic grammar. Never evaluates source code.
//!
//! expr   := term (('+'|'-') term)*
//! term   := unary (('*'|'/'|'%') unary | <implicit> unary)*
//! unary  := ('-'|'+') unary | power
//! power  := primary ('^' unary)?
//! primary:= number | ident '(' args ')' | ident | '(' expr ')'

pub const MAX_LEN: usize = 512;
const MAX_DEPTH: u8 = 32;
const MAX_TOKENS: usize = 256;

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Op(char),
    Open,
    Close,
    Comma,
}

pub struct Eval {
    pub value: f64,
    /// Binary operators and function calls. Zero means the input was only a number.
    pub operations: usize,
}

fn normalize(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '×' | '✕' | '·' => '*',
            '÷' => '/',
            '（' => '(',
            '）' => ')',
            '，' => ',',
            '－' | '−' => '-',
            '＋' => '+',
            _ => c,
        })
        .collect::<String>()
        .replace("**", "^")
}

fn lex(s: &str) -> Option<Vec<Tok>> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut out = vec![];
    // true for a function-call parenthesis
    let mut parens: Vec<bool> = vec![];
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if out.len() > MAX_TOKENS {
            return None;
        }
        if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit)) {
            let radix = match (c, b.get(i + 1).map(u8::to_ascii_lowercase)) {
                (b'0', Some(b'x')) => 16,
                (b'0', Some(b'b')) => 2,
                (b'0', Some(b'o')) => 8,
                _ => 10,
            };
            if radix != 10 {
                let start = i + 2;
                let end = start + b[start..].iter().take_while(|d| d.is_ascii_hexdigit()).count();
                let v = u64::from_str_radix(std::str::from_utf8(&b[start..end]).ok()?, radix).ok()?;
                out.push(Tok::Num(v as f64));
                i = end;
                continue;
            }
            let mut text = String::new();
            let start = i;
            while i < b.len() && b[i].is_ascii_digit() {
                text.push(b[i] as char);
                i += 1;
            }
            // Thousands separators: 1,234,567 outside function arguments only.
            if !parens.contains(&true) && i - start <= 3 {
                while b.get(i) == Some(&b',')
                    && b.len() >= i + 4
                    && b[i + 1..i + 4].iter().all(u8::is_ascii_digit)
                    && !b.get(i + 4).is_some_and(u8::is_ascii_digit)
                {
                    text.push_str(std::str::from_utf8(&b[i + 1..i + 4]).ok()?);
                    i += 4;
                }
            }
            if b.get(i) == Some(&b'.') {
                text.push('.');
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    text.push(b[i] as char);
                    i += 1;
                }
            }
            if matches!(b.get(i), Some(b'e' | b'E')) {
                let sign = matches!(b.get(i + 1), Some(b'+' | b'-')) as usize;
                if b.get(i + 1 + sign).is_some_and(u8::is_ascii_digit) {
                    text.push('e');
                    if sign == 1 {
                        text.push(b[i + 1] as char);
                    }
                    i += 1 + sign;
                    while i < b.len() && b[i].is_ascii_digit() {
                        text.push(b[i] as char);
                        i += 1;
                    }
                }
            }
            out.push(Tok::Num(text.parse().ok()?));
            continue;
        }
        if c.is_ascii_alphabetic() {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Tok::Ident(s[start..i].to_ascii_lowercase()));
            continue;
        }
        match c {
            b'+' | b'-' | b'*' | b'/' | b'%' | b'^' => out.push(Tok::Op(c as char)),
            b'(' => {
                parens.push(matches!(out.last(), Some(Tok::Ident(_))));
                out.push(Tok::Open)
            }
            b')' => {
                parens.pop()?;
                out.push(Tok::Close)
            }
            b',' => out.push(Tok::Comma),
            _ => return None,
        }
        i += 1;
    }
    Some(out)
}

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    ops: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        self.pos += 1;
        t
    }
    fn expr(&mut self, d: u8) -> Option<f64> {
        if d > MAX_DEPTH {
            return None;
        }
        let mut v = self.term(d + 1)?;
        while let Some(Tok::Op(op @ ('+' | '-'))) = self.peek().cloned() {
            self.pos += 1;
            let r = self.term(d + 1)?;
            self.ops += 1;
            v = if op == '+' { v + r } else { v - r };
        }
        v.is_finite().then_some(v)
    }
    fn term(&mut self, d: u8) -> Option<f64> {
        if d > MAX_DEPTH {
            return None;
        }
        let mut v = self.unary(d + 1)?;
        loop {
            match self.peek() {
                Some(Tok::Op(op @ ('*' | '/' | '%'))) => {
                    let op = *op;
                    self.pos += 1;
                    let r = self.unary(d + 1)?;
                    self.ops += 1;
                    v = match op {
                        '*' => v * r,
                        '/' if r == 0.0 => return None,
                        '/' => v / r,
                        _ if r == 0.0 => return None,
                        _ => v % r,
                    };
                }
                // Implicit multiplication: 2(3+4), 2pi, (1+2)(3+4), 2 sqrt(4)
                Some(Tok::Open | Tok::Ident(_)) => {
                    let r = self.unary(d + 1)?;
                    self.ops += 1;
                    v *= r;
                }
                _ => break,
            }
            if !v.is_finite() {
                return None;
            }
        }
        Some(v)
    }
    fn unary(&mut self, d: u8) -> Option<f64> {
        if d > MAX_DEPTH {
            return None;
        }
        match self.peek() {
            Some(Tok::Op('-')) => {
                self.pos += 1;
                Some(-self.unary(d + 1)?)
            }
            Some(Tok::Op('+')) => {
                self.pos += 1;
                self.unary(d + 1)
            }
            _ => self.power(d + 1),
        }
    }
    fn power(&mut self, d: u8) -> Option<f64> {
        let base = self.primary(d + 1)?;
        if let Some(Tok::Op('^')) = self.peek() {
            self.pos += 1;
            let e = self.unary(d + 1)?;
            self.ops += 1;
            let v = base.powf(e);
            return v.is_finite().then_some(v);
        }
        Some(base)
    }
    fn primary(&mut self, d: u8) -> Option<f64> {
        if d > MAX_DEPTH {
            return None;
        }
        match self.next()? {
            Tok::Num(n) => Some(n),
            Tok::Open => {
                let v = self.expr(d + 1)?;
                (self.next()? == Tok::Close).then_some(v)
            }
            Tok::Ident(name) => {
                if self.peek() != Some(&Tok::Open) {
                    return match name.as_str() {
                        "pi" | "π" => Some(std::f64::consts::PI),
                        "e" => Some(std::f64::consts::E),
                        "tau" => Some(std::f64::consts::TAU),
                        _ => None,
                    };
                }
                self.pos += 1;
                let mut args = vec![];
                if self.peek() != Some(&Tok::Close) {
                    loop {
                        args.push(self.expr(d + 1)?);
                        match self.next()? {
                            Tok::Comma if args.len() < 16 => continue,
                            Tok::Close => break,
                            _ => return None,
                        }
                    }
                } else {
                    self.pos += 1;
                }
                self.ops += 1;
                call(&name, &args)
            }
            _ => None,
        }
    }
}

fn call(name: &str, a: &[f64]) -> Option<f64> {
    let one = || (a.len() == 1).then(|| a[0]);
    let v = match name {
        "sqrt" => one().filter(|x| *x >= 0.0)?.sqrt(),
        "cbrt" => one()?.cbrt(),
        "abs" => one()?.abs(),
        "round" => one()?.round(),
        "floor" => one()?.floor(),
        "ceil" => one()?.ceil(),
        "trunc" => one()?.trunc(),
        "exp" => one()?.exp(),
        "ln" => one().filter(|x| *x > 0.0)?.ln(),
        "log2" => one().filter(|x| *x > 0.0)?.log2(),
        "log10" => one().filter(|x| *x > 0.0)?.log10(),
        "log" => match a {
            [x] if *x > 0.0 => x.log10(),
            [x, base] if *x > 0.0 && *base > 0.0 && *base != 1.0 => x.log(*base),
            _ => return None,
        },
        "sin" => one()?.sin(),
        "cos" => one()?.cos(),
        "tan" => one()?.tan(),
        "asin" => one().filter(|x| x.abs() <= 1.0)?.asin(),
        "acos" => one().filter(|x| x.abs() <= 1.0)?.acos(),
        "atan" => one()?.atan(),
        "pow" => match a {
            [x, y] => x.powf(*y),
            _ => return None,
        },
        "min" if !a.is_empty() => a.iter().copied().fold(f64::INFINITY, f64::min),
        "max" if !a.is_empty() => a.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        _ => return None,
    };
    v.is_finite().then_some(v)
}

pub fn eval(input: &str) -> Option<Eval> {
    if input.len() > MAX_LEN {
        return None;
    }
    let toks = lex(&normalize(input))?;
    if toks.is_empty() {
        return None;
    }
    let mut p = Parser { toks, pos: 0, ops: 0 };
    let value = p.expr(0)?;
    (p.pos == p.toks.len()).then_some(Eval {
        value: if value == 0.0 { 0.0 } else { value },
        operations: p.ops,
    })
}

/// Plain result text, suitable for copying.
pub fn format(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    if v.abs() >= 1e15 || v.abs() < 1e-9 {
        return format!("{v:e}");
    }
    let s = format!("{v:.12}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    // Remove floating noise such as 0.30000000000000004 → 0.3
    let rounded: f64 = format!("{v:.10}").parse().unwrap_or(v);
    let r = format!("{rounded:.10}");
    let r = r.trim_end_matches('0').trim_end_matches('.');
    if r.len() < s.len() { r.into() } else { s.into() }
}

/// 1234567.5 → 1,234,567.5
pub fn grouped(text: &str) -> String {
    let (sign, rest) = text.strip_prefix('-').map_or(("", text), |r| ("-", r));
    if rest.contains('e') {
        return text.into();
    }
    let (int, frac) = rest.split_once('.').map_or((rest, None), |(a, b)| (a, Some(b)));
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    match frac {
        Some(f) => format!("{sign}{out}.{f}"),
        None => format!("{sign}{out}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn v(s: &str) -> Option<f64> {
        eval(s).map(|e| e.value)
    }
    #[test]
    fn arithmetic_functions_and_notation() {
        assert_eq!(v("1+2*3"), Some(7.0));
        assert_eq!(v("-2 + 3*(4 + 5)"), Some(25.0));
        assert_eq!(v("2(3+4)"), Some(14.0));
        assert_eq!(v("(1+2)(3+4)"), Some(21.0));
        assert_eq!(v("2^10"), Some(1024.0));
        assert_eq!(v("2^3^2"), Some(512.0));
        assert_eq!(v("-2^2"), Some(-4.0));
        assert_eq!(v("sqrt(16)+0x10"), Some(20.0));
        assert_eq!(v("0b1010 + 0o7"), Some(17.0));
        assert_eq!(v("1,000*3"), Some(3000.0));
        assert_eq!(v("max(1,2,3) + min(4, 5)"), Some(7.0));
        assert_eq!(v("10 % 3"), Some(1.0));
        assert_eq!(v("1.5e3 / 3"), Some(500.0));
        assert_eq!(v("2pi"), Some(std::f64::consts::TAU));
        assert_eq!(v("3×4÷2"), Some(6.0));
        assert_eq!(v("log(100)"), Some(2.0));
        assert_eq!(v("log(8, 2)"), Some(3.0));
        assert_eq!(eval("42").unwrap().operations, 0);
        assert_eq!(eval("-42").unwrap().operations, 0);
    }
    #[test]
    fn rejects_invalid_and_unbounded_input() {
        for s in [
            "1/0", "(1+2", "2 3", "()", "1+", "1exec()", "foo(1)", "sqrt(-1)", "1 % 0", "a=b",
            "1,2", "10^400",
        ] {
            assert!(eval(s).is_none(), "{s}");
        }
        assert!(eval(&"(".repeat(40).to_string()).is_none());
        assert!(eval(&format!("{}1{}", "(".repeat(40), ")".repeat(40))).is_none());
        assert!(eval(&"1+".repeat(300)).is_none());
    }
    #[test]
    fn formatting() {
        assert_eq!(format(0.1 + 0.2), "0.3");
        assert_eq!(format(7.0), "7");
        assert_eq!(format(1.0 / 3.0), "0.3333333333");
        assert_eq!(format(1e20), "1e20");
        assert_eq!(grouped("1234567.25"), "1,234,567.25");
        assert_eq!(grouped("-1234"), "-1,234");
        assert_eq!(grouped("123"), "123");
    }
}

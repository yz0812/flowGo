//! Small bounded arithmetic grammar. Never evaluates source code.
pub fn eval(s: &str) -> Option<f64> {
    if s.len() > 512 {
        return None;
    }
    let mut p = Parser(s.trim_start());
    let n = p.expr(0, 0)?;
    (p.0.trim().is_empty() && n.is_finite()).then_some(n)
}

struct Parser<'a>(&'a str);
impl Parser<'_> {
    fn expr(&mut self, min: u8, depth: u8) -> Option<f64> {
        if depth > 32 {
            return None;
        }
        self.0 = self.0.trim_start();
        let mut n = if let Some(t) = self.0.strip_prefix('(') {
            self.0 = t;
            let v = self.expr(0, depth + 1)?;
            self.0 = self.0.trim_start().strip_prefix(')')?;
            v
        } else if let Some(t) = self.0.strip_prefix('-') {
            self.0 = t;
            -self.expr(3, depth + 1)?
        } else {
            let end = self
                .0
                .bytes()
                .take_while(|b| b.is_ascii_digit() || *b == b'.')
                .count();
            let v = self.0[..end].parse::<f64>().ok()?;
            self.0 = &self.0[end..];
            v
        };
        loop {
            self.0 = self.0.trim_start();
            let Some(&op) = self.0.as_bytes().first() else {
                break;
            };
            let prio = match op {
                b'+' | b'-' => 1,
                b'*' | b'/' => 2,
                _ => break,
            };
            if prio < min {
                break;
            }
            self.0 = &self.0[1..];
            let b = self.expr(prio + 1, depth + 1)?;
            n = match op {
                b'+' => n + b,
                b'-' => n - b,
                b'*' => n * b,
                _ => n / b,
            };
            if !n.is_finite() {
                return None;
            }
        }
        Some(n)
    }
}

#[test]
fn correct_or_rejected() {
    assert_eq!(eval("-2 + 3*(4 + 5)"), Some(25.));
    for s in ["1/0", "(1+2", "2 3", "()", "1+", "1exec()"] {
        assert_eq!(eval(s), None);
    }
}

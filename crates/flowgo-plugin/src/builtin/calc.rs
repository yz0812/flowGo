use crate::{Context, Item, ItemAction, Manifest, Plugin, Query, math};
use regex::Regex;

pub struct Calculator {
    manifest: Manifest,
    date_like: Regex,
}
impl Calculator {
    pub fn new() -> Self {
        Self {
            manifest: Manifest::builtin(
                super::CALCULATOR,
                "计算器",
                "直接输入算式：+ - * / % ^、括号、sqrt/abs/round/log/sin 等函数，0x/0b/0o 进制与千分位",
                &[("calc", "以 = 开头强制计算", &[])],
            ),
            // Dates, phone numbers and IDs look like subtraction. Leave them to other plugins.
            date_like: Regex::new(r"^\d{4}[-/.]\d{1,2}[-/.]\d{1,2}|^\d+(-\d+){2,}$|^\d{1,3}(\.\d{1,3}){2,}$")
                .unwrap(),
        }
    }
    fn item(&self, input: &str, forced: bool, cx: &Context) -> Option<Item> {
        if !forced && self.date_like.is_match(input) {
            return None;
        }
        let e = math::eval(input)?;
        if e.operations == 0 && !forced {
            return None;
        }
        let text = math::format(e.value);
        let mut sub = vec![format!("= {}", math::grouped(&text))];
        if e.value.fract() == 0.0 && e.value >= 0.0 && e.value < 9_007_199_254_740_992.0 {
            let n = e.value as u64;
            sub.push(format!("0x{n:X}"));
            if n < 1 << 32 {
                sub.push(format!("0b{n:b}"));
            }
        }
        sub.push(cx.l("回车复制", "Enter to copy").into());
        Some(Item::new(text.clone(), sub.join(" · "), ItemAction::copy(text)).icon("calculator").score(100))
    }
}
impl Plugin for Calculator {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    fn query(&self, q: &Query, cx: &Context) -> Vec<Item> {
        self.item(&q.text, true, cx).into_iter().collect()
    }
    fn direct(&self, input: &str, cx: &Context) -> Vec<Item> {
        if let Some(expr) = input.strip_prefix('=') {
            return self.item(expr.trim(), true, cx).into_iter().collect();
        }
        // Cheap pre-filter: an operator, parenthesis or a letter (function / constant).
        if !input.contains(['+', '-', '*', '/', '%', '^', '(', '×', '÷', '（']) {
            return vec![];
        }
        self.item(input, false, cx).into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::Preferences;
    #[test]
    fn triggers_only_on_expressions() {
        let p = Preferences::default();
        let cx = Context { prefs: &p, english: false };
        let c = Calculator::new();
        assert_eq!(c.direct("1+2*3", &cx)[0].title, "7");
        assert_eq!(c.direct("sqrt(2)", &cx)[0].title, "1.4142135624");
        assert!(c.direct("=42", &cx)[0].subtitle.contains("0x2A"));
        for s in ["42", "-5", "2024-01-01", "138-1234-5678", "192.168.1.1", "c++", "notepad", "1.2.3"] {
            assert!(c.direct(s, &cx).is_empty(), "{s}");
        }
    }
}

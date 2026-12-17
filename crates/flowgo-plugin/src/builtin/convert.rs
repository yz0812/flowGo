use crate::{Context, Item, ItemAction, Manifest, Plugin, Query};
use flowgo_tools::Tool;
use regex::Regex;

pub struct Convert {
    manifest: Manifest,
    base: Regex,
}
impl Convert {
    pub fn new() -> Self {
        Self {
            manifest: Manifest::builtin(
                super::CONVERT,
                "转换与编码",
                "直接识别单位（12 km to m）、进制（255 to hex）、颜色、JSON、URL 与 Base64；b64/url/json 关键字编码",
                &[
                    ("b64", "Base64 编码", &["b64", "base64"]),
                    ("url", "URL 编码", &["url", "urlencode"]),
                    ("json", "JSON 格式化", &["json"]),
                ],
            ),
            base: Regex::new(
                r"(?i)^(0x[0-9a-f]+|0b[01]+|0o[0-7]+|\d+)\s*(?:to|in|转|->)\s*(hex|bin|oct|dec|十六进制|二进制|八进制|十进制)$",
            )
            .unwrap(),
        }
    }
    fn enabled(cx: &Context) -> bool {
        cx.prefs.modules.tools && cx.prefs.modules.suggestions
    }
    fn base(&self, input: &str, cx: &Context) -> Option<Item> {
        let c = self.base.captures(input.trim())?;
        let n = c[1].to_ascii_lowercase();
        let value = if let Some(h) = n.strip_prefix("0x") {
            u64::from_str_radix(h, 16)
        } else if let Some(b) = n.strip_prefix("0b") {
            u64::from_str_radix(b, 2)
        } else if let Some(o) = n.strip_prefix("0o") {
            u64::from_str_radix(o, 8)
        } else {
            n.parse()
        }
        .ok()?;
        let target = c[2].to_lowercase();
        let (text, label) = match target.as_str() {
            "hex" | "十六进制" => (format!("0x{value:X}"), cx.l("十六进制", "Hexadecimal")),
            "bin" | "二进制" => (format!("0b{value:b}"), cx.l("二进制", "Binary")),
            "oct" | "八进制" => (format!("0o{value:o}"), cx.l("八进制", "Octal")),
            _ => (value.to_string(), cx.l("十进制", "Decimal")),
        };
        Some(Item::new(text.clone(), label, ItemAction::copy(text)).icon("calculator").score(95))
    }
}
impl Plugin for Convert {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    fn query(&self, q: &Query, cx: &Context) -> Vec<Item> {
        if q.text.is_empty() || !cx.prefs.modules.tools {
            return vec![];
        }
        let (tool, ops): (Tool, &[(usize, &str)]) = match q.feature.as_str() {
            "b64" => (Tool::Base64, &[(0, "Base64 编码"), (1, "Base64 解码")]),
            "url" => (Tool::Url, &[(0, "URL 编码"), (1, "URL 解码")]),
            "json" => (Tool::Json, &[(0, "格式化"), (1, "压缩"), (2, "转义"), (3, "反转义")]),
            _ => return vec![],
        };
        ops.iter()
            .filter_map(|(op, label)| {
                let text = tool.convert(&q.text, *op).ok()?.text;
                let title = text.split_whitespace().collect::<Vec<_>>().join(" ");
                Some(Item::new(title, *label, ItemAction::copy(text)).icon("pen").score(80))
            })
            .collect()
    }
    fn direct(&self, input: &str, cx: &Context) -> Vec<Item> {
        if !Self::enabled(cx) || input.contains("://") {
            return vec![];
        }
        if let Some(item) = self.base(input, cx) {
            return vec![item];
        }
        let Some(s) = flowgo_tools::suggest(input) else {
            return vec![];
        };
        // Timestamps belong to the time plugin.
        if s.tool == Tool::Time {
            return vec![];
        }
        let title = s.result.split_whitespace().collect::<Vec<_>>().join(" ");
        vec![Item::new(title, s.hint, ItemAction::copy(s.result)).icon("calculator").score(90)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::Preferences;
    #[test]
    fn bases_units_and_codecs() {
        let mut p = Preferences::default();
        let c = Convert::new();
        let cx = Context { prefs: &p, english: false };
        assert_eq!(c.direct("255 to hex", &cx)[0].title, "0xFF");
        assert_eq!(c.direct("0xff to dec", &cx)[0].title, "255");
        assert_eq!(c.direct("10 转 二进制", &cx)[0].title, "0b1010");
        assert!(!c.direct("12 km to m", &cx).is_empty());
        assert!(c.direct("1700000000", &cx).is_empty());
        let q = Query { feature: "b64".into(), keyword: "b64".into(), text: "hello".into(), mode: crate::Mode::Keyword };
        assert_eq!(c.query(&q, &cx)[0].title, "aGVsbG8=");
        p.modules.suggestions = false;
        let cx = Context { prefs: &p, english: false };
        assert!(c.direct("255 to hex", &cx).is_empty());
    }
}

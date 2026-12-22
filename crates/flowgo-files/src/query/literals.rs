//! Text that a regular expression cannot match without.
use crate::disk::scan::MAX_NEEDLES;
use regex_syntax::hir::{Hir, HirKind, literal::Extractor};

/// Adjacent parts that are joined into one piece of text. Letters that ignore
/// case are a part each.
const JOINED: usize = 8;
/// Bounds the work for long, pasted patterns.
const STARTS: usize = 64;

/// Lists of texts in ASCII lower case. Every match contains at least one text
/// of each list, given that `ſ` counts as `s` and the Kelvin sign as `k`.
pub(super) fn required(pattern: &str) -> Vec<Vec<String>> {
    // The defaults are those of `RegexBuilder`.
    let Ok(parsed) = regex_syntax::parse(pattern) else {
        return Vec::new();
    };
    let mut hir = &parsed;
    while let HirKind::Capture(group) = hir.kind() {
        hir = &group.sub;
    }
    let parts = match hir.kind() {
        HirKind::Concat(parts) => parts.as_slice(),
        _ => std::slice::from_ref(hir),
    };
    let mut found: Vec<Vec<String>> = Vec::new();
    for start in 0..parts.len().min(STARTS) {
        // What these parts match is inside of what the whole matches, and it
        // begins with one of the literals.
        let joined = &parts[start..parts.len().min(start + JOINED)];
        let Some(texts) = beginnings(&Hir::concat(joined.to_vec())) else {
            continue;
        };
        // "onfig" says nothing new after "config".
        let implied = found.iter().any(|known| {
            known
                .iter()
                .all(|k| texts.iter().any(|text| k.contains(text.as_str())))
        });
        if !implied {
            found.push(texts);
        }
    }
    found
}

fn beginnings(hir: &Hir) -> Option<Vec<String>> {
    let seq = Extractor::new().extract(hir);
    let mut texts = Vec::new();
    for literal in seq.literals()? {
        // The length limit can cut a character in two.
        let bytes = literal.as_bytes();
        let text = std::str::from_utf8(bytes)
            .or_else(|e| std::str::from_utf8(&bytes[..e.valid_up_to()]))
            .ok()?
            .replace('ſ', "s")
            .replace('\u{212a}', "k")
            .to_ascii_lowercase();
        if text.is_empty() {
            return None;
        }
        if !texts.contains(&text) {
            texts.push(text);
        }
    }
    (1..=MAX_NEEDLES).contains(&texts.len()).then_some(texts)
}

#[cfg(test)]
mod tests {
    use super::required;

    #[test]
    fn finds_the_text_around_what_varies() {
        for (pattern, expected) in [
            ("^main$", &[&["main"][..]][..]),
            (r"\.dll$", &[&[".dll"]]),
            (r"^lib.*\.DLL$", &[&["lib"], &[".dll"]]),
            (r"(lib|bin)-\d+\.log", &[&["lib-", "bin-"], &[".log"]]),
            (r"(?i)config\d", &[&["config"]]),
            ("(?i)skin", &[&["skin"]]),
            ("ſK", &[&["sk"]]),
            ("colou?r", &[&["colour", "color"]]),
            ("(?:ab){2,}", &[&["abab"]]),
            ("((a|b)报告)", &[&["a报告", "b报告"]]),
            ("É|main", &[&["É", "main"]]),
            // Nothing that every match contains, or too many choices.
            ("", &[]),
            ("a*", &[]),
            ("main|", &[]),
            ("[a-z]+", &[]),
            ("a|b|c|d|e", &[]),
            ("^$", &[]),
            ("[", &[]),
        ] {
            assert_eq!(required(pattern), expected, "{pattern}");
        }
        // Longer than the literals can get, with a character on the edge.
        for lead in 97..=100 {
            let pattern = format!("{}报告", "x".repeat(lead));
            let found = required(&pattern);
            assert!(pattern.contains(&found[0][0]), "{lead} {found:?}");
        }
        assert!(!required(&"[a-z]main.".repeat(400)).is_empty());
    }

    #[test]
    fn every_match_contains_a_text_of_each_list() {
        let names = [
            "main.rs",
            "MAIN.RS",
            "domain.Rs",
            "ma\u{17f}k",
            "S\u{212a}IN",
            "skin",
            "ſkin.txt",
            "É.rs",
            "é.rs",
            "İma",
            "报告 main.docx",
            "a.b",
            "aab",
            "abab",
            "k",
            "s",
            "ＭＡＩＮ",
            "color",
            "Colour",
            "lib-12.log",
            "x\ny",
        ];
        let parts = [
            "main",
            "(?i:main)",
            "(?i:SKIN)",
            "(?-i:S)",
            "[sſ]",
            "(?i:k)",
            ".",
            ".*",
            ".+?",
            "a*",
            "(a|ab)",
            "(?:b|)",
            r"\.",
            "[^a]",
            r"\w",
            r"\b",
            "^",
            "$",
            "(?i:é)",
            "报告",
            "[a-c]{2}",
            "(ma|sk)i?n",
        ];
        let mut matches = 0;
        for a in parts {
            for b in parts {
                for c in ["", "in", r"\.(rs|txt)$", "(?i:N)"] {
                    for pattern in [format!("{a}{b}{c}"), format!("(?:{a}{c})|{b}")] {
                        let Ok(regex) = regex::Regex::new(&pattern) else {
                            continue;
                        };
                        let lists = required(&pattern);
                        for name in names.iter().filter(|name| regex.is_match(name)) {
                            matches += 1;
                            let folded = name
                                .replace('ſ', "s")
                                .replace('\u{212a}', "k")
                                .to_ascii_lowercase();
                            for list in &lists {
                                assert!(
                                    list.iter().any(|text| folded.contains(text.as_str())),
                                    "{pattern} matches {name} without {list:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
        assert!(matches > 1000);
    }
}

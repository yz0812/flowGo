//! Preferences for ordinary launcher queries. Explicit scopes use independent routes.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MatchMode {
    #[default]
    Strict,
    Relaxed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowScope {
    #[default]
    Included,
    CurrentUser,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchOptions {
    pub match_mode: MatchMode,
    pub files: bool,
    pub grouped: bool,
    pub smart_ranking: bool,
    pub windows: bool,
    pub window_scope: WindowScope,
}
impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            match_mode: MatchMode::Strict,
            files: true,
            grouped: true,
            smart_ranking: true,
            windows: false,
            window_scope: WindowScope::Included,
        }
    }
}
impl SearchOptions {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

use crate::{Preferences, index::Request};

/// Desktop-only modules. More sensitive sources require their own explicit grants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Modules {
    pub tools: bool,
    pub suggestions: bool,
}
impl Default for Modules {
    fn default() -> Self {
        Self {
            tools: true,
            suggestions: true,
        }
    }
}
impl Modules {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Route<'a> {
    Catalog,
    /// Explicit desktop path. Never send it to the index or mixed search.
    Path(&'a str),
    File(Request),
    Windows(&'a str),
    Bookmarks(&'a str),
    Tabs(&'a str),
    Clipboard(&'a str),
    Mixed(&'a str),
}

/// Recognize intent only. Expansion and disk access belong to the desktop worker.
/// Reserve UNC and device namespaces for direct-path validation. A single
/// leading separator before a name anchors a component in an indexed path.
pub fn path_input(text: &str) -> bool {
    let text = text.trim_start().trim_matches('"');
    matches!(text.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic())
        || text == r"\"
        || matches!(text.as_bytes(), [b'\\' | b'/', b'\\' | b'/', ..])
        || text.starts_with(r"\??\")
        || text.starts_with('%')
        || text == "~"
        || text.starts_with("~/")
        || text.starts_with(r"~\")
        || text
            .get(..6)
            .is_some_and(|s| s.eq_ignore_ascii_case("shell:"))
}

/// `25*25`, `(1+2)*3`, `2^10`: arithmetic, not a wildcard file pattern. The term must start
/// and end with a digit or parenthesis, so `*.rs`, `2024*` and `*2024` stay file searches.
fn arithmetic(term: &str) -> bool {
    let edge = |c: char| c.is_ascii_digit() || matches!(c, '(' | ')' | '（' | '）');
    term.starts_with(edge)
        && term.ends_with(edge)
        && term.contains(['+', '-', '*', '/', '%', '^', '×', '÷'])
        && term.chars().all(|c| {
            c.is_ascii_digit()
                || c.is_whitespace()
                || matches!(c, '+' | '-' | '*' | '/' | '%' | '^' | '.' | ',' | '(' | ')' | '×' | '÷' | '（' | '）')
        })
}

pub fn route<'a>(input: &'a str, prefs: &Preferences) -> Route<'a> {
    let text = input.trim_start();
    if let Some(request) = Request::shortcut(text) {
        return Route::File(request);
    }
    if path_input(text) {
        return Route::Path(text);
    }
    if text.is_empty()
        || text.starts_with(['=', '?', '>', ':', '{', '['])
        || prefs.parameter_input(text).is_some()
    {
        return Route::Catalog;
    }
    if let Some((prefix, rest)) = text.split_once(' ') {
        match prefix.to_ascii_lowercase().as_str() {
            "w" => return Route::Windows(rest.trim()),
            "bm" => return Route::Bookmarks(rest.trim()),
            "clip" => return Route::Clipboard(rest.trim()),
            "tab" => return Route::Tabs(rest.trim()),
            "app" | "set" | "s" | "p" | "wf" => return Route::Catalog,
            _ => {}
        }
    }
    let term = text.trim_end();
    if text.contains(" -- ")
        || term.ends_with(" --")
        || term.contains("://")
        || term.eq_ignore_ascii_case("gh")
        || term.len() > 4096
    {
        return Route::Catalog;
    }
    let alias = prefs.aliases.contains_key(&term.to_lowercase());
    if arithmetic(term) {
        return Route::Catalog;
    }
    // Preserve the leading separator: "foo\bar" also matches "myfoo\bar",
    // whereas "\foo\bar" must start at a directory boundary.
    let fragment = term.contains(['\\', '/']) && term != "/" && !term.contains(':');
    if !alias
        && (fragment
            || term.contains(['*', '?'])
            || term.split_whitespace().any(|word| {
                word.split_once(':').is_some_and(|(name, _)| {
                    matches!(
                        name.to_ascii_lowercase().as_str(),
                        "ext"
                            | "size"
                            | "dm"
                            | "dc"
                            | "file"
                            | "folder"
                            | "pic"
                            | "audio"
                            | "video"
                            | "doc"
                            | "zip"
                            | "exe"
                            | "py"
                            | "pysx"
                            | "path"
                            | "case"
                            | "ww"
                            | "wfn"
                            | "regex"
                            | "content"
                            | "ansicontent"
                            | "utf8content"
                    )
                })
            }))
    {
        return Route::File(Request {
            input: term.into(),
            limit: 8,
            ..Default::default()
        });
    }
    if term.contains([':', '\\', '/', '"']) || term.starts_with('@') {
        return Route::Catalog;
    }
    Route::Mixed(term)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Group {
    pub start: usize,
    pub count: usize,
    pub label: &'static str,
}

/// Fold full-width ASCII only for matching, never for routing or execution.
pub fn normalize(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(ch as u32 - 0xfee0).unwrap(),
            '\u{3000}' => ' ',
            other => other,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_modes_cannot_receive_unrelated_results() {
        let p = Preferences::default();
        for q in [
            "",
            "  ",
            "? 搜索",
            "=1+2",
            "app demo",
            "set x",
            r#"{"pattern":"*.log?"}"#,
            r#"["?"]"#,
            "https://example.invalid/file?x",
            "gh sample",
            "p demo",
            "wf flow",
            "demo -- extra",
            "gh code",
            ">cmd",
            ":demo",
            "s 系统",
            "25*25",
            "12/3",
            "https://example.invalid/a/b",
            "(1+2)*3",
            "2 * 3.5",
            "1,000*3",
        ] {
            assert_eq!(route(q, &p), Route::Catalog, "{q}");
        }
        for q in [
            "f note",
            "d work",
            "es ",
            "@missing xx",
            "ext:rs",
            "a size:>2mb",
            "content:abc",
            "*.log",
            "2024*",
            "*2024",
            "report*2024",
        ] {
            assert!(matches!(route(q, &p), Route::File(_)), "{q}");
        }
        assert_eq!(route("W  note", &p), Route::Windows("note"));
        assert_eq!(route("w ", &p), Route::Windows(""));
        assert_eq!(route(" BM  *.note", &p), Route::Bookmarks("*.note"));
        assert_eq!(route("bm ", &p), Route::Bookmarks(""));
        assert_eq!(route("TAB  x", &p), Route::Tabs("x"));
        assert_eq!(route("tab ", &p), Route::Tabs(""));
        assert_eq!(route("CLIP  ext:rs", &p), Route::Clipboard("ext:rs"));
        assert_eq!(route("clip ", &p), Route::Clipboard(""));
        for q in ["w", "app", "f", "notes 项目", "工作", "foo bar"] {
            assert_eq!(route(q, &p), Route::Mixed(q));
        }
    }

    #[test]
    fn direct_paths_do_not_fall_through_to_index_filters_or_mixed_search() {
        let p = Preferences::default();
        for input in [
            r"D:\work\foo",
            "c:/",
            r#""D:\我的 文档""#,
            "~",
            "~/Desktop",
            r"%temp%\abc",
            "%USERPROFILE%",
            "SHELL:startup",
            r"shell:startup\",
            r"\\host\share",
            r"\\?\C:\",
            r"C:\*.log",
            "C:relative",
            "//host/share",
            r"\??\C:\work",
            r"\/host/share",
            r"\",
        ] {
            assert_eq!(route(input, &p), Route::Path(input), "{input}");
        }
        for input in [
            r"f C:\foo",
            "d ~",
            "es %temp%",
            "@work shell:startup",
            r"path:C:\",
        ] {
            assert!(matches!(route(input, &p), Route::File(_)), "{input}");
        }
        assert_eq!(route("~name", &p), Route::Mixed("~name"));
        assert_eq!(route("=10%2", &p), Route::Catalog);
        assert_eq!(route("w C:/", &p), Route::Windows("C:/"));
    }
}

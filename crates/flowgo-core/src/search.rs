//! Preferences for ordinary launcher queries. Explicit scopes use independent routes.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowScope {
    #[default]
    Included,
    CurrentUser,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchOptions {
    pub files: bool,
    pub grouped: bool,
    pub windows: bool,
    pub window_scope: WindowScope,
}
impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            files: true,
            grouped: true,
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
    File(Request),
    Windows(&'a str),
    Bookmarks(&'a str),
    Tabs(&'a str),
    Clipboard(&'a str),
    Mixed(&'a str),
}

pub fn route<'a>(input: &'a str, prefs: &Preferences) -> Route<'a> {
    let text = input.trim_start();
    if let Some(request) = Request::shortcut(text) {
        return Route::File(request);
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
    if !alias
        && (term.contains(['*', '?'])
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
            r"D:\work\foo",
            "s 系统",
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
}

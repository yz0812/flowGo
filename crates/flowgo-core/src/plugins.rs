//! User-facing plugin settings. Plugin code never reads these directly: the registry
//! resolves enablement and keywords before dispatching a query.
use crate::workspace::Step;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WebShortcut {
    pub keyword: String,
    pub name: String,
    /// Must be https and contain `{q}`, replaced by the percent-encoded query.
    pub url: String,
}
impl WebShortcut {
    pub fn valid(&self) -> bool {
        let k = self.keyword.trim();
        !k.is_empty()
            && k.len() <= 16
            && !k.contains(char::is_whitespace)
            && !self.name.trim().is_empty()
            && self.name.len() <= 64
            && self.url.len() <= 1024
            && self.url.starts_with("https://")
            && self.url.contains("{q}")
            && !self.url.chars().any(char::is_control)
    }
    pub fn defaults() -> Vec<Self> {
        [
            ("g", "Google", "https://www.google.com/search?q={q}"),
            ("bd", "百度", "https://www.baidu.com/s?wd={q}"),
            ("bing", "Bing", "https://www.bing.com/search?q={q}"),
            ("gh", "GitHub", "https://github.com/search?q={q}"),
            ("wiki", "Wikipedia", "https://zh.wikipedia.org/w/index.php?search={q}"),
        ]
        .into_iter()
        .map(|(k, n, u)| Self {
            keyword: k.into(),
            name: n.into(),
            url: u.into(),
        })
        .collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Snippet {
    pub name: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct PluginSettings {
    /// Disabled plugin IDs. Every known plugin is enabled unless listed here.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled: BTreeSet<String>,
    /// Keyword overrides keyed by `plugin-id/feature-code`. An empty list removes all keywords.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub keywords: BTreeMap<String, Vec<String>>,
    /// None keeps the built-in table.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web: Option<Vec<WebShortcut>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub snippets: Vec<Snippet>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub workspaces: BTreeMap<String, Vec<Step>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub python: Option<PathBuf>,
}
impl PluginSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn enabled(&self, id: &str) -> bool {
        !self.disabled.contains(id)
    }
    pub fn web_shortcuts(&self) -> Vec<WebShortcut> {
        match &self.web {
            Some(list) => list.iter().filter(|s| s.valid()).cloned().collect(),
            None => WebShortcut::defaults(),
        }
    }
    pub fn valid(&self) -> bool {
        self.snippets.len() <= 512
            && self
                .snippets
                .iter()
                .all(|s| !s.name.trim().is_empty() && s.name.len() <= 64 && s.text.len() <= 64 * 1024)
            && self.workspaces.len() <= 64
            && self.workspaces.keys().all(|k| !k.trim().is_empty() && k.len() <= 64)
            && self
                .keywords
                .values()
                .flatten()
                .all(|k| !k.is_empty() && k.len() <= 16 && !k.contains(char::is_whitespace))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_are_valid_and_omitted() {
        let p = PluginSettings::default();
        assert!(p.is_default() && p.valid());
        assert!(p.web_shortcuts().iter().all(WebShortcut::valid));
        let bad = WebShortcut {
            keyword: "x".into(),
            name: "x".into(),
            url: "http://example.invalid/{q}".into(),
        };
        assert!(!bad.valid());
    }
}

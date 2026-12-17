//! Unified plugin model. Built-in plugins run in process and synchronously; external
//! plugins (WASM components and stdio processes) share the same manifest and result
//! types but are executed asynchronously by their hosts.
//!
//! The result types mirror `crates/flowgo-plugin-wasm/wit/plugin.wit` field for field;
//! the JSON-RPC channel serialises the very same structs.
pub mod builtin;
pub mod manifest;
mod math;
pub mod registry;

pub use manifest::{Cmd, Feature, Manifest, Rule, Runtime};
pub use registry::{Dispatch, ExternalJob, Registry};

use flowgo_core::{Destination as D, Glyph, PluginAction, PluginTarget, Preferences, Target};
use serde::{Deserialize, Serialize};

pub const API_VERSION: u32 = 1;
/// Every plugin row ID starts with this prefix.
pub const TARGET_PREFIX: &str = "temporary:plugin:";
pub const MAX_ITEMS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// The input began with one of the feature keywords.
    Keyword,
    /// The whole input matched a regex command.
    Regex,
    /// Any text within the declared length range.
    Over,
    /// Built-in recognition without a keyword.
    Direct,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    pub feature: String,
    #[serde(default)]
    pub keyword: String,
    pub text: String,
    pub mode: Mode,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionKind {
    #[default]
    Copy,
    Paste,
    /// https or http URL only.
    Open,
    /// Call back into the plugin's `action` entry point.
    Plugin,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemAction {
    pub kind: ActionKind,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub value: String,
}
impl ItemAction {
    pub fn copy(value: impl Into<String>) -> Self {
        Self {
            kind: ActionKind::Copy,
            id: String::new(),
            value: value.into(),
        }
    }
    pub fn open(url: impl Into<String>) -> Self {
        Self {
            kind: ActionKind::Open,
            id: String::new(),
            value: url.into(),
        }
    }
    pub fn paste(value: impl Into<String>) -> Self {
        Self {
            kind: ActionKind::Paste,
            id: String::new(),
            value: value.into(),
        }
    }
    pub fn callback(id: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            kind: ActionKind::Plugin,
            id: id.into(),
            value: value.into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    /// A glyph name (`calculator`, `clock`, `network`, `globe`, `terminal`, `file`,
    /// `folder`, `plugin`). Unknown names fall back to the plugin glyph.
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub score: u8,
    /// The first action runs on Enter. Later actions are reserved for future menus.
    #[serde(default)]
    pub actions: Vec<ItemAction>,
}
impl Item {
    pub fn new(title: impl Into<String>, subtitle: impl Into<String>, action: ItemAction) -> Self {
        Self {
            title: title.into(),
            subtitle: subtitle.into(),
            icon: None,
            score: 50,
            actions: vec![action],
        }
    }
    pub fn icon(mut self, icon: &str) -> Self {
        self.icon = Some(icon.into());
        self
    }
    pub fn score(mut self, score: u8) -> Self {
        self.score = score;
        self
    }
    fn valid(&self) -> bool {
        let ok = |s: &str, max| s.len() <= max && !s.contains('\0');
        !self.title.trim().is_empty()
            && ok(&self.title, 1024)
            && ok(&self.subtitle, 2048)
            && self.actions.len() <= 8
            && self.actions.iter().all(|a| ok(&a.id, 256) && ok(&a.value, 128 * 1024))
    }

    /// Convert to a transient launcher row. Returns None for malformed or unsafe items.
    pub fn into_target(self, plugin: &str, feature: &str, index: usize) -> Option<Target> {
        if !self.valid() {
            return None;
        }
        let action = self.actions.into_iter().next()?;
        let destination = match action.kind {
            ActionKind::Copy => D::Copy(action.value),
            ActionKind::Open => {
                let lower = action.value.to_ascii_lowercase();
                if !(lower.starts_with("https://") || lower.starts_with("http://"))
                    || action.value.chars().any(|c| c.is_control() || c.is_whitespace())
                {
                    return None;
                }
                D::Website(action.value)
            }
            ActionKind::Paste => D::Plugin(Box::new(PluginTarget {
                plugin: plugin.into(),
                feature: feature.into(),
                action: PluginAction::Paste(action.value),
            })),
            ActionKind::Plugin => D::Plugin(Box::new(PluginTarget {
                plugin: plugin.into(),
                feature: feature.into(),
                action: PluginAction::Callback {
                    id: action.id,
                    value: action.value,
                },
            })),
        };
        let glyph = match self.icon.as_deref() {
            Some("calculator") => Glyph::Calculator,
            Some("clock") => Glyph::Clock,
            Some("network") => Glyph::Network,
            Some("globe") => Glyph::Globe,
            Some("terminal") => Glyph::Terminal,
            Some("file") => Glyph::File,
            Some("folder") => Glyph::Folder,
            Some("settings") => Glyph::Settings,
            Some("pen") => Glyph::Pen,
            _ => Glyph::Plugin,
        };
        let title: String = self.title.chars().take(256).collect();
        Some(Target::new(
            format!("{TARGET_PREFIX}{plugin}:{feature}:{index}"),
            title.split_whitespace().collect::<Vec<_>>().join(" "),
            glyph,
            destination,
            self.subtitle,
        ))
    }
}

/// Reply to a callback action.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    /// Replace the result list with these rows.
    #[serde(default)]
    pub items: Vec<Item>,
    /// Hide the launcher after the action.
    #[serde(default)]
    pub hide: bool,
    /// Text the host should copy for the user.
    #[serde(default)]
    pub copy: Option<String>,
}

pub struct Context<'a> {
    pub prefs: &'a Preferences,
    pub english: bool,
}
impl Context<'_> {
    pub fn l<'s>(&self, zh: &'s str, en: &'s str) -> &'s str {
        if self.english { en } else { zh }
    }
}

/// In-process plugin. External plugins are adapted by their hosts.
pub trait Plugin: Send + Sync {
    fn manifest(&self) -> &Manifest;
    /// Keyword table. Built-ins may compute it from preferences (for example web shortcuts).
    fn keywords(&self, _cx: &Context) -> Vec<(String, String)> {
        self.manifest().keywords()
    }
    /// Results for keyword, regex or over commands declared in the manifest.
    fn query(&self, q: &Query, cx: &Context) -> Vec<Item>;
    /// Recognise ordinary input without a keyword (calculator, timestamps, colours…).
    fn direct(&self, _input: &str, _cx: &Context) -> Vec<Item> {
        vec![]
    }
    fn action(&self, _feature: &str, _id: &str, _value: &str, _cx: &Context) -> Reply {
        Reply::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn items_map_to_safe_destinations() {
        let t = Item::new("7", "", ItemAction::copy("7"))
            .into_target("p", "f", 0)
            .unwrap();
        assert_eq!(t.destination, D::Copy("7".into()));
        assert!(!t.persistent());
        assert!(Item::new("x", "", ItemAction::open("file:///C:/x")).into_target("p", "f", 0).is_none());
        assert!(Item::new("x", "", ItemAction::open("https://a b")).into_target("p", "f", 0).is_none());
        assert!(Item::new(" ", "", ItemAction::copy("x")).into_target("p", "f", 0).is_none());
        let json = r#"{"title":"a","actions":[{"kind":"plugin","id":"go","value":"1"}]}"#;
        let item: Item = serde_json::from_str(json).unwrap();
        let t = item.into_target("p", "f", 1).unwrap();
        assert!(matches!(t.destination, D::Plugin(_)));
    }
}

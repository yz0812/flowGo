//! Presentation-independent discovery and user decisions. Only available entries may launch.
use crate::{Destination, Discovery, Preferences, Target};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
mod rules;
mod versions;
pub use rules::{FolderRule, Scope, SourceKind, SourceOptions};
pub use versions::{VersionFamily, inferred_versions};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    #[serde(default)]
    pub kind: SourceKind,
    pub root: PathBuf,
    pub path: PathBuf,
}

impl Source {
    /// A non-executable preference, never an authorization to reopen a saved path.
    pub fn preference_key(&self) -> Option<String> {
        use sha2::{Digest, Sha256};
        let kind = match self.kind {
            SourceKind::Shortcuts => "shortcuts",
            SourceKind::Registered => "registered",
            SourceKind::ProgramFiles => "program-files",
            SourceKind::UserPrograms => "user-programs",
            SourceKind::Path => "path",
            SourceKind::Pinned => "pinned",
            SourceKind::Folder => "folder",
            SourceKind::Manual => "manual",
            _ => return None,
        };
        let mut hash = Sha256::new();
        hash.update(kind);
        for path in [&self.root, &self.path] {
            hash.update([0]);
            hash.update(path.as_os_str().as_encoded_bytes());
        }
        Some(format!("{:x}", hash.finalize()))
    }

    pub fn entry(&self) -> Option<Destination> {
        if !self.path.is_absolute() {
            return None;
        }
        let extension = self.path.extension()?;
        if extension.eq_ignore_ascii_case("exe") {
            Some(Destination::Program(self.path.clone()))
        } else if extension.eq_ignore_ascii_case("lnk") {
            Some(Destination::Link(self.path.clone()))
        } else {
            None
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Available,
    Missing,
    Unavailable,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppState {
    Included,
    Review,
    Broken,
    Hidden,
}

#[derive(Default, Clone, Debug, Eq, PartialEq)]
pub struct AppMetadata {
    pub product: String,
    pub company: String,
    pub version: String,
    pub reason: &'static str,
    pub first_seen: u64,
}

/// The same path can belong to distinct sources with independent filters.
pub type SourceKey = (SourceKind, PathBuf);

#[derive(Default, Clone, Debug)]
pub struct SourceReport {
    pub kind: SourceKind,
    pub root: PathBuf,
    pub entries: usize,
    pub errors: usize,
    pub refreshed: u64,
    pub limited: bool,
}

impl SourceReport {
    pub fn supports_rescan(&self) -> bool {
        !self.root.as_os_str().is_empty()
            && !matches!(
                self.kind,
                SourceKind::Legacy
                    | SourceKind::ControlPanel
                    | SourceKind::System
                    | SourceKind::Indexed
            )
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirectoryUsage {
    pub directories: u64,
    pub files: u64,
    pub bytes: u64,
    pub skipped: u64,
    pub errors: u64,
}

#[derive(Clone)]
pub struct Application {
    pub metadata: AppMetadata,
    pub target: Target,
    pub program_id: Option<String>,
    pub program: PathBuf,
    pub arguments: String,
    pub working_dir: PathBuf,
    pub elevated: bool,
    pub sources: Vec<Source>,
    pub health: Health,
    pub recommended: bool,
    pub changed: bool,
}

impl Application {
    /// An explicit click can measure the concrete program's directory, never a drive root.
    pub fn usage_root(&self) -> Option<&std::path::Path> {
        if self.health != Health::Available
            || self.program_id.is_none()
            || !matches!(
                self.target.destination,
                Destination::Program(_) | Destination::Link(_)
            )
            || !self.program.is_absolute()
        {
            return None;
        }
        self.program.parent().filter(|dir| dir.parent().is_some())
    }
    pub fn primary_unavailable(&self, p: &Preferences) -> bool {
        let Some(key) = p.primary_sources.get(&self.target.id) else {
            return false;
        };
        self.health != Health::Available
            || !self.sources.iter().any(|s| {
                s.preference_key().as_ref() == Some(key)
                    && self.target.destination.path() == Some(&s.path)
                    && self.accepts_source(s, p)
            })
    }

    pub fn accepts_source(&self, source: &Source, p: &Preferences) -> bool {
        self.health == Health::Available
            && self.program_id.is_some()
            && self.target.id.starts_with("app:")
            && self.sources.contains(source)
            && source.preference_key().is_some()
            && match source.entry() {
                Some(Destination::Program(_)) => true,
                Some(Destination::Link(_)) => !p.arguments.contains_key(&self.target.id),
                _ => false,
            }
    }

    pub fn display<'a>(&'a self, p: &'a Preferences) -> &'a str {
        p.app_names
            .get(&self.target.id)
            .map_or(&self.target.title, String::as_str)
    }

    pub fn launch_target(&self, p: &Preferences) -> Target {
        let mut target = self.target.clone();
        if let Some(name) = p.app_names.get(&target.id) {
            target.keywords.push(' ');
            target.keywords.push_str(&target.title);
            target.title.clone_from(name);
        }
        target.keywords.push(' ');
        target.keywords.push_str(&self.metadata.version);
        target
    }

    pub fn same_product(&self, other: &Self) -> bool {
        self.target.id != other.target.id
            && !self.same_program(other)
            && self.health == Health::Available
            && other.health == Health::Available
            && !self.metadata.product.trim().is_empty()
            && !self.metadata.company.trim().is_empty()
            && self
                .metadata
                .product
                .trim()
                .eq_ignore_ascii_case(other.metadata.product.trim())
            && self
                .metadata
                .company
                .trim()
                .eq_ignore_ascii_case(other.metadata.company.trim())
    }

    pub fn portable(&self) -> bool {
        self.sources
            .iter()
            .any(|s| matches!(s.kind, SourceKind::Folder | SourceKind::Indexed))
            && !self.sources.iter().any(|s| {
                matches!(
                    s.kind,
                    SourceKind::Registered
                        | SourceKind::ProgramFiles
                        | SourceKind::UserPrograms
                        | SourceKind::Packaged
                )
            })
    }

    pub fn batch_eligible(&self, p: &Preferences) -> bool {
        self.state(p) == AppState::Review
            && !self.changed
            && !self.elevated
            && self.program_id.is_some()
    }

    pub fn same_program(&self, other: &Self) -> bool {
        self.program_id.is_some() && self.program_id == other.program_id
    }
    pub fn state(&self, p: &Preferences) -> AppState {
        let id = &self.target.id;
        if p.hidden_apps.contains(id) {
            AppState::Hidden
        } else if self.health != Health::Available || self.primary_unavailable(p) {
            AppState::Broken
        } else if !p.approved_apps.contains(id)
            && (self.changed
                || self.elevated
                || p.discovery == Discovery::Review
                || (!self.recommended
                    && (p.discovery == Discovery::Smart
                        || self.sources.iter().any(|s| match s.kind {
                            SourceKind::ProgramFiles
                            | SourceKind::UserPrograms
                            | SourceKind::Indexed => true,
                            SourceKind::Folder if p.discovery == Discovery::Custom => {
                                p.folder_rule(&s.root).smart
                            }
                            _ => false,
                        }))))
        {
            AppState::Review
        } else {
            AppState::Included
        }
    }
}

impl Preferences {
    pub fn valid_app_display(&self) -> bool {
        let mut used = std::collections::BTreeSet::new();
        self.separate_versions
            .iter()
            .all(|id| !id.is_empty() && used.insert(id))
            && self.primary_sources.iter().all(|(id, key)| {
                id.starts_with("app:")
                    && id.len() > 4
                    && key.len() == 64
                    && key
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            && self.app_names.iter().all(|(id, name)| {
                !id.is_empty()
                    && !name.trim().is_empty()
                    && name.chars().count() <= 64
                    && !name.chars().any(char::is_control)
            })
            && self.version_groups.iter().all(|(preferred, members)| {
                members.len() >= 2
                    && members.contains(preferred)
                    && members.iter().all(|id| !id.is_empty() && used.insert(id))
            })
    }

    pub fn version_group(&self, id: &str) -> Option<(&str, &std::collections::BTreeSet<String>)> {
        self.version_groups
            .iter()
            .find(|(_, members)| members.contains(id))
            .map(|(key, members)| (key.as_str(), members))
    }

    pub fn bound(&self, id: &str) -> bool {
        self.favorite(id)
            || self.hidden_apps.contains(id)
            || self.approved_apps.contains(id)
            || self.app_names.contains_key(id)
            || self.primary_sources.contains_key(id)
            || self.separate_versions.contains(id)
            || self.version_group(id).is_some()
            || self.arguments.contains_key(id)
            || self.aliases.values().any(|ids| ids.iter().any(|s| s == id))
            || self.history.iter().any(|row| row.id == id)
    }

    /// Conflicts must be resolved explicitly in the destination's own editor.
    pub fn rebind_conflict(&self, old: &str, new: &str) -> Option<&'static str> {
        if old == new {
            return None;
        }
        if self.arguments.contains_key(new) {
            return Some("候选已有独立启动参数");
        }
        if self.primary_sources.contains_key(new) {
            return Some("候选已指定主要来源");
        }
        if self.app_names.contains_key(new) {
            return Some("候选已有自定义名称");
        }
        if self.separate_versions.contains(new) {
            return Some("候选已设置为独立展示");
        }
        if self.version_group(new).is_some() {
            return Some("候选已加入版本分组");
        }
        None
    }

    /// Reassign explicit bindings only after the coordinator has checked both identities.
    /// Keep usage under the original id: the new program has not yet been launched.
    pub fn rebind(&mut self, prior: &Application, next: &Application) -> bool {
        let old = &prior.target.id;
        let new = &next.target.id;
        if next.health != Health::Available
            || prior.health == Health::Available
            || !prior.same_program(next)
            || self.hidden_apps.contains(new)
            || self.rebind_conflict(old, new).is_some()
            || (old != new
                && self.arguments.contains_key(old)
                && !matches!(next.target.destination, Destination::Program(_)))
        {
            return false;
        }
        // Explicit relocation invalidates the old source, even for a same-id move.
        self.primary_sources.remove(old);
        if old == new {
            self.approved_apps.insert(new.clone());
            return true;
        }
        for ids in self
            .aliases
            .values_mut()
            .chain(std::iter::once(&mut self.favorites))
        {
            if ids.iter().any(|s| s == old) {
                ids.retain(|s| s != new);
                if let Some(slot) = ids.iter_mut().find(|s| *s == old) {
                    *slot = new.clone();
                }
            }
        }
        if let Some(args) = self.arguments.remove(old) {
            self.arguments.insert(new.clone(), args);
        }
        if self.separate_versions.remove(old) {
            self.separate_versions.insert(new.clone());
        }
        if let Some(name) = self.app_names.remove(old) {
            self.app_names.insert(new.clone(), name);
        }
        if let Some(key) = self.version_group(old).map(|(key, _)| key.to_owned())
            && let Some(mut members) = self.version_groups.remove(&key)
        {
            members.remove(old);
            members.insert(new.clone());
            let preferred = if &key == old { new.clone() } else { key };
            self.version_groups.insert(preferred, members);
        }
        self.approved_apps.remove(old);
        self.manual_apps.remove(old);
        self.approved_apps.insert(new.clone());
        self.hidden_apps.insert(old.into());
        true
    }

    pub fn aliases_for<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a str> {
        self.aliases
            .iter()
            .filter(move |(_, ids)| ids.iter().any(|s| s == id))
            .map(|(name, _)| name.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Glyph;

    fn example() -> Application {
        let program = PathBuf::from(r"C:\Apps\test.exe");
        Application {
            metadata: Default::default(),
            target: Target::new(
                "app:new",
                "例子",
                Glyph::Application,
                Destination::Program(program.clone()),
                "",
            ),
            program_id: Some("app:identity".into()),
            program,
            arguments: String::new(),
            working_dir: PathBuf::new(),
            elevated: false,
            sources: vec![],
            health: Health::Available,
            recommended: false,
            changed: false,
        }
    }

    #[test]
    fn source_preferences_are_scoped_and_cannot_bypass_program_arguments() {
        let mut app = example();
        let mut p = Preferences::default();
        let source = Source {
            kind: SourceKind::Folder,
            root: r"C:\Apps\demo".into(),
            path: r"C:\Apps\demo\Demo.lnk".into(),
        };
        app.sources.push(source.clone());
        assert!(app.accepts_source(&source, &p));
        let key = source.preference_key().unwrap();
        let mut other = source.clone();
        other.root = r"C:\Apps".into();
        assert_ne!(other.preference_key(), Some(key.clone()));
        assert!(!app.accepts_source(&other, &p));
        other.kind = SourceKind::Indexed;
        assert!(other.preference_key().is_none());
        other.kind = SourceKind::Running;
        assert!(other.preference_key().is_none());
        let id = app.target.id.clone();
        app.target.destination = source.entry().unwrap();
        p.primary_sources.insert(id.clone(), key);
        assert!(!app.primary_unavailable(&p));
        assert!(p.valid_app_display());
        p.arguments.insert(id.clone(), vec!["--test".into()]);
        assert!(!app.accepts_source(&source, &p));
        assert!(app.primary_unavailable(&p));
        p.primary_sources.insert(id, "not a fingerprint".into());
        assert!(!p.valid_app_display());
    }

    #[test]
    fn grouping_is_explicit_and_does_not_rebind() {
        let mut a = example();
        let mut b = example();
        b.target.id = "app:b".into();
        b.program_id = Some("app:other".into());
        assert!(!a.same_product(&b));
        a.metadata.product = "Demo".into();
        a.metadata.company = "Publisher".into();
        a.metadata.version = "1.2".into();
        b.metadata = a.metadata.clone();
        assert!(a.same_product(&b));
        b.metadata.company = "Other".into();
        assert!(!a.same_product(&b));
        let mut prefs = Preferences::default();
        let key = &a.target.id;
        let members = std::collections::BTreeSet::from([key.clone(), b.target.id.clone()]);
        prefs.app_names.insert(key.clone(), "自定义".into());
        prefs.version_groups.insert(key.clone(), members.clone());
        assert!(prefs.valid_app_display());
        let item = a.launch_target(&prefs);
        assert_eq!(item.title, "自定义");
        assert!(item.keywords.contains("1.2"));
        assert_eq!(item.id, a.target.id);
        assert_eq!(item.destination, a.target.destination);
        prefs.version_groups.insert(b.target.id.clone(), members);
        assert!(!prefs.valid_app_display());
    }

    #[test]
    fn approved_items_still_need_a_current_source_and_can_be_hidden() {
        let mut app = example();
        let mut p = Preferences::default();
        assert_eq!(app.state(&p), AppState::Included);
        p.discovery = Discovery::Smart;
        assert_eq!(app.state(&p), AppState::Review);
        app.recommended = true;
        assert_eq!(app.state(&p), AppState::Included);
        p.discovery = Discovery::Review;
        assert_eq!(app.state(&p), AppState::Review);
        p.approved_apps.insert("app:new".into());
        assert_eq!(app.state(&p), AppState::Included);
        app.health = Health::Missing;
        assert_eq!(app.state(&p), AppState::Broken);
        p.hidden_apps.insert("app:new".into());
        assert_eq!(app.state(&p), AppState::Hidden);
    }

    #[test]
    fn repair_keeps_custom_name_group_role_and_separate_history() {
        use std::collections::BTreeSet;
        let mut old = example();
        old.target.id = "old".into();
        old.health = Health::Missing;
        let next = example();
        for preferred in ["old", "other"] {
            let mut p = Preferences::default();
            p.version_groups.insert(
                preferred.into(),
                BTreeSet::from(["old".into(), "other".into()]),
            );
            p.record_success("old", 1);
            p.app_names.insert("old".into(), "旧版终端".into());
            p.app_names.insert("app:new".into(), "其他配置".into());
            let before = p.clone();
            assert!(!p.rebind(&old, &next));
            assert_eq!(p, before);
            p.app_names.remove("app:new");
            p.version_groups.insert(
                "app:new".into(),
                BTreeSet::from(["app:new".into(), "fourth".into()]),
            );
            let before = p.clone();
            assert!(!p.rebind(&old, &next));
            assert_eq!(p, before);
            p.version_groups.remove("app:new");
            assert!(p.rebind(&old, &next));
            assert!(p.valid_app_display());
            assert_eq!(
                p.version_group("app:new").unwrap().0,
                if preferred == "old" {
                    "app:new"
                } else {
                    "other"
                }
            );
            assert_eq!(p.app_names["app:new"], "旧版终端");
            assert!(!p.app_names.contains_key("old") && p.version_group("old").is_none());
            assert_eq!(p.history[0].id, "old");
        }
    }

    #[test]
    fn repair_preserves_order_and_never_overwrites_an_existing_profile() {
        let mut p = Preferences::default();
        let app = example();
        p.aliases.insert(
            "wx".into(),
            vec!["old".into(), "other".into(), "app:new".into()],
        );
        p.favorites.push("old".into());
        p.arguments.insert("old".into(), vec!["--old".into()]);
        p.arguments.insert("app:new".into(), vec!["--new".into()]);
        p.record_success("old", 1);
        let mut old = example();
        old.target.id = "old".into();
        old.health = Health::Missing;
        let before = p.clone();
        assert!(!p.rebind(&old, &app));
        assert_eq!(p, before);
        let saved = p.arguments.remove("old").unwrap();
        let without_args = p.clone();
        assert!(!p.rebind(&old, &app));
        assert_eq!(p, without_args);
        p.arguments.insert("old".into(), saved);
        p.arguments.remove("app:new");
        old.program_id = None;
        assert!(!p.rebind(&old, &app));
        old.program_id = Some("app:different".into());
        assert!(!p.rebind(&old, &app));
        old.program_id = app.program_id.clone();
        assert!(p.rebind(&old, &app));
        assert_eq!(p.aliases["wx"], ["app:new", "other"]);
        assert_eq!(p.arguments["app:new"], ["--old"]);
        assert!(p.favorite("app:new") && p.hidden_apps.contains("old"));
        assert_eq!(p.history[0].id, "old");
    }
}

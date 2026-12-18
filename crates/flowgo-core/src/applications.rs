//! Presentation-independent discovery and user decisions. Only available entries may launch.
use crate::{Destination, Preferences, Target};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
mod display;
mod rules;
mod versions;
pub use display::{CompiledRule, Condition, DisplayRule, DisplayRules, Visibility};
pub use rules::{FolderRule, FolderWeight, Scope, SourceKind, SourceOptions};
pub use versions::{VersionFamily, inferred_versions};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    #[serde(default)]
    pub kind: SourceKind,
    pub root: PathBuf,
    pub path: PathBuf,
}

impl Source {
    pub fn likely_helper(&self, program: &std::path::Path) -> bool {
        let stem = program
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        [
            "helper",
            "updater",
            "unins",
            "crash",
            "reporter",
            "installer",
            "setup",
            "uninstall",
        ]
        .iter()
        .any(|token| stem.contains(token))
            || program
                .strip_prefix(&self.root)
                .unwrap_or(program)
                .components()
                .any(|c| {
                    matches!(
                        c.as_os_str().to_string_lossy().to_lowercase().as_str(),
                        "build" | "cache" | "obj" | "temp" | "debug" | "release"
                    )
                })
    }

    /// Strong evidence of an auxiliary file is relative to a discovery root.
    /// Never infer this from a user-selected executable or a shortcut target.
    pub fn artifact_reason(&self) -> Option<&'static str> {
        if !matches!(
            self.kind,
            SourceKind::Indexed
                | SourceKind::Folder
                | SourceKind::ProgramFiles
                | SourceKind::UserPrograms
        ) || !self.path.extension()?.eq_ignore_ascii_case("exe")
        {
            return None;
        }
        let relative = self.path.strip_prefix(&self.root).ok()?;
        let mut build = false;
        let mut output = false;
        for component in relative.parent()?.components() {
            match component
                .as_os_str()
                .to_string_lossy()
                .to_lowercase()
                .as_str()
            {
                "node_modules" | "__pycache__" | ".git" | ".gradle" | "site-packages"
                | ".cache" | "cmakefiles" | ".nuget" | "obj" => {
                    return Some("位于依赖、缓存或构建中间目录");
                }
                "bin" | "build" | "target" | "out" => build = true,
                "debug" | "release" => output = true,
                _ => {}
            }
        }
        if build && output {
            return Some("位于调试或发布构建输出目录");
        }
        let stem = relative.file_stem()?.to_str()?.to_lowercase();
        let compact: String = stem.chars().filter(|c| c.is_alphanumeric()).collect();
        if [
            "crashreporter",
            "crashhandler",
            "crashpadhandler",
            "errorreporter",
            "updatehelper",
            "uninstaller",
            "uninstall",
            "卸载程序",
            "崩溃报告",
        ]
        .iter()
        .any(|suffix| compact.ends_with(suffix))
        {
            return Some("文件名表明这是卸载、上报或更新辅助程序");
        }
        None
    }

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
    FileOnly,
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
    /// First scan error, without paths or free-form OS messages.
    pub first_error: Option<std::io::ErrorKind>,
    /// Shared directory work counts toward each participating source.
    pub elapsed: Option<std::time::Duration>,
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

    /// Use one directory for all three presentation fields. A pinned source wins,
    /// otherwise a nested directory is more specific than its parent.
    fn folder_style<'a>(
        &'a self,
        p: &'a Preferences,
    ) -> Option<(&'a std::path::Path, &'a FolderRule)> {
        let primary = p.primary_sources.get(&self.target.id);
        self.sources
            .iter()
            .filter(|s| s.kind == SourceKind::Folder)
            .filter(|s| primary.is_none_or(|key| s.preference_key().as_ref() == Some(key)))
            .filter_map(|s| {
                let rule = p.folder_rules.get(&s.root)?;
                rule.enabled.then_some((s.root.as_path(), rule))
            })
            .max_by_key(|(root, _)| root.components().count())
    }

    pub fn category<'a>(&'a self, p: &'a Preferences) -> &'a str {
        self.folder_style(p)
            .map_or("", |(_, rule)| rule.category.trim())
    }

    pub fn display<'a>(&'a self, p: &'a Preferences) -> std::borrow::Cow<'a, str> {
        if let Some(name) = p.app_names.get(&self.target.id) {
            return name.as_str().into();
        }
        if let Some((root, rule)) = self.folder_style(p) {
            return rule.title(&self.target.title, root);
        }
        self.target.title.as_str().into()
    }

    pub fn launch_target(&self, p: &Preferences) -> Target {
        let mut target = self.target.clone();
        target.configurable = self.can_configure(p);
        target.app_source = target
            .destination
            .path()
            .and_then(|path| self.sources.iter().find(|s| s.path == path).map(|s| s.kind));
        let title = self.display(p);
        if title != target.title {
            target.keywords.push(' ');
            target.keywords.push_str(&target.title);
            target.title = title.into_owned();
        }
        if let Some((_, rule)) = self.folder_style(p) {
            target.folder_weight = rule.weight;
            if !rule.category.trim().is_empty() {
                target.keywords.push(' ');
                target.keywords.push_str(rule.category.trim());
            }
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

    pub fn same_program(&self, other: &Self) -> bool {
        self.program_id.is_some() && self.program_id == other.program_id
    }
}

impl Preferences {
    /// Do not silently repoint an existing manual binding, including a hard link.
    pub fn manual_conflict(&self, app: &Application) -> Option<&'static str> {
        if app.health != Health::Available
            || !matches!(&app.target.destination, Destination::Program(path) if path == &app.program)
            || app.program_id.as_ref() != Some(&app.target.id)
            || !app
                .sources
                .iter()
                .any(|s| s.kind == SourceKind::Manual && s.path == app.program)
        {
            return Some("请重新核对本机程序文件。");
        }
        if self.manual_apps.contains_key(&app.target.id) {
            return Some("该程序已有手动来源。重新定位请使用失效修复。");
        }
        let normalized = |path: &std::path::Path| {
            path.components()
                .collect::<PathBuf>()
                .to_string_lossy()
                .to_lowercase()
        };
        let wanted = normalized(&app.program);
        self.manual_apps
            .values()
            .any(|path| normalized(path) == wanted)
            .then_some("该路径已绑定其他文件，请先核对原有来源。")
    }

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
        self.has_app_settings(id) || self.history.iter().any(|row| row.id == id)
    }

    /// Usage alone does not require a repair entry after uninstall.
    pub fn has_app_settings(&self, id: &str) -> bool {
        self.favorite(id)
            || self.hidden_apps.contains(id)
            || self.approved_apps.contains(id)
            || self.app_names.contains_key(id)
            || self.primary_sources.contains_key(id)
            || self.separate_versions.contains(id)
            || self.version_group(id).is_some()
            || self.arguments.contains_key(id)
            || self.profiles_for(id).next().is_some()
            || self.aliases.values().any(|ids| ids.iter().any(|s| s == id))
    }

    /// Conflicts must be resolved explicitly in the destination's own editor.
    pub fn rebind_conflict(&self, old: &str, new: &str) -> Option<&'static str> {
        if old == new {
            return None;
        }
        if self.collection.labels.contains_key(new) && self.favorite(old) {
            return Some("候选已有命名收藏或分类");
        }
        if self.profiles_for(new).next().is_some() {
            return Some("候选已有启动配置");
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
            || self
                .profiles_for(old)
                .any(|(_, v)| !v.matches(prior) || next.elevated)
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
        self.move_search_bindings(old, new);
        for profile in self
            .launch_profiles
            .values_mut()
            .filter(|v| &v.application == old)
        {
            profile.application.clone_from(new);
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

    /// For a verified replacement, move only search aliases and favorites.
    /// Never transfer launch profiles, arguments, history or execution grants.
    pub fn move_search_bindings(&mut self, old: &str, new: &str) {
        if old == new {
            return;
        }
        self.collection.move_label(old, new);
        for ids in self
            .aliases
            .values_mut()
            .chain(std::iter::once(&mut self.favorites))
        {
            if ids.iter().any(|s| s == old) {
                ids.retain(|s| s != new);
                if let Some(slot) = ids.iter_mut().find(|s| *s == old) {
                    *slot = new.to_owned();
                }
            }
        }
        for preferred in self.alias_defaults.values_mut() {
            if preferred == old {
                *preferred = new.to_owned();
            }
        }
        self.prune_alias_defaults();
        self.prune_quick();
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
    use crate::{Discovery, Glyph};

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
    fn quick_requires_exact_consent_and_drops_stale_or_duplicate_bindings() {
        use crate::quick::{Grant, Trigger};
        let mut app = example();
        let id = app.target.id.clone();
        app.program_id = Some(id.clone());
        let mut p = Preferences::default();
        p.approved_apps.insert(id.clone());
        p.aliases.insert("v".into(), vec![id.clone()]);
        assert!(p.quick_aliases.is_empty());
        let mut grant = Grant {
            target: p.quick_target("v", std::slice::from_ref(&app)).unwrap(),
            trigger: Trigger::Immediate,
        };
        assert!(grant.target.matches(&app.launch_target(&p)));
        assert!(p.grant_valid("v", &grant));
        p.quick_aliases.insert("v".into(), grant.clone());
        p.aliases.insert("vm".into(), vec![id.clone()]);
        p.prune_quick();
        assert!(p.quick_aliases.is_empty());
        for ms in [0, 99, 10001, u16::MAX] {
            grant.trigger = Trigger::Delay(ms);
            assert!(!p.grant_valid("v", &grant));
        }
        grant.trigger = Trigger::Delay(400);
        assert!(p.grant_valid("v", &grant));
        assert!(!p.grant_valid(
            "vm",
            &Grant {
                target: crate::quick::QuickTarget {
                    id: "app:other".into(),
                    ..grant.target.clone()
                },
                ..grant.clone()
            }
        ));
        p.aliases.get_mut("v").unwrap().push("app:another".into());
        p.alias_defaults.insert("v".into(), id.clone());
        assert!(!p.grant_valid("v", &grant));
        assert!(p.quick_target("v", std::slice::from_ref(&app)).is_err());
        p.aliases.insert("v".into(), vec![id.clone()]);
        p.arguments.insert(id.clone(), vec![String::new()]);
        assert!(!p.grant_valid("v", &grant));
        p.arguments.clear();
        p.hidden_apps.insert(id);
        assert!(!p.grant_valid("v", &grant));
    }

    #[test]
    fn quick_never_inherits_a_command_or_a_modified_profile() {
        use crate::{
            launch::*,
            quick::{Grant, Trigger},
        };
        let mut app = example();
        let id = app.target.id.clone();
        app.program_id = Some(id.clone());
        let mut p = Preferences::default();
        p.approved_apps.insert(id.clone());
        let profile_id = new_id();
        p.launch_profiles.insert(
            profile_id.clone(),
            LaunchProfile {
                dynamic: false,
                application: id.clone(),
                program_id: id,
                name: "普通配置".into(),
                arguments: vec![],
                working_dir: None,
                environment: Default::default(),
                policy: Default::default(),
                independent: true,
            },
        );
        p.aliases.insert("vm".into(), vec![profile_id.clone()]);
        let get = |p: &Preferences, a: &Application| p.quick_target("vm", std::slice::from_ref(a));
        let grant = Grant {
            target: get(&p, &app).unwrap(),
            trigger: Trigger::Immediate,
        };
        assert!(p.grant_valid("vm", &grant));
        for change in 0..5 {
            let mut next = p.clone();
            let profile = next.launch_profiles.get_mut(&profile_id).unwrap();
            match change {
                0 => profile.arguments.push("/x".into()),
                1 => profile.policy.administrator = true,
                2 => profile.environment.inherit = false,
                3 => profile.working_dir = Some(r"C:\tmp".into()),
                _ => profile.policy.mode = WindowMode::Only,
            }
            assert!(!next.grant_valid("vm", &grant));
        }
        for change in 0..7 {
            let mut a = app.clone();
            match change {
                0 => a.arguments = "-x".into(),
                1 => a.target.path_command = true,
                2 => a.elevated = true,
                3 => a.target.destination = Destination::Link(r"C:\Apps\x.lnk".into()),
                4 => a.program_id = Some("app:changed".into()),
                5 => a.changed = true,
                _ => {
                    a.program.set_file_name("shutdown.exe");
                    a.target.destination = Destination::Program(a.program.clone());
                }
            }
            assert!(get(&p, &a).is_err());
        }
    }

    #[test]
    fn launch_bindings_follow_only_a_confirmed_program_and_are_cleaned_on_delete() {
        use crate::launch::*;
        let mut p = Preferences::default();
        let mut app = example();
        let old = app.target.id.clone();
        p.approved_apps.insert(old.clone());
        let id = new_id();
        let mut profile = LaunchProfile {
            dynamic: false,
            application: old.clone(),
            program_id: app.program_id.clone().unwrap(),
            name: "项目甲".into(),
            arguments: vec!["".into(), "a b".into()],
            working_dir: Some(r"C:\test".into()),
            environment: ProcessEnvironment::default(),
            independent: true,
            policy: Default::default(),
        };
        assert!(profile.validate().is_ok());
        assert_eq!(profile.target(&id, &app, &p).unwrap().id, id);
        app.elevated = true;
        assert!(profile.target(&id, &app, &p).is_none());
        app.elevated = false;
        p.approved_apps.clear();
        p.hidden_apps.insert(old.clone());
        assert!(profile.target(&id, &app, &p).is_none());
        p.hidden_apps.clear();
        profile.environment.variables = vec![
            Variable {
                name: "TEST".into(),
                value: None,
            },
            Variable {
                name: "test".into(),
                value: Some("".into()),
            },
        ];
        assert!(profile.validate().is_err());
        profile.environment.variables.pop();
        for dir in [r"\\host\test", r"C:\a\..\b", "relative", "C:relative"] {
            profile.environment.append = vec![dir.into()];
            assert!(profile.validate().is_err());
        }
        profile.environment.append.clear();
        p.launch_profiles.insert(id.clone(), profile.clone());
        assert!(p.valid_profiles() && p.bound(&old));
        p.toggle_favorite(&id);
        p.aliases
            .insert("term".into(), vec![id.clone(), "other".into()]);
        p.record_success(&id, 3);
        let mut next = app.clone();
        next.target.id = "app:moved".into();
        app.health = Health::Missing;
        let second = new_id();
        profile.application = next.target.id.clone();
        p.launch_profiles.insert(second.clone(), profile);
        assert!(!p.rebind(&app, &next));
        p.remove_profile(&second);
        assert!(p.rebind(&app, &next));
        assert!(p.launch_profiles[&id].matches(&next));
        assert!(p.remove_profile(&id) && !p.favorite(&id));
        assert_eq!(p.aliases["term"], ["other"]);
        assert!(p.history.is_empty() && p.valid_profiles());
    }

    fn filter(condition: Condition, action: Visibility) -> DisplayRule {
        DisplayRule {
            name: "样本".into(),
            enabled: true,
            condition,
            action,
            expires: None,
        }
    }

    #[test]
    fn visibility_is_ordered_and_never_grants_access_or_approval() {
        let mut app = example();
        let mut p = Preferences {
            discovery: Discovery::Smart,
            ..Default::default()
        };
        let id = app.target.id.clone();
        let mut show = filter(Condition::Application(id.clone()), Visibility::Show);
        show.expires = Some(500);
        let hide = filter(Condition::Wildcard("*.exe".into()), Visibility::Hide);
        p.display_rules = vec![show.clone(), hide.clone()].try_into().unwrap();
        assert_eq!(p.display_rules.next_expiry(499), Some(500));
        assert_eq!(app.decision(&p, 499), (AppState::Included, Some(0)));
        assert_eq!(app.decision(&p, 500), (AppState::Hidden, Some(1)));
        assert_eq!(p.display_rules.next_expiry(500), None);
        assert!(p.approved_apps.is_empty() && p.files.roots.is_empty());
        app.changed = true;
        assert_eq!(app.state_at(&p, 499), AppState::Included);
        app.changed = false;
        app.elevated = true;
        assert_eq!(app.state_at(&p, 499), AppState::Review);
        app.elevated = false;
        p.discovery = Discovery::Review;
        assert_eq!(app.state_at(&p, 499), AppState::Review);
        p.discovery = Discovery::Smart;
        p.display_rules = vec![hide.clone(), show.clone()].try_into().unwrap();
        assert_eq!(app.decision(&p, 499), (AppState::Hidden, Some(0)));
        p.approved_apps.insert(id.clone());
        assert_eq!(app.decision(&p, 499), (AppState::Included, None));
        app.health = Health::Missing;
        assert_eq!(app.state_at(&p, 499), AppState::Broken);
        p.hidden_apps.insert(id);
        assert_eq!(app.decision(&p, 499), (AppState::Hidden, None));
        show.enabled = false;
        p.display_rules = vec![show].try_into().unwrap();
        assert_eq!(p.display_rules.next_expiry(499), None);
    }

    #[test]
    fn display_conditions_match_program_not_shortcut_or_similar_directory() {
        let mut app = example();
        app.program = r"C:\Apps\编辑器\TeSt.exe".into();
        app.metadata.company = "Example Inc".into();
        app.sources.push(Source {
            kind: SourceKind::Shortcuts,
            root: r"C:\Apps".into(),
            path: r"C:\Apps\alias.lnk".into(),
        });
        app.target.destination = Destination::Link(app.sources[0].path.clone());
        let matches = |condition| {
            CompiledRule::try_from(filter(condition, Visibility::Hide))
                .unwrap()
                .matches(&app)
        };
        for condition in [
            Condition::Directory(r"c:\APPS".into()),
            Condition::Directory(r"C:\Apps\编辑器\".into()),
            Condition::Wildcard("te?t.*".into()),
            Condition::Regex(r"^test\.exe$".into()),
            Condition::Publisher("example inc".into()),
            Condition::Source(SourceKind::Shortcuts),
        ] {
            assert!(matches(condition));
        }
        for condition in [
            Condition::Directory(r"c:\App".into()),
            Condition::Wildcard("*.lnk".into()),
            Condition::Wildcard("st.exe".into()),
            Condition::Wildcard("Te*t+exe".into()),
            Condition::Publisher("Example".into()),
            Condition::Application("app:other".into()),
            Condition::Source(SourceKind::Indexed),
        ] {
            assert!(!matches(condition));
        }
    }

    #[test]
    fn invalid_or_oversized_display_filters_are_rejected_even_when_paused() {
        for condition in [
            Condition::Regex("(".into()),
            Condition::Regex("a{9999999}".into()),
            Condition::Regex("a".repeat(257)),
            Condition::Wildcard(r"C:\*.exe".into()),
            Condition::Directory(r"relative\path".into()),
            Condition::Directory(r"C:\Apps\..\Users".into()),
            Condition::Publisher("\n".into()),
        ] {
            let mut draft = filter(condition, Visibility::Hide);
            draft.enabled = false;
            assert!(CompiledRule::try_from(draft).is_err());
        }
        let one = filter(Condition::Source(SourceKind::Folder), Visibility::Hide);
        assert!(DisplayRules::try_from(vec![one; DisplayRules::LIMIT + 1]).is_err());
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
    fn manual_conflicts_never_replace_a_path_or_identity() {
        let mut app = example();
        let mut p = Preferences::default();
        assert!(p.manual_conflict(&app).is_some());
        app.program_id = Some(app.target.id.clone());
        app.sources.push(Source {
            kind: SourceKind::Manual,
            root: app.program.clone(),
            path: app.program.clone(),
        });
        p.hidden_apps.insert(app.target.id.clone());
        assert_eq!(p.manual_conflict(&app), None);
        assert_eq!(app.state(&p), AppState::Hidden);
        p.manual_apps
            .insert(app.target.id.clone(), r"D:\Other\test.exe".into());
        assert!(p.manual_conflict(&app).is_some());
        p.manual_apps.clear();
        p.manual_apps
            .insert("app:old".into(), r"c:/APPS/TEST.exe".into());
        assert!(p.manual_conflict(&app).is_some());
        assert!(p.approved_apps.is_empty() && p.folders.is_empty());
    }

    #[test]
    fn folder_style_uses_one_source_and_preserves_identity_and_manual_names() {
        let mut a = example();
        let mut p = Preferences::default();
        a.target.title = "终端".into();
        for (root, label, weight) in [
            (r"C:\Apps", "通用", FolderWeight::Lower),
            (r"C:\Apps\项目甲", "开发", FolderWeight::Higher),
        ] {
            a.sources.push(Source {
                kind: SourceKind::Folder,
                root: root.into(),
                path: r"C:\Apps\项目甲\tool.exe".into(),
            });
            p.folders.push(root.into());
            p.folder_rules.insert(
                root.into(),
                FolderRule {
                    category: label.into(),
                    weight,
                    template: "{name} · {folder} · {category}".into(),
                    ..Default::default()
                },
            );
        }
        let item = a.launch_target(&p);
        assert_eq!(item.title, "终端 · 项目甲 · 开发");
        assert_eq!(item.folder_weight, FolderWeight::Higher);
        assert_eq!(item.id, a.target.id);
        assert_eq!(item.destination, a.target.destination);
        assert_eq!(a.target.title, "终端");
        p.primary_sources
            .insert(a.target.id.clone(), a.sources[0].preference_key().unwrap());
        assert_eq!(a.display(&p), "终端 · Apps · 通用");
        p.app_names.insert(a.target.id.clone(), "自己的别名".into());
        let manual = a.launch_target(&p);
        assert_eq!(manual.title, "自己的别名");
        assert_eq!(manual.folder_weight, FolderWeight::Lower);
        assert!(manual.keywords.contains("通用") && manual.keywords.contains("终端"));
        p.folder_rules.clear();
        assert_eq!(a.launch_target(&p).folder_weight, FolderWeight::Normal);
        assert_eq!(a.category(&p), "");
    }

    #[test]
    fn template_values_are_literal_and_invalid_placeholders_are_rejected() {
        let root = std::path::Path::new(r"D:\工具");
        let mut rule = FolderRule {
            template: "{name} {category}".into(),
            category: "{folder}".into(),
            ..Default::default()
        };
        assert_eq!(rule.title("A{name}", root), "A{name} {folder}");
        for pattern in ["{}", "{path}", "abc}", "{{name}}", "{name", "{Name}", "\n"] {
            rule.template = pattern.into();
            assert!(!rule.valid());
        }
        rule.template = "{category}".into();
        rule.category.clear();
        assert_eq!(rule.title("A", root), "A");
        rule.category = "长".repeat(33);
        assert!(!rule.valid());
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
        assert_eq!(app.state(&p), AppState::Included);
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
        p.label_favorite("old", "收藏 A", "").unwrap();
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
        assert_eq!(p.collection.display("app:new", ""), "收藏 A");
        assert_eq!(p.history[0].id, "old");
    }
}

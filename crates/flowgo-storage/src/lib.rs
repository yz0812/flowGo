//! Single writer and replace-on-commit preferences in the current user's data directory.
#![forbid(unsafe_code)]
pub mod applications;
pub mod clipboard;
pub mod deployment;
pub mod portable;
pub mod recovery;
pub mod update;
use flowgo_core::Preferences;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub struct Instance(File);
impl Instance {
    pub fn acquire(root: &Path) -> io::Result<Option<Self>> {
        fs::create_dir_all(root)?;
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("desktop.lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(file))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e),
        }
    }
}
impl Drop for Instance {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    preferences: Preferences,
}

const MAX_BYTES: u64 = 4 * 1024 * 1024;
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn parse(bytes: &[u8]) -> io::Result<Document> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    let mut doc: Document = serde_json::from_slice(bytes).map_err(|_| {
        // A newer schema may no longer share any fields with Document.
        #[derive(Deserialize)]
        struct Header {
            version: u64,
        }
        if serde_json::from_slice::<Header>(bytes).is_ok_and(|header| header.version > 1) {
            io::ErrorKind::Unsupported.into()
        } else {
            invalid()
        }
    })?;
    match doc.version {
        0 => doc.version = 1, // Pre-release settings without the new optional fields.
        1 => (),
        _ => return Err(io::ErrorKind::Unsupported.into()),
    }
    // A stale or conflicting grant never invalidates otherwise readable settings.
    doc.preferences.prune_quick();
    let p = &doc.preferences;
    if !p.layout.valid()
        || !p.hotkeys.valid(p.shortcut)
        || !p.window_position.valid()
        || !p.files.valid()
        || !p.bookmarks.valid()
        || !p.clipboard.valid()
        || !p.plugins.valid()
        || !p.collection.valid(&p.favorites)
        || !p.valid_app_display()
        || !p.valid_profiles()
        || p.alias_defaults.iter().any(|(name, id)| {
            !p.aliases
                .get(name)
                .is_some_and(|ids| ids.len() > 1 && ids.first() == Some(id))
        })
        || p.saved_searches
            .iter()
            .any(|r| !r.valid_scope() || r.limit != 250 || r.offset != 0 || r.input.len() > 4096)
        || p.folders.iter().any(|x| !x.is_absolute())
        || p.folder_rules
            .iter()
            .any(|(path, rule)| !p.folders.contains(path) || !rule.valid())
        || p.manual_apps.values().any(|path| {
            !path.is_absolute()
                || !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        })
        || p.history.len() > 200
        || p.favorites.iter().any(String::is_empty)
        || p.aliases
            .iter()
            .any(|(a, v)| a.trim().is_empty() || v.is_empty())
    {
        return Err(invalid());
    }
    Ok(doc)
}

use read_local_file as read;
pub fn read_local_file(path: &Path) -> io::Result<Vec<u8>> {
    recovery::read_local(path).map(|(bytes, _)| bytes)
}

/// Keep the old document intact until the replacement has been flushed.
/// A crashed writer only leaves an unreferenced temporary file.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    atomic_write_with(path, |f| f.write_all(bytes), || true)
}

/// Streaming variant. An expired writer cannot replace a live document after fsync.
pub fn atomic_write_with(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
    current: impl FnOnce() -> bool,
) -> io::Result<()> {
    let temp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let mut file = File::create_new(&temp)?;
    let written = write(&mut file).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| {
        if !current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        fs::rename(&temp, path)
    });
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

/// Publish a completed export without replacing a destination created during the write.
pub fn export_new(
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
    current: impl Fn() -> bool,
) -> io::Result<()> {
    use flowgo_platform::windows;
    let parent = path.parent().ok_or_else(invalid)?;
    let dir = windows::directory_identity(parent)?;
    if !windows::fixed_path(path) || path.try_exists()? || !current() {
        return Err(invalid());
    }
    let _directory = windows::PinnedDirectory::open(parent, &dir)?;
    let tmp = parent.join(format!(".flowgo-{}.tmp", Uuid::new_v4()));
    let mut f = File::create_new(&tmp)?;
    let id = windows::file_identity(&tmp);
    let cleanup_id = id.as_ref().ok().cloned();
    let written = id.and_then(|id| {
        write(&mut f)?;
        f.sync_all()?;
        Ok(id)
    });
    drop(f);
    let result = written.and_then(|id| {
        if !current() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        windows::move_checked(&tmp, &id, &dir, path, &dir)
    });
    if result.is_err() && cleanup_id.is_some_and(|id| windows::file_identity(&tmp).ok() == Some(id))
    {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub struct Store {
    path: PathBuf,
}

/// Include only the explicitly portable portion of preferences. A future field
/// cannot enter the export by default.
fn exportable(id: &str) -> bool {
    matches!(
        id,
        "explorer"
            | "terminal"
            | "notepad"
            | "calculator"
            | "paint"
            | "settings"
            | "snip"
            | "downloads"
    ) || id.strip_prefix("app:").is_some_and(|s| {
        s.len() >= 40 && s.len() <= 80 && s.chars().all(|c| c.is_ascii_hexdigit() || c == ':')
    })
}
pub fn export_settings(p: &Preferences, path: &Path) -> io::Result<()> {
    if !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
    {
        return Err(invalid());
    }
    let aliases = p
        .aliases
        .iter()
        .filter_map(|(key, values)| {
            if key.contains(['/', '\\', ':']) || key.chars().any(char::is_control) {
                return None;
            }
            let ids: Vec<_> = values.iter().filter(|id| exportable(id)).collect();
            (!ids.is_empty()).then_some((key, ids))
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let alias_defaults = p
        .alias_defaults
        .iter()
        .filter(|(name, id)| {
            aliases
                .get(name)
                .is_some_and(|ids| ids.len() > 1 && ids.first() == Some(id))
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut collection = p.collection.clone();
    collection.labels.retain(|id, _| exportable(id));
    let payload = serde_json::json!({
        "collection":collection,
        "format":"flowGo-settings","version":1,"appearance":p.appearance,"accent":p.accent,"language":p.language,"home":p.home,
        "shortcut":p.shortcut,"hide_on_blur":p.hide_on_blur,"private":p.private,"errors":p.errors,
        "favorites":p.favorites.iter().filter(|id|exportable(id)).collect::<Vec<_>>(),"aliases":aliases,"alias_defaults":alias_defaults
    });
    let bytes = serde_json::to_vec_pretty(&payload)?;
    let mut file = File::create_new(path)?;
    let result = file.write_all(&bytes).and_then(|_| file.sync_all());
    drop(file);
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

/// Accept only the existing version-one export projection. Merge new bindings
/// without changing local choices, grants, credentials or history.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    format: String,
    version: u32,
    appearance: flowgo_core::Appearance,
    accent: flowgo_core::Accent,
    language: flowgo_core::Language,
    home: flowgo_core::Home,
    hide_on_blur: bool,
    #[serde(rename = "private")]
    _private: bool,
    #[serde(rename = "errors")]
    _errors: bool,
    #[serde(rename = "shortcut")]
    _shortcut: flowgo_core::Shortcut,
    favorites: Vec<String>,
    aliases: std::collections::BTreeMap<String, Vec<String>>,
    #[serde(rename = "alias_defaults")]
    _defaults: std::collections::BTreeMap<String, String>,
    collection: flowgo_core::favorites::Collection,
}
pub fn import_settings(p: &Preferences, bytes: &[u8]) -> io::Result<(Preferences, usize)> {
    if bytes.len() > MAX_BYTES as usize {
        return Err(invalid());
    }
    let input: Export = serde_json::from_slice(bytes)?;
    if input.version != 1
        || input.format != "flowGo-settings"
        || !input.collection.valid(&input.favorites)
        || !input
            .favorites
            .iter()
            .chain(input.aliases.values().flatten())
            .all(|id| exportable(id))
    {
        return Err(invalid());
    }
    let mut result = p.clone();
    result.appearance = input.appearance;
    result.home = input.home;
    result.accent = input.accent;
    result.language = input.language;
    result.hide_on_blur = input.hide_on_blur;
    let mut conflicts = 0;
    for group in input.collection.groups {
        if !result
            .collection
            .groups
            .iter()
            .any(|g| g.to_lowercase() == group.to_lowercase())
        {
            result.collection.groups.push(group)
        }
    }
    for id in input.favorites {
        if result.favorite(&id) {
            conflicts += 1;
            continue;
        }
        if let Some(label) = input.collection.labels.get(&id) {
            let mut label = label.clone();
            if let Some(existing) = result
                .collection
                .groups
                .iter()
                .find(|g| g.to_lowercase() == label.category.to_lowercase())
            {
                label.category = existing.clone()
            }
            result.collection.labels.insert(id.clone(), label);
        }
        result.favorites.push(id);
    }
    for (alias, ids) in input.aliases {
        if alias != alias.to_lowercase()
            || !flowgo_core::quick::valid_alias(&alias)
            || ids.is_empty()
        {
            return Err(invalid());
        }
        if result.aliases.contains_key(&alias)
            || result.parameter_aliases.contains_key(&alias)
            || result
                .quick_aliases
                .keys()
                .any(|name| name.starts_with(&alias) || alias.starts_with(name))
        {
            conflicts += 1;
            continue;
        }
        result.aliases.insert(alias, ids);
    }
    let checked = parse(&serde_json::to_vec(&Document {
        version: 1,
        preferences: result.clone(),
    })?)?;
    if checked.preferences != result {
        return Err(invalid());
    }
    Ok((result, conflicts))
}

impl Store {
    pub fn new(root: &Path) -> Self {
        Self {
            path: root.join("config").join("settings.json"),
        }
    }
    pub fn load(&self) -> io::Result<Preferences> {
        self.load_or_else(Preferences::default)
    }
    pub fn load_or_else(&self, defaults: impl FnOnce() -> Preferences) -> io::Result<Preferences> {
        match read(&self.path) {
            Ok(bytes) => Ok(parse(&bytes)?.preferences),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(defaults()),
            Err(e) => Err(e),
        }
    }
    pub fn previous(&self) -> io::Result<Preferences> {
        Ok(parse(&read(&self.path.with_extension("previous"))?)?.preferences)
    }
    pub fn restore_candidate(&self, p: &Preferences) -> io::Result<Preferences> {
        self.merge_presentation(self.previous()?, p)
    }
    fn merge_presentation(&self, mut old: Preferences, p: &Preferences) -> io::Result<Preferences> {
        // Profile bindings are local to the current document. Never restore stale ids.
        old.favorites.extend(
            p.favorites
                .iter()
                .filter(|id| p.launch_profiles.contains_key(*id))
                .cloned(),
        );
        for (id, label) in &p.collection.labels {
            if p.launch_profiles.contains_key(id) {
                let mut label = label.clone();
                if !label.category.is_empty()
                    && !old.collection.groups.contains(&label.category)
                    && old.collection.set_group(None, &label.category).is_err()
                {
                    label.category.clear();
                }
                old.collection.labels.insert(id.clone(), label);
            }
        }
        for (name, ids) in &p.aliases {
            if ids.iter().any(|id| p.launch_profiles.contains_key(id)) {
                old.aliases.insert(name.clone(), ids.clone());
                old.alias_defaults.remove(name);
                if let Some(id) = p.alias_defaults.get(name) {
                    old.alias_defaults.insert(name.clone(), id.clone());
                }
            }
        }
        // Restore presentation and bindings only. User-granted scopes, startup,
        // arguments, privacy settings and history stay with the running instance.
        Ok(Preferences {
            appearance: old.appearance,
            language: old.language,
            accent: old.accent,
            home: old.home,
            hide_on_blur: old.hide_on_blur,
            window_position: old.window_position,
            shortcut: old.shortcut,
            hotkeys: old.hotkeys,
            favorites: old.favorites,
            collection: old.collection,
            aliases: old.aliases,
            alias_defaults: old.alias_defaults,
            quick_aliases: Default::default(),
            parameter_aliases: Default::default(),
            ..p.clone()
        })
    }
    pub fn save(&self, p: &Preferences) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(&Document {
            version: 1,
            preferences: p.clone(),
        })?;
        let decoded = parse(&bytes)?.preferences;
        if decoded.quick_aliases != p.quick_aliases
            || decoded.parameter_aliases != p.parameter_aliases
        {
            return Err(invalid());
        }
        fs::create_dir_all(self.path.parent().unwrap())?;
        let prior_bytes = match read(&self.path) {
            Ok(old) => {
                let mut prior = parse(&old)?;
                if old == bytes {
                    return Ok(());
                }
                // History writes must not replace the recovery point, nor may
                // clearing history leave a copy in a recovery file.
                let mut next = p.clone();
                next.history.clear();
                prior.preferences.history.clear();
                if prior.preferences != next {
                    self.checkpoint(&prior.preferences)?;
                }
                Some(old)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        atomic_write_with(
            &self.path,
            |f| f.write_all(&bytes),
            || match read(&self.path) {
                Ok(current) => prior_bytes.as_ref() == Some(&current),
                Err(e) => prior_bytes.is_none() && e.kind() == io::ErrorKind::NotFound,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quick_consent_is_local_and_never_recovered_or_exported() -> io::Result<()> {
        use flowgo_core::quick::{Grant, QuickTarget, Trigger};
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let store = Store::new(&dir);
        let mut p = Preferences::default();
        let id = format!("app:{}", "a".repeat(40));
        p.aliases.insert("vm".into(), vec![id.clone()]);
        p.aliases.insert("demo".into(), vec![id.clone()]);
        p.parameter_aliases.insert("demo".into(), id.clone());
        p.quick_aliases.insert(
            "vm".into(),
            Grant {
                target: QuickTarget {
                    id: id.clone(),
                    program_id: id,
                    policy: Default::default(),
                    program: r"C:\Samples\SynthTerm.exe".into(),
                },
                trigger: Trigger::Delay(400),
            },
        );
        store.save(&p)?;
        assert_eq!(store.load()?, p);
        p.hide_on_blur = !p.hide_on_blur;
        store.save(&p)?;
        assert!(store.previous()?.quick_aliases.is_empty());
        assert!(store.previous()?.parameter_aliases.is_empty());
        assert!(store.restore_candidate(&p)?.parameter_aliases.is_empty());
        assert!(store.restore_candidate(&p)?.quick_aliases.is_empty());
        let export = dir.join("export.json");
        export_settings(&p, &export)?;
        for path in [export, store.path.with_extension("previous")] {
            let bytes = fs::read_to_string(path)?;
            assert!(
                bytes.contains("vm")
                    && !bytes.contains("quick_aliases")
                    && !bytes.contains("parameter_aliases")
                    && !bytes.contains("SynthTerm")
            );
        }
        p.aliases.clear();
        assert!(store.save(&p).is_err());
        assert!(store.load()?.quick_aliases.contains_key("vm"));
        fs::remove_dir_all(dir)
    }

    #[test]
    fn explicit_alias_defaults_must_match_the_first_binding() -> io::Result<()> {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let store = Store::new(&dir);
        let mut p = Preferences::default();
        p.aliases
            .insert("run".into(), vec!["terminal".into(), "notepad".into()]);
        p.alias_defaults.insert("run".into(), "notepad".into());
        assert!(store.save(&p).is_err());
        p.alias_defaults.insert("run".into(), "terminal".into());
        store.save(&p)?;
        let saved = store.load()?;
        assert_eq!(saved.alias_default("run"), Some("terminal"));
        p.alias_defaults.clear();
        store.save(&p)?;
        assert_eq!(
            store.restore_candidate(&p)?.alias_defaults,
            saved.alias_defaults
        );
        fs::remove_dir_all(dir)
    }
    #[test]
    fn launch_data_stays_local_and_recovery_keeps_live_bindings() -> io::Result<()> {
        use flowgo_core::launch::*;
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let store = Store::new(&dir);
        let id = new_id();
        let mut p = Preferences::default();
        let mut environment = ProcessEnvironment::default();
        environment.variables.push(Variable {
            name: "SAMPLE".into(),
            value: Some("local-sample-value".into()),
        });
        p.launch_profiles.insert(
            id.clone(),
            LaunchProfile {
                dynamic: false,
                application: "app:owner".into(),
                program_id: "app:program".into(),
                name: "local-profile".into(),
                arguments: vec!["local-arg".into()],
                working_dir: None,
                environment,
                independent: false,
                policy: Default::default(),
            },
        );
        let mut legacy = serde_json::to_value(&p.launch_profiles[&id])?;
        legacy.as_object_mut().unwrap().remove("dynamic");
        legacy["arguments"] = serde_json::json!(["{clipboard}"]);
        let literal: LaunchProfile = serde_json::from_value(legacy)?;
        assert!(!literal.dynamic);
        assert_eq!(
            literal.expand(|_| unreachable!()).unwrap().arguments,
            ["{clipboard}"]
        );
        p.launch_profiles.get_mut(&id).unwrap().dynamic = true;
        let key = EnvironmentGroup::new_id();
        let group = EnvironmentGroup {
            name: "local-environment".into(),
            ..Default::default()
        };
        p.save_group(key.clone(), group.clone()).unwrap();
        assert!(p.save_group(EnvironmentGroup::new_id(), group).is_err());
        let env = &mut p.launch_profiles.get_mut(&id).unwrap().environment;
        env.group = Some(key.clone());
        env.credentials.push(CredentialRef {
            name: "DEMO_AUTH".into(),
            reference: "local-credential".into(),
        });
        assert!(p.delete_group(&key).is_err());
        let mut invalid = p.clone();
        invalid.environment_groups.clear();
        assert!(store.save(&invalid).is_err());
        p.toggle_favorite(&id);
        p.collection.set_group(None, "常用").unwrap();
        p.label_favorite(&id, "local-favorite", "常用").unwrap();
        p.aliases.insert("localalias".into(), vec![id.clone()]);
        p.record_success(&id, 5);
        store.save(&p)?;
        assert_eq!(store.load()?, p);
        p.hide_on_blur = !p.hide_on_blur;
        store.save(&p)?;
        let export = dir.join("export.json");
        export_settings(&p, &export)?;
        for path in [export, store.path.with_extension("previous")] {
            let text = fs::read_to_string(path)?;
            for data in [
                &id,
                "localalias",
                "local-sample-value",
                "local-arg",
                "local-favorite",
                "local-profile",
                "local-environment",
                "local-credential",
            ] {
                assert!(!text.contains(data));
            }
        }
        let restored = store.restore_candidate(&p)?;
        assert!(restored.favorite(&id) && restored.valid_profiles());
        assert_eq!(restored.collection, p.collection);
        assert_eq!(restored.aliases, p.aliases);
        assert_eq!(restored.launch_profiles, p.launch_profiles);
        assert_eq!(restored.environment_groups, p.environment_groups);
        p.arguments.insert(id.clone(), vec![]);
        assert!(store.save(&p).is_err());
        p.arguments.clear();
        p.launch_profiles.clear();
        assert!(store.save(&p).is_err());
        fs::remove_dir_all(dir)
    }
    #[test]
    fn failed_and_cancelled_streams_keep_the_last_commit() -> io::Result<()> {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&dir)?;
        let dest = dir.join("sample");
        atomic_write(&dest, b"old")?;
        for cancel in [false, true] {
            let result = atomic_write_with(
                &dest,
                |f| {
                    f.write_all(b"partial")?;
                    if cancel {
                        Ok(())
                    } else {
                        Err(io::ErrorKind::FileTooLarge.into())
                    }
                },
                || !cancel,
            );
            assert!(result.is_err());
            assert_eq!(fs::read(&dest)?, b"old");
            assert_eq!(fs::read_dir(&dir)?.count(), 1);
        }
        fs::remove_file(dest)?;
        fs::remove_dir(dir)
    }
    #[test]
    fn legacy_sources_and_folder_rules_are_compatible() {
        let old =
            parse(br#"{"version":1,"preferences":{"folders":["C:\\Tools"],"shortcuts":false}}"#)
                .unwrap()
                .preferences;
        assert!(old.launch_profiles.is_empty());
        assert_eq!(old.folder_rule(&old.folders[0]).depth, 4);
        assert!(!old.shortcuts && !old.source_options.program_files && !old.source_options.path);
        assert!(old.source_options.system);
        assert!(!old.auto_versions && old.separate_versions.is_empty());
        assert!(parse(br#"{"version":1,"preferences":{"folders":["C:\\Tools"],"folder_rules":{"C:\\Tools":{"depth":99}}}}"#).is_err());
        assert!(
            parse(br#"{"version":1,"preferences":{"folder_rules":{"C:\\Tools":{}}}}"#).is_err()
        );
    }

    #[test]
    fn legacy_search_defaults_to_strict_and_mode_survives_restart() -> io::Result<()> {
        use flowgo_core::search::MatchMode;
        let mut p =
            parse(br#"{"version":1,"preferences":{"search":{"grouped":false}}}"#)?.preferences;
        assert_eq!(p.search.match_mode, MatchMode::Strict);
        assert!(!p.search.grouped);
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let store = Store::new(&dir);
        for mode in [MatchMode::Relaxed, MatchMode::Strict] {
            p.search.match_mode = mode;
            store.save(&p)?;
            assert_eq!(store.load()?.search, p.search);
        }
        fs::remove_dir_all(dir)
    }

    #[test]
    fn language_defaults_and_local_restore_do_not_change_user_text() -> io::Result<()> {
        use flowgo_core::Language;
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let store = Store::new(&dir);
        let mut p = parse(br#"{"version":1,"preferences":{}}"#)?.preferences;
        assert_eq!(p.language, Language::System);
        assert!(p.language.english(true) && !p.language.english(false));
        p.aliases
            .insert("设置".to_owned(), vec!["notepad".to_owned()]);
        p.language = Language::English;
        assert!(p.language.english(false));
        store.save(&p)?;
        assert_eq!(store.load()?, p);
        p.language = Language::SimplifiedChinese;
        assert!(!p.language.english(true));
        store.save(&p)?;
        let restored = store.restore_candidate(&store.load()?)?;
        assert_eq!(restored.language, Language::English);
        assert_eq!(restored.aliases, p.aliases);
        fs::remove_dir_all(dir)
    }

    #[test]
    fn accent_survives_restart_and_local_recovery() -> io::Result<()> {
        use flowgo_core::{Accent, Appearance};
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let store = Store::new(&dir);
        let mut p = parse(br#"{"version":1,"preferences":{"appearance":"Dark"}}"#)?.preferences;
        assert_eq!(p.accent, Accent::Green);
        p.accent = Accent::Custom([0, 32, 255]);
        store.save(&p)?;
        assert_eq!(store.load()?, p);
        assert_eq!(recovery::projection(&p).accent, p.accent);
        store.save(&Preferences {
            accent: Accent::Windows,
            ..p.clone()
        })?;
        let next = store.load()?;
        assert_eq!(
            (next.appearance, next.accent),
            (Appearance::Dark, Accent::Windows)
        );
        assert_eq!(store.restore_candidate(&next)?.accent, p.accent);
        fs::remove_dir_all(dir)
    }

    #[test]
    fn legacy_display_settings_are_empty_and_bad_patterns_fail_loading() {
        let legacy = parse(br#"{"version":1,"preferences":{}}"#).unwrap();
        assert!(legacy.preferences.display_rules.entries().is_empty());
        assert!(
            parse(
                br#"{"version":1,"preferences":{"display_rules":[{
            "name":"test","enabled":true,"action":"Show","condition":{"Regex":"("},"expires":null
        }]}}"#
            )
            .is_err()
        );
    }

    #[test]
    fn export_and_restore_never_regrant_sources_or_recover_history() -> io::Result<()> {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let store = Store::new(&dir);
        let mut p = Preferences {
            folders: vec![dir.join("private-dir")],
            ..Default::default()
        };
        p.folder_rules.insert(
            p.folders[0].clone(),
            flowgo_core::applications::FolderRule {
                name: "private-rule".into(),
                ..Default::default()
            },
        );
        use flowgo_core::applications::{Condition, DisplayRule, Visibility};
        p.display_rules = vec![DisplayRule {
            name: "private-filter".into(),
            condition: Condition::Regex("private-expression".into()),
            action: Visibility::Hide,
            enabled: true,
            expires: None,
        }]
        .try_into()
        .unwrap();
        p.app_names.insert("app:1".into(), "private-name".into());
        p.version_groups.insert(
            "app:1".into(),
            ["app:1".to_owned(), "app:2".to_owned()].into(),
        );
        p.primary_sources.insert("app:1".into(), "a".repeat(64));
        p.separate_versions.insert("app:split".into());
        p.record_success("private-history", 1);
        p.aliases.insert("np".into(), vec!["notepad".into()]);
        p.arguments
            .insert("notepad".into(), vec!["private-arg".into()]);
        p.search.windows = true;
        p.clipboard.history = true;
        p.clipboard.suggestions = true;
        p.clipboard.excluded.push(dir.join("private-exclude.exe"));
        p.bookmarks.enabled = true;
        p.bookmarks.sources.push(flowgo_core::bookmarks::Grant {
            browser: flowgo_core::bookmarks::Browser::Chrome,
            profile: "private-profile".into(),
            path: dir.join("Bookmarks"),
            directory: format!("dir:{}", "a".repeat(40)),
        });
        store.save(&p)?;
        assert_eq!(store.load()?.bookmarks, p.bookmarks);
        assert!(store.load()?.search.windows);
        assert_eq!(store.load()?.display_rules, p.display_rules);
        let dest = dir.join("backup.json");
        export_settings(&p, &dest)?;
        assert_eq!(
            export_settings(&p, &dest).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let text = fs::read_to_string(&dest)?;
        assert!(text.contains("np"));
        for value in [
            "private-dir",
            "private-rule",
            "private-filter",
            "private-expression",
            "display_rules",
            "private-name",
            "primary_sources",
            "app:split",
            "private-history",
            "private-profile",
            "private-exclude.exe",
            "clipboard",
            "Bookmarks",
            "windows",
            "private-arg",
            "folders",
            "history",
            "arguments",
            "autostart",
        ] {
            assert!(!text.contains(value));
        }
        p.folders.clear();
        p.folder_rules.clear();
        p.history.clear();
        p.arguments.clear();
        p.home = flowgo_core::Home::Minimal;
        p.private = true;
        p.search.windows = false;
        p.bookmarks = Default::default();
        p.clipboard = Default::default();
        store.save(&p)?;
        assert!(store.previous()?.clipboard.is_default());
        assert!(store.restore_candidate(&p)?.clipboard.is_default());
        assert!(store.previous()?.bookmarks.is_default());
        assert!(store.restore_candidate(&p)?.bookmarks.is_default());
        let restored = store.restore_candidate(&p)?;
        assert!(restored.folders.is_empty() && restored.private && restored.arguments.is_empty());
        assert_eq!(restored.home, flowgo_core::Home::Grid);
        assert!(!store.previous()?.search.windows && !restored.search.windows);
        assert!(store.previous()?.history.is_empty());
        assert!(store.previous()?.folder_rules.is_empty());
        assert!(store.previous()?.display_rules.entries().is_empty());
        assert_eq!(restored.display_rules, p.display_rules);
        assert!(
            store.previous()?.app_names.is_empty() && store.previous()?.version_groups.is_empty()
        );
        assert!(store.previous()?.primary_sources.is_empty());
        assert!(store.previous()?.separate_versions.is_empty());
        assert_eq!(restored.separate_versions, p.separate_versions);
        assert_eq!(restored.primary_sources, p.primary_sources);
        assert_eq!(restored.version_groups, p.version_groups);
        assert_eq!(restored.app_names, p.app_names);
        store.save(&restored)?;
        assert_eq!(store.restore_candidate(&restored)?.home, p.home);
        fs::remove_file(dest)?;
        fs::remove_dir_all(dir.join("backups"))?;
        fs::remove_file(&store.path)?;
        fs::remove_file(store.path.with_extension("previous"))?;
        fs::remove_dir(dir.join("config"))?;
        fs::remove_dir(dir)
    }
    #[test]
    fn single_instance_releases_on_drop() -> io::Result<()> {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let first = Instance::acquire(&dir)?.unwrap();
        assert!(Instance::acquire(&dir)?.is_none());
        drop(first);
        drop(Instance::acquire(&dir)?.unwrap());
        fs::remove_file(dir.join("desktop.lock"))?;
        fs::remove_dir(dir)
    }
    #[test]
    fn migration_and_rollback_do_not_overwrite_invalid_or_future_settings() -> io::Result<()> {
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let store = Store::new(&dir);
        fs::create_dir_all(dir.join("config"))?;
        fs::write(
            &store.path,
            br#"{"version":0,"preferences":{"private":true}}"#,
        )?;
        let mut p = store.load()?;
        assert!(p.private && !p.autostart);
        p.onboarded = true;
        store.save(&p)?;
        assert_eq!(store.load()?, p);
        assert!(!store.previous()?.onboarded);
        fs::write(store.path.with_extension("tmp"), b"partial")?;
        assert_eq!(store.load()?, p);
        for data in ["bad", r#"{"version":55,"preferences":{}}"#] {
            fs::write(&store.path, data)?;
            assert!(store.load().is_err() && store.save(&p).is_err());
            assert_eq!(fs::read_to_string(&store.path)?, data);
        }
        for ext in ["json", "previous", "tmp"] {
            fs::remove_file(store.path.with_extension(ext))?;
        }
        fs::remove_dir(dir.join("config"))?;
        fs::remove_dir(dir)
    }

    #[test]
    fn hotkeys_roundtrip_and_rejects_invalid_or_duplicate_bindings() -> io::Result<()> {
        use flowgo_core::hotkeys::{HotkeyChord, HotkeySlot, VK_SPACE};
        let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let store = Store::new(&dir);
        let default_json = serde_json::to_string(&Preferences::default())?;
        assert!(!default_json.contains("hotkeys"));

        let mut p = Preferences::default();
        p.set_hotkey_chord(
            HotkeySlot::Launcher,
            Some(HotkeyChord::new(true, true, false, VK_SPACE)),
        );
        p.set_hotkey_chord(
            HotkeySlot::Files,
            Some(HotkeyChord::new(true, false, true, b'F'.into())),
        );
        p.hotkeys.set_override(HotkeySlot::Launcher, true);
        store.save(&p)?;
        assert_eq!(store.load()?, p);

        let mut dup = p.clone();
        dup.hotkeys.clipboard = dup.hotkeys.files;
        assert!(store.save(&dup).is_err());

        let mut orphan_override = p.clone();
        orphan_override.hotkeys.clipboard = None;
        orphan_override.hotkeys.clipboard_override = true;
        assert!(store.save(&orphan_override).is_err());

        fs::remove_dir_all(dir)
    }
}

//! Establish a baseline after discovery, without blocking the first search.
use super::*;
use flowgo_core::{
    Discovery,
    applications::{Health, SourceKind, Visibility},
};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

pub(super) type Checks = HashMap<String, Option<String>>;

#[derive(Default)]
pub(super) struct Verifier {
    generation: Generation,
    failed: HashSet<String>,
}

impl Verifier {
    pub(super) fn cancel(&mut self) {
        self.generation.cancel();
        self.failed.clear();
    }
}

fn plain(app: &Application) -> bool {
    app.health == Health::Available
        && !app.elevated
        && app.arguments.is_empty()
        && app.program_id.is_some()
        && match &app.target.destination {
            Destination::Program(path) => {
                path == &app.program && app.working_dir.as_os_str().is_empty()
            }
            Destination::Link(_) => {
                app.target.shortcut_program.as_ref() == Some(&app.program)
                    && (app.working_dir.as_os_str().is_empty()
                        || app.program.parent() == Some(&app.working_dir))
            }
            _ => false,
        }
        && app.sources.iter().any(|s| {
            !matches!(
                s.kind,
                SourceKind::Running | SourceKind::Indexed | SourceKind::Manual
            ) && Some(s.path.as_path()) == app.target.destination.path()
        })
}

fn fingerprint(app: &Application) -> Option<String> {
    let (cert, product) = windows::verified_product(&app.program, app.program_id.as_deref()?)?;
    // Pin the actual signing certificate and product, not the editable company
    // label. A renewed certificate needs a new explicit confirmation.
    let mut hash = Sha256::new();
    hash.update(Sha256::digest(cert));
    hash.update([u8::from(!app.working_dir.as_os_str().is_empty())]);
    hash.update(product);
    Some(format!("{:x}", hash.finalize()))
}

fn predecessor<'a>(
    app: &Application,
    apps: &'a [Application],
    signatures: &HashMap<&str, Option<&str>>,
    prefs: &Preferences,
) -> Option<&'a Application> {
    if !app.changed
        || prefs.discovery == Discovery::Review
        || app.elevated
        || app.state(prefs) != AppState::Included
    {
        return None;
    }
    // Re-evaluate all current visibility rules with only the replacement
    // flag removed. Do not grant an exemption via approved_apps.
    let mut candidate = app.clone();
    candidate.changed = false;
    if candidate.state(prefs) != AppState::Included {
        return None;
    }
    // Prefer a verified baseline. In smart mode a signed replacement can
    // also be discovered as a fresh app, without inheriting any bindings.
    let same_entry = |old: &&Application| {
        old.program == app.program
            && old.program_id != app.program_id
            && old.sources.iter().any(|s| app.sources.contains(s))
    };
    let signed = |old: &Application| {
        signatures
            .get(old.target.id.as_str())
            .is_some_and(Option::is_some)
    };
    let candidates = apps.iter().filter(same_entry);
    let has_baseline = candidates.clone().any(signed);
    if !has_baseline && (prefs.discovery != Discovery::Smart || !app.recommended) {
        return None;
    }
    let mut matching = candidates.filter(|old| {
        if has_baseline {
            signed(old)
        } else {
            !old.changed
        }
    });
    let old = matching.next()?;
    let id = &old.target.id;
    if matching.next().is_some()
        || old.health != Health::Missing
        || prefs.hidden_apps.contains(id)
        || prefs.display_rules.entries().iter().any(|rule| {
            rule.rule().active(now()) && rule.rule().action == Visibility::Hide && rule.matches(old)
        })
        || (old.changed && !prefs.approved_apps.contains(id))
        || prefs.primary_sources.contains_key(id)
        || prefs.manual_apps.contains_key(id)
        || prefs.rebind_conflict(id, &app.target.id).is_some()
    {
        return None;
    }
    Some(old)
}

impl Desktop {
    pub(super) fn save_app_cache(&mut self) {
        if !self.read_only
            && let Err(e) = self.app_cache.save(&self.root)
        {
            self.source_warning = Some(ServiceWarning {
                key: "无法保存本机应用缓存",
                diagnostic: self.log_failure(Module::Provider, Stage::Commit, Code::SaveFailed, &e),
            });
        }
    }

    pub(super) fn check_signatures(&mut self) {
        let ticket = self.upgrades.generation.begin();
        if self.read_only || self.prefs.private {
            return;
        }
        let Some(port) = self.port.clone() else {
            return;
        };
        let signatures: HashMap<_, _> = self.app_cache.signatures().collect();
        let mut priority = Vec::new();
        let mut baselines = Vec::new();
        for app in &self.applications {
            let id = &app.target.id;
            if signatures.get(id.as_str()) != Some(&None)
                || self.upgrades.failed.contains(id)
                || !plain(app)
            {
                continue;
            }
            if app.state(&self.prefs) == AppState::Included {
                if app.changed {
                    priority.push(app.clone());
                } else {
                    baselines.push(app.clone());
                }
            } else if predecessor(app, &self.applications, &signatures, &self.prefs).is_some() {
                priority.push(app.clone());
            }
        }
        if priority.is_empty() && baselines.is_empty() {
            return;
        }
        let _ = thread::Builder::new()
            .name("flowgo-signatures".into())
            .spawn(move || {
                // Existing upgrades must not wait for a full initial scan.
                for group in std::iter::once(priority.as_slice()).chain(baselines.chunks(256)) {
                    let mut checks = Checks::new();
                    for app in group {
                        if !ticket.current() {
                            return;
                        }
                        let result = fingerprint(app);
                        checks.insert(app.target.id.clone(), result);
                    }
                    if !checks.is_empty() && ticket.current() {
                        if port
                            .tx
                            .send(Message::Signatures(ticket.clone(), checks))
                            .is_err()
                        {
                            return;
                        }
                        port.wake.wake();
                    }
                }
            });
    }

    pub(super) fn apply_signatures(&mut self, mut checks: Checks) {
        if self.read_only || self.prefs.private {
            return;
        }
        let signatures: HashMap<_, _> = self.app_cache.signatures().collect();
        let mut verified = HashMap::new();
        let mut upgrades = HashSet::new();
        let mut next = None;
        for app in &self.applications {
            let id = &app.target.id;
            let Some(result) = checks.remove(id) else {
                continue;
            };
            let Some(signature) = result else {
                self.upgrades.failed.insert(id.clone());
                continue;
            };
            if signatures.get(id.as_str()) != Some(&None) || !plain(app) {
                continue;
            }
            if app.changed {
                let Some(old) = predecessor(app, &self.applications, &signatures, &self.prefs)
                else {
                    continue;
                };
                let prior = &old.target.id;
                let baseline = signatures.get(prior.as_str()).copied().flatten();
                if baseline.is_some_and(|value| value != signature)
                    || flowgo_providers::verify(&app.target).is_err()
                    || self.check_app_source(&app.target).is_err()
                {
                    continue;
                }
                if baseline.is_some()
                    && (self.prefs.favorite(prior)
                        || self.prefs.aliases_for(prior).next().is_some())
                {
                    if self.settings.editing_preferences(&self.prefs) {
                        continue;
                    }
                    next.get_or_insert_with(|| self.prefs.clone())
                        .move_search_bindings(prior, id);
                }
                upgrades.insert(id.clone());
            }
            verified.insert(id.clone(), signature);
        }
        if verified.is_empty() {
            return;
        }
        if let Some(prefs) = next
            && let Err(e) = self.commit(prefs)
        {
            self.settings.error = Some(e);
            return;
        }
        self.app_cache.record_signatures(verified, &upgrades);
        self.save_app_cache();
        if !upgrades.is_empty() {
            for app in &mut self.applications {
                if upgrades.contains(&app.target.id) {
                    app.changed = false;
                }
            }
            self.rebuild_catalog(now());
            self.refresh_app_results();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::applications::Scope;
    use std::fs;

    fn batch(path: &Path) -> io::Result<Batch> {
        let root = path.parent().unwrap().to_owned();
        let mut app = flowgo_providers::inspect_program(path)?;
        app.sources[0].kind = SourceKind::Folder;
        app.sources[0].root = root.clone();
        Ok(Batch {
            apps: vec![app],
            scopes: vec![Scope {
                kind: SourceKind::Folder,
                root,
                rule: Default::default(),
            }],
            ..Default::default()
        })
    }

    #[test]
    fn replacement_keeps_search_bindings_only_after_matching_verification() -> io::Result<()> {
        run_replacement(None)
    }

    #[test]
    #[ignore = "requires FLOWGO_SIGNED_EXE with a locally trusted embedded signature"]
    fn signed_replacement() -> io::Result<()> {
        let exe = PathBuf::from(std::env::var_os("FLOWGO_SIGNED_EXE").unwrap());
        run_replacement(Some(&exe))
    }

    #[test]
    #[ignore = "requires FLOWGO_SIGNED_LINK pointing at an installed plain signed shortcut"]
    fn installed_shortcut_supports_verification() {
        let link = PathBuf::from(std::env::var_os("FLOWGO_SIGNED_LINK").unwrap());
        let prefs = Preferences {
            shortcuts: false,
            source_options: Default::default(),
            folders: vec![link.parent().unwrap().to_owned()],
            ..Default::default()
        };
        let mut found = false;
        flowgo_providers::monitor(&prefs, &Generation::default().begin(), |batch| {
            let app = batch
                .apps
                .iter()
                .find(|a| a.target.destination.path() == Some(&link))
                .unwrap();
            assert!(plain(app));
            flowgo_providers::verify(&app.target).unwrap();
            assert!(fingerprint(app).is_some());
            found = true;
            false
        });
        assert!(found);
    }

    fn run_replacement(signed: Option<&Path>) -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&root)?;
        let exe = root.join("微信.exe");
        let install = || -> io::Result<()> {
            if let Some(source) = signed {
                fs::copy(source, &exe)?;
            } else {
                fs::write(&exe, b"fixture")?;
            }
            Ok(())
        };
        install()?;
        let initial = batch(&exe)?;
        let old = initial.apps[0].target.id.clone();
        let mut prefs = Preferences::default();
        prefs.aliases.insert("chat".into(), vec![old.clone()]);
        prefs.parameter_aliases.insert("chat".into(), old.clone());
        prefs.toggle_favorite(&old);
        prefs.collection.set_group(None, "办公").unwrap();
        prefs.label_favorite(&old, "微信", "办公").unwrap();
        prefs.record_success(&old, now());
        let mut desk = Desktop::new(
            root.clone(),
            Log::open(root.join("logs")),
            Store::new(&root),
            prefs,
            None,
            None,
        );
        let (tx, rx) = mpsc::sync_channel(4);
        if signed.is_some() {
            desk.port = Some(Port {
                tx,
                wake: Waker::new(|| {}),
            });
        }
        let results = |id: &str| {
            if signed.is_none() {
                return HashMap::from([(id.to_owned(), Some("verified".into()))]);
            }
            let Message::Signatures(ticket, checks) =
                rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap()
            else {
                panic!("expected background signature verification")
            };
            assert!(ticket.current() && checks[id].is_some());
            checks
        };
        desk.publish(initial);
        desk.apply_signatures(results(&old));
        desk.app_cache = AppCache::load(&root)?;
        fs::rename(&exe, root.join("old.exe"))?;
        install()?;
        desk.publish(batch(&exe)?);
        let id = desk.applications[0].target.id.clone();
        assert_ne!(id, old);
        assert!(desk.applications[0].changed);
        assert!(desk.catalog.get(&id).is_some());
        for query in ["wx", "weix", "app wx", "微信"] {
            let matches = desk.catalog.query(query, &desk.prefs, now());
            assert!(matches.warning.is_none());
            assert_eq!(matches.items[0].id, id);
        }
        desk.apply_signatures(HashMap::from([(
            id.clone(),
            Some("another publisher".into()),
        )]));
        assert!(desk.applications[0].changed);
        assert!(desk.prefs.favorite(&old));
        let checks = results(&id);
        let original_cache = AppCache::load(&root)?;
        let mut legacy = serde_json::to_value(&desk.app_cache)?;
        for item in legacy["items"].as_array_mut().unwrap() {
            item.as_object_mut().unwrap().remove("signature");
        }
        desk.app_cache = serde_json::from_value(legacy)?;
        desk.apply_signatures(checks.clone());
        assert!(desk.applications[0].changed);
        desk.prefs.discovery = Discovery::Smart;
        desk.apply_signatures(checks.clone());
        assert!(desk.catalog.get(&id).is_some());
        assert!(desk.prefs.favorite(&old) && !desk.prefs.favorite(&id));
        assert_eq!(desk.prefs.aliases["chat"], [old.clone()]);
        desk.prefs.discovery = Discovery::Basic;
        desk.applications[0].changed = true;
        desk.app_cache = original_cache;
        desk.prefs.hidden_apps.insert(old.clone());
        desk.apply_signatures(checks.clone());
        assert!(desk.applications[0].changed);
        desk.prefs.hidden_apps.remove(&old);
        desk.applications[0].arguments = "--changed".into();
        desk.apply_signatures(checks.clone());
        assert!(desk.applications[0].changed);
        desk.applications[0].arguments.clear();
        desk.prefs.discovery = Discovery::Review;
        desk.apply_signatures(checks.clone());
        assert!(desk.applications[0].changed);
        desk.prefs.discovery = Discovery::Basic;
        desk.applications[0].elevated = true;
        desk.apply_signatures(checks.clone());
        assert!(desk.applications[0].changed);
        desk.applications[0].elevated = false;
        desk.apply_signatures(checks);
        assert!(desk.catalog.get(&id).is_some(), "{:?}", desk.settings.error);
        let saved = desk.store.load()?;
        assert_eq!(saved.aliases["chat"], [id.clone()]);
        assert!(saved.favorite(&id) && !saved.favorite(&old));
        assert!(saved.collection.labels.contains_key(&id));
        assert!(!saved.parameter_aliases.contains_key("chat"));
        assert!(!saved.approved_apps.contains(&id));
        assert!(saved.history.iter().any(|h| h.id == old));
        desk.app_cache = AppCache::load(&root)?;
        desk.publish(batch(&exe)?);
        for query in ["wx", "weix", "微信", "chat"] {
            let matches = desk.catalog.query(query, &desk.prefs, now());
            assert!(matches.warning.is_none());
            assert_eq!(matches.items[0].id, id);
        }
        drop(desk);
        fs::remove_dir_all(root)
    }
}

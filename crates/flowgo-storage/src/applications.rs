//! Local repair metadata. A snapshot is never a source of executable targets.
use super::{MAX_BYTES, atomic_write, invalid, read};
use flowgo_core::{
    Destination, Glyph, Target,
    applications::{Application, Health, Scope, Source, SourceKind},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
struct Known {
    id: String,
    #[serde(default)]
    program_id: Option<String>,
    name: String,
    #[serde(default)]
    first_seen: u64,
    program: PathBuf,
    sources: Vec<Source>,
    changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signature: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct AppCache {
    items: Vec<Known>,
    #[serde(skip)]
    seen: HashMap<String, u64>,
}

impl AppCache {
    /// Only persistent sources can establish continuity. Older snapshots have
    /// no verified signature, including entries already awaiting review.
    pub fn signatures(&self) -> impl Iterator<Item = (&str, Option<&str>)> {
        self.items
            .iter()
            .map(|i| (i.id.as_str(), i.signature.as_deref()))
    }

    pub fn record_signatures(
        &mut self,
        mut verified: HashMap<String, String>,
        upgrades: &HashSet<String>,
    ) {
        // A manual confirmation (e.g. after certificate renewal) also replaces
        // the old baseline. Retain the old ID for history and repair only.
        let covered: HashSet<_> = self
            .items
            .iter()
            .filter(|i| verified.contains_key(&i.id))
            .flat_map(|i| i.sources.iter().map(|s| s.path.clone()))
            .collect();
        for entry in &mut self.items {
            if let Some(signature) = verified.remove(&entry.id) {
                entry.signature = Some(signature);
                if upgrades.contains(&entry.id) {
                    entry.changed = false;
                }
            } else if !self.seen.contains_key(&entry.id)
                && entry.sources.iter().any(|s| covered.contains(&s.path))
            {
                entry.signature = None;
            }
        }
    }

    pub fn load(root: &Path) -> io::Result<Self> {
        match read(&root.join("applications-v1.cache")) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| invalid()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, root: &Path) -> io::Result<()> {
        let path = root.join("applications-v1.cache");
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(invalid());
        }
        if read(&path).is_ok_and(|old| old == bytes) {
            return Ok(());
        }
        atomic_write(&path, &bytes)
    }

    /// Discard reconstructible snapshots only. Keep repair evidence, approval
    /// decisions, bound targets, and this session's baseline for the next scan.
    pub fn clear_derived(
        &self,
        root: &Path,
        live: &[Application],
        p: &flowgo_core::Preferences,
    ) -> io::Result<()> {
        let ordinary: HashSet<_> = live
            .iter()
            .filter(|a| {
                a.health == Health::Available
                    && !a.changed
                    && a.state(p) == flowgo_core::applications::AppState::Included
                    && !p.bound(&a.target.id)
            })
            .map(|a| a.target.id.as_str())
            .collect();
        Self {
            items: self
                .items
                .iter()
                .filter(|i| i.changed || !ordinary.contains(i.id.as_str()))
                .cloned()
                .collect(),
            seen: HashMap::new(),
        }
        .save(root)
    }

    pub fn reconcile(
        &mut self,
        live: &mut Vec<Application>,
        roots: &[Scope],
        unavailable: &HashSet<PathBuf>,
        prefs: &flowgo_core::Preferences,
    ) {
        for known in &mut self.items {
            known
                .sources
                .retain(|s| roots.iter().any(|scope| scope.retains(s)));
        }
        self.items
            .retain(|i| !i.sources.is_empty() && i.id.starts_with("app:"));
        let by_id: HashMap<_, _> = self.items.iter().map(|i| (&i.id, i)).collect();
        let by_path: HashMap<_, _> = self
            .items
            .iter()
            .flat_map(|i| i.sources.iter().map(move |s| (&s.path, &i.id)))
            .collect();
        let mut current = HashSet::new();
        let mut replaced = HashSet::new();
        let needs_repair = |id: &str, sources: &[Source]| {
            prefs.has_app_settings(id)
                || sources
                    .iter()
                    .any(|s| s.kind == SourceKind::Manual || unavailable.contains(&s.root))
        };
        // A broken link's own file id is not the id of its previously verified target.
        // Keep the repairable record instead of displaying a second, unverified copy.
        live.retain(|app| {
            if app.health == Health::Missing && !needs_repair(&app.target.id, &app.sources) {
                return false;
            }
            app.program_id.is_some()
                || !app.sources.iter().any(|s| {
                    by_path
                        .get(&s.path)
                        .is_some_and(|id| by_id[id].program_id.is_some())
                })
        });
        for app in live.iter_mut() {
            let id = &app.target.id;
            current.insert(id.clone());
            for src in &app.sources {
                if let Some(&old) = by_path.get(&src.path)
                    && old != id
                {
                    replaced.insert(old);
                }
            }
            let initial = by_id
                .get(id)
                .map_or(app.metadata.first_seen, |i| i.first_seen);
            app.metadata.first_seen = *self.seen.entry(id.clone()).or_insert(initial);
            app.changed = by_id.get(id).map_or_else(
                || {
                    app.sources
                        .iter()
                        .any(|s| by_path.get(&s.path).is_some_and(|old| *old != id))
                },
                |i| i.changed,
            );
        }
        self.seen.retain(|id, _| current.contains(id));
        for known in &self.items {
            if current.contains(&known.id) {
                continue;
            }
            if !known.changed
                && !needs_repair(&known.id, &known.sources)
                && !replaced.contains(&known.id)
            {
                continue;
            }
            let entry = known.sources[0].path.clone();
            let dest = if entry
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("lnk"))
            {
                Destination::Link(entry)
            } else {
                Destination::Program(entry)
            };
            let offline = known.sources.iter().any(|s| unavailable.contains(&s.root));
            live.push(Application {
                metadata: flowgo_core::applications::AppMetadata {
                    first_seen: known.first_seen,
                    ..Default::default()
                },
                target: Target::new(&known.id, &known.name, Glyph::Application, dest, ""),
                program_id: known.program_id.clone(),
                program: known.program.clone(),
                sources: known.sources.clone(),
                arguments: String::new(),
                working_dir: PathBuf::new(),
                elevated: false,
                health: if offline {
                    Health::Unavailable
                } else {
                    Health::Missing
                },
                recommended: false,
                changed: known.changed,
            });
        }
        let stamp = flowgo_core::now();
        self.items = live
            .iter()
            .filter(|app| {
                app.health != Health::Unsupported
                    && app.state_at(prefs, stamp) != flowgo_core::applications::AppState::FileOnly
            })
            .map(|app| Known {
                id: app.target.id.clone(),
                program_id: app.program_id.clone(),
                name: app.target.title.clone(),
                first_seen: app.metadata.first_seen,
                program: app.program.clone(),
                sources: app
                    .sources
                    .iter()
                    .filter(|src| {
                        !matches!(
                            src.kind,
                            SourceKind::Running | SourceKind::Packaged | SourceKind::Indexed
                        )
                    })
                    .cloned()
                    .collect(),
                changed: app.changed,
                signature: by_id
                    .get(&app.target.id)
                    .filter(|old| old.program == app.program && old.program_id == app.program_id)
                    .and_then(|old| old.signature.clone()),
            })
            .filter(|known| !known.sources.is_empty())
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::{Preferences, applications::AppState};

    fn example(dir: &Path, id: &str) -> Application {
        let path = dir.join("demo.exe");
        Application {
            metadata: Default::default(),
            program_id: Some(id.into()),
            target: Target::new(
                id,
                "测试",
                Glyph::Application,
                Destination::Program(path.clone()),
                "",
            ),
            program: path.clone(),
            arguments: "do-not-store".into(),
            sources: vec![Source {
                kind: Default::default(),
                root: dir.to_owned(),
                path,
            }],
            working_dir: PathBuf::new(),
            elevated: false,
            recommended: true,
            changed: false,
            health: Health::Available,
        }
    }

    #[test]
    fn cleanup_retains_review_records_and_bindings_without_mutating_the_live_baseline()
    -> io::Result<()> {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&dir)?;
        let mut cache = AppCache::default();
        let mut prefs = Preferences::default();
        let mut live = ["app:plain", "app:fixed", "app:missing", "app:review"]
            .map(|k| example(&dir, k))
            .to_vec();
        prefs.toggle_favorite("app:fixed");
        cache.reconcile(&mut live, &[], &HashSet::new(), &prefs);
        live[2].health = Health::Missing;
        live[3].changed = true;
        cache.clear_derived(&dir, &live, &prefs)?;
        let kept = AppCache::load(&dir)?;
        assert_eq!(
            kept.items.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(),
            ["app:fixed", "app:missing", "app:review"]
        );
        assert_eq!(cache.items.len(), 4);
        std::fs::remove_dir_all(dir)
    }
    #[test]
    fn transient_sources_do_not_enter_repair_metadata() {
        let root = Path::new(r"C:\Fixture");
        let mut app = example(root, "app:sample");
        app.sources[0].kind = SourceKind::Running;
        let mut cache = AppCache::default();
        cache.reconcile(
            &mut vec![app.clone()],
            &[],
            &HashSet::new(),
            &Preferences::default(),
        );
        assert!(cache.items.is_empty());
        let mut mixed = app.clone();
        mixed.sources.push(Source {
            kind: SourceKind::Folder,
            root: root.to_path_buf(),
            path: app.program.clone(),
        });
        cache.reconcile(
            &mut vec![mixed],
            &[],
            &HashSet::new(),
            &Preferences::default(),
        );
        assert_eq!(cache.items[0].sources.len(), 1);
        assert_eq!(cache.items[0].sources[0].kind, SourceKind::Folder);
    }

    #[test]
    fn uninstall_prunes_history_only_entries_but_keeps_user_bindings() -> io::Result<()> {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&dir)?;
        let roots = [Scope {
            root: dir.clone(),
            kind: SourceKind::Folder,
            rule: Default::default(),
        }];
        let mut prefs = Preferences::default();
        prefs.history.push(flowgo_core::Usage {
            id: "app:used".into(),
            last: 1,
            count: 1,
        });
        prefs.toggle_favorite("app:pinned");
        let mut cache = AppCache::default();
        let mut live = vec![example(&dir, "app:used"), example(&dir, "app:pinned")];
        live[1].sources[0].path = dir.join("pinned.exe");
        cache.reconcile(&mut live, &roots, &HashSet::new(), &prefs);
        live.clear();
        cache.reconcile(&mut live, &roots, &HashSet::from([dir.clone()]), &prefs);
        assert_eq!(live.len(), 2);
        let mut broken = example(&dir, "app:dead-link");
        broken.health = Health::Missing;
        broken.program_id = None;
        broken.sources[0].path = dir.join("dead.lnk");
        live = vec![broken];
        cache.reconcile(&mut live, &roots, &HashSet::new(), &prefs);
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].target.id, "app:pinned");
        assert_eq!(live[0].health, Health::Missing);
        cache.save(&dir)?;
        let saved = AppCache::load(&dir)?;
        assert_eq!(saved.items.len(), 1);
        assert_eq!(saved.items[0].id, "app:pinned");
        std::fs::remove_dir_all(dir)
    }

    #[test]
    fn restart_replacement_offline_and_scope_revocation() -> io::Result<()> {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&dir)?;
        let roots = [Scope {
            root: dir.clone(),
            kind: flowgo_core::applications::SourceKind::Folder,
            rule: Default::default(),
        }];
        let mut cache = AppCache::load(&dir)?;
        cache.reconcile(
            &mut vec![example(&dir, "app:old")],
            &roots,
            &HashSet::new(),
            &Preferences::default(),
        );
        cache.save(&dir)?;
        let path = dir.join("applications-v1.cache");
        assert!(!std::fs::read_to_string(&path)?.contains("do-not-store"));
        let mut cache = AppCache::load(&dir)?;
        let mut live = vec![example(&dir, "app:new")];
        cache.reconcile(&mut live, &roots, &HashSet::new(), &Preferences::default());
        assert!(live[0].changed);
        assert_eq!(live[0].state(&Preferences::default()), AppState::Included);
        assert_eq!(
            live[0].state(&Preferences {
                discovery: flowgo_core::Discovery::Review,
                ..Default::default()
            }),
            AppState::Review
        );
        assert_eq!(live[1].health, Health::Missing);
        let mut offline = vec![];
        cache.reconcile(
            &mut offline,
            &roots,
            &HashSet::from([dir.clone()]),
            &Preferences::default(),
        );
        assert_eq!(offline.len(), 2);
        assert!(offline.iter().all(|i| i.health == Health::Unavailable));
        let mut filtered = roots.clone();
        filtered[0].rule.exclude = "demo.*".into();
        let mut to_filter = AppCache::load(&dir)?;
        let mut blocked = Vec::new();
        to_filter.reconcile(
            &mut blocked,
            &filtered,
            &HashSet::new(),
            &Preferences::default(),
        );
        assert!(blocked.is_empty() && to_filter.items.is_empty());
        let mut revoked = vec![];
        cache.reconcile(&mut revoked, &[], &HashSet::new(), &Preferences::default());
        cache.save(&dir)?;
        assert!(revoked.is_empty() && AppCache::load(&dir)?.items.is_empty());
        std::fs::remove_file(path)?;
        std::fs::remove_dir(dir)
    }
}

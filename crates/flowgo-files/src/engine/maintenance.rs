//! Maintenance requests apply to the current authorization generation. A
//! volume rebuild never replaces watchers on other drives.
use super::*;
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Commands {
    active: Mutex<Option<(IndexSettings, Pending)>>,
}
#[derive(Default, Clone)]
pub(super) struct Pending(Arc<Mutex<BTreeSet<u8>>>);

impl Commands {
    pub(super) fn replace(&self, scope: &IndexSettings, paused: bool) -> Pending {
        let pending = Pending::default();
        *self.active.lock().unwrap() = (scope.enabled && !paused && !scope.roots.is_empty())
            .then(|| (scope.clone(), pending.clone()));
        pending
    }
    fn schedule(&self, expected: &IndexSettings, drive: u8) -> io::Result<()> {
        let current = self.active.lock().unwrap();
        let (scope, pending) = current.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        if scope != expected || !scope.roots.iter().any(|root| root.drive() == Some(drive)) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        pending.0.lock().unwrap().insert(drive);
        Ok(())
    }
}
impl Pending {
    pub(super) fn mark(&self, scope: &IndexSettings, dirty: &mut [bool], force: &mut [bool]) {
        let mut pending = self.0.lock().unwrap();
        if pending.is_empty() {
            return;
        }
        for ((root, flag), rebuild) in scope.roots.iter().zip(dirty).zip(force) {
            if root.drive().is_some_and(|drive| pending.contains(&drive)) {
                *flag = true;
                *rebuild = true;
            }
        }
        pending.clear();
    }
}

impl Controller {
    pub fn rebuild_volume(&self, expected: &IndexSettings, drive: u8) -> io::Result<()> {
        self.commands.schedule(expected, drive)?;
        self.wake_worker();
        Ok(())
    }
    pub fn clear_cache(&self, scope: IndexSettings, paused: bool) -> io::Result<()> {
        self.configure_inner(scope, paused, true)
    }
}

/// Only purge disposable on-disk snapshots. Keep the live comparison baseline,
/// change sequence and allowed history, including while indexing is paused.
pub(super) fn purge(path: &Path, config: &IndexSettings, view: &FileView) -> io::Result<()> {
    if !config.history {
        return if clear(path) {
            Ok(())
        } else {
            Err(io::ErrorKind::PermissionDenied.into())
        };
    }
    save_cache(
        path,
        config,
        &disk_view(view, &vec![true; view.coverage.len()], true),
        // This bounded history-only write must finish even on desktop shutdown.
        &Generation::default().begin(),
    )
    .map(|_| ())
}

/// Live snapshots may still be needed to compare a returning root. After a
/// cache purge, never write such a baseline back until a full scan succeeds.
pub(super) fn disk_view(view: &FileView, purged: &[bool], keep_baseline: bool) -> FileView {
    assert_eq!(view.coverage.len(), purged.len());
    let mut disk = view.clone();
    disk.cache_failed = false;
    for (row, &clear) in disk.coverage.iter_mut().zip(purged) {
        // Without history or journal replay, a volume is rebuilt on every
        // launch. Avoid serializing millions of unused rows into the bounded cache.
        if row.root.path.parent().is_none() && !keep_baseline {
            row.discard_baseline();
        } else if clear {
            disk.gap = true;
            disk.checkpoints.remove(&row.root.identity);
            row.discard_baseline();
        }
    }
    disk
}

/// The caller holds the desktop lock. Do not scan paths from settings during
/// uninstall. The application catalog contains replacement/repair evidence and
/// cannot be classified as disposable without the live catalog.
pub fn clear_offline_cache(root: &Path, prefs: &flowgo_core::Preferences) -> io::Result<()> {
    use flowgo_platform::windows::ScopedFile;
    let path = root.join(CACHE);
    let id = directory_identity(root)?;
    for item in fs::read_dir(root)? {
        let item = item?;
        if item
            .file_name()
            .to_str()
            .is_some_and(flowgo_core::index::share_cache_name)
        {
            drop(ScopedFile::open(root, &id, &item.path())?);
            fs::remove_file(item.path())?;
        }
    }
    let file = match ScopedFile::open(root, &id, &path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let Some(view) = read_cache_file(file, &path, &prefs.files)? else {
        // Reading a cache from before v0.3.0 already removes it.
        return match path.try_exists()? {
            true => Err(io::ErrorKind::InvalidData.into()),
            false => Ok(()),
        };
    };
    let trimmed = disk_view(&view, &vec![true; view.coverage.len()], true);
    drop(view);
    if directory_identity(root)? != id {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    purge(&path, &prefs.files, &trimmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_cleanup_accepts_a_legacy_cache_and_keeps_an_unknown_one() -> io::Result<()> {
        let root =
            std::env::temp_dir().join(format!("flowgo-legacy-{}-{}", std::process::id(), now()));
        fs::create_dir(&root)?;
        let path = root.join(CACHE);
        let prefs = flowgo_core::Preferences::default();
        let view = serde_json::json!({"revision":0,"coverage":[],"changes":[],"gap":false,
            "cache_failed":false,"sequence":0});
        let legacy = serde_json::json!({"version":1,"scope":prefs.files,"view":view});
        fs::write(&path, serde_json::to_vec(&legacy)?)?;
        clear_offline_cache(&root, &prefs)?;
        assert!(!path.exists());
        fs::write(&path, b"{")?;
        assert!(clear_offline_cache(&root, &prefs).is_err() && path.exists());
        fs::remove_dir_all(root)
    }

    #[test]
    fn offline_cleanup_preserves_history_and_does_not_touch_the_source() -> io::Result<()> {
        let root =
            std::env::temp_dir().join(format!("flowgo-offline-{}-{}", std::process::id(), now()));
        fs::create_dir(&root)?;
        let path = root.join(CACHE);
        let mut prefs = flowgo_core::Preferences::default();
        let scope = Root {
            path: root.join("absent"),
            identity: "dir:local".into(),
            alias: "example".into(),
        };
        prefs.files.roots.push(scope.clone());
        prefs.files.enabled = true;
        prefs.files.history = true;
        let change = Change {
            object: None,
            sequence: 1,
            observed: now(),
            root: scope.identity.clone(),
            path: "item.txt".into(),
            kind: ChangeKind::Added,
        };
        let mut entries = Snapshot::new();
        entries.insert(
            "item.txt",
            crate::Entry {
                number: None,
                directory: false,
                size: 65,
                modified: None,
                created: None,
                attributes: 0,
            },
        );
        let view = FileView {
            sequence: 1,
            changes: Arc::new(VecDeque::from([change])),
            coverage: vec![Coverage {
                root: scope,
                phase: Phase::Ready,
                watching: false,
                verified: true,
                visited: 1,
                updated: now(),
                entries: Arc::new(entries),
            }],
            ..Default::default()
        };
        save_cache(&path, &prefs.files, &view, &Generation::default().begin())?;
        clear_offline_cache(&root, &prefs)?;
        let after = read_cache(&path, &prefs.files)?.unwrap();
        assert!(after.gap && after.coverage[0].entries.is_empty());
        assert_eq!(after.changes.len(), 1);
        assert_eq!(after.sequence, 1);
        prefs.files.history = false;
        assert!(clear_offline_cache(&root, &prefs).is_err());
        assert!(path.exists());
        save_cache(&path, &prefs.files, &view, &Generation::default().begin())?;
        fs::hard_link(&path, root.join("shared"))?;
        assert!(read_cache(&path, &prefs.files).is_err());
        assert!(clear_offline_cache(&root, &prefs).is_err());
        fs::remove_file(root.join("shared"))?;
        clear_offline_cache(&root, &prefs)?;
        assert!(!path.exists());
        fs::remove_dir(root)
    }

    #[test]
    fn selected_volume_keeps_other_notifications_and_rejects_stale_scope() {
        let mut scope = IndexSettings {
            enabled: true,
            ..Default::default()
        };
        for (i, path) in [r"C:\docs", r"D:\project", r"C:\code", r"E:\books"]
            .iter()
            .enumerate()
        {
            scope.roots.push(Root {
                identity: format!("dir:{i}"),
                path: path.into(),
                alias: format!("r{i}"),
            });
        }
        let commands = Commands::default();
        let pending = commands.replace(&scope, false);
        assert!(commands.schedule(&scope, b'Q').is_err());
        commands.schedule(&scope, b'C').unwrap();
        commands.schedule(&scope, b'C').unwrap();
        let mut dirty = [false, false, false, true];
        let mut force = [false; 4];
        pending.mark(&scope, &mut dirty, &mut force);
        assert_eq!(force, [true, false, true, false]);
        assert_eq!(dirty, [true, false, true, true]);
        dirty.fill(false);
        pending.mark(&scope, &mut dirty, &mut force);
        assert_eq!(dirty, [false; 4]);
        commands.schedule(&scope, b'D').unwrap();
        let mut revoked = scope.clone();
        revoked.revoke("dir:1");
        let current = commands.replace(&revoked, false);
        assert!(commands.schedule(&scope, b'D').is_err());
        assert!(commands.schedule(&revoked, b'D').is_err());
        current.mark(&revoked, &mut dirty, &mut force);
        assert_eq!(dirty, [false; 4]);
        commands.replace(&revoked, true);
        assert!(commands.schedule(&revoked, b'C').is_err());
    }
}

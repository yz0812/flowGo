//! Compare the desktop index with a fresh directory walk under two independent roots.
//! Only use the build output and system temporary directory, never a supplied path.
use super::*;
use std::sync::Arc;

fn wait(w: &Watch, stage: &str, done: impl Fn(&FileView) -> bool) -> io::Result<FileView> {
    let started = Instant::now();
    while let Some(left) = LIMIT.checked_sub(started.elapsed()) {
        if w.notifications.recv_timeout(left).is_err() {
            break;
        }
        if let Some(view) = w.engine.take()
            && view.coverage.len() == 2
            && done(&view)
        {
            assert!(!view.cache_failed, "{stage}: cache unavailable");
            println!(
                "stage={stage} elapsed_us={} visible={} history={} gap={} checkpoints={} memory={:?}",
                started.elapsed().as_micros(),
                view.count(),
                view.changes.len(),
                view.gap,
                view.coverage
                    .iter()
                    .filter(|c| view.journal_checkpoint(&c.root.identity).is_some())
                    .count(),
                process_memory()?
            );
            return Ok(view);
        }
    }
    Err(io::Error::new(io::ErrorKind::TimedOut, stage.to_owned()))
}

fn ready(view: &FileView) -> bool {
    view.coverage
        .iter()
        .all(|c| c.phase == Phase::Ready && c.watching && c.visible())
}

fn compare(view: &FileView, scope: &IndexSettings) -> io::Result<()> {
    for (row, root) in view.coverage.iter().zip(&scope.roots) {
        assert_eq!(row.root, *root);
        if !row.visible() {
            continue;
        }
        let actual: flowgo_files::Snapshot = flowgo_files::scan(&root.path)?
            .into_iter()
            .filter(|(p, _)| !scope.excludes(&root.path.join(p)))
            .collect();
        assert!(
            row.entries.keys().eq(actual.keys()),
            "visible path mismatch"
        );
        for (path, entry) in actual {
            let indexed = &row.entries.get(&path).unwrap();
            assert_eq!(
                (indexed.directory, indexed.size),
                (entry.directory, entry.size)
            );
        }
    }
    Ok(())
}

fn disk(a: &Fixture) -> io::Result<FileView> {
    let bytes = fs::read(a.private.join("file-index-v1.cache"))?;
    let mut record: serde_json::Value = serde_json::from_slice(&bytes)?;
    Ok(serde_json::from_value(record["view"].take())?)
}

// An unavailable root and a different directory at its old path must never
// turn into a tree of deletions, or authorize reading the replacement.
struct Displaced<'a> {
    fixture: &'a Fixture,
    parked: PathBuf,
}
impl Drop for Displaced<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.fixture.files.join("unrelated.tmp"));
        let _ = fs::remove_dir(&self.fixture.files);
        let _ = fs::rename(&self.parked, &self.fixture.files);
    }
}

fn displace(fixture: &Fixture) -> io::Result<Displaced<'_>> {
    let parked = fixture.base.join("parked");
    fs::rename(&fixture.files, &parked)?;
    let guard = Displaced { fixture, parked };
    fs::create_dir(&fixture.files)?;
    fs::File::create_new(fixture.files.join("unrelated.tmp"))?;
    Ok(guard)
}

fn exercise(a: &Fixture, b: &Fixture, distinct: bool) -> io::Result<()> {
    let mut scope = a.scope(true)?;
    scope.use_journal = true;
    scope
        .roots
        .push(authorize(&b.files, "second", &scope, &a.private)?);
    let drive = scope.roots[0].drive().unwrap();
    if distinct {
        // The identity carries the volume serial before the file reference.
        if scope.roots[1].drive() == Some(drive)
            || scope.roots[0].identity.get(4..12) == scope.roots[1].identity.get(4..12)
        {
            return Err(io::Error::other("two distinct volumes required"));
        }
    }
    println!("distinct_volumes={distinct} roots=2 files_per_root={FILES}");
    let w = Watch::start(&a.private, &scope)?;
    let initial = wait(&w, "initial", ready)?;
    assert!(initial.changes.is_empty());
    compare(&initial, &scope)?;
    if distinct {
        w.engine.rebuild_volume(&scope, drive)?;
        let rebuilt = wait(&w, "one_volume", |v| {
            ready(v) && v.revision > initial.revision
        })?;
        assert!(!Arc::ptr_eq(
            &initial.coverage[0].entries,
            &rebuilt.coverage[0].entries
        ));
        assert!(Arc::ptr_eq(
            &initial.coverage[1].entries,
            &rebuilt.coverage[1].entries
        ));
        compare(&rebuilt, &scope)?;
    }
    a.mutate(0)?;
    b.mutate(0)?;
    let both = wait(&w, "live_create", |v| {
        ready(v) && v.count() == initial.count() + 2
    })?;
    compare(&both, &scope)?;
    std::thread::scope(|threads| -> io::Result<()> {
        let op = threads.spawn(|| a.mutate(1));
        b.mutate(1)?;
        op.join().unwrap()?;
        Ok(())
    })?;
    let renamed = wait(&w, "concurrent_rename", |v| {
        ready(v)
            && v.coverage
                .iter()
                .all(|c| c.entries.contains_key(Path::new("甲/event-new.tmp")))
    })?;
    compare(&renamed, &scope)?;
    for r in &scope.roots {
        assert!(
            renamed
                .changes
                .iter()
                .any(|c| c.root == r.identity && c.kind == ChangeKind::Renamed)
        );
    }
    w.engine.configure(scope.clone(), true)?;
    let paused = wait(&w, "pause", |v| {
        v.coverage.iter().all(|c| c.phase == Phase::Paused)
    })?;
    assert_eq!(paused.count(), renamed.count());
    let cache = a.private.join("file-index-v1.cache");
    let before = fs::read(&cache)?;
    let displaced = displace(b)?;
    let detached = wait(&w, "paused_replacement", |v| {
        v.coverage[0].phase == Phase::Paused && v.coverage[1].phase == Phase::Offline
    })?;
    assert!(detached.coverage[0].visible());
    assert!(!detached.coverage[1].visible());
    assert_eq!(detached.count(), FILES + 3);
    assert_eq!(detached.changes, paused.changes);
    assert!(Arc::ptr_eq(
        &detached.coverage[1].entries,
        &paused.coverage[1].entries
    ));
    // Move both test files without waking the writer. The paused snapshot on
    // the sibling stays put, while the detached one must not become live again.
    a.mutate(2)?;
    fs::rename(
        displaced.parked.join("甲/event-new.tmp"),
        displaced.parked.join("乙/event-new.tmp"),
    )?;
    drop(displaced);
    let reattached = wait(&w, "paused_return", |v| {
        v.coverage.iter().all(|c| c.phase == Phase::Paused)
    })?;
    assert!(reattached.coverage.iter().all(|c| !c.watching));
    assert!(!reattached.coverage[1].visible());
    assert_eq!(reattached.changes, paused.changes);
    assert_eq!(reattached.count(), FILES + 3);
    assert!(Arc::ptr_eq(
        &reattached.coverage[0].entries,
        &paused.coverage[0].entries
    ));
    assert!(fs::read(cache)? == before);
    let query = Request::shortcut("f *.tmp").unwrap();
    let page = reattached
        .search(&query, SystemTime::now(), &w.generation.begin())
        .map_err(io::Error::other)?;
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].path, a.renamed);
    w.engine.configure(scope.clone(), false)?;
    let resumed = wait(&w, "resume", ready)?;
    assert!(resumed.gap);
    compare(&resumed, &scope)?;
    for r in &scope.roots {
        assert_eq!(
            resumed
                .changes
                .iter()
                .filter(|c| c.root == r.identity && c.kind == ChangeKind::Moved)
                .count(),
            1
        );
    }
    drop(w);
    let replaced = displace(b)?;
    let w = Watch::start(&a.private, &scope)?;
    let offline = |v: &FileView| {
        v.coverage[0].phase == Phase::Ready
            && v.coverage[1].phase == Phase::Offline
            && !v.coverage[1].visible()
    };
    let first = wait(&w, "identity_changed", offline)?;
    assert_eq!(first.count(), FILES + 3);
    assert_eq!(first.coverage[1].entries, resumed.coverage[1].entries);
    let query = Request::shortcut("f *.tmp").unwrap();
    let page = first
        .search(&query, SystemTime::now(), &w.generation.begin())
        .map_err(io::Error::other)?;
    assert!(page.partial && page.total == 1 && page.items[0].path == a.moved);
    a.mutate(3)?;
    let live = wait(&w, "online_change", |v| {
        offline(v) && v.count() == FILES + 2
    })?;
    compare(&live, &scope)?;
    let saved = disk(a)?;
    assert_eq!(saved.revision, live.revision);
    assert_eq!(saved.changes, live.changes);
    assert_eq!(saved.coverage[1].entries, resumed.coverage[1].entries);
    assert!(
        !saved
            .changes
            .iter()
            .any(|c| c.root == scope.roots[1].identity && c.kind == ChangeKind::Removed)
    );
    drop(w);
    let w = Watch::start(&a.private, &scope)?;
    let restored = wait(&w, "offline_restart", offline)?;
    assert_eq!(restored.changes, live.changes);
    assert_eq!(restored.coverage[1].entries, resumed.coverage[1].entries);
    // A retry for an unchanged offline root must not invalidate the whole view.
    assert!(matches!(
        w.notifications.recv_timeout(Duration::from_secs(6)),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    ));
    assert!(w.engine.take().is_none());
    println!("stable_offline_retry=true");
    w.engine.clear_cache(scope.clone(), false)?;
    wait(&w, "purge", |v| {
        offline(v) && v.revision > restored.revision
    })?;
    let trimmed = disk(a)?;
    assert_eq!(trimmed.coverage[0].entries.len(), FILES + 2);
    assert!(trimmed.coverage[1].entries.is_empty());
    assert!(
        trimmed
            .journal_checkpoint(&scope.roots[1].identity)
            .is_none()
    );
    drop(replaced);
    let returned = wait(&w, "original_returned", ready)?;
    assert_eq!(returned.changes, live.changes);
    compare(&returned, &scope)?;
    scope.excluded.push(b.files.join("乙"));
    w.engine.configure(scope.clone(), false)?;
    let narrowed = wait(&w, "exclude", ready)?;
    compare(&narrowed, &scope)?;
    assert!(narrowed.changes.is_empty());
    assert!(
        !disk(a)?.coverage[1]
            .entries
            .contains_key(Path::new("乙/event-new.tmp"))
    );
    println!("walk_match=true simulated_root_replacement=true physical_remount=false");
    Ok(())
}

pub(super) fn run() -> io::Result<()> {
    let a = Fixture::new()?;
    let b = Fixture::under(&env::temp_dir())?;
    let paths = [a.base.clone(), b.base.clone()];
    exercise(&a, &b, true)?;
    drop((a, b));
    for path in paths {
        assert!(!path.try_exists()?);
    }
    Ok(())
}

#[test]
fn offline_root_does_not_block_sibling_commits_or_restore_purged_names() -> io::Result<()> {
    exercise(&Fixture::new()?, &Fixture::new()?, false)
}

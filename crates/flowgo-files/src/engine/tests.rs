use super::*;

#[test]
fn volume_scope_can_scan_and_open_a_file_without_following_unrelated_paths() -> io::Result<()> {
    let sample = std::env::current_dir()?.join("Cargo.toml");
    let drive = sample.ancestors().last().unwrap();
    let private = std::env::temp_dir().join("flowgo-volume-test");
    let scope = fixed_drive_index(&private);
    let root = scope.roots.iter().find(|r| r.path == drive).unwrap();
    assert!(authorize(sample.parent().unwrap(), "nested", &scope, &private).is_err());
    let entries = walk(drive, false, |path| !sample.starts_with(path), |_| true)?;
    assert!(entries.contains_key(sample.strip_prefix(drive).unwrap()));
    assert!(entries.keys().all(|p| sample.starts_with(drive.join(p))));
    let open = |id: &str| flowgo_platform::windows::ScopedFile::open(drive, id, &sample);
    open(&root.identity)?;
    assert!(open("dir:invalid").is_err());
    Ok(())
}

#[test]
fn history_and_baseline_are_bound_even_without_a_journal() -> io::Result<()> {
    let root = Root {
        identity: "dir:local".into(),
        path: r"C:\example".into(),
        alias: "example".into(),
    };
    let scope = IndexSettings {
        enabled: true,
        history: true,
        roots: vec![root.clone()],
        ..Default::default()
    };
    let change = Change {
        root: root.identity.clone(),
        object: None,
        sequence: 3,
        observed: now(),
        path: "item.txt".into(),
        kind: ChangeKind::Added,
    };
    let mut manifest = cache::ManifestV2 {
        proof_version: 2,
        proof: Vec::new(),
        version: 2,
        scope: scope.clone(),
        revision: 0,
        changes: VecDeque::from([change]),
        gap: false,
        sequence: 3,
        checkpoints: HashMap::new(),
        coverage: vec![cache::ManifestCoverage {
            root,
            phase: Phase::Ready,
            watching: true,
            visited: 0,
            updated: now(),
            segment: None,
            segment_sha256: None,
        }],
    };
    manifest.proof = incremental::seal_manifest(&manifest, &Generation::default().begin())?;
    let raw = serde_json::to_value(&manifest)?;
    let decode = |raw: &serde_json::Value| {
        let m: cache::ManifestV2 = serde_json::from_value(raw.clone())?;
        decode_manifest(m, None, &scope)
    };
    assert_eq!(
        decode(&raw)?.unwrap().changes,
        Arc::new(manifest.changes.clone())
    );
    for (field, replacement) in [
        ("/sequence", 4.into()),
        ("/revision", 1.into()),
        ("/changes/0/path", "other.txt".into()),
        ("/changes/0/kind", "Removed".into()),
        ("/coverage/0/updated", 0.into()),
        ("/gap", true.into()),
        ("/proof", serde_json::json!([])),
    ] {
        let mut modified = raw.clone();
        *modified.pointer_mut(field).unwrap() = replacement;
        assert_eq!(
            decode(&modified).unwrap_err().kind(),
            io::ErrorKind::InvalidData,
            "{field}"
        );
    }
    let mut legacy_proof = raw.clone();
    legacy_proof
        .as_object_mut()
        .unwrap()
        .remove("proof_version");
    legacy_proof.as_object_mut().unwrap().remove("proof");
    let mut legacy = decode(&legacy_proof)?.unwrap();
    assert!(legacy.gap && !legacy.coverage[0].visible());
    // Do not turn an unverified old baseline into a new removal event.
    legacy.diff(0, &Snapshot::new(), now());
    assert_eq!(legacy.changes, Arc::new(manifest.changes));
    assert!(legacy.coverage[0].entries.is_empty());
    assert_eq!(legacy.coverage[0].updated, 0);
    let mut dup_events = raw;
    let events = dup_events["changes"].as_array_mut().unwrap();
    events.push(events[0].clone());
    assert!(decode(&dup_events).is_err());
    Ok(())
}

#[test]
fn queued_purge_survives_pause_or_shutdown_without_publishing_cancelled_work() -> io::Result<()> {
    let base = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    let private = base.join("private");
    let dir = base.join("source");
    fs::create_dir_all(&private)?;
    fs::create_dir(&dir)?;
    let file = dir.join("kept.txt");
    fs::write(&file, "source")?;
    let path = private.join(CACHE);
    let mut scope = IndexSettings {
        enabled: true,
        ..Default::default()
    };
    scope.roots.push(authorize(&dir, "test", &scope, &private)?);
    let mut purged = vec![];
    for history in [false, true] {
        scope.history = history;
        let engine = Controller::start(private.clone(), || {})?;
        engine.configure(scope.clone(), false)?;
        let mut baseline = wait(&engine, |v| v.count() == 1);
        drop(engine);
        if history {
            baseline.diff(0, &Snapshot::new(), now());
            assert_eq!(baseline.changes.len(), 1);
        }
        for pause in [false, true] {
            let generation = Generation::default();
            let ticket = generation.begin();
            save_cache(&path, &scope, &baseline, &ticket)?;
            // Queue the requests before starting the worker. No timing race
            // between dispatching the clear and replacing its scan ticket.
            let (tx, rx) = mpsc::channel();
            let request = |purge, ticket| Request {
                purge,
                pending: Default::default(),
                scope: scope.clone(),
                paused: !purge,
                ticket,
            };
            tx.send(request(true, ticket)).unwrap();
            if pause {
                tx.send(request(false, generation.begin())).unwrap();
            } else {
                generation.cancel();
            }
            drop(tx);
            let published = std::cell::Cell::new(false);
            run(private.clone(), &rx, |ticket, view| {
                assert!(ticket.current());
                assert_eq!(view.coverage[0].phase, Phase::Paused);
                assert_eq!(view.count(), 0);
                published.set(true);
            });
            assert_eq!(published.get(), pause);
            if history {
                let cached = read_cache(&path, &scope)?.unwrap();
                assert_eq!(cached.changes, baseline.changes);
                assert_eq!(cached.sequence, baseline.sequence);
                purged.push(cached.coverage[0].entries.is_empty() && cached.gap);
            } else {
                purged.push(!path.exists());
            }
        }
    }
    assert_eq!(fs::read(&file)?, b"source");
    fs::remove_file(file)?;
    fs::remove_file(path)?;
    for folder in [dir, private, base] {
        fs::remove_dir(folder)?;
    }
    assert_eq!(purged, [true; 4]);
    Ok(())
}

#[test]
fn cache_writes_stop_before_quota_and_never_retry_cancelled_tasks() {
    let generation = Generation::default();
    let ticket = generation.begin();
    let mut out = CacheWriter {
        writer: Vec::<u8>::new(),
        remaining: 6,
        ticket: &ticket,
    };
    out.write_all(b"1234").unwrap();
    assert_eq!(
        out.write_all(b"abc").unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );
    generation.cancel();
    assert_eq!(
        out.write_all(b"5").unwrap_err().kind(),
        io::ErrorKind::ConnectionAborted
    );
    assert_eq!(out.writer, b"1234");
}

#[test]
fn exclusions_clear_disk_state_even_when_the_desktop_immediately_exits() -> io::Result<()> {
    let base = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    let private = base.join("state");
    let dir = base.join("project");
    let blocked = dir.join("sub");
    fs::create_dir_all(&private)?;
    fs::create_dir_all(&blocked)?;
    let file = blocked.join("sample.txt");
    fs::write(&file, b"sample")?;
    let mut scope = IndexSettings {
        enabled: true,
        ..Default::default()
    };
    scope.roots.push(authorize(&dir, "test", &scope, &private)?);
    let controller = Controller::start(private.clone(), || {})?;
    controller.configure(scope.clone(), false)?;
    wait(&controller, |v| v.count() == 2);
    assert!(private.join(CACHE).is_file());
    scope.excluded.push(blocked.clone());
    controller.configure(scope, true)?;
    drop(controller);
    assert!(!private.join(CACHE).exists());
    fs::remove_file(file)?;
    for d in [blocked, dir, private, base] {
        fs::remove_dir(d)?;
    }
    Ok(())
}
fn wait(controller: &Controller, matches: impl Fn(&FileView) -> bool) -> FileView {
    let timer = Instant::now();
    while timer.elapsed() < Duration::from_secs(6) {
        if let Some(view) = controller.take()
            && matches(&view)
        {
            return view;
        }
        thread::sleep(Duration::from_millis(20));
    }
    panic!("index failed to publish requested state");
}
#[test]
fn local_scopes_pause_restart_changes_and_revocation() -> io::Result<()> {
    let parent = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    let private = parent.join("flowGo");
    let dir = parent.join("项目甲");
    let omitted = dir.join("target");
    fs::create_dir_all(&private)?;
    fs::create_dir_all(&omitted)?;
    fs::write(omitted.join("main.rs"), "excluded")?;
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    fs::write(&a, "test")?;
    let mut scope = IndexSettings {
        enabled: true,
        history: true,
        ..Default::default()
    };
    let approved = authorize(&dir, "demo", &scope, &private)?;
    scope.roots.push(approved.clone());
    assert!(authorize(&omitted, "nested", &scope, &private).is_err());
    scope.excluded.push(omitted.clone());
    let engine = Controller::start(private.clone(), || {})?;
    engine.configure(scope.clone(), false)?;
    let initial = wait(&engine, |v| v.count() == 1);
    let query = crate::query::Request::shortcut("f @demo ext:txt").unwrap();
    let hit = initial
        .search(
            &query,
            std::time::SystemTime::now(),
            &Generation::default().begin(),
        )
        .unwrap()
        .items
        .remove(0);
    let ticket = Generation::default().begin();
    assert!(
        matches!(initial.read_preview(&hit, &ticket)?, crate::Preview::Text {value, ..} if value == "test")
    );
    let mut forged = hit.clone();
    forged.path = omitted.join("main.rs");
    assert!(initial.read_preview(&forged, &ticket).is_err());
    assert!(initial.changes.is_empty() && !initial.cache_failed);
    assert!(initial.coverage[0].entries.contains_key(Path::new("a.txt")));
    fs::rename(&a, &b)?;
    assert!(initial.verify_hit(&hit).is_err());
    let changed = wait(&engine, |v| {
        v.coverage[0].entries.contains_key(Path::new("b.txt"))
    });
    assert_eq!(changed.changes.len(), 1);
    assert_eq!(changed.changes[0].kind, ChangeKind::Renamed);
    assert_eq!(changed.changes[0].path, Path::new("b.txt"));
    assert!(initial.coverage[0].entries.contains_key(Path::new("a.txt")));
    let drive = approved.drive().unwrap();
    engine.rebuild_volume(&scope, drive)?;
    let rebuilt = wait(&engine, |v| {
        v.revision > changed.revision && v.coverage[0].phase == Phase::Ready
    });
    assert_eq!(rebuilt.changes.len(), 1);
    assert!(!Arc::ptr_eq(
        &changed.coverage[0].entries,
        &rebuilt.coverage[0].entries
    ));
    engine.clear_cache(scope.clone(), true)?;
    let paused = wait(&engine, |v| v.coverage[0].phase == Phase::Paused);
    assert!(engine.rebuild_volume(&scope, drive).is_err());
    let trimmed = read_cache(&private.join(CACHE), &scope)?.unwrap();
    assert!(trimmed.coverage[0].entries.is_empty());
    assert_eq!(trimmed.changes.len(), 1);
    assert!(trimmed.gap && !trimmed.cache_failed);
    assert_eq!(paused.count(), 1);
    fs::write(&a, "while paused")?;
    engine.configure(scope.clone(), false)?;
    let resumed = wait(&engine, |v| v.count() == 2);
    assert!(resumed.gap);
    assert_eq!(resumed.changes.len(), 2);
    drop(engine);
    fs::remove_file(&a)?;
    let engine = Controller::start(private.clone(), || {})?;
    engine.configure(scope.clone(), false)?;
    let reopened = wait(&engine, |v| v.count() == 1);
    assert!(reopened.gap);
    assert_eq!(reopened.changes.len(), 3);
    drop(engine);
    fs::write(private.join(CACHE), b"damaged")?;
    let engine = Controller::start(private.clone(), || {})?;
    engine.configure(scope.clone(), false)?;
    let rebuilt = wait(&engine, |v| v.count() == 1);
    assert!(rebuilt.gap && rebuilt.changes.is_empty());
    scope.revoke(&approved.identity);
    engine.configure(scope, false)?;
    let removed = wait(&engine, |v| v.coverage.is_empty());
    assert!(removed.changes.is_empty() && !private.join(CACHE).exists());
    drop(engine);
    fs::remove_file(b)?;
    fs::remove_file(omitted.join("main.rs"))?;
    fs::remove_dir(omitted)?;
    fs::remove_dir(dir)?;
    fs::remove_dir(private)?;
    fs::remove_dir(parent)
}
#[test]
fn cannot_publish_a_cancelled_walk_or_an_invalid_relative_path() {
    assert_eq!(
        walk(&std::env::temp_dir(), false, |_| false, |_| false)
            .unwrap_err()
            .kind(),
        io::ErrorKind::Interrupted
    );
    for path in [
        "",
        r"..\example",
        r"C:\file",
        r"\\server\share",
        r"name:stream",
    ] {
        assert!(!relative(Path::new(path)));
    }
}

#[test]
fn portable_and_installed_instances_exclude_all_private_state() -> io::Result<()> {
    let base = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    let common = base.join("flowGo");
    let current = common.join("portable/current");
    let other = common.join("portable/other");
    for dir in [&current, &other, &common] {
        fs::create_dir_all(dir)?;
        fs::write(dir.join("private.txt"), "hidden")?;
    }
    fs::write(base.join("visible.txt"), "public")?;
    for private in [&current, &common] {
        let mut scope = IndexSettings {
            enabled: true,
            ..Default::default()
        };
        for hidden in [&current, &other, &common] {
            assert!(authorize(hidden, "unsafe", &scope, private).is_err());
        }
        scope
            .roots
            .push(authorize(&base, "public", &scope, private)?);
        let controller = Controller::start(private.to_owned(), || {})?;
        controller.configure(scope, false)?;
        let view = wait(&controller, |v| {
            v.coverage.first().is_some_and(Coverage::visible)
        });
        assert_eq!(view.count(), 1);
        assert!(
            view.coverage[0]
                .entries
                .contains_key(Path::new("visible.txt"))
        );
        drop(controller);
    }
    assert!(base.is_absolute() && base.parent() == Some(std::env::temp_dir().as_path()));
    fs::remove_dir_all(base)
}

#[test]
fn history_tracks_swaps_overwrites_and_ambiguous_links() {
    use crate::Entry;
    use std::{num::NonZeroU64, time::UNIX_EPOCH};
    let snapshot = |items: &[(&str, u64, u64)]| -> Snapshot {
        items
            .iter()
            .map(|&(path, number, birth)| {
                (
                    PathBuf::from(path),
                    Entry {
                        number: NonZeroU64::new(number),
                        created: Some(UNIX_EPOCH + Duration::from_secs(birth)),
                        size: 1,
                        modified: None,
                        attributes: 0,
                        directory: false,
                    },
                )
            })
            .collect()
    };
    let before = snapshot(&[
        ("left", 1, 1),
        ("right", 2, 1),
        ("target", 3, 1),
        ("dir/source", 4, 1),
        ("link1", 5, 1),
        ("link2", 5, 1),
        ("same-number", 6, 1),
        ("edited", 7, 1),
        ("kind", 8, 1),
    ]);
    let mut after = snapshot(&[
        ("left", 2, 1),
        ("right", 1, 1),
        ("target", 4, 1),
        ("new1", 5, 1),
        ("new2", 5, 1),
        ("same-number", 6, 2),
        ("edited", 7, 1),
        ("kind", 8, 1),
    ]);
    assert!(after.update(Path::new("edited"), |e| e.size = 2));
    assert!(after.update(Path::new("kind"), |e| e.directory = true));
    let mut view = FileView::default();
    view.coverage.push(Coverage {
        root: Root {
            identity: "local".into(),
            path: r"C:\sample".into(),
            alias: "test".into(),
        },
        phase: Phase::Ready,
        watching: true,
        verified: true,
        visited: before.len(),
        updated: 1,
        entries: Arc::new(before),
    });
    view.diff(0, &after, 2);
    use ChangeKind::*;
    let expected = [
        ("left", Renamed, 2),
        ("right", Renamed, 1),
        ("target", Removed, 3),
        ("target", Moved, 4),
        ("link1", Removed, 5),
        ("link2", Removed, 5),
        ("new1", Added, 5),
        ("new2", Added, 5),
        ("same-number", Removed, 6),
        ("same-number", Added, 6),
        ("edited", Modified, 7),
        ("kind", Removed, 8),
        ("kind", Added, 8),
    ];
    assert_eq!(view.changes.len(), expected.len());
    for (path, kind, number) in expected {
        let change = view
            .changes
            .iter()
            .find(|e| e.path == Path::new(path) && e.kind == kind)
            .unwrap();
        let object = change.object.unwrap();
        assert_eq!(object.0.get(), number);
        if path == "same-number" {
            assert_eq!(
                object.1,
                UNIX_EPOCH + Duration::from_secs(if kind == Added { 2 } else { 1 })
            );
        }
    }
}

/// Use a real drive root but exclude siblings at every level down to the fixture.
fn isolated_drive_fixture(use_journal: bool) -> io::Result<(PathBuf, IndexSettings)> {
    let dir = std::env::current_dir()?.join(flowgo_core::diagnostics::Operation::begin().id());
    let private = dir.join("private");
    fs::create_dir_all(&private)?;
    let drive = dir.ancestors().last().unwrap();
    let mut scope = IndexSettings {
        enabled: true,
        use_journal,
        history: !use_journal,
        ..Default::default()
    };
    let root = authorize(drive, "drive", &scope, &private)?;
    scope.roots.push(root);
    for parent in dir.ancestors().skip(1) {
        for child in fs::read_dir(parent)? {
            let path = child?.path();
            if !dir.starts_with(&path) {
                scope.excluded.push(path);
            }
        }
    }
    assert!(scope.valid());
    Ok((dir, scope))
}

#[test]
#[ignore = "uses the current drive with only the fixture included"]
fn probe_drive_rebuild_retires_segments_without_a_journal() -> io::Result<()> {
    let (dir, scope) = isolated_drive_fixture(false)?;
    let private = dir.join("private");
    let drive = scope.roots[0].drive().unwrap();
    fs::write(dir.join("one.txt"), "one")?;
    let engine = Controller::start(private.clone(), || {})?;
    engine.configure(scope.clone(), false)?;
    let mut previous = None;
    for i in 0..=4 {
        if i != 0 {
            engine.rebuild_volume(&scope, drive)?;
        }
        let view = wait(&engine, |v| v.coverage[0].phase == Phase::Ready);
        assert!(!view.cache_failed);
        let (seg, delta) = view.coverage[0].entries.disk_parts().unwrap();
        assert!(!delta);
        assert!(seg.path().is_file());
        // Read the raw manifest. Loading a view would sweep orphans and mask the bug.
        let ManifestRead::V2(manifest) =
            cache::read_manifest(fs::File::open(private.join(CACHE))?)?
        else {
            panic!("expected a segment manifest");
        };
        assert_eq!(manifest.coverage[0].segment.as_deref(), seg.file_name());
        assert_ne!(previous.as_deref(), seg.file_name());
        previous = manifest.coverage[0].segment.clone();
        assert_eq!(fs::read_dir(private.join(cache::SEG_DIR))?.count(), 1);
    }
    drop(engine);
    assert_eq!(fs::read_dir(private.join(cache::SEG_DIR))?.count(), 1);
    fs::remove_dir_all(dir)
}

#[test]
#[ignore = "requires NTFS and readable USN records on the current drive"]
fn probe_drive_controller_restart() -> io::Result<()> {
    let (dir, scope) = isolated_drive_fixture(true)?;
    let private = dir.join("private");
    let root = &scope.roots[0];
    let drive = &root.path;
    let file = dir.join("first.txt");
    let renamed = dir.join("renamed.txt");
    let relative = |p: &Path| p.strip_prefix(drive).unwrap().to_owned();
    let ready = |v: &FileView| v.coverage[0].phase == Phase::Ready;
    let start = || -> io::Result<Controller> {
        let engine = Controller::start(private.clone(), || {})?;
        engine.configure(scope.clone(), false)?;
        Ok(engine)
    };
    let engine = start()?;
    let first = wait(&engine, ready);
    assert!(!first.cache_failed && first.journal_checkpoint(&root.identity).is_some());
    assert!(
        first.coverage[0]
            .entries
            .keys()
            .all(|p| dir.starts_with(drive.join(p)))
    );
    fs::write(&file, "a")?;
    let live = wait(&engine, |v| {
        ready(v) && v.coverage[0].entries.contains_key(&relative(&file))
    });
    assert!(!live.gap);
    drop(engine);
    fs::rename(&file, &renamed)?;
    let engine = start()?;
    let restored = wait(&engine, ready);
    assert!(!restored.gap && restored.journal_checkpoint(&root.identity).is_some());
    assert!(
        restored.coverage[0]
            .entries
            .contains_key(&relative(&renamed))
    );
    assert!(!restored.coverage[0].entries.contains_key(&relative(&file)));
    fs::remove_file(&renamed)?;
    wait(&engine, |v| {
        ready(v) && !v.coverage[0].entries.contains_key(&relative(&renamed))
    });
    drop(engine);
    // Each retained reader can still hold a scoped Windows segment handle.
    drop((first, live, restored));
    fs::remove_dir_all(dir)
}

#[test]
fn cache_interval_scales_with_rows() {
    assert_eq!(cache_interval(0), CACHE_INTERVAL);
    assert_eq!(cache_interval(1_000_000), CACHE_INTERVAL);
    assert_eq!(cache_interval(1_000_001), CACHE_INTERVAL * 2);
    assert_eq!(cache_interval(8_230_000), CACHE_INTERVAL * 9);
    assert_eq!(cache_interval(usize::MAX), CACHE_INTERVAL_MAX);
    assert!(too_large::<()>(&Err(io::ErrorKind::FileTooLarge.into())));
    assert!(!too_large::<()>(&Err(io::ErrorKind::Interrupted.into())));
    assert!(!too_large::<()>(&Ok(())));
}

#[test]
fn journal_recovery_interval_backs_off_and_caps() {
    assert_eq!(journal_recovery_interval(0), Duration::from_secs(30));
    assert_eq!(journal_recovery_interval(1), Duration::from_secs(60));
    assert_eq!(journal_recovery_interval(2), Duration::from_secs(120));
    assert_eq!(journal_recovery_interval(3), Duration::from_secs(240));
    assert_eq!(journal_recovery_interval(4), Duration::from_secs(480));
    assert_eq!(journal_recovery_interval(5), Duration::from_secs(600));
    assert_eq!(journal_recovery_interval(u32::MAX), Duration::from_secs(600));
}

use super::*;
use flowgo_platform::windows::{JournalRecord, usn_reason::*};

#[test]
fn incomplete_directory_rename_rebuilds_before_advancing_the_checkpoint() -> io::Result<()> {
    let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    let private = dir.join("private");
    let old = dir.join("old");
    let new = dir.join("renamed");
    fs::create_dir_all(&old)?;
    fs::write(old.join("child.txt"), "original")?;
    let mut scope = IndexSettings {
        enabled: true,
        use_journal: true,
        history: true,
        ..Default::default()
    };
    let root = authorize(&dir, "fixture", &scope, &private)?;
    scope.roots.push(root.clone());
    let ticket = Generation::default().begin();
    let scan = Scan {
        root: &root,
        scope: &scope,
        private: &private,
        seg_dir: None,
        ticket: &ticket,
        volume: None,
    };
    let full = || walk(&dir, true, |p| scan.excluded(p), |_| true);
    let before = full()?;
    let file_ref = before.get(Path::new("old")).unwrap().number.unwrap().get();
    let parent_ref = history_number(&dir).unwrap().get();
    fs::rename(&old, &new)?;
    fs::create_dir(&old)?;
    fs::write(old.join("replacement.txt"), "different")?;
    let expected = full()?;
    let cp = JournalCheckpoint {
        journal_id: 8,
        next_usn: 31,
    };
    let window = JournalWindow {
        id: 8,
        first: 1,
        end: 32,
    };
    let mut results = Vec::new();
    for (reason, name) in [
        (USN_REASON_RENAME_NEW_NAME, "renamed"),
        (USN_REASON_RENAME_OLD_NAME, "old"),
    ] {
        let mut walked = false;
        let update = scan.refresh_from(
            &before,
            Some(cp),
            false,
            |phase, _| walked |= phase == Phase::Building,
            || Ok(window),
            |_, cursor| {
                Ok(JournalBatch {
                    next_usn: window.end,
                    records: if cursor == cp.next_usn {
                        vec![JournalRecord {
                            usn: cursor,
                            file_ref,
                            parent_ref,
                            reason,
                            attributes: 16,
                            file_name: name.into(),
                        }]
                    } else {
                        vec![]
                    },
                })
            },
        )?;
        results.push((name, walked, update));
    }
    fs::remove_file(old.join("replacement.txt"))?;
    fs::remove_file(new.join("child.txt"))?;
    fs::remove_dir(old)?;
    fs::remove_dir(new)?;
    fs::remove_dir(dir)?;
    for (name, walked, update) in results {
        assert_eq!(update.entries, expected, "only {name} was reported");
        assert!(walked && update.gap);
        assert_eq!(
            update.checkpoint,
            Some(JournalCheckpoint { next_usn: 32, ..cp })
        );
    }
    Ok(())
}

#[test]
fn split_directory_moves_across_the_boundary_use_only_authorized_names() -> io::Result<()> {
    let base = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    let dir = base.join("scope");
    let private = base.join("private");
    let inside = dir.join("inside");
    let outside = base.join("outside-sentinel");
    fs::create_dir_all(&inside)?;
    fs::write(inside.join("child.txt"), "initial")?;
    let mut scope = IndexSettings {
        enabled: true,
        use_journal: true,
        history: true,
        ..Default::default()
    };
    let root = authorize(&dir, "fixture", &scope, &private)?;
    scope.roots.push(root.clone());
    let ticket = Generation::default().begin();
    let scan = Scan {
        root: &root,
        scope: &scope,
        private: &private,
        seg_dir: None,
        ticket: &ticket,
        volume: None,
    };
    let full = || walk(&dir, true, |p| scan.excluded(p), |_| true);
    let mut previous = full()?;
    let file_ref = previous
        .get(Path::new("inside"))
        .unwrap()
        .number
        .unwrap()
        .get();
    let mut cp = JournalCheckpoint {
        journal_id: 8,
        next_usn: 31,
    };
    for (from, to) in [(&inside, &outside), (&outside, &inside)] {
        fs::rename(from, to)?;
        let window = JournalWindow {
            id: cp.journal_id,
            first: 1,
            end: cp.next_usn + 2,
        };
        let update = scan.refresh_from(
            &previous,
            Some(cp),
            false,
            |phase, _| assert_eq!(phase, Phase::CatchingUp),
            || Ok(window),
            |_, cursor| {
                let (path, reason) = if cursor == cp.next_usn {
                    (from, USN_REASON_RENAME_OLD_NAME)
                } else {
                    (to, USN_REASON_RENAME_NEW_NAME)
                };
                Ok(JournalBatch {
                    next_usn: cursor + 1,
                    records: vec![JournalRecord {
                        usn: cursor,
                        file_ref,
                        reason,
                        attributes: 16,
                        parent_ref: history_number(path.parent().unwrap()).unwrap().get(),
                        file_name: path.file_name().unwrap().to_str().unwrap().into(),
                    }],
                })
            },
        )?;
        assert_eq!(update.entries, full()?);
        assert!(!update.gap);
        cp = update.checkpoint.unwrap();
        assert_eq!(cp.next_usn, window.end);
        previous = update.entries;
        if to == &outside {
            assert!(previous.is_empty());
            fs::write(outside.join("child.txt"), "updated while outside")?;
        }
    }
    fs::remove_file(inside.join("child.txt"))?;
    fs::remove_dir(inside)?;
    fs::remove_dir(dir)?;
    fs::remove_dir(base)
}

#[test]
fn split_moves_nested_rename_and_restart_match_an_independent_walk() -> io::Result<()> {
    let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    let private = dir.join("private");
    fs::create_dir_all(dir.join("src/tree"))?;
    fs::create_dir(dir.join("dest"))?;
    fs::create_dir(&private)?;
    fs::create_dir(dir.join("omit"))?;
    fs::write(dir.join("src/tree/nested.txt"), "before")?;
    fs::write(dir.join("src/old.txt"), "move")?;
    fs::write(dir.join("delete.txt"), "remove")?;
    let mut scope = IndexSettings {
        enabled: true,
        use_journal: true,
        history: true,
        ..Default::default()
    };
    let root = authorize(&dir, "fixture", &scope, &private)?;
    scope.roots.push(root.clone());
    scope.excluded.push(dir.join("omit"));
    let generation = Generation::default();
    let ticket = generation.begin();
    let scan = Scan {
        root: &root,
        scope: &scope,
        private: &private,
        seg_dir: None,
        ticket: &ticket,
        volume: None,
    };
    let full = || walk(&dir, true, |path| scan.excluded(path), |_| true);
    let before = full()?;
    let number = |path: &str| before.get(Path::new(path)).unwrap().number.unwrap().get();
    let top = history_number(&dir).unwrap().get();
    let src = number("src");
    let dest = number("dest");
    let tree = number("src/tree");
    let moved = number("src/old.txt");
    fs::rename(dir.join("src/old.txt"), dir.join("dest/改名.txt"))?;
    fs::rename(dir.join("src/tree"), dir.join("src/renamed"))?;
    fs::write(dir.join("src/renamed/nested.txt"), "after changed")?;
    fs::write(dir.join("omit/hidden"), "excluded")?;
    fs::remove_file(dir.join("delete.txt"))?;
    let omitted = history_number(&dir.join("omit")).unwrap().get();
    let hidden = history_number(&dir.join("omit/hidden")).unwrap().get();
    let changes = [
        (moved, src, USN_REASON_RENAME_OLD_NAME, "old.txt"),
        (moved, dest, USN_REASON_RENAME_NEW_NAME, "改名.txt"),
        (tree, src, USN_REASON_RENAME_OLD_NAME, "tree"),
        (tree, src, USN_REASON_RENAME_NEW_NAME, "renamed"),
        (
            number("src/tree/nested.txt"),
            tree,
            USN_REASON_DATA_EXTEND,
            "nested.txt",
        ),
        (hidden, omitted, USN_REASON_FILE_CREATE, "hidden"),
        (
            number("delete.txt"),
            top,
            USN_REASON_FILE_DELETE,
            "delete.txt",
        ),
    ];
    let cp = JournalCheckpoint {
        journal_id: 42,
        next_usn: 100,
    };
    let window = JournalWindow {
        id: 42,
        first: 10,
        end: 100 + changes.len() as i64,
    };
    let page = |id, cursor| {
        assert_eq!(id, cp.journal_id);
        let (file_ref, parent_ref, reason, name) = changes[(cursor - cp.next_usn) as usize];
        Ok(JournalBatch {
            next_usn: cursor + 1,
            records: vec![JournalRecord {
                usn: cursor,
                file_ref,
                parent_ref,
                reason,
                attributes: if file_ref == tree { 16 } else { 0 },
                file_name: name.into(),
            }],
        })
    };
    let mut steps = Vec::new();
    let update = scan.refresh_from(
        &before,
        Some(cp),
        false,
        |phase, n| steps.push((phase, n)),
        || Ok(window),
        page,
    )?;
    assert_eq!(
        steps,
        (0..=changes.len())
            .map(|n| (Phase::CatchingUp, n))
            .collect::<Vec<_>>()
    );
    assert_eq!(update.entries, full()?);
    assert!(!update.gap);
    let end = update.checkpoint.unwrap();
    assert_eq!(end.next_usn, window.end);
    assert_eq!(
        scan.refresh_from(&before, Some(cp), false, |_, _| {}, || Ok(window), page)?
            .entries,
        update.entries
    );

    // The unprivileged Windows control omits names, including both
    // halves of a rename. Reconcile the same changes without a full walk.
    let unnamed = scan.refresh_from(
        &before,
        Some(cp),
        false,
        |phase, _| assert_eq!(phase, Phase::CatchingUp),
        || Ok(window),
        |id, cursor| {
            let mut batch = page(id, cursor)?;
            batch.records[0].file_name.clear();
            Ok(batch)
        },
    )?;
    assert_eq!(unnamed.entries, update.entries);
    assert_eq!(unnamed.checkpoint, Some(end));
    assert!(!unnamed.gap);

    let mut view = FileView::default();
    view.coverage.push(Coverage {
        root: root.clone(),
        phase: Phase::CatchingUp,
        watching: true,
        verified: true,
        visited: changes.len(),
        updated: now(),
        entries: Arc::new(before),
    });
    assert!(view.coverage[0].visible());
    view.diff(0, &update.entries, now());
    for (path, kind) in [
        ("dest/改名.txt", ChangeKind::Moved),
        ("src/renamed", ChangeKind::Renamed),
        ("delete.txt", ChangeKind::Removed),
    ] {
        assert_eq!(
            view.changes
                .iter()
                .filter(|e| e.path == Path::new(path) && e.kind == kind)
                .count(),
            1
        );
    }
    assert!(!view.changes.iter().any(|e| e.path.starts_with("omit")));
    let row = &mut view.coverage[0];
    row.phase = Phase::Ready;
    row.visited = update.entries.len();
    row.entries = Arc::new(update.entries);
    view.checkpoints.insert(root.identity.clone(), end);
    let file = private.join(CACHE);
    save_cache(&file, &scope, &view, &ticket)?;
    let mut restored = read_cache(&file, &scope)?.unwrap();
    assert!(!restored.coverage[0].visible());
    let idle = scan.refresh_from(
        &restored.coverage[0].entries,
        restored.journal_checkpoint(&root.identity),
        false,
        |phase, _| assert_eq!(phase, Phase::CatchingUp),
        || Ok(window),
        |_, cursor| {
            assert_eq!(cursor, window.end);
            Ok(JournalBatch {
                next_usn: cursor,
                records: vec![],
            })
        },
    )?;
    restored.diff(0, &idle.entries, now());
    assert_eq!(restored.changes, view.changes);
    assert_eq!(restored.sequence, view.sequence);
    assert_eq!(idle.entries, full()?);
    drop(restored);
    drop(idle);
    fs::remove_file(file)?;
    let _ = fs::remove_dir_all(private.join(cache::SEG_DIR));
    fs::remove_file(dir.join("src/renamed/nested.txt"))?;
    fs::remove_file(dir.join("dest/改名.txt"))?;
    fs::remove_file(dir.join("omit/hidden"))?;
    for path in ["private", "src/renamed", "src", "dest", "omit"] {
        fs::remove_dir(dir.join(path))?;
    }
    fs::remove_dir(dir)
}

#[test]
fn change_after_enumeration_is_replayed_and_cancellation_discards_all_pages() -> io::Result<()> {
    let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    fs::create_dir(&dir)?;
    let private = dir.join("private");
    let scope = IndexSettings {
        enabled: true,
        use_journal: true,
        ..Default::default()
    };
    let root = authorize(&dir, "fixture", &scope, &private)?;
    let generation = Generation::default();
    let ticket = generation.begin();
    let scan = Scan {
        root: &root,
        scope: &scope,
        private: &private,
        seg_dir: None,
        ticket: &ticket,
        volume: None,
    };
    let initial = JournalWindow {
        id: 7,
        first: 1,
        end: 100,
    };
    let latest = JournalWindow {
        end: 110,
        ..initial
    };
    let late = dir.join("late.txt");
    let mut phases = Vec::new();
    let calls = std::cell::Cell::new(0);
    let update = scan.refresh_from(
        &Snapshot::new(),
        None,
        false,
        |phase, _| phases.push(phase),
        || {
            let n = calls.get();
            calls.set(n + 1);
            if n == 0 {
                return Ok(initial);
            }
            if n == 1 {
                fs::write(&late, "created after walk")?;
            }
            Ok(latest)
        },
        |id, cursor| {
            assert_eq!((id, cursor), (initial.id, initial.end));
            Ok(JournalBatch {
                next_usn: latest.end,
                records: vec![JournalRecord {
                    usn: cursor,
                    file_ref: history_number(&late).unwrap().get(),
                    parent_ref: history_number(&dir).unwrap().get(),
                    reason: USN_REASON_FILE_CREATE,
                    attributes: 0,
                    file_name: "late.txt".into(),
                }],
            })
        },
    )?;
    phases.dedup();
    assert_eq!(phases, [Phase::Building, Phase::CatchingUp]);
    assert_eq!(calls.get(), 3);
    assert_eq!(update.entries, walk(&dir, true, |_| false, |_| true)?);
    let saved = update.checkpoint.unwrap();
    assert_eq!(saved.next_usn, latest.end);
    assert!(!update.gap);

    // A real read failure on page two must compare the whole authorized tree,
    // while a cancelled read must not start another walk or advance the cursor.
    fs::remove_file(&late)?;
    let newer = JournalWindow {
        end: 130,
        ..initial
    };
    for cancel in [false, true] {
        let mut reads = Vec::new();
        let mut walked = false;
        let result = scan.refresh_from(
            &update.entries,
            Some(saved),
            false,
            |phase, _| walked |= phase == Phase::Building,
            || Ok(newer),
            |_, cursor| {
                reads.push(cursor);
                if cursor == 120 && cancel {
                    generation.cancel();
                }
                if cursor >= 120 && !cancel {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                Ok(JournalBatch {
                    next_usn: cursor + 10,
                    records: vec![],
                })
            },
        );
        if cancel {
            assert_eq!(reads, [110, 120]);
            assert_eq!(result.err().unwrap().kind(), io::ErrorKind::Interrupted);
            assert!(!walked);
        } else {
            assert_eq!(reads, [110, 120, 130]);
            let fallback = result?;
            assert!(walked && fallback.gap && fallback.entries.is_empty());
            assert_eq!(fallback.checkpoint, None);
        }
        assert!(update.entries.contains_key(Path::new("late.txt")));
    }
    fs::remove_dir(dir)
}

#[test]
fn forced_walk_marks_a_gap_if_the_journal_disappears_or_wraps() -> io::Result<()> {
    let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    let private = dir.join("private");
    fs::create_dir(&dir)?;
    let scope = IndexSettings {
        enabled: true,
        use_journal: true,
        ..Default::default()
    };
    let root = authorize(&dir, "fixture", &scope, &private)?;
    let ticket = Generation::default().begin();
    let scan = Scan {
        root: &root,
        scope: &scope,
        private: &private,
        seg_dir: None,
        ticket: &ticket,
        volume: None,
    };
    let saved = JournalCheckpoint {
        journal_id: 3,
        next_usn: 10,
    };
    let before = JournalWindow {
        id: 3,
        first: 1,
        end: 20,
    };
    let mut results = Vec::new();
    for after in [
        None,
        Some(JournalWindow { id: 4, ..before }),
        Some(JournalWindow {
            first: 21,
            end: 25,
            ..before
        }),
    ] {
        let initial = std::cell::Cell::new(true);
        results.push(scan.refresh_from(
            &Snapshot::new(),
            Some(saved),
            true,
            |_, _| {},
            || {
                if initial.replace(false) {
                    Ok(before)
                } else {
                    after.ok_or(io::ErrorKind::PermissionDenied.into())
                }
            },
            |_, _| panic!("must not read from a discontinuous journal"),
        )?);
    }
    fs::remove_dir(dir)?;
    for update in results {
        assert!(update.gap);
        assert_eq!(update.checkpoint, None);
    }
    Ok(())
}

#[test]
fn replay_matches_a_walk_after_move_rename_exclusion_and_delete() -> io::Result<()> {
    let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    let private = dir.join("private");
    fs::create_dir_all(dir.join("old"))?;
    fs::create_dir(dir.join("dest"))?;
    fs::write(dir.join("old/note.txt"), "1")?;
    fs::write(dir.join("remove.txt"), "2")?;
    let mut scope = IndexSettings {
        enabled: true,
        use_journal: true,
        ..Default::default()
    };
    let root = authorize(&dir, "demo", &scope, &private)?;
    scope.roots.push(root.clone());
    scope.excluded.push(dir.join("omit"));
    let ticket = Generation::default().begin();
    let scan = Scan {
        root: &root,
        scope: &scope,
        private: &private,
        seg_dir: None,
        ticket: &ticket,
        volume: None,
    };
    let complete = || walk(&dir, true, |p| scan.excluded(p), |_| true);
    let before = complete()?;
    fs::rename(dir.join("old/note.txt"), dir.join("dest/renamed.txt"))?;
    fs::rename(dir.join("old"), dir.join("new"))?;
    fs::write(dir.join("new/other"), "3")?;
    fs::remove_file(dir.join("remove.txt"))?;
    fs::create_dir(&private)?;
    fs::create_dir(dir.join("omit"))?;
    fs::write(dir.join("omit/secret"), "no")?;
    let dirs = HashMap::from([
        (5, PathBuf::new()),
        (7, PathBuf::from("old")),
        (8, PathBuf::from("dest")),
    ]);
    let cp = JournalCheckpoint {
        journal_id: 2,
        next_usn: 10,
    };
    let records = [
        (11, 7, USN_REASON_RENAME_OLD_NAME, "note.txt"),
        (11, 8, USN_REASON_RENAME_NEW_NAME, "renamed.txt"),
        (7, 5, USN_REASON_RENAME_OLD_NAME, "old"),
        (7, 5, USN_REASON_RENAME_NEW_NAME, "new"),
        (9, 5, USN_REASON_FILE_DELETE, "remove.txt"),
        (12, 5, USN_REASON_FILE_CREATE, "private"),
        (13, 5, USN_REASON_FILE_CREATE, "omit"),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (file_ref, parent_ref, reason, name))| JournalRecord {
        usn: 10 + i as i64,
        file_ref,
        parent_ref,
        reason,
        attributes: if file_ref == 7 { 16 } else { 0 },
        file_name: name.into(),
    })
    .collect();
    let batch = JournalBatch {
        next_usn: 20,
        records,
    };
    let next = scan.reconcile(&before, cp, 5, &dirs, batch.clone(), &HashSet::new())?;
    assert_eq!(next, complete()?);
    assert_eq!(
        scan.reconcile(&next, cp, 5, &dirs, batch, &HashSet::new())?,
        next
    );
    let mut view = FileView::default();
    view.checkpoints.insert(root.identity.clone(), cp);
    view.coverage.push(Coverage {
        root: root.clone(),
        phase: Phase::Ready,
        watching: true,
        verified: true,
        visited: next.len(),
        updated: now(),
        entries: Arc::new(next),
    });
    let idle = JournalWindow {
        id: cp.journal_id,
        first: 1,
        end: cp.next_usn,
    };
    let entry = &view.coverage[0].entries;
    let empty = |next_usn| {
        Ok(JournalBatch {
            next_usn,
            records: vec![],
        })
    };
    let mut reads = 0;
    let restored = scan.replay(
        entry,
        cp,
        idle,
        |cursor| {
            reads += 1;
            empty(cursor)
        },
        || Ok(idle),
    )?;
    assert_eq!(reads, 1);
    assert_eq!(restored.checkpoint, Some(cp));
    assert_eq!(&restored.entries, entry.as_ref());
    assert!(
        scan.replay(
            entry,
            cp,
            idle,
            |_| Err(io::ErrorKind::PermissionDenied.into()),
            || Ok(idle)
        )
        .is_err()
    );
    assert!(
        scan.replay(entry, cp, idle, empty, || Ok(JournalWindow {
            id: 99,
            ..idle
        }))
        .is_err()
    );
    let advanced = JournalWindow { end: 30, ..idle };
    assert!(
        scan.replay(entry, cp, advanced, empty, || Ok(advanced))
            .is_err()
    );
    let replayed = scan.replay(
        entry,
        cp,
        advanced,
        |cursor| empty(cursor + 10),
        || Ok(advanced),
    )?;
    assert_eq!(replayed.checkpoint.unwrap().next_usn, 30);
    let file_ref = entry
        .get(Path::new("dest/renamed.txt"))
        .unwrap()
        .number
        .unwrap()
        .get();
    let writes = |file_ref| JournalBatch {
        next_usn: advanced.end,
        records: vec![JournalRecord {
            usn: cp.next_usn,
            file_ref,
            parent_ref: 0xdeadbeef,
            reason: USN_REASON_DATA_EXTEND,
            attributes: 0,
            file_name: "outside.txt".into(),
        }],
    };
    // An unknown parent is harmless only if the changed identity isn't indexed.
    let other = scan.replay(entry, cp, advanced, |_| Ok(writes(0)), || Ok(advanced))?;
    assert_eq!(&other.entries, entry.as_ref());
    let alias = scan.replay(
        entry,
        cp,
        advanced,
        |_| Ok(writes(file_ref)),
        || Ok(advanced),
    );
    assert_eq!(alias.err().unwrap().kind(), io::ErrorKind::InvalidData);
    let path = private.join(CACHE);
    save_cache(&path, &scope, &view, &ticket)?;
    let cached = read_cache(&path, &scope)?.unwrap();
    assert_eq!(cached.journal_checkpoint(&root.identity), Some(cp));
    assert_eq!(cached.count(), 0);
    assert!(!cached.gap);
    let mut raw: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    raw["checkpoints"][&root.identity]["next_usn"] = 999.into();
    let tampered: cache::ManifestV2 = serde_json::from_value(raw)?;
    assert_eq!(
        decode_manifest(tampered, None, &scope)
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    drop(cached);
    drop(view);
    fs::remove_file(path)?;
    let _ = fs::remove_dir_all(private.join(cache::SEG_DIR));
    fs::remove_dir(private)?;
    fs::remove_file(dir.join("omit/secret"))?;
    fs::remove_dir(dir.join("omit"))?;
    fs::remove_file(dir.join("new/other"))?;
    fs::remove_dir(dir.join("new"))?;
    fs::remove_file(dir.join("dest/renamed.txt"))?;
    fs::remove_dir(dir.join("dest"))?;
    fs::remove_dir(dir)
}

#[test]
fn walk_catch_up_retries_transient_invalid_data_to_keep_checkpoint() -> io::Result<()> {
    let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    fs::create_dir(&dir)?;
    let private = dir.join("private");
    let scope = IndexSettings {
        enabled: true,
        use_journal: true,
        ..Default::default()
    };
    let root = authorize(&dir, "fixture", &scope, &private)?;
    let ticket = Generation::default().begin();
    let scan = Scan {
        root: &root,
        scope: &scope,
        private: &private,
        seg_dir: None,
        ticket: &ticket,
        volume: None,
    };
    let initial = JournalWindow {
        id: 7,
        first: 1,
        end: 100,
    };
    let old = dir.join("old.txt");
    let renamed = dir.join("new.txt");
    let calls = std::cell::Cell::new(0);
    let file_ref = std::cell::Cell::new(0u64);
    let parent_ref = history_number(&dir).unwrap().get();
    let update = scan.refresh_from(
        &Snapshot::new(),
        None,
        false,
        |_, _| {},
        || {
            let n = calls.get();
            calls.set(n + 1);
            match n {
                0 => Ok(initial),
                1 => {
                    fs::write(&old, "data")?;
                    file_ref.set(history_number(&old).unwrap().get());
                    fs::rename(&old, &renamed)?;
                    Ok(JournalWindow {
                        end: 101,
                        ..initial
                    })
                }
                _ => Ok(JournalWindow {
                    end: 102,
                    ..initial
                }),
            }
        },
        |_, cursor| {
            let records = match cursor {
                100 if calls.get() == 2 => vec![JournalRecord {
                    usn: 100,
                    file_ref: file_ref.get(),
                    parent_ref,
                    reason: USN_REASON_RENAME_OLD_NAME,
                    attributes: 0,
                    file_name: "old.txt".into(),
                }],
                100 => vec![
                    JournalRecord {
                        usn: 100,
                        file_ref: file_ref.get(),
                        parent_ref,
                        reason: USN_REASON_RENAME_OLD_NAME,
                        attributes: 0,
                        file_name: "old.txt".into(),
                    },
                    JournalRecord {
                        usn: 101,
                        file_ref: file_ref.get(),
                        parent_ref,
                        reason: USN_REASON_RENAME_NEW_NAME,
                        attributes: 0,
                        file_name: "new.txt".into(),
                    },
                ],
                _ => vec![],
            };
            let next_usn = if calls.get() == 2 { 101 } else { 102 };
            Ok(JournalBatch { next_usn, records })
        },
    )?;
    assert_eq!(
        update.checkpoint,
        Some(JournalCheckpoint {
            journal_id: 7,
            next_usn: 102,
        })
    );
    assert!(update.entries.contains_key(Path::new("new.txt")));
    assert!(!update.entries.contains_key(Path::new("old.txt")));
    fs::remove_dir_all(dir)
}

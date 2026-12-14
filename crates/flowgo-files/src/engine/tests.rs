use super::*;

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

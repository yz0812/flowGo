use super::*;
use flowgo_core::{Home, index::Root};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> io::Result<Self> {
        let dir = std::env::temp_dir().join(format!("flowgo-deploy-{}", Uuid::new_v4().simple()));
        fs::create_dir(&dir)?;
        directory_identity(&dir)?;
        Ok(Self(dir))
    }
    fn open(&self) -> io::Result<Deployment> {
        Deployment::open(&self.0)
    }
    fn bundle(&self, version: u32) -> io::Result<Bundle> {
        let source = self.0.join("payload");
        ensure(&source)?;
        let bytes = version.to_le_bytes();
        fs::write(source.join("flowgo.exe"), bytes)?;
        fs::write(source.join("THIRD-PARTY.txt"), b"notices")?;
        fs::write(source.join("Uninstall.exe"), b"uninstaller")?;
        Bundle::from_installer(
            &source,
            [0, 1, version],
            &digest(&bytes),
            &digest(b"notices"),
        )
    }
    fn update(&self, deploy: &mut Deployment, n: u32) -> io::Result<Release> {
        let bundle = self.bundle(n)?;
        let release = bundle.release.clone();
        deploy.install(deploy.current()?.as_ref(), bundle)?;
        assert_eq!(deploy.current()?.as_ref(), Some(&release));
        Ok(release)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert!(self.0.is_absolute() && self.0.parent() == Some(std::env::temp_dir().as_path()));
        assert!(
            self.0
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("flowgo-deploy-")
        );
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn reinstall_and_upgrade_preserve_user_settings() -> io::Result<()> {
    let f = Fixture::new()?;
    let mut deploy = f.open()?;
    f.update(&mut deploy, 1)?;
    let prefs = Preferences {
        hotkeys_paused: true,
        index_paused: true,
        ..Default::default()
    };
    deploy.store.save(&prefs)?;
    let root = f.0.join("flowGo");
    let files = ["mcp-v1.dat", "browser-trust-v1.bin", "file-view-v1.json"];
    for file in files {
        fs::write(root.join(file), file.as_bytes())?;
    }
    for version in [1, 2] {
        f.update(&mut deploy, version)?;
        drop(deploy);
        deploy = f.open()?;
        assert_eq!(deploy.store.load()?, prefs);
        for file in files {
            assert_eq!(fs::read(root.join(file))?, file.as_bytes());
        }
    }
    Ok(())
}

#[test]
fn only_the_complete_installed_desktop_can_hand_off_an_update() -> io::Result<()> {
    let f = Fixture::new()?;
    let mut deploy = f.open()?;
    let exe = deploy.live.join("flowgo.exe");
    let version = [0, 1, 1];
    assert!(!matches_installation(&f.0, &exe, version));
    f.update(&mut deploy, 1)?;
    assert!(matches_installation(&f.0, &exe, version));
    assert!(!matches_installation(&f.0, &exe, [0, 1, 2]));
    assert!(!matches_installation(
        &f.0,
        &f.0.join("payload/flowgo.exe"),
        version
    ));
    assert!(!matches_installation(
        &f.0,
        &deploy.live.join("flowgo-portable.exe"),
        version
    ));
    fs::write(deploy.live.join("Uninstall.exe"), b"changed")?;
    assert!(!matches_installation(&f.0, &exe, version));
    Ok(())
}

#[test]
fn install_excludes_desktop_and_rechecks_displayed_versions() -> io::Result<()> {
    let f = Fixture::new()?;
    let lock = Instance::acquire(&f.0.join("flowGo"))?.unwrap();
    assert!(matches!(f.open(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
    drop(lock);
    let mut deploy = f.open()?;
    assert!(Instance::acquire(&f.0.join("flowGo"))?.is_none());
    assert_eq!(deploy.current()?, None);
    let a = f.update(&mut deploy, 1)?;
    assert_eq!(a.label(), "0.1.1");
    assert!(deploy.install(None, f.bundle(2)?).is_err());
    deploy.install(Some(&a), f.bundle(1)?)?;
    assert!(deploy.install(Some(&a), f.bundle(0)?).is_err());
    let b = f.update(&mut deploy, 2)?;
    assert!(deploy.install(Some(&a), f.bundle(3)?).is_err());
    assert!(deploy.rollback(&b, f.bundle(0)?.release()).is_err());
    let mut rebuilt = f.bundle(3)?;
    rebuilt.release.version = b.version;
    let replacement = rebuilt.release.clone();
    deploy.install(Some(&b), rebuilt)?;
    assert_eq!(deploy.current()?, Some(replacement.clone()));
    assert_eq!(deploy.previous()?, Some(a.clone()));
    deploy.install(Some(&replacement), f.bundle(2)?)?;
    assert_eq!(deploy.previous()?, Some(a.clone()));
    let c = f.update(&mut deploy, 3)?;
    assert_eq!(deploy.previous()?, Some(b.clone()));
    assert!(deploy.rollback(&c, &a).is_err());
    deploy.rollback(&c, &b)?;
    assert_eq!(deploy.current()?, Some(b.clone()));
    assert!(deploy.rollback(&b, &c).is_err());
    Ok(())
}

#[test]
fn interrupted_program_removal_never_replays_data_deletion() -> io::Result<()> {
    for moved in [false, true] {
        let f = Fixture::new()?;
        let mut deploy = f.open()?;
        f.update(&mut deploy, 1)?;
        let release = f.update(&mut deploy, 2)?;
        deploy.store.save(&Preferences::default())?;
        let plan = serde_json::json!({
            "program": release,
            "directory": directory_identity(&deploy.live)?,
            "previous": deploy.backup()?
        });
        atomic_write(
            &deploy.state.join("removal.json"),
            &serde_json::to_vec(&plan)?,
        )?;
        if moved {
            fs::rename(&deploy.live, deploy.state.join("uninstalling"))?;
            fs::remove_file(deploy.state.join("previous/program/flowgo.exe"))?;
        }
        drop(deploy);
        let after = f.open()?;
        assert_eq!(after.current()?.is_none(), moved);
        assert_eq!(after.previous()?.is_none(), moved);
        assert!(!after.state.join("removal.json").exists());
        assert!(after.store.path.is_file());
    }
    Ok(())
}

#[test]
fn uninstall_options_are_explicit_and_never_follow_indexed_paths() -> io::Result<()> {
    for cleanup in [Cleanup::Keep, Cleanup::Cache, Cleanup::Data] {
        let f = Fixture::new()?;
        let mut deploy = f.open()?;
        let a = f.update(&mut deploy, 1)?;
        let data = f.0.join("flowGo");
        let source = f.0.join("my-files");
        fs::create_dir(&source)?;
        let document = source.join("item.txt");
        fs::write(&document, b"mine")?;
        let mut prefs = Preferences::default();
        prefs.files.roots.push(Root {
            path: source,
            identity: "dir:local".into(),
            alias: "test".into(),
        });
        deploy.store.save(&prefs)?;
        let b = f.update(&mut deploy, 2)?;
        let cache = data.join("file-index-v1.cache");
        for name in [
            "backups",
            "clipboard-v1",
            "file-index-v2",
            "logs",
            "quarantine",
        ] {
            ensure(&data.join(name))?;
        }
        let managed = [
            "config/settings.json",
            "config/settings.previous",
            "applications-v1.cache",
            "settings-position-v1.cache",
            "mcp-v1.dat",
            "browser-trust-v1.bin",
            "file-view-v1.json",
            "tool-window-v1.json",
            "update-attempt-v1.json",
            "logs/flowgo-13000-0.jsonl",
            "clipboard-v1/0123456789abcdef0123456789abcdef.clip",
            "file-index-v2/vol-0123456789abcdef-1-1.seg",
            "quarantine/settings-broken-0123456789abcdef0123456789abcdef.bin",
            "backups/settings-00000000000000000001-0123456789abcdef0123456789abcdef.json",
            "desktop.endpoint",
        ];
        let foreign = [
            "logs/manual.jsonl",
            "clipboard-v1/item.clip",
            "file-index-v2/notes.txt",
            "config/mine.json",
            "backups/settings-02.json",
            "quarantine/other.bin",
        ];
        for name in managed.iter().skip(2).chain(foreign.iter()) {
            fs::write(data.join(name), b"sample")?;
        }
        fs::write(&cache, b"cache")?;
        assert!(
            deploy
                .uninstall(&a, cleanup, |_, _| panic!(), |_| panic!())
                .is_err()
        );
        let mut cleared = false;
        deploy.uninstall(
            &b,
            cleanup,
            |root, p| {
                cleared = true;
                assert_eq!(p, &prefs);
                assert_eq!(root, data);
                fs::remove_file(&cache)
            },
            |_| panic!(),
        )?;
        assert_eq!(cleared, cleanup == Cleanup::Cache);
        assert_eq!(cache.exists(), cleanup == Cleanup::Keep);
        assert_eq!(deploy.current()?, None);
        assert_eq!(deploy.previous()?, None);
        assert_eq!(read(&document)?, b"mine");
        for name in managed {
            assert_eq!(data.join(name).exists(), cleanup != Cleanup::Data, "{name}");
        }
        for name in foreign {
            assert_eq!(read(&data.join(name))?, b"sample");
        }
        f.update(&mut deploy, 1)?;
        assert_eq!(deploy.previous()?, None);
    }
    Ok(())
}

#[test]
fn startup_needs_saved_consent_and_is_never_reenabled_by_reinstall() -> io::Result<()> {
    for cleanup in [Cleanup::Keep, Cleanup::Cache, Cleanup::Data] {
        let f = Fixture::new()?;
        let mut deploy = f.open()?;
        let a = f.update(&mut deploy, 1)?;
        let prefs = Preferences {
            autostart: true,
            private: true,
            ..Default::default()
        };
        deploy.store.save(&prefs)?;
        let blocked = deploy.uninstall(
            &a,
            cleanup,
            |_, _| Ok(()),
            |_| Err(io::ErrorKind::PermissionDenied.into()),
        );
        assert!(matches!(blocked, Err(e) if e.kind() == io::ErrorKind::PermissionDenied));
        assert_eq!(deploy.current()?.as_ref(), Some(&a));
        assert_eq!(deploy.store.load()?, prefs);
        let mut called = false;
        deploy.uninstall(
            &a,
            cleanup,
            |_, _| Ok(()),
            |program| {
                assert_eq!(program, f.0.join("Programs/flowGo/flowgo.exe"));
                called = true;
                Ok(())
            },
        )?;
        assert!(called);
        f.update(&mut deploy, 1)?;
        let kept = deploy.store.load()?;
        assert!(!kept.autostart);
        assert_eq!(kept.private, cleanup != Cleanup::Data);
    }
    Ok(())
}

#[test]
fn unsafe_data_selection_and_cache_failures_leave_program_available() -> io::Result<()> {
    let f = Fixture::new()?;
    let mut deploy = f.open()?;
    let a = f.update(&mut deploy, 1)?;
    deploy.store.save(&Preferences::default())?;
    let data = f.0.join("flowGo");
    fs::write(data.join("applications-v1.cache"), b"before")?;
    fs::hard_link(&deploy.store.path, f.0.join("linked"))?;
    assert!(
        deploy
            .uninstall(&a, Cleanup::Data, |_, _| panic!(), |_| panic!())
            .is_err()
    );
    assert_eq!(read(&data.join("applications-v1.cache"))?, b"before");
    fs::remove_file(f.0.join("linked"))?;
    assert!(
        deploy
            .uninstall(&a, Cleanup::Cache, |_, _| Err(invalid()), |_| panic!())
            .is_err()
    );
    assert_eq!(deploy.current()?.as_ref(), Some(&a));
    assert!(deploy.store.path.exists());
    fs::write(&deploy.store.path, br#"{"version":99}"#)?;
    assert!(
        deploy
            .uninstall(&a, Cleanup::Data, |_, _| panic!(), |_| panic!())
            .is_err()
    );
    deploy.uninstall(&a, Cleanup::Keep, |_, _| panic!(), |_| panic!())?;
    assert_eq!(read(&deploy.store.path)?, br#"{"version":99}"#);
    Ok(())
}

#[test]
fn rollback_restores_presentation_only_and_keeps_a_fresh_checkpoint() -> io::Result<()> {
    let f = Fixture::new()?;
    let mut deploy = f.open()?;
    let a = f.update(&mut deploy, 1)?;
    let mut old = Preferences {
        home: Home::List,
        autostart: true,
        folders: vec![f.0.join("private-folder")],
        ..Default::default()
    };
    old.files.enabled = true;
    old.files.roots.push(Root {
        path: f.0.join("private-index"),
        identity: "dir:test".into(),
        alias: "private".into(),
    });
    old.arguments
        .insert("settings".into(), vec!["secret-argument".into()]);
    old.record_success("old-hit", 1);
    old.aliases
        .insert("previous".into(), vec!["settings".into()]);
    deploy.store.save(&old)?;
    let b = f.update(&mut deploy, 2)?;
    assert_eq!(deploy.store.load()?, old);
    let text = fs::read_to_string(deploy.state.join("previous/presentation.json"))?;
    for key in [
        "private-folder",
        "private-index",
        "secret-argument",
        "old-hit",
    ] {
        assert!(!text.contains(key));
    }
    let mut now = Preferences {
        home: Home::Minimal,
        ..Default::default()
    };
    now.record_success("new-hit", 2);
    now.private = true;
    now.aliases.insert("latest".into(), vec!["settings".into()]);
    deploy.store.save(&now)?;
    deploy.rollback(&b, &a)?;
    let next = deploy.store.load()?;
    assert_eq!(next.home, Home::List);
    assert!(next.aliases.contains_key("previous") && !next.aliases.contains_key("latest"));
    assert!(next.private && !next.autostart);
    assert!(next.folders.is_empty() && next.arguments.is_empty());
    assert!(next.files.roots.is_empty() && !next.files.enabled);
    assert_eq!(next.history, now.history);
    assert_eq!(deploy.store.previous()?, recovery::projection(&now));
    assert_eq!(deploy.previous()?, Some(b));
    Ok(())
}

#[test]
fn damaged_inputs_foreign_files_and_links_are_never_accepted() -> io::Result<()> {
    let f = Fixture::new()?;
    let mut deploy = f.open()?;
    let a = f.update(&mut deploy, 1)?;
    let source = f.0.join("payload");
    let checked = || {
        Bundle::from_installer(
            &source,
            [0, 1, 1],
            &digest(&1_u32.to_le_bytes()),
            &digest(b"notices"),
        )
    };
    for name in ["flowgo.exe", "THIRD-PARTY.txt", "Uninstall.exe"] {
        fs::write(source.join(name), b"")?;
        assert!(checked().is_err());
        f.bundle(1)?;
    }
    fs::write(source.join("THIRD-PARTY.txt"), b"changed")?;
    assert!(checked().is_err());
    f.bundle(1)?;
    fs::write(source.join("flowgo.exe"), b"changed")?;
    assert!(checked().is_err());
    f.bundle(1)?;
    fs::hard_link(source.join("Uninstall.exe"), f.0.join("other"))?;
    assert!(checked().is_err());
    fs::remove_file(f.0.join("other"))?;
    let foreign = deploy.live.join("mine.txt");
    fs::write(&foreign, b"keep")?;
    assert!(deploy.install(Some(&a), f.bundle(2)?).is_err());
    assert_eq!(read(&foreign)?, b"keep");
    fs::remove_file(&foreign)?;
    let b = f.update(&mut deploy, 2)?;
    let extra = deploy.state.join("previous/mine.txt");
    fs::write(&extra, b"keep")?;
    assert!(deploy.install(Some(&b), f.bundle(3)?).is_err());
    assert_eq!(read(&extra)?, b"keep");
    fs::remove_file(&extra)?;
    fs::write(deploy.state.join("previous/program/flowgo.exe"), b"bad")?;
    assert!(deploy.rollback(&b, &a).is_err());
    assert!(deploy.install(Some(&b), f.bundle(3)?).is_err());
    assert_eq!(deploy.current()?, Some(b));
    Ok(())
}

#[test]
fn refuses_foreign_settings_and_orphaned_previous_versions() -> io::Result<()> {
    let f = Fixture::new()?;
    let mut deploy = f.open()?;
    let a = f.update(&mut deploy, 1)?;
    ensure(deploy.store.path.parent().unwrap())?;
    for raw in [r#"{"version":90,"later":true}"#, "{broken"] {
        fs::write(&deploy.store.path, raw)?;
        assert!(deploy.install(Some(&a), f.bundle(2)?).is_err());
        assert_eq!(read(&deploy.store.path)?, raw.as_bytes());
        assert_eq!(deploy.current()?.as_ref(), Some(&a));
    }
    fs::remove_file(&deploy.store.path)?;
    f.update(&mut deploy, 2)?;
    fs::rename(&deploy.live, f.0.join("missing"))?;
    assert!(deploy.install(None, f.bundle(3)?).is_err());
    assert_eq!(deploy.previous()?, Some(a));
    assert_eq!(deploy.current()?, None);
    Ok(())
}

#[test]
fn interrupted_upgrade_recovers_at_each_directory_boundary() -> io::Result<()> {
    for step in 0..=5 {
        let f = Fixture::new()?;
        let mut deploy = f.open()?;
        let a = f.update(&mut deploy, 1)?;
        let b = f.update(&mut deploy, 2)?;
        let target = f.bundle(3)?;
        let work = deploy.prepare(Some(b.clone()), &target, None)?;
        if step >= 1 {
            fs::rename(&deploy.live, work.join("before/program"))?;
        }
        if step >= 2 {
            fs::rename(work.join("staged"), &deploy.live)?;
        }
        if step >= 3 {
            fs::rename(deploy.state.join("previous"), work.join("retired"))?;
        }
        if step >= 4 {
            fs::rename(work.join("before"), deploy.state.join("previous"))?;
        }
        if step >= 5 {
            fs::remove_file(work.join("retired/program/flowgo.exe"))?;
        }
        drop(deploy);
        let next = f.open()?;
        if step < 2 {
            assert_eq!(next.current()?, Some(b));
            assert_eq!(next.previous()?, Some(a));
        } else {
            assert_eq!(next.current()?, Some(target.release));
            assert_eq!(next.previous()?, Some(b));
        }
        assert!(!work.exists() && !next.state.join("pending.json").exists());
    }
    Ok(())
}

#[test]
fn interrupted_rollback_never_restores_grants_or_loses_them_on_abort() -> io::Result<()> {
    for step in 0..=4 {
        let f = Fixture::new()?;
        let mut deploy = f.open()?;
        let a = f.update(&mut deploy, 1)?;
        let b = f.update(&mut deploy, 2)?;
        let mut live = Preferences {
            home: Home::List,
            ..Default::default()
        };
        let id = format!("app:{}", "a".repeat(40));
        live.aliases.insert("demo".into(), vec![id.clone()]);
        live.parameter_aliases.insert("demo".into(), id);
        deploy.store.save(&live)?;
        let (snapshot, target, prefs) = Snapshot::load(&deploy.state.join("previous"))?;
        let merged = deploy.store.merge_presentation(prefs.clone(), &live)?;
        let work = deploy.prepare(Some(b.clone()), &target, Some((snapshot, prefs)))?;
        fs::rename(&deploy.live, work.join("before/program"))?;
        if step >= 1 {
            fs::rename(work.join("staged"), &deploy.live)?;
        }
        if step == 2 {
            deploy.store.save(&merged)?;
        }
        if step == 3 {
            live.private = true;
            deploy.store.save(&live)?;
        }
        if step == 4 {
            fs::write(&deploy.store.path, r#"{"version":999}"#)?;
        }
        drop(deploy);
        if step >= 3 {
            assert!(f.open().is_err());
        }
        let next = f.open()?;
        if step == 0 || step >= 3 {
            assert_eq!(next.current()?, Some(b));
            if step == 4 {
                assert_eq!(read(&next.store.path)?, br#"{"version":999}"#);
            } else {
                assert_eq!(next.store.load()?, live);
            }
            assert_eq!(next.previous()?, Some(a));
        } else {
            assert_eq!(next.current()?, Some(a));
            assert_eq!(next.previous()?, Some(b));
            assert!(merged.parameter_aliases.is_empty());
            assert_eq!(next.store.load()?, merged);
        }
        assert!(!work.exists());
    }
    Ok(())
}

#[test]
fn journal_must_match_an_owned_directory_and_the_complete_record() -> io::Result<()> {
    let f = Fixture::new()?;
    let mut deploy = f.open()?;
    let a = f.update(&mut deploy, 1)?;
    let work = deploy.prepare(Some(a.clone()), &f.bundle(2)?, None)?;
    let marker = deploy.state.join("pending.json");
    let record = read(&marker)?;
    let mut doc: serde_json::Value = serde_json::from_slice(&record)?;
    let unrelated = deploy.state.join("a".repeat(32));
    fs::create_dir(&unrelated)?;
    let keep = unrelated.join("record.json");
    for id in ["../previous", &"A".repeat(32), &"a".repeat(32)] {
        doc["id"] = id.into();
        let bad = serde_json::to_vec(&doc)?;
        fs::write(&keep, &bad)?;
        fs::write(&marker, &bad)?;
        assert!(deploy.reconcile().is_err());
        assert_eq!(read(&keep)?, bad);
    }
    fs::write(&marker, b"{")?;
    assert!(deploy.reconcile().is_err());
    fs::write(&marker, &record)?;
    fs::write(work.join("record.json"), b"mismatch")?;
    assert!(deploy.reconcile().is_err());
    fs::write(work.join("record.json"), &record)?;
    fs::write(work.join("staged/flowgo.exe"), b"other")?;
    assert!(deploy.reconcile().is_err());
    assert_eq!(read(&work.join("staged/flowgo.exe"))?, b"other");
    assert_eq!(deploy.current()?, Some(a));
    Ok(())
}

#[test]
fn default_empty_directory_and_existing_parent_case_are_supported() -> io::Result<()> {
    let f = Fixture::new()?;
    let default = f.0.join("Programs").join("flowGo");
    fs::create_dir_all(&default)?;
    let mut d = f.open()?;
    assert_eq!(d.install_dir().as_os_str(), default.as_os_str());
    assert!(d.current()?.is_none());
    d.install_at(&default, f.bundle(1)?)?;
    assert!(d.current()?.is_some());
    let f = Fixture::new()?;
    fs::create_dir(f.0.join("Tools"))?;
    let chosen = f.0.join("tools/New Folder/flowGo");
    validate_install_dir(&f.0, &chosen)?;
    let mut d = f.open()?;
    d.install_at(&chosen, f.bundle(1)?)?;
    assert_eq!(d.install_dir(), f.0.join("Tools/New Folder/flowGo"));
    assert!(matches_installation(
        &f.0,
        &chosen.join("flowgo.exe"),
        [0, 1, 1]
    ));
    Ok(())
}

#[test]
fn custom_path_preflight_does_not_write_and_refuses_conflicts() -> io::Result<()> {
    let f = Fixture::new()?;
    let target = f.0.join("中文 程序/子目录/flowGo");
    validate_install_dir(&f.0, &target)?;
    assert!(!f.0.join("中文 程序").exists());
    for invalid in [
        PathBuf::from(r"relative\flowGo"),
        PathBuf::from(r"\\server\share\flowGo"),
        f.0.join("..\\flowGo"),
        f.0.join("nul.txt/flowGo"),
        f.0.join("wrong-name"),
        f.0.join("flowGo"),
        f.0.join("FLOWGO/cache/flowGo"),
        f.0.join("Programs/flowGo/other/flowGo"),
        f.0.join("folder./flowGo"),
    ] {
        assert!(validate_install_dir(&f.0, &invalid).is_err(), "{invalid:?}");
    }
    fs::create_dir_all(&target)?;
    let mine = target.join("mine.txt");
    fs::write(&mine, "keep")?;
    assert!(validate_install_dir(&f.0, &target).is_err());
    let mut d = f.open()?;
    assert!(d.install_at(&target, f.bundle(1)?).is_err());
    assert_eq!(read(&mine)?, b"keep");
    fs::remove_file(mine)?;
    d.install_at(&target, f.bundle(1)?)?;
    assert_eq!(d.install_dir(), target);
    assert!(!d.install_dir().to_string_lossy().contains('/'));
    assert!(
        d.install_at(&f.0.join("other/flowGo"), f.bundle(2)?)
            .is_err()
    );
    assert!(matches_installation(
        &f.0,
        &target.join("flowgo.exe"),
        [0, 1, 1]
    ));
    drop(d);
    assert_eq!(f.open()?.install_dir(), target);
    assert!(Deployment::open_scoped(&f.0, &f.0.join("only/flowGo")).is_err());
    fs::rename(&target, f.0.join("renamed"))?;
    fs::create_dir(&target)?;
    assert!(f.open().is_err());
    assert!(!matches_installation(
        &f.0,
        &target.join("flowgo.exe"),
        [0, 1, 1]
    ));
    Ok(())
}

#[test]
fn scoped_install_and_interrupted_publication_recover_only_the_chosen_tree() -> io::Result<()> {
    for published in [false, true] {
        let f = Fixture::new()?;
        let target = f.0.join("Custom Path").join("flowGo");
        let open = || Deployment::open_scoped(&f.0, &target);
        let mut d = open()?;
        assert!(
            d.install_at(&f.0.join("outside/flowGo"), f.bundle(1)?)
                .is_err()
        );
        assert!(!f.0.join("outside").exists());
        d.install_at(&target, f.bundle(1)?)?;
        let old = d.current()?.unwrap();
        let new = f.bundle(2)?;
        let work = d.prepare(Some(old.clone()), &new, None)?;
        let (stage, backup) = d.swap_paths(&work);
        fs::rename(&target, &backup)?;
        if published {
            fs::rename(&stage, &target)?;
        }
        drop(d);
        assert!(Deployment::open_scoped(&f.0, &f.0.join("wrong/flowGo")).is_err());
        let after = open()?;
        assert_eq!(after.install_dir(), target);
        assert_eq!(after.previous()?, published.then_some(old.clone()));
        assert_eq!(
            after.current()?,
            Some(if published { new.release } else { old })
        );
        assert!(!work.exists() && !backup.exists() && !stage.exists());
    }
    Ok(())
}

#[test]
fn custom_install_upgrade_rollback_and_uninstall_across_volumes() -> io::Result<()> {
    let f = Fixture::new()?;
    let build = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("target");
    let parent = build.join(format!("deploy-test-{}", Uuid::new_v4().simple()));
    let target = parent.join("自定义 路径").join("flowGo");
    let mut d = f.open()?;
    d.install_at(&target, f.bundle(1)?)?;
    let first = d.current()?.unwrap();
    let prefs = Preferences {
        autostart: true,
        ..Default::default()
    };
    d.store.save(&prefs)?;
    drop(d);
    let mut d = f.open()?;
    assert_eq!(d.install_dir(), target);
    let second = f.update(&mut d, 2)?;
    assert_eq!(d.previous()?, Some(first.clone()));
    assert!(d.state.join("previous/program/flowgo.exe").is_file());
    drop(d);
    let mut d = f.open()?;
    d.rollback(&second, &first)?;
    assert_eq!(d.current()?, Some(first.clone()));
    assert_eq!(d.store.load()?, prefs);
    drop(d);
    let mut d = f.open()?;
    d.uninstall(
        &first,
        Cleanup::Keep,
        |_, _| panic!(),
        |program| {
            assert_eq!(program, target.join("flowgo.exe"));
            Ok(())
        },
    )?;
    assert!(!target.exists());
    assert!(d.store.path.exists());
    assert!(d.current()?.is_none());
    assert_eq!(d.install_dir(), target);
    drop(d);
    assert_eq!(f.open()?.install_dir(), f.0.join("Programs").join("flowGo"));
    assert_eq!(parent.parent(), Some(build.as_path()));
    fs::remove_dir(target.parent().unwrap())?;
    fs::remove_dir(parent)
}

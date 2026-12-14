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
    assert!(deploy.install(Some(&a), f.bundle(1)?).is_err());
    assert!(deploy.install(Some(&a), f.bundle(0)?).is_err());
    let b = f.update(&mut deploy, 2)?;
    assert!(deploy.install(Some(&a), f.bundle(3)?).is_err());
    assert!(deploy.rollback(&b, f.bundle(0)?.release()).is_err());
    let c = f.update(&mut deploy, 3)?;
    assert_eq!(deploy.previous()?, Some(b.clone()));
    assert!(deploy.rollback(&c, &a).is_err());
    deploy.rollback(&c, &b)?;
    assert_eq!(deploy.current()?, Some(b.clone()));
    assert!(deploy.rollback(&b, &c).is_err());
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

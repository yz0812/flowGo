use super::*;
use flowgo_core::{Appearance, Home};

fn profile() -> io::Result<(PathBuf, Store)> {
    let root = std::env::temp_dir().join(Uuid::new_v4().simple().to_string());
    fs::create_dir_all(root.join("config"))?;
    let store = Store::new(&root);
    Ok((root, store))
}

#[test]
fn newest_five_checkpoints_omit_sensitive_scopes_and_ignore_history_only_writes() -> io::Result<()>
{
    let (dir, store) = profile()?;
    let mut p = Preferences {
        onboarded: true,
        autostart: true,
        shortcuts: true,
        folders: vec![r"C:\private-scope".into()],
        ..Default::default()
    };
    p.clipboard.history = true;
    p.search.windows = true;
    p.arguments
        .insert("settings".into(), vec!["excluded-argument".into()]);
    p.record_success("history-only", 1);
    for i in 0..9 {
        p.aliases
            .insert(format!("alias{i}"), vec!["settings".into()]);
        store.save(&p)?;
    }
    let before = store.recovery(Mode::Normal)?;
    assert_eq!(
        before
            .summaries()
            .iter()
            .map(|s| s.aliases)
            .collect::<Vec<_>>(),
        [8, 7, 6, 5, 4]
    );
    for point in &before.points {
        let saved = point.verify()?;
        assert!(saved.private && !saved.autostart && !saved.shortcuts && !saved.search.windows);
        assert!(saved.history.is_empty() && !saved.clipboard.history && saved.arguments.is_empty());
        let text = fs::read_to_string(&point.path)?;
        assert!(
            !text.contains("private-scope")
                && !text.contains("history-only")
                && !text.contains("excluded-argument")
        );
    }
    fs::write(dir.join("backups/other.json"), "keep")?;
    p.record_success("history-only", 2);
    store.save(&p)?;
    let after = store.recovery(Mode::Normal)?;
    assert_eq!(before.summaries(), after.summaries());
    assert_eq!(archives(&dir.join("backups"))?.len(), 4);
    let restored = store.restore_point(&before, 3, &p)?;
    assert_eq!(restored.aliases.len(), 5);
    assert_eq!(restored.folders, p.folders);
    assert_eq!(restored.history, p.history);
    assert_eq!(restored.arguments, p.arguments);
    assert!(restored.clipboard.history && restored.autostart);
    store.save(&restored)?;
    assert_eq!(fs::read_to_string(dir.join("backups/other.json"))?, "keep");
    assert!(store.restore_point(&before, 0, &restored).is_err());
    fs::remove_dir_all(dir)
}

#[test]
fn explicit_repair_preserves_original_and_refuses_changed_inputs() -> io::Result<()> {
    let (dir, store) = profile()?;
    let mut p = Preferences {
        home: Home::List,
        appearance: Appearance::Dark,
        autostart: true,
        ..Default::default()
    };
    p.collection.set_group(None, "开发").unwrap();
    p.label_favorite("settings", "选项", "开发").unwrap();
    store.save(&p)?;
    p.home = Home::Grid;
    store.save(&p)?;
    assert!(store.recovery(Mode::Corrupt).is_err());
    let original = b"{bad";
    fs::write(&store.path, original)?;
    let review = store.recovery(Mode::Corrupt)?;
    assert_eq!(review.summaries()[0].home, Home::List);
    assert_eq!(fs::read(&store.path)?, original);
    assert!(!dir.join("quarantine").exists());
    fs::write(&store.path, "changed")?;
    assert!(store.repair(&review, Some(0)).is_err());
    assert_eq!(fs::read_to_string(&store.path)?, "changed");
    fs::write(&store.path, original)?;
    assert!(store.repair(&review, Some(17)).is_err());
    store.repair(&review, Some(0))?;
    let new = store.load()?;
    assert!(new.onboarded && new.private && !new.autostart && !new.shortcuts);
    assert_eq!(new.home, Home::List);
    assert_eq!(new.collection.category("settings"), "开发");
    assert_eq!(new.source_options, Default::default());
    let file = fs::read_dir(dir.join("quarantine"))?.next().unwrap()?;
    assert_eq!(fs::read(file.path())?, original);
    assert!(store.repair(&review, None).is_err());
    fs::remove_dir_all(dir)
}

#[test]
fn unsupported_formats_links_and_failed_quarantine_do_not_replace_current_data() -> io::Result<()> {
    let (dir, store) = profile()?;
    let future = br#"{"version":321,"new_format":{"anything":true}}"#;
    fs::write(&store.path, future)?;
    assert_eq!(store.load().unwrap_err().kind(), io::ErrorKind::Unsupported);
    assert!(store.recovery(Mode::Corrupt).is_err());
    assert!(store.recovery(Mode::Newer).is_err());
    assert!(store.save(&Preferences::default()).is_err());
    assert_eq!(fs::read(&store.path)?, future);
    fs::write(&store.path, "broken")?;
    let alias = dir.join("alias");
    fs::hard_link(&store.path, &alias)?;
    assert_eq!(
        store.load().unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        store.save(&Preferences::default()).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(store.recovery(Mode::Corrupt).is_err());
    fs::remove_file(alias)?;
    let session = store.recovery(Mode::Corrupt)?;
    fs::write(dir.join("quarantine"), "busy")?;
    assert!(store.repair(&session, None).is_err());
    assert_eq!(fs::read_to_string(&store.path)?, "broken");
    fs::remove_file(dir.join("quarantine"))?;
    store.repair(&session, None)?;
    assert_eq!(store.load()?, Preferences::safe_start());
    fs::remove_dir_all(dir)
}

#[test]
fn archive_preserves_checkpoint_time_and_rejects_future_backup() -> io::Result<()> {
    let (dir, store) = profile()?;
    let mut p = Preferences::default();
    store.save(&p)?;
    p.hide_on_blur = !p.hide_on_blur;
    store.save(&p)?;
    let previous = store.path.with_extension("previous");
    let modified = UNIX_EPOCH + std::time::Duration::from_secs(1_704_067_200);
    File::options()
        .write(true)
        .open(&previous)?
        .set_modified(modified)?;
    p.appearance = Appearance::Dark;
    store.save(&p)?;
    let entries = store.recovery(Mode::Normal)?;
    assert_eq!(entries.points[1].saved, modified);
    let future = br#"{"version":42,"next":true}"#;
    fs::write(&previous, future)?;
    let mut alternative = p.clone();
    alternative.hide_on_blur = !p.hide_on_blur;
    assert_eq!(
        store.save(&alternative).unwrap_err().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(fs::read(previous)?, future);
    assert_eq!(store.load()?, p);
    fs::remove_dir_all(dir)
}

#[test]
fn oversized_settings_cannot_start_a_repair_session() -> io::Result<()> {
    let (dir, store) = profile()?;
    fs::write(&store.path, vec![b' '; MAX_BYTES as usize + 1])?;
    assert_eq!(
        store.load().unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );
    assert!(store.recovery(Mode::Corrupt).is_err());
    assert!(store.save(&Preferences::default()).is_err());
    assert_eq!(fs::metadata(&store.path)?.len(), MAX_BYTES + 1);
    fs::remove_dir_all(dir)
}

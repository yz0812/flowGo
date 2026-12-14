use super::*;
use flowgo_core::{Appearance, Home};

fn directory() -> io::Result<PathBuf> {
    let root = std::env::temp_dir().join(format!("travel-{}", Uuid::new_v4().simple()));
    fs::create_dir(&root)?;
    Ok(root)
}

#[test]
fn display_selection_is_limited_to_three_properties_and_checked_at_confirmation() -> io::Result<()>
{
    let dir = directory()?;
    let profile = dir.join("display-profile.json");
    let mut prefs = Preferences {
        home: Home::Minimal,
        appearance: Appearance::Dark,
        hide_on_blur: false,
        autostart: true,
        folders: vec![dir.join("sensitive")],
        ..Default::default()
    };
    prefs
        .aliases
        .insert("private".into(), vec!["settings".into()]);
    prefs.record_success("old", 1);
    let selection = DisplayReview::inspect(&dir)?;
    assert_eq!(fs::read_dir(&dir)?.count(), 0);
    assert_eq!(selection.display(), None);
    assert!(
        selection
            .save_if(DisplayProfile::from(&prefs), || false)
            .is_err()
    );
    assert_eq!(fs::read_dir(&dir)?.count(), 0);
    assert!(selection.load().is_err());
    selection.save(DisplayProfile::from(&prefs))?;
    assert!(selection.save(DisplayProfile::from(&prefs)).is_err());
    let value: serde_json::Value = serde_json::from_slice(&fs::read(&profile)?)?;
    assert_eq!(
        value,
        serde_json::json!({"version":1,"display":{"appearance":"Dark","home":"Minimal","hide_on_blur":false}})
    );
    let review = DisplayReview::inspect(&dir)?;
    let mut local = Preferences {
        private: true,
        ..Default::default()
    };
    local.record_success("retained", 1);
    let expected = Preferences {
        appearance: Appearance::Dark,
        home: Home::Minimal,
        hide_on_blur: false,
        ..local.clone()
    };
    review.load()?.apply(&mut local);
    assert_eq!(local, expected);
    let second = DisplayReview::inspect(&dir)?;
    review.save(DisplayProfile::from(&Preferences::default()))?;
    assert!(second.load().is_err() && second.save(DisplayProfile::from(&prefs)).is_err());
    let moved = DisplayReview::inspect(&dir)?;
    let old = dir.with_extension("old");
    fs::rename(&dir, &old)?;
    fs::create_dir(&dir)?;
    fs::copy(old.join("display-profile.json"), &profile)?;
    assert!(moved.load().is_err());
    assert!(moved.save(DisplayProfile::from(&local)).is_err());
    for root in [dir, old] {
        fs::remove_file(root.join("display-profile.json"))?;
        fs::remove_dir(root)?;
    }
    Ok(())
}

#[test]
fn unsafe_and_unknown_portable_documents_are_never_overwritten() -> io::Result<()> {
    let dir = directory()?;
    let path = dir.join("display-profile.json");
    let valid =
        r#"{"version":1,"display":{"appearance":"Light","home":"Grid","hide_on_blur":true}}"#;
    for content in [
        valid.replace("true", "true,\"autostart\":true"),
        valid.replace("true", "true,\"files\":{}"),
        valid.replace("true", "true,\"appearance\":\"Dark\""),
        valid.replace("1,", "2,"),
        valid.replace("1,", "1,\"arguments\":{},"),
        "{broken".into(),
        "a".repeat(4097),
    ] {
        fs::write(&path, &content)?;
        assert!(DisplayReview::inspect(&dir).is_err());
        assert_eq!(fs::read_to_string(&path)?, content);
    }
    fs::write(&path, valid)?;
    let review = DisplayReview::inspect(&dir)?;
    fs::hard_link(&path, dir.join("linked"))?;
    assert!(review.load().is_err());
    assert!(
        review
            .save(DisplayProfile::from(&Preferences::default()))
            .is_err()
    );
    assert!(DisplayReview::inspect(&dir).is_err());
    fs::remove_file(dir.join("linked"))?;
    fs::write(dir.join("flowgo-release.json"), "reserved")?;
    assert!(DisplayReview::inspect(&dir).is_err());
    assert_eq!(fs::read_to_string(&path)?, valid);
    for name in ["flowgo-release.json", "display-profile.json"] {
        fs::remove_file(dir.join(name))?;
    }
    fs::remove_dir(dir)
}

#[test]
fn separate_portable_copies_do_not_select_installed_grants_or_locks() -> io::Result<()> {
    let dir = directory()?;
    let base = dir.join("local");
    let a = dir.join("绿色软件");
    let b = dir.join("copied");
    for path in [&base, &a, &b] {
        fs::create_dir(path)?;
    }
    let installed = private_root(&base, &a.join("flowgo.exe"))?;
    let first = private_root(&base, &a.join("flowgo-portable.exe"))?;
    let second = private_root(&base, &b.join("flowgo-portable.exe"))?;
    assert_eq!(installed, base.join("flowGo"));
    assert_ne!(first, second);
    assert_eq!(private_root(&base, &a.join("flowGo-Portable.exe"))?, first);
    assert!(first.starts_with(installed.join("portable")));
    for dir in [&first, &second, &installed] {
        assert_eq!(flowgo_core::portable::data_boundary(dir), installed);
    }
    let locks = [&installed, &first, &second].map(|p| Instance::acquire(p).unwrap().unwrap());
    assert!(Instance::acquire(&first)?.is_none());
    let state = Preferences {
        onboarded: true,
        folders: vec![a.clone()],
        ..Default::default()
    };
    Store::new(&installed).save(&state)?;
    assert_eq!(Store::new(&first).load()?, Preferences::default());
    Store::new(&first).save(&state)?;
    assert_eq!(Store::new(&second).load()?, Preferences::default());
    assert_eq!(fs::read_dir(&a)?.count() + fs::read_dir(&b)?.count(), 0);
    drop(locks);
    assert!(dir.is_absolute() && dir.parent() == Some(std::env::temp_dir().as_path()));
    fs::remove_dir_all(dir)
}

use super::*;
use std::sync::mpsc;

fn profile(hub: &mut Hub, id: &str, label: &str) -> (mpsc::Receiver<Command>, Ticket) {
    let generation = Generation::default();
    let ticket = generation.begin();
    let (commands, rx) = mpsc::sync_channel(4);
    hub.sessions.insert(
        id.into(),
        Session {
            connected: true,
            browser: Browser::Chrome,
            label: label.into(),
            generation,
            code: None,
            since: Instant::now(),
            commands,
            tabs: std::sync::Arc::from([Tab {
                token: "a".repeat(32),
                title: "Example".into(),
                host: "example.com".into(),
                window: 1,
                position: 1,
            }]),
            partial: false,
            switching: None,
        },
    );
    (rx, ticket)
}

#[test]
fn identical_tabs_are_routed_and_revoked_per_profile() {
    let mut hub = Hub::default();
    let (a, first) = profile(&mut hub, "one", "甲");
    let (b, second) = profile(&mut hub, "two", "乙");
    assert_eq!(hub.results("example").items.len(), 2);
    let matches = hub.results("甲 CHROME example.com").items;
    assert_eq!(matches.len(), 1);
    let selected = &matches[0];
    hub.select(selected).unwrap();
    assert!(matches!(a.try_recv(), Ok(Command::Select(_))));
    assert!(b.try_recv().is_err());
    assert!(hub.select(selected).is_err());
    hub.sessions.remove("one");
    assert!(!first.current() && second.current());
    assert!(hub.results("甲").items.is_empty());
    let (_new, _) = profile(&mut hub, "three", "甲");
    assert!(hub.select(selected).is_err());
    hub.select(&hub.results("乙").items[0]).unwrap();
    assert!(matches!(b.try_recv(), Ok(Command::Select(_))));
}

#[test]
fn pending_pair_and_moved_tab_cannot_be_selected() {
    let mut hub = Hub::default();
    let (commands, _) = profile(&mut hub, "one", "甲");
    let old = hub.results("").items.pop().unwrap();
    hub.sessions.get_mut("one").unwrap().code = Some("pending".into());
    assert!(hub.results("").items.is_empty());
    assert!(hub.select(&old).is_err());
    let s = hub.sessions.get_mut("one").unwrap();
    s.code = None;
    std::sync::Arc::make_mut(&mut s.tabs)[0].position = 2;
    assert!(hub.select(&old).is_err());
    assert!(commands.try_recv().is_err());
}

#[test]
fn development_folders_match_extension_versions() {
    for (browser, manifest) in [
        (Browser::Chrome, include_str!("extension/chromium.json")),
        (Browser::Edge, include_str!("extension/chromium.json")),
        (Browser::Firefox, include_str!("extension/firefox.json")),
    ] {
        let manifest: serde_json::Value = serde_json::from_str(manifest).unwrap();
        let version = manifest["version"].as_str().unwrap();
        let folder = install::folder(std::path::Path::new("root"), browser);
        assert!(folder.to_str().unwrap().ends_with(&format!("-{version}")));
    }
}

#[test]
fn encrypted_trust_survives_restart_pause_and_profile_revocation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    assert!(read_grants(root).unwrap().is_empty());
    let mut hub = Hub::default();
    let mut grants = BTreeMap::new();
    for label in ["first", "second"] {
        grants.insert(
            label.into(),
            Grant {
                label: label.into(),
                browser: Browser::Firefox,
                paused: label == "first",
                key: format!("{}{}", Operation::begin().id(), Operation::begin().id()),
            },
        );
    }
    hub.save(root, grants).unwrap();
    let file = root.join(TRUST_FILE);
    let bytes = std::fs::read(&file).unwrap();
    assert!(
        !bytes
            .windows(64)
            .any(|w| w == hub.grants["first"].key.as_bytes())
    );
    let stored = read_grants(root).unwrap();
    assert_eq!(stored.len(), 2);
    assert!(stored[0].paused);
    assert_eq!(stored[0].key, hub.grants["first"].key);
    hub.forget(root, "first").unwrap();
    let remaining = read_grants(root).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].label, "second");
    assert!(!remaining[0].paused);
    std::fs::write(&file, b"broken").unwrap();
    assert!(read_grants(root).is_err());
    assert_eq!(std::fs::read(file).unwrap(), b"broken");
}

mod common;
use common::Fixture;
use flowgo_core::index::IndexSettings;
use flowgo_mcp::{Global, Grant, Registry};
use serde_json::json;
use std::{fs, time::Instant};

#[test]
fn editing_permissions_preserves_the_key_and_cancels_only_the_changed_client() {
    let f = Fixture::new();
    let r = &f.registry;
    let (id, key) = r.create(f.grant()).unwrap();
    let (second, _) = r
        .create(Grant {
            name: "other".into(),
            ..f.grant()
        })
        .unwrap();
    let running = r.begin(id, "1", "count", false, 5000).unwrap();
    let unaffected = r.begin(second, "1", "count", false, 5000).unwrap();
    assert_eq!(
        r.update_grant(id, Grant::software(" OTHER ".into())),
        Err("INVALID_GRANT")
    );
    assert!(running.status().is_ok());
    let mut restricted = f.grant();
    restricted.tools[2] = false;
    r.update_grant(id, restricted).unwrap();
    assert_eq!(running.finish(None, 0), Err("CANCELLED"));
    assert!(unaffected.finish(None, 0).is_ok());
    assert_eq!(r.authenticate(&key), Ok(id));
    assert_eq!(
        r.begin(id, "2", "count", false, 5000).err(),
        Some("TOOL_DISABLED")
    );
    r.update_grant(id, f.grant()).unwrap();
    assert!(r.begin(id, "3", "count", false, 5000).is_ok());
    r.revoke(id);
    assert_eq!(r.update_grant(id, f.grant()), Err("UNAUTHORIZED"));
    assert!(r.authenticate(&key).is_err());
}

#[test]
fn key_rotation_revokes_existing_and_in_flight_access() {
    let f = Fixture::new();
    let r = &f.registry;
    let (id, key) = r.create(f.grant()).unwrap();
    assert_eq!(r.authenticate(&key), Ok(id));
    assert!(r.authenticate("").is_err());
    for (tool, body, code) in [
        ("count", true, "PATH_DENIED"),
        ("read_file", false, "PATH_DENIED"),
        ("grep", false, "PATH_DENIED"),
        ("index_changes", false, "HISTORY_DISABLED"),
        ("search_everywhere", false, "GLOBAL_SEARCH_DISABLED"),
        ("launch", false, "UNKNOWN_TOOL"),
    ] {
        assert_eq!(r.begin(id, "1", tool, body, 1000).err(), Some(code));
    }
    let call = r.begin(id, "1", "count", false, 1000).unwrap();
    assert_eq!(call.coverage_count(), 1);
    let next = r.rotate(id).unwrap();
    assert_eq!(call.finish(None, 0), Err("CANCELLED"));
    assert!(r.authenticate(&key).is_err() && r.begin(id, "2", "count", false, 10).is_err());
    let new = r.authenticate(&next).unwrap();
    let job = r.begin(new, "12", "list_folder", false, 1000).unwrap();
    r.publish(&IndexSettings::default(), &f.view);
    assert!(job.status().is_err() && r.authenticate(&next).is_err());
    assert_eq!(r.stats().denied, 5);
}

#[test]
fn deadlines_request_ids_and_content_capacity_are_client_local() {
    let f = Fixture::new();
    let r = &f.registry;
    let (a, _) = r
        .create(Grant {
            content: true,
            global: Global::Ask,
            ..f.grant()
        })
        .unwrap();
    let (b, _) = r
        .create(Grant {
            name: "second".into(),
            content: true,
            ..f.grant()
        })
        .unwrap();
    let a1 = r.begin(a, "1", "grep", false, 5000).unwrap();
    let a2 = r.begin(a, "2", "count", true, 5000).unwrap();
    assert_eq!(
        r.begin(a, "3", "read_file", false, 5000).err(),
        Some("BUSY")
    );
    let b1 = r.begin(b, "1", "read_file", false, 5000).unwrap();
    r.cancel(a, "1");
    assert_eq!(a1.finish(None, 0), Err("CANCELLED"));
    assert!(b1.finish(None, 0).is_ok());
    assert!(a2.finish(None, 0).is_ok());
    assert_eq!(
        r.call(
            a,
            "4",
            "search_everywhere",
            &json!({"pattern":"main","timeout_ms":10})
        )
        .unwrap_err(),
        "TIMEOUT"
    );
    assert!(r.pending().is_none());
    assert_eq!(r.running(), 0);
    let stats = r
        .call(b, "5", "server_diagnostics", &json!({}))
        .unwrap()
        .data;
    assert_eq!(stats["calls"], 1);
    assert_eq!(stats["succeeded"], 1);
    assert!(stats["last_error"].is_null());
}

#[test]
fn folder_grant_never_includes_a_sibling_or_a_replaced_root() {
    let f = Fixture::new();
    let r = &f.registry;
    let (id, _) = r.create(f.grant()).unwrap();
    let call = r.begin(id, "1", "count", false, 5000).unwrap();
    let dir = &f.config.roots[0].path;
    assert!(call.root(&dir.join("src")).is_ok());
    for bad in [
        r"..\other",
        r"src\..\state",
        r"src\.\main.rs",
        "src:stream",
        "hidden",
        "HiDden",
        "state",
        ".ENV.example",
        "demo.key",
        r".git\objects",
    ] {
        assert!(call.root(&dir.join(bad)).is_err(), "{bad}");
    }
    assert!(call.root(&f.config.roots[1].path).is_err());
    fs::rename(dir, f.base.join("old")).unwrap();
    fs::create_dir(dir).unwrap();
    assert!(call.root(dir).is_err());
}

#[test]
fn global_review_approves_exactly_one_request_and_cancels_on_revoke() {
    let f = Fixture::new();
    let r = &f.registry;
    let (id, _) = r
        .create(Grant {
            global: Global::Ask,
            ..f.grant()
        })
        .unwrap();
    for i in 1..=2 {
        let job = r.begin(id, "1", "search_everywhere", false, 3000).unwrap();
        let worker = std::thread::spawn(move || job.check_global("main"));
        let start = Instant::now();
        let review = loop {
            if let Some(review) = r.pending() {
                break review;
            }
            assert!(start.elapsed().as_secs() < 2);
            std::thread::yield_now();
        };
        assert_eq!(review.roots.len(), 1);
        if i == 1 {
            r.answer(review.id, true);
        } else {
            r.revoke(id);
        }
        assert_eq!(worker.join().unwrap().is_ok(), i == 1);
        assert!(r.pending().is_none());
    }
}

#[test]
fn portable_clients_cannot_see_installed_or_sibling_profile_files() {
    let mut f = Fixture::new();
    let parent = &f.config.roots[0].path;
    let common = parent.join("flowGo");
    let current = common.join("portable/current");
    let other = common.join("portable/other");
    for dir in [&current, &other, &common] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("private-test.txt"), "hidden").unwrap();
    }
    // Inject even the private rows. Policy must filter before counting.
    f.view.coverage[0].entries = std::sync::Arc::new(flowgo_files::scan(parent).unwrap());
    for profile in [&common, &current, &other] {
        let registry = Registry::new(profile.to_owned());
        registry.publish(&f.config, &f.view);
        let (id, _) = registry.create(f.grant()).unwrap();
        let call = registry.begin(id, "1", "count", false, 5000).unwrap();
        assert!(call.root(&parent.join("src")).is_ok());
        for path in [&common, &current, &other] {
            assert!(call.root(&path.join("private-test.txt")).is_err());
        }
        let result = registry
            .call(
                id,
                "2",
                "count",
                &json!({"folder":parent,"pattern":"private-test"}),
            )
            .unwrap();
        assert_eq!(result.data["count"], 0);
    }
}

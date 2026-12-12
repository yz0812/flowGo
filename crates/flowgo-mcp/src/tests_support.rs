use super::*;
use flowgo_core::index::IndexSettings;
use flowgo_files::{Coverage, FileView, Phase, authorize, scan};
use std::{fs, path::PathBuf, sync::Arc, time::Instant};
use uuid::Uuid;

pub struct Fixture {
    pub base: PathBuf,
    pub config: IndexSettings,
    pub registry: Registry,
    pub view: FileView,
}
impl Fixture {
    pub fn new() -> Self {
        let base = std::env::temp_dir().join(format!("flowgo-mcp-{}", Uuid::new_v4()));
        let dir = base.join("项目甲");
        let private = dir.join("state");
        let registry = Registry::new(private.clone());
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir(dir.join("target")).unwrap();
        fs::create_dir(dir.join("hidden")).unwrap();
        fs::create_dir(&private).unwrap();
        fs::create_dir(base.join("项目甲副本")).unwrap();
        for (file, data) in [
            ("项目甲/src/main.rs", "fn main() {}"),
            ("项目甲/src/main.toml", "key = 3"),
            ("项目甲/target/main.rs", "fn main() {}"),
            ("项目甲/说明.txt", "说明\n第二行\n第三行"),
            ("项目甲/.env.example", "private"),
            ("项目甲/hidden/account", "private"),
            ("项目甲/state/settings", "private"),
            ("项目甲副本/main.rs", "private"),
        ] {
            fs::write(base.join(file), data).unwrap();
        }
        let mut config = IndexSettings {
            enabled: true,
            ..Default::default()
        };
        let mut view = FileView::default();
        for (name, alias) in [("项目甲", "demo"), ("项目甲副本", "other")] {
            let root = authorize(&base.join(name), alias, &config, &private).unwrap();
            config.roots.push(root.clone());
            view.coverage.push(Coverage {
                entries: Arc::new(scan(&root.path).unwrap()),
                root,
                phase: Phase::Ready,
                watching: true,
                verified: true,
                visited: 0,
                updated: 1,
            });
        }
        config.excluded.push(dir.join("hidden"));
        registry.publish(&config, &view);
        Self {
            base,
            config,
            registry,
            view,
        }
    }
    pub fn grant(&self) -> Grant {
        Grant {
            name: "test".into(),
            roots: vec![self.config.roots[0].clone()],
            tools: [true; 8],
            ..Default::default()
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.base).unwrap();
    }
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

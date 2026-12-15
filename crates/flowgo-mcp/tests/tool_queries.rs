mod common;
use common::Fixture;
use flowgo_mcp::{Client, Global, Grant, LINE_CHARS, Registry, Result};
use serde_json::{Value, json};
use std::{fs, path::Path};

#[test]
fn history_checks_current_objects_and_hides_old_names() {
    use flowgo_files::{Controller, Phase};
    use std::{
        thread,
        time::{Duration, Instant},
    };
    let mut f = Fixture::new();
    f.config.history = true;
    let dir = &f.config.roots[0].path;
    let engine = Controller::start(dir.join("state"), || {}).unwrap();
    engine.configure(f.config.clone(), false).unwrap();
    let sync = |name: &str| {
        let begin = Instant::now();
        loop {
            if let Some(view) = engine.take()
                && view.coverage.iter().all(|c| c.phase == Phase::Ready)
                && view.coverage[0].entries.contains_key(Path::new(name))
            {
                f.registry.publish(&f.config, &view);
                break;
            }
            assert!(begin.elapsed() < Duration::from_secs(6));
            thread::sleep(Duration::from_millis(20));
        }
    };
    sync("说明.txt");
    let (id, _) = f
        .registry
        .create(Grant {
            history: true,
            ..f.grant()
        })
        .unwrap();
    let query = |kind: &str| invoke(&f, id, "index_changes", json!({"action":kind})).unwrap();
    fs::rename(dir.join("说明.txt"), dir.join("new.txt")).unwrap();
    sync("new.txt");
    let changed = query("renamed");
    assert_eq!(changed["count"], 1);
    assert!(!changed.to_string().contains("说明"));
    let next = dir.join("src").join("new.txt");
    fs::rename(dir.join("new.txt"), &next).unwrap();
    sync(r"src\new.txt");
    assert_eq!(query("renamed")["count"], 0);
    assert_eq!(query("moved")["events"][0]["path"], json!(next));
    fs::rename(&next, dir.join("old.txt")).unwrap();
    fs::write(&next, "different object").unwrap();
    assert_eq!(query("moved")["count"], 0);
    assert_eq!(
        invoke(&f, id, "index_changes", json!({"action":"deleted"})),
        Err("HISTORY_UNAVAILABLE")
    );
}
fn invoke(f: &Fixture, id: Client, tool: &str, args: Value) -> Result<Value> {
    f.registry.call(id, "1", tool, &args).map(|r| r.data)
}
#[test]
fn filtered_counts_pages_and_aliases_agree_on_both_sides_of_a_grant() {
    let f = Fixture::new();
    let dir = &f.config.roots[0].path;
    let (id, _) = f
        .registry
        .create(Grant {
            global: Global::Allow,
            ..f.grant()
        })
        .unwrap();
    let run = |tool, args| invoke(&f, id, tool, args);
    let list = run("list_folder", json!({"folder":dir})).unwrap();
    assert_eq!(list["count"], 3);
    assert_eq!(list["items"][0]["size"], 0);
    assert!(list["items"][0].get("path").is_none());
    let mut args = json!({"folder":dir,"pattern":"ext:rs;toml","exclude":["target"]});
    assert_eq!(run("count", args.clone()).unwrap()["count"], 2);
    args["max_results"] = json!(1);
    for i in 0..2 {
        args["offset"] = json!(i);
        let page = run("search_in_folder", args.clone()).unwrap();
        assert_eq!(page["results"][0]["name"], ["main.rs", "main.toml"][i]);
        assert_eq!(page["total"], 2);
        assert_eq!(page["truncated"], i == 0);
    }
    assert_eq!(
        run("count", json!({"folder":dir,"pattern":"content:fn"})),
        Err("PATH_DENIED")
    );
    assert_eq!(
        run("count", json!({"folder":dir,"pattern":"@other main"})),
        Err("PATH_DENIED")
    );
    assert_eq!(
        run(
            "search_everywhere",
            json!({"pattern":"@demo main","exclude":"target"})
        )
        .unwrap()["count"],
        2
    );
    for bad in [
        json!({"pattern":"a"}),
        json!({"pattern":"!<CONTENT:fn>"}),
        json!({"pattern":"abc","exclude":"!content:main"}),
        json!({"pattern":"ok","offset":-1}),
        json!({"pattern":"ok","max_results":2001}),
        json!({"pattern":"ok","extra":true}),
    ] {
        assert_eq!(run("search_everywhere", bad), Err("INVALID_PARAMS"));
    }
    let global = run(
        "search_everywhere",
        json!({"pattern":"MAIN","match_whole_word":true}),
    )
    .unwrap();
    assert_eq!(global["total"], 3);
    assert!(!global.to_string().contains("副本"));
}
#[test]
fn text_windows_are_bounded_and_never_open_sensitive_or_linked_files() {
    let f = Fixture::new();
    let dir = &f.config.roots[0].path;
    let (id, _) = f
        .registry
        .create(Grant {
            content: true,
            ..f.grant()
        })
        .unwrap();
    let read = |args| f.registry.call(id, "1", "read_file", &args);
    let path = dir.join("说明.txt");
    let tail = read(json!({"path":path,"tail_lines":2,"line_numbers":true})).unwrap();
    assert_eq!(tail.body.unwrap(), "2: 第二行\n3: 第三行");
    assert_eq!(tail.data["start_line"], 2);
    assert!(tail.data["next_start_line"].is_null());
    assert_eq!(
        read(json!({"path":path,"start_line":4})).unwrap_err(),
        "LINE_OUT_OF_RANGE"
    );
    assert_eq!(
        read(json!({"path":path,"start_line":1,"tail_lines":1})).unwrap_err(),
        "INVALID_PARAMS"
    );
    fs::write(&path, format!("{}\nnext", "甲".repeat(20000))).unwrap();
    let clipped = read(json!({"path":path,"max_lines":1})).unwrap();
    assert_eq!(clipped.body.unwrap().chars().count(), LINE_CHARS);
    assert_eq!(clipped.data["clipped_lines"], 1);
    assert_eq!(clipped.data["next_start_line"], 2);
    fs::write(&path, [0, 1, 255]).unwrap();
    assert_eq!(read(json!({"path":path})).unwrap_err(), "BINARY_CONTENT");
    fs::hard_link(dir.join("src/main.rs"), dir.join("copy.rs")).unwrap();
    for blocked in [
        dir.join("src/main.rs"),
        dir.join(".env.example"),
        dir.join("state/settings"),
        dir.join("hidden/account"),
        f.base.join("项目甲副本/main.rs"),
        dir.join("copy.rs"),
    ] {
        assert_eq!(read(json!({"path":blocked})).unwrap_err(), "PATH_DENIED");
    }
}
#[test]
fn grep_has_three_consistent_modes_and_scans_only_filtered_candidates() {
    let f = Fixture::new();
    let dir = &f.config.roots[0].path;
    let (id, _) = f
        .registry
        .create(Grant {
            content: true,
            ..f.grant()
        })
        .unwrap();
    for (mode, key) in [
        ("content", "matches"),
        ("filesWithMatches", "files"),
        ("count", "counts"),
    ] {
        let v = invoke(
            &f,
            id,
            "grep",
            json!({"folder":dir,"pattern":"^FN MAIN","case_insensitive":true,
            "output_mode":mode,"filter":"ext:rs","exclude":["target"],"context_lines":1}),
        )
        .unwrap();
        assert_eq!(v["candidates"], 1);
        assert_eq!(v["bytes_scanned"], 12);
        assert_eq!(v[key][0]["path"], json!(dir.join("src").join("main.rs")));
        assert_eq!(v["count"], 1);
    }
    let grep = invoke(
        &f,
        id,
        "grep",
        json!({"folder":dir,"pattern":"第二","context_lines":1}),
    )
    .unwrap();
    assert_eq!(grep["matches"][0]["before"], json!(["说明"]));
    assert_eq!(grep["matches"][0]["after"], json!(["第三行"]));
    let count = invoke(
        &f,
        id,
        "count",
        json!({"folder":dir,"pattern":"ext:rs content:\"fn main\"","exclude":"target"}),
    )
    .unwrap();
    assert_eq!(count["count"], 1);
    let hidden = invoke(
        &f,
        id,
        "count",
        json!({"folder":dir,"pattern":"content:private"}),
    )
    .unwrap();
    assert_eq!(hidden["count"], 0);
}
#[test]
fn disabled_history_and_snapshot_unavailability_are_explicit() {
    let mut f = Fixture::new();
    let (id, _) = f
        .registry
        .create(Grant {
            content: true,
            history: true,
            ..f.grant()
        })
        .unwrap();
    assert_eq!(
        invoke(&f, id, "index_changes", json!({})),
        Err("HISTORY_DISABLED")
    );
    f.config.enabled = false;
    f.registry.publish(&f.config, &f.view);
    let dir = &f.config.roots[0].path;
    assert_eq!(
        invoke(&f, id, "list_folder", json!({"folder":dir})),
        Err("INDEX_DISABLED")
    );
    let stats = invoke(&f, id, "server_diagnostics", json!({})).unwrap();
    assert_eq!(stats["index"], "off");
    assert!(!stats.to_string().contains("项目甲"));
    assert!(invoke(&f, id, "read_file", json!({"path":dir.join("说明.txt")})).is_ok());
}

#[test]
fn all_eight_tools_enforce_errors_and_cancellation_matrix() {
    let mut f = Fixture::new();
    f.config.history = true;
    f.registry.publish(&f.config, &f.view);

    let dir = f.config.roots[0].path.clone();
    let sibling = f.base.join("项目甲副本");
    let missing = dir.join("missing");
    let text_file = dir.join("说明.txt");

    let (full_id, _) = f
        .registry
        .create(Grant {
            name: "full".into(),
            content: true,
            history: true,
            global: Global::Allow,
            ..f.grant()
        })
        .unwrap();
    let (denied_global_id, _) = f
        .registry
        .create(Grant {
            name: "restricted".into(),
            content: true,
            history: true,
            global: Global::Deny,
            ..f.grant()
        })
        .unwrap();

    for (tool, args) in [
        ("search_in_folder", json!({"folder": dir})),
        (
            "search_in_folder",
            json!({"folder": dir, "pattern": "main", "offset": -1}),
        ),
        (
            "search_in_folder",
            json!({"folder": dir, "pattern": "[", "match_regex": true}),
        ),
        (
            "search_in_folder",
            json!({"folder": dir, "pattern": "main", "exclude": "content:fn"}),
        ),
        ("list_folder", json!({})),
        ("list_folder", json!({"folder": dir, "max_results": 2001})),
        ("count", json!({})),
        ("count", json!({"folder": dir, "exclude": 123})),
        ("search_everywhere", json!({})),
        (
            "search_everywhere",
            json!({"pattern": "main", "timeout_ms": 0}),
        ),
        ("index_changes", json!({"extra": true})),
        ("index_changes", json!({"since": "not-a-timestamp"})),
        (
            "index_changes",
            json!({"since": "2026-12-15T00:00:00Z", "until": "2026-12-14T00:00:00Z"}),
        ),
        ("read_file", json!({})),
        (
            "read_file",
            json!({"path": text_file, "start_line": 1, "tail_lines": 1}),
        ),
        ("grep", json!({"folder": dir})),
        ("grep", json!({"folder": dir, "pattern": "["})),
        (
            "grep",
            json!({"folder": dir, "pattern": "fn", "filter": "content:fn"}),
        ),
        ("server_diagnostics", json!({"extra": true})),
    ] {
        assert_eq!(
            invoke(&f, full_id, tool, args),
            Err("INVALID_PARAMS"),
            "{tool}"
        );
    }

    for (tool, args) in [
        (
            "search_in_folder",
            json!({"folder": sibling, "pattern": "main"}),
        ),
        ("list_folder", json!({"folder": sibling})),
        ("count", json!({"folder": sibling})),
        ("grep", json!({"folder": sibling, "pattern": "private"})),
        ("read_file", json!({"path": sibling.join("main.rs")})),
        ("index_changes", json!({"path": sibling})),
    ] {
        assert_eq!(
            invoke(&f, full_id, tool, args),
            Err("PATH_DENIED"),
            "{tool}"
        );
    }
    assert_eq!(
        invoke(
            &f,
            denied_global_id,
            "search_everywhere",
            json!({"pattern": "main"})
        ),
        Err("GLOBAL_SEARCH_DISABLED")
    );

    for (tool, args) in [
        ("list_folder", json!({"folder": missing})),
        ("count", json!({"folder": missing})),
        (
            "search_in_folder",
            json!({"folder": missing, "pattern": "main"}),
        ),
        ("grep", json!({"folder": missing, "pattern": "fn"})),
    ] {
        assert_eq!(
            invoke(&f, full_id, tool, args),
            Err("FOLDER_UNAVAILABLE"),
            "{tool}"
        );
    }

    assert_eq!(
        invoke(&f, full_id, "index_changes", json!({"action": "deleted"})),
        Err("HISTORY_UNAVAILABLE")
    );
    f.config.history = false;
    f.registry.publish(&f.config, &f.view);
    assert_eq!(
        invoke(&f, full_id, "index_changes", json!({})),
        Err("HISTORY_DISABLED")
    );

    f.config.history = true;
    let mut unverified = f.view.clone();
    for coverage in &mut unverified.coverage {
        coverage.verified = false;
    }
    f.registry.publish(&f.config, &unverified);
    for (tool, args) in [
        (
            "search_in_folder",
            json!({"folder": dir, "pattern": "main"}),
        ),
        ("list_folder", json!({"folder": dir})),
        ("count", json!({"folder": dir})),
        ("grep", json!({"folder": dir, "pattern": "fn"})),
        ("search_everywhere", json!({"pattern": "main"})),
        ("index_changes", json!({})),
    ] {
        assert_eq!(
            invoke(&f, full_id, tool, args),
            Err("INDEX_NOT_READY"),
            "{tool}"
        );
    }

    f.config.enabled = false;
    f.registry.publish(&f.config, &f.view);
    for (tool, args) in [
        (
            "search_in_folder",
            json!({"folder": dir, "pattern": "main"}),
        ),
        ("list_folder", json!({"folder": dir})),
        ("count", json!({"folder": dir})),
        ("grep", json!({"folder": dir, "pattern": "fn"})),
        ("search_everywhere", json!({"pattern": "main"})),
        ("index_changes", json!({})),
    ] {
        assert_eq!(
            invoke(&f, full_id, tool, args),
            Err("INDEX_DISABLED"),
            "{tool}"
        );
    }
    assert!(invoke(&f, full_id, "read_file", json!({"path": text_file})).is_ok());
    assert_eq!(
        invoke(&f, full_id, "server_diagnostics", json!({})).unwrap()["index"],
        "off"
    );

    f.config.enabled = true;
    f.registry.publish(&f.config, &f.view);
    for (i, tool) in flowgo_mcp::NAMES.iter().enumerate() {
        let req_id = format!("cancel-{i}");
        let job = f
            .registry
            .begin(full_id, &req_id, tool, false, 5000)
            .unwrap();
        f.registry.cancel(full_id, &req_id);
        assert_eq!(job.status().err(), Some("CANCELLED"), "{tool}");
        assert_eq!(job.finish(None, 0), Err("CANCELLED"), "{tool}");
    }
    assert_eq!(f.registry.running(), 0);
}

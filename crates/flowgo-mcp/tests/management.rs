use flowgo_mcp::{DesktopReply, Grant, Registry};
use serde_json::json;
use std::{sync::mpsc, thread, time::Duration};

fn registry() -> Registry {
    Registry::new(std::env::temp_dir().join("flowgo-mcp-private"))
}

#[test]
fn software_permissions_do_not_require_or_imply_file_grants() {
    let r = registry();
    assert_eq!(
        r.save_grant(Grant {
            names: true,
            tools: [true; 8],
            ..Default::default()
        }),
        Err("INVALID_GRANT")
    );
    let mut g = Grant::software();
    g.management[0] = false;
    assert_eq!(r.save_grant(g.clone()), Err("INVALID_GRANT"));
    g.management = [true, false, false, false, false, false, false];
    r.save_grant(g).unwrap();
    assert_eq!(
        r.call("0", "count", &json!({"folder":"C:\\"})).unwrap_err(),
        "TOOL_DISABLED"
    );
    assert_eq!(
        r.call("1", "update_settings", &json!({"version":1,"home":"Grid"}))
            .unwrap_err(),
        "TOOL_DISABLED"
    );
    assert_eq!(
        r.call("2", "list_managed_apps", &json!({})).unwrap_err(),
        "TOOL_DISABLED"
    );
    let other = registry();
    assert_ne!(r.app_id("app:one"), other.app_id("app:one"));
}

#[test]
fn invalid_input_is_rejected_before_dispatch() {
    let r = registry();
    r.save_grant(Grant::software()).unwrap();
    r.on_desktop(|_| panic!("unexpected desktop message"));
    for args in [
        json!({"columns":5}),
        json!({"version":1,"files":{"roots":[]}}),
        json!({"version":1,"private":false}),
        json!({"version":1,"columns":8}),
        json!({"version":1,"appearance":"other"}),
        json!({"version":1,"dry_run":1}),
    ] {
        assert_eq!(
            r.call("1", "update_settings", &args).unwrap_err(),
            "INVALID_PARAMS"
        );
    }
}

#[test]
fn cancelled_or_cleared_ui_messages_cannot_commit() {
    let r = registry();
    let (tx, rx) = mpsc::channel();
    r.on_desktop(move |req| tx.send(req).unwrap());
    r.save_grant(Grant::software()).unwrap();
    thread::scope(|scope| {
        for clear in [false, true] {
            let worker = scope.spawn(|| {
                r.call(
                    "1",
                    "update_settings",
                    &json!({"version":1,"home":"Minimal"}),
                )
            });
            let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
            if clear {
                r.clear_grant()
            } else {
                r.cancel("1")
            }
            assert!(request.claim_commit().is_err());
            request.reply(Ok(DesktopReply::Done(json!({}))));
            assert_eq!(worker.join().unwrap().unwrap_err(), "CANCELLED");
            if clear {
                r.save_grant(Grant::software()).unwrap();
            }
        }
    });
    assert_eq!(r.running(), 0);
}

#[test]
fn review_binds_to_one_request_and_is_cleared_on_clear_grant() {
    let r = registry();
    let (tx, rx) = mpsc::channel();
    r.on_review(move || tx.send(()).unwrap());
    r.on_desktop(|req| req.reply(Ok(DesktopReply::Review(vec!["shortcut".into()]))));
    thread::scope(|scope| {
        for clear in [false, true] {
            r.save_grant(Grant::software()).unwrap();
            let worker = scope.spawn(|| {
                r.call(
                    "1",
                    "update_settings",
                    &json!({"version":1,"shortcut":"AltQ"}),
                )
            });
            rx.recv_timeout(Duration::from_secs(2)).unwrap();
            let review = r.pending().unwrap();
            assert!(review.roots.is_empty());
            assert_eq!(review.changes, ["shortcut"]);
            if clear {
                r.clear_grant()
            } else {
                r.answer(review.id, false)
            }
            assert!(r.pending().is_none());
            r.answer(review.id, true);
            assert_eq!(
                worker.join().unwrap().unwrap_err(),
                if clear { "CANCELLED" } else { "REVIEW_DENIED" }
            );
        }
    });
}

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
        r.create(Grant {
            name: "files".into(),
            ..Default::default()
        }),
        Err("INVALID_GRANT")
    );
    let mut g = Grant::software("agent".into());
    g.management[0] = false;
    assert_eq!(r.create(g.clone()), Err("INVALID_GRANT"));
    g.management = [true, false, false, false, false, false, false];
    let (client, key) = r.create(g).unwrap();
    assert_eq!(
        r.call(client, "0", "count", &json!({"folder":"C:\\"}))
            .unwrap_err(),
        "TOOL_DISABLED"
    );
    assert_eq!(
        r.call(
            client,
            "1",
            "update_settings",
            &json!({"version":1,"home":"Grid"})
        )
        .unwrap_err(),
        "TOOL_DISABLED"
    );
    assert_eq!(
        r.call(client, "2", "list_managed_apps", &json!({}))
            .unwrap_err(),
        "TOOL_DISABLED"
    );
    let next = r.rotate(client).unwrap();
    assert!(r.authenticate(&key).is_err());
    assert_ne!(
        client.app_id("app:one"),
        r.authenticate(&next).unwrap().app_id("app:one")
    );
}

#[test]
fn invalid_input_is_rejected_before_dispatch() {
    let r = registry();
    let (client, _) = r.create(Grant::software("agent".into())).unwrap();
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
            r.call(client, "1", "update_settings", &args).unwrap_err(),
            "INVALID_PARAMS"
        );
    }
}

#[test]
fn cancelled_or_revoked_ui_messages_cannot_commit() {
    let r = registry();
    let (tx, rx) = mpsc::channel();
    r.on_desktop(move |req| tx.send(req).unwrap());
    let (client, _) = r.create(Grant::software("agent".into())).unwrap();
    thread::scope(|scope| {
        for revoke in [false, true] {
            let worker = scope.spawn(|| {
                r.call(
                    client,
                    "1",
                    "update_settings",
                    &json!({"version":1,"home":"Minimal"}),
                )
            });
            let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
            if revoke {
                r.revoke(client)
            } else {
                r.cancel(client, "1")
            }
            assert!(request.claim_commit().is_err());
            request.reply(Ok(DesktopReply::Done(json!({}))));
            assert_eq!(worker.join().unwrap().unwrap_err(), "CANCELLED");
        }
    });
    assert_eq!(r.running(), 0);
}

#[test]
fn review_binds_to_one_request_and_is_cleared_on_revoke() {
    let r = registry();
    let (client, _) = r.create(Grant::software("agent".into())).unwrap();
    let (tx, rx) = mpsc::channel();
    r.on_review(move || tx.send(()).unwrap());
    r.on_desktop(|req| req.reply(Ok(DesktopReply::Review(vec!["shortcut".into()]))));
    thread::scope(|scope| {
        for revoke in [false, true] {
            let worker = scope.spawn(|| {
                r.call(
                    client,
                    "1",
                    "update_settings",
                    &json!({"version":1,"shortcut":"AltQ"}),
                )
            });
            rx.recv_timeout(Duration::from_secs(2)).unwrap();
            let review = r.pending().unwrap();
            assert!(review.roots.is_empty());
            assert_eq!(review.changes, ["shortcut"]);
            if revoke {
                r.revoke(client)
            } else {
                r.answer(review.id, false)
            }
            assert!(r.pending().is_none());
            r.answer(review.id, true);
            assert_eq!(
                worker.join().unwrap().unwrap_err(),
                if revoke { "CANCELLED" } else { "REVIEW_DENIED" }
            );
        }
    });
}

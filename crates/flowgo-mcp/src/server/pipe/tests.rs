use super::*;
use crate::{Global, Grant, Server, VERSION, tests_support::Fixture};
use serde_json::json;
use std::net::{Ipv4Addr, TcpListener, TcpStream};

fn post(port: u16, headers: &str, value: &Value) -> (u16, Value) {
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let bytes = value.to_string();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{headers}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{bytes}",
        bytes.len()
    );
    socket.write_all(request.as_bytes()).unwrap();
    let mut out = String::new();
    socket.read_to_string(&mut out).unwrap();
    let (head, body) = out.split_once("\r\n\r\n").unwrap();
    (
        head[9..12].parse().unwrap(),
        if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(body).unwrap()
        },
    )
}

fn exchange(channel: &mut Channel, value: &Value) -> Value {
    channel.send(value.to_string().as_bytes(), || true).unwrap();
    serde_json::from_slice(&channel.wait(MAX_REPLY, || true).unwrap()).unwrap()
}

fn contract(dir: &Path, mut send: impl FnMut(&Value) -> Value) {
    let init = json!({"id":0,"jsonrpc":"2.0","method":"initialize",
        "params":{"protocolVersion":VERSION,"capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}});
    let init_reply = send(&init);
    assert_eq!(init_reply["result"]["protocolVersion"], VERSION);
    assert!(
        init_reply["result"]["instructions"]
            .as_str()
            .is_some_and(|s| s.contains("flowGo"))
    );
    let mut legacy = init.clone();
    legacy["params"]["protocolVersion"] = json!("2025-06-18");
    assert_eq!(send(&legacy)["result"]["protocolVersion"], "2025-06-18");
    let list = send(&json!({"id":11,"jsonrpc":"2.0","method":"tools/list"}));
    assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 8);
    let fixtures: Value = serde_json::from_str(include_str!("../../../contract.json")).unwrap();
    for case in fixtures["cases"].as_array().unwrap() {
        let mut request = case["request"].clone();
        let args = &mut request["params"]["arguments"];
        for field in ["path", "folder"] {
            if let Some(p) = args[field].as_str() {
                args[field] = json!(dir.join(Path::new(p).strip_prefix(r"C:\fixture").unwrap()));
            }
        }
        let args = &request["params"]["arguments"];
        let reply = send(&request);
        let expected = &case["response"];
        assert_eq!(reply["id"], expected["id"]);
        assert_eq!(reply["error"], expected["error"]);
        if expected.get("error").is_some() {
            continue;
        }
        let r = &reply["result"];
        assert_eq!(r["isError"], expected["result"]["isError"]);
        let data = &r["structuredContent"];
        assert_eq!(
            data,
            &serde_json::from_str::<Value>(r["content"][0]["text"].as_str().unwrap()).unwrap()
        );
        for (field, v) in expected["result"]["structuredContent"].as_object().unwrap() {
            match field.as_str() {
                "folder" | "path" => assert_eq!(data[field], args[field]),
                "results" | "items" | "matches" => assert_eq!(data[field][0]["name"], v[0]["name"]),
                _ => assert_eq!(data[field], *v, "{} {field}", request["id"]),
            }
        }
        if request["id"] == 6 {
            assert_eq!(r["content"][1]["text"], "fn main() {}");
        }
    }
    let unknown = json!({"id":12,"jsonrpc":"2.0","method":"tools/call","params":{"name":"launch"}});
    assert_eq!(send(&unknown)["error"]["code"], -32602);
    let mut future = init.clone();
    future["params"]["protocolVersion"] = json!("2099-01-01");
    assert_eq!(send(&future)["result"]["protocolVersion"], VERSION);
    let missing = json!({"id":13,"jsonrpc":"2.0","method":"initialize","params":{}});
    assert_eq!(send(&missing)["error"]["code"], -32602);
}

#[test]
fn both_transports_share_the_ten_cases_and_shutdown_releases_endpoints() {
    let f = Fixture::new();
    let registry = &f.registry;
    registry
        .save_grant(Grant {
            content: true,
            ..f.grant()
        })
        .unwrap();
    let server = Server::start(registry, Some(0), Some(&f.base)).unwrap();
    let port = server.port().unwrap();
    let headers = format!("MCP-Protocol-Version: {VERSION}\r\n");
    assert!(Server::start(registry, Some(port), None).is_err());
    let ping = json!({"jsonrpc":"2.0","method":"ping","id":1});
    assert_eq!(post(port, "", &ping).0, 200);
    assert_eq!(post(port, &headers, &ping).0, 200);
    assert_eq!(post(port, "MCP-Protocol-Version: 2025-06-18\r\n", &ping).0, 200);
    assert_eq!(
        post(
            port,
            &format!("Origin: https://example.org\r\n{headers}"),
            &ping
        )
        .0,
        403
    );
    assert_eq!(
        post(port, &format!("Host: localhost\r\n{headers}"), &ping).0,
        400
    );
    assert_eq!(
        post(port, &headers.replace(VERSION, "unknown"), &ping).0,
        400
    );
    assert_eq!(
        post(
            port,
            &headers,
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .0,
        202
    );
    contract(&f.base, |v| {
        let (code, reply) = post(port, &headers, v);
        assert_eq!(code, 200);
        reply
    });
    let mut relay = connect(&f.base).unwrap();
    contract(&f.base, |v| exchange(&mut relay, v));
    let mut index = f.config.clone();
    index.enabled = false;
    registry.publish(&index, &f.view);
    let count = json!({"id":20,"jsonrpc":"2.0","method":"tools/call",
        "params":{"name":"count","arguments":{"folder":index.roots[0].path}}});
    assert_eq!(
        post(port, &headers, &count).1["result"]["structuredContent"]["code"],
        "INDEX_DISABLED"
    );
    registry.publish(&f.config, &f.view);
    assert_eq!(
        post(port, &headers, &count).1["result"]["structuredContent"]["count"],
        6
    );
    drop(server);
    assert!(relay.wait(100, || true).is_err());
    drop(relay);
    assert!(connect(&f.base).is_err());
    assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok());
}

#[test]
fn pending_approval_is_cancelled_from_the_same_transport() {
    let f = Fixture::new();
    f.registry
        .save_grant(Grant {
            global: Global::Ask,
            ..f.grant()
        })
        .unwrap();
    let server = Server::start(&f.registry, None, Some(&f.base)).unwrap();
    assert!(server.port().is_none());
    let mut relay = connect(&f.base).unwrap();
    let init =
        json!({"id":1,"jsonrpc":"2.0","method":"initialize","params":{"protocolVersion":VERSION}});
    assert!(exchange(&mut relay, &init)["result"].is_object());
    let search = json!({"id":"a","jsonrpc":"2.0","method":"tools/call","params":{"name":"search_everywhere","arguments":{"pattern":"main"}}});
    relay.send(search.to_string().as_bytes(), || true).unwrap();
    let start = Instant::now();
    while f.registry.pending().is_none() {
        assert!(start.elapsed() < Duration::from_secs(2));
        thread::sleep(TICK);
    }
    let cancel =
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"a"}});
    let reply = exchange(&mut relay, &cancel);
    assert_eq!(reply["id"], "a");
    assert_eq!(reply["error"]["message"], "CANCELLED");
    assert!(f.registry.pending().is_none());
}

#[test]
fn concurrent_reviews_stop_on_clear_or_root_removal() {
    // Use fresh directories on the temp and build volumes. Single-volume
    // builders still exercise the two-root policy and both transports.
    let f = Fixture::new();
    let second = Fixture::under(std::env::current_exe().unwrap().parent().unwrap());
    let a = &f.config.roots[0];
    let b = &second.config.roots[1];
    let distinct = a.drive() != b.drive() && a.identity.get(4..12) != b.identity.get(4..12);
    println!("roots=2 distinct_volumes={distinct}");
    let mut config = f.config.clone();
    config.roots[1] = b.clone();
    let mut view = f.view.clone();
    view.coverage[1] = second.view.coverage[1].clone();
    let r = &f.registry;
    let (ready, reviews) = mpsc::channel();
    r.on_review(move || ready.send(()).unwrap());
    let server = Server::start(r, Some(0), Some(&f.base)).unwrap();
    let port = server.port().unwrap();
    let args = |root: &Path| json!({"folder":root,"pattern":"ext:rs"});
    let headers = format!("MCP-Protocol-Version: {VERSION}\r\n");
    for remove_root in [false, true] {
        r.publish(&config, &view);
        r.save_grant(Grant {
            roots: config.roots.clone(),
            global: Global::Ask,
            ..f.grant()
        })
        .unwrap();
        let mut relay = connect(&f.base).unwrap();
        let init = json!({"id":1,"jsonrpc":"2.0","method":"initialize","params":{"protocolVersion":VERSION}});
        assert!(exchange(&mut relay, &init)["result"].is_object());
        // A has src/main.rs and target/main.rs, B has just main.rs.
        for (root, expected) in [(a, 2), (b, 1)] {
            let count = json!({"id":2,"jsonrpc":"2.0","method":"tools/call",
                "params":{"name":"count","arguments":args(&root.path)}});
            let (code, reply) = post(port, &headers, &count);
            assert_eq!(code, 200);
            assert_eq!(reply["result"]["structuredContent"]["count"], expected);
        }
        // Two HTTP agents and a pipe reuse one request ID. Wait for all review
        // callbacks so a fast policy change cannot bypass the in-flight case.
        let search = json!({"id":3,"jsonrpc":"2.0","method":"tools/call",
            "params":{"name":"search_everywhere","arguments":{"pattern":"main.rs"}}});
        relay.send(search.to_string().as_bytes(), || true).unwrap();
        thread::scope(|scope| {
            let http =
                scope.spawn(|| post(port, &format!("{headers}X-FlowGo-Agent: Pi\r\n"), &search));
            let second_http = scope.spawn(|| {
                post(
                    port,
                    &format!("{headers}X-FlowGo-Agent: Codex\r\n"),
                    &search,
                )
            });
            for _ in 0..3 {
                reviews.recv_timeout(Duration::from_secs(2)).unwrap();
            }
            assert_eq!(r.running(), 3);
            let pending = r.pending().unwrap();
            assert_eq!(pending.roots, [a.path.clone(), b.path.clone()]);
            if remove_root {
                let mut narrowed = config.clone();
                narrowed.revoke(&b.identity);
                // The stale view still includes the removed root.
                r.publish(&narrowed, &view);
            } else {
                r.clear_grant();
            }
            r.answer(pending.id, true);
            assert!(r.pending().is_none());
            assert_eq!(http.join().unwrap().1["error"]["code"], -32800);
            assert_eq!(second_http.join().unwrap().1["error"]["code"], -32800);
        });
        let pipe_reply: Value =
            serde_json::from_slice(&relay.wait(MAX_REPLY, || true).unwrap()).unwrap();
        assert_eq!(pipe_reply["error"]["code"], -32800);
        assert_eq!(r.running(), 0);
        if remove_root {
            assert_eq!(
                r.call("2", "count", &args(&b.path)).unwrap_err(),
                "PATH_DENIED"
            );
            assert_eq!(
                r.call("3", "count", &args(&a.path)).unwrap().data["count"],
                2
            );
        }
    }
}

#[test]
fn cancellation_sent_with_a_queued_settings_write_prevents_commit() {
    let f = Fixture::new();
    f.registry.save_grant(Grant::software()).unwrap();
    let (tx, rx) = mpsc::channel();
    f.registry.on_desktop(move |req| tx.send(req).unwrap());
    let _server = Server::start(&f.registry, None, Some(&f.base)).unwrap();
    let mut relay = connect(&f.base).unwrap();
    let init =
        json!({"id":1,"jsonrpc":"2.0","method":"initialize","params":{"protocolVersion":VERSION}});
    assert!(exchange(&mut relay, &init)["result"].is_object());
    let write = json!({"id":"settings","jsonrpc":"2.0","method":"tools/call",
        "params":{"name":"update_settings","arguments":{"version":1,"appearance":"Dark"}}});
    let cancel = json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"settings"}});
    relay
        .send(format!("{write}\n{cancel}").as_bytes(), || true)
        .unwrap();
    let bytes = relay.wait(MAX_REPLY, || true).unwrap();
    let reply: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(reply["id"], "settings");
    assert_eq!(reply["error"]["code"], -32800);
    for queued in rx.try_iter() {
        assert!(queued.claim_commit().is_err());
    }
}

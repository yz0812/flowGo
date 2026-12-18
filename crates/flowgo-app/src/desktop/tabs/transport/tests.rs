use super::*;
use flowgo_core::{Generation, diagnostics::Operation};

#[test]
fn local_handshake_checks_protocol_browser_code_and_expiry() {
    if windows::require_unelevated().is_err() {
        return;
    }
    for case in [
        "legacy",
        "unknown",
        "wrong-browser",
        "wrong-code",
        "expired",
        "valid",
    ] {
        let code = &Operation::begin().id()[..16];
        let name = tag(code).unwrap();
        let listener = LocalListener::bind(&name).unwrap();
        let mut client = Pipe::new(windows::connect_local(&name).unwrap());
        let mut hello = serde_json::json!({"browser":"Edge","code":code,"protocol":2});
        let mut deadline = Instant::now() + PAIR_WINDOW;
        match case {
            "legacy" => {
                hello.as_object_mut().unwrap().remove("protocol");
            }
            "unknown" => hello["protocol"] = 4.into(),
            "wrong-browser" => hello["browser"] = "Chrome".into(),
            "wrong-code" => hello["code"] = "bad".into(),
            "expired" => deadline = Instant::now(),
            _ => (),
        }
        client.send(&serde_json::to_vec(&hello).unwrap()).unwrap();
        let generation = Generation::default();
        let (tx, rx) = mpsc::sync_channel(1);
        drop(tx);
        let ready = std::cell::Cell::new(false);
        let result = run(
            listener,
            code,
            deadline,
            Browser::Edge,
            &generation.begin(),
            rx,
            |e| {
                assert!(matches!(e, Event::Ready));
                ready.set(true);
                Ok(())
            },
        );
        assert_eq!(ready.get(), case == "valid", "{case}");
        assert_eq!(result.is_ok(), case == "valid", "{case}");
        if case == "valid" {
            assert_eq!(client.receive(512).unwrap().unwrap(), br#"{"op":"ready"}"#);
        }
        drop(client);
        assert!(windows::connect_local(&name).is_err());
    }
}

use std::{
    os::windows::process::CommandExt,
    process::{Child, Command as Process, Stdio},
};
struct Host(Child);
impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn frame(data: &[u8]) -> Vec<u8> {
    [&(data.len() as u32).to_le_bytes()[..], data].concat()
}

fn simulate(browser: &str) {
    let code = &Operation::begin().id()[..16];
    let name = format!("{:x}", Sha256::digest(format!("flowGo/tabs/v1/{code}")));
    let mut server = LocalListener::bind(&name[..32]).unwrap();
    let mut host = Host(
        Process::new(env::current_exe().unwrap())
            .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
            .env("FLOWGO_TEST_TAB_RELAY", browser)
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let hello = frame(
        serde_json::json!({"browser":browser,"code":code,"protocol":2})
            .to_string()
            .as_bytes(),
    );
    let mut input = host.0.stdin.take().unwrap();
    input.write_all(&hello).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let wait = |stage: &str| {
        assert!(
            Instant::now() < deadline,
            "{browser} relay timed out at {stage}"
        );
        thread::sleep(Duration::from_millis(10));
    };
    let mut pipe = loop {
        if let Some(pipe) = server.accept().unwrap() {
            break pipe;
        }
        assert_eq!(
            host.0.try_wait().unwrap(),
            None,
            "{browser} crashed before accept"
        );
        wait("accept");
    };
    drop(server);
    let ready = frame(br#"{"op":"ready"}"#);
    let snapshot = frame(br#"{"op":"snapshot","tabs":[],"partial":false}"#);
    let receive = |pipe: &mut std::fs::File, expected: &[u8]| {
        let mut received = Vec::new();
        while received.len() < expected.len() {
            if windows::local_pipe_ready(pipe).unwrap() {
                let mut bytes = [0u8; 512];
                let n = pipe.read(&mut bytes).unwrap();
                assert_ne!(n, 0);
                received.extend_from_slice(&bytes[..n]);
            } else {
                wait("read pipe");
            }
        }
        assert_eq!(received, expected);
    };
    receive(&mut pipe, &hello);
    pipe.write_all(&ready).unwrap();
    let mut output = host.0.stdout.take().unwrap();
    let size = ready.len();
    let reader = thread::spawn(move || {
        // Skip only the Rust test runner preamble up to the child marker.
        let mut prefix = [0u8; 1];
        for _ in 0..4096 {
            output.read_exact(&mut prefix).unwrap();
            if prefix == [0] {
                break;
            }
        }
        assert_eq!(prefix, [0]);
        let mut data = vec![0; size];
        output.read_exact(&mut data).unwrap();
        (output, data)
    });
    while !reader.is_finished() {
        wait("stdout");
    }
    let (_stdout, received) = reader.join().unwrap();
    assert_eq!(received, ready);
    input.write_all(&snapshot).unwrap();
    receive(&mut pipe, &snapshot);
    // Revoke while the simulated browser still holds stdin open.
    drop(pipe);
    loop {
        if let Some(status) = host.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        wait("shutdown");
    }
}

#[test]
fn native_stdio_relay_exits_on_desktop_disconnect() {
    if windows::require_unelevated().is_err() {
        return;
    }
    if let Ok(browser) = env::var("FLOWGO_TEST_TAB_RELAY") {
        let caller = match browser.as_str() {
            "Chrome" => origin(Browser::Chrome),
            "Edge" => origin(Browser::Edge),
            "Firefox" => None,
            _ => panic!("unexpected test browser"),
        };
        io::stdout().write_all(&[0]).unwrap();
        io::stdout().flush().unwrap();
        let result = relay(caller.as_deref()).unwrap_err();
        assert!(matches!(
            result.kind(),
            io::ErrorKind::BrokenPipe | io::ErrorKind::UnexpectedEof
        ));
        return;
    }
    for browser in ["Chrome", "Edge", "Firefox"] {
        simulate(browser);
    }
}

// Two independent browser profiles can report identical window numbers, tab
// positions and tokens. Exercise the real pipe reader and command queues.
struct TestProfile {
    client: Pipe,
    commands: mpsc::SyncSender<Command>,
    events: mpsc::Receiver<Event>,
    generation: Generation,
    worker: thread::JoinHandle<io::Result<()>>,
}

impl TestProfile {
    fn open(browser: Browser) -> Self {
        let code = Operation::begin().id()[..16].to_owned();
        let name = tag(&code).unwrap();
        let listener = LocalListener::bind(&name).unwrap();
        let mut client = Pipe::new(windows::connect_local(&name).unwrap());
        let generation = Generation::default();
        let ticket = generation.begin();
        let (commands, rx) = mpsc::sync_channel(4);
        let (tx, events) = mpsc::channel();
        let hello = serde_json::json!({"browser":format!("{browser:?}"),"protocol":2,"code":code});
        client.send(&serde_json::to_vec(&hello).unwrap()).unwrap();
        let worker = thread::spawn(move || {
            run(
                listener,
                &code,
                Instant::now() + PAIR_WINDOW,
                browser,
                &ticket,
                rx,
                |event| {
                    if !ticket.current() {
                        return Err(disconnected());
                    }
                    tx.send(event).map_err(|_| disconnected())
                },
            )
        });
        let mut p = Self {
            client,
            commands,
            events,
            generation,
            worker,
        };
        assert!(matches!(p.event(), Event::Ready));
        p.expect(serde_json::json!({"op":"ready"}));
        p
    }

    fn event(&self) -> Event {
        self.events.recv_timeout(Duration::from_secs(4)).unwrap()
    }

    fn expect(&mut self, message: serde_json::Value) {
        let start = Instant::now();
        loop {
            if let Some(bytes) = self.client.receive(512).unwrap() {
                assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
                    message
                );
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(4),
                "missing desktop command"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn snapshot(&mut self, token: Option<&str>) {
        let tabs: Vec<_> = token
            .into_iter()
            .map(|token| {
                serde_json::json!({
                    "token":token,"title":"Fixture","host":"example.org","window":7,"position":1
                })
            })
            .collect();
        let data = serde_json::json!({"op":"snapshot","tabs":tabs,"partial":false});
        self.client
            .send(&serde_json::to_vec(&data).unwrap())
            .unwrap();
        let Event::Snapshot(rows, false) = self.event() else {
            panic!("missing snapshot")
        };
        assert_eq!(rows.first().map(|t| t.token.as_str()), token);
    }

    fn request(&self, token: &str, position: u32) {
        self.commands
            .send(Command::Select(Tab {
                token: token.to_owned(),
                title: "Fixture".into(),
                host: "example.org".into(),
                window: 7,
                position,
            }))
            .unwrap();
    }

    fn select(&mut self, token: &str) {
        self.request(token, 1);
        self.expect(serde_json::json!({"op":"select","token":token}));
    }

    fn acknowledge(&mut self, token: &str) -> bool {
        let ack = serde_json::json!({"op":"activated","token":token,"ok":true});
        self.client
            .send(&serde_json::to_vec(&ack).unwrap())
            .unwrap();
        let Event::Activated(ok) = self.event() else {
            panic!("missing switch reply")
        };
        ok
    }

    fn revoke(self) {
        self.generation.cancel();
        drop(self.commands);
        self.worker.join().unwrap().unwrap();
        assert!(matches!(
            self.events.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }
}

#[test]
fn concurrent_profiles_reject_late_success_after_removal_and_keep_other_pipe_live() {
    if windows::require_unelevated().is_err() {
        return;
    }
    let token = "d".repeat(32);
    for browser in [Browser::Chrome, Browser::Edge, Browser::Firefox] {
        let mut a = TestProfile::open(browser);
        let mut b = TestProfile::open(browser);
        a.snapshot(Some(&token));
        b.snapshot(Some(&token));
        a.request(&token, 2);
        assert!(matches!(a.event(), Event::Activated(false)));
        assert!(a.client.receive(512).unwrap().is_none());
        a.select(&token);
        assert!(b.client.receive(512).unwrap().is_none());
        b.select(&token);
        a.snapshot(None);
        a.snapshot(Some(&token));
        assert!(!a.acknowledge(&token), "late success after disappearance");
        a.commands.send(Command::Refresh).unwrap();
        a.expect(serde_json::json!({"op":"refresh"}));
        a.revoke();
        assert!(b.acknowledge(&token));
        b.commands.send(Command::Refresh).unwrap();
        b.expect(serde_json::json!({"op":"refresh"}));
        b.snapshot(Some(&token));
        b.revoke();
    }
}

#[test]
fn trusted_handshake_issues_once_and_resumes_after_pair_window() {
    if windows::require_unelevated().is_err() {
        return;
    }
    let key = "d".repeat(64);
    let short = &Operation::begin().id()[..16];
    for (code, protocol, accepted) in [
        (short, 3, true),
        (key.as_str(), 3, true),
        (key.as_str(), 2, false),
    ] {
        let name = tag(code).unwrap();
        let listener = LocalListener::bind(&name).unwrap();
        let mut client = Pipe::new(windows::connect_local(&name).unwrap());
        let hello = serde_json::json!({"browser":"Edge","code":code,"protocol":protocol});
        client.send(&serde_json::to_vec(&hello).unwrap()).unwrap();
        let generation = Generation::default();
        let (tx, rx) = mpsc::sync_channel(1);
        drop(tx);
        let deadline = if code == short {
            Instant::now() + PAIR_WINDOW
        } else {
            Instant::now()
        };
        let result = run(
            listener,
            code,
            deadline,
            Browser::Edge,
            &generation.begin(),
            rx,
            |event| {
                match event {
                    Event::Trust(reply) if code == short => reply.send(key.clone()).unwrap(),
                    Event::Ready => (),
                    _ => panic!("unexpected event"),
                }
                Ok(())
            },
        );
        assert_eq!(result.is_ok(), accepted);
        if accepted {
            let ready: serde_json::Value =
                serde_json::from_slice(&client.receive(512).unwrap().unwrap()).unwrap();
            assert_eq!(ready["op"], "ready");
            assert_eq!(
                ready["key"].as_str(),
                (code == short).then_some(key.as_str())
            );
        }
    }
}

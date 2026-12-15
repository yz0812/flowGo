//! A foreign executable cannot impersonate the desktop pipe server.
//! No browser, registration, real profile or desktop instance is needed.
#![cfg(windows)]
use flowgo_core::diagnostics::Operation;
use flowgo_platform::windows::{self, LocalListener};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    os::windows::process::CommandExt,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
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

fn relay(browser: &str, args: [String; 2]) {
    let code = &Operation::begin().id()[..16];
    let name = format!("{:x}", Sha256::digest(format!("flowGo/tabs/v1/{code}")));
    let _server = LocalListener::bind(&name[..32]).unwrap();
    let mut host = Host(
        Command::new(env!("CARGO_BIN_EXE_flowgo"))
            .args(args)
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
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
    // A different image path must fail even under the same user and logon.
    while host.0.try_wait().unwrap().is_none() {
        wait("reject foreign server");
    }
    let mut error = String::new();
    host.0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut error)
        .unwrap();
    assert!(error.contains("PermissionDenied"), "{browser}: {error}");
}

#[test]
fn native_hosts_reject_an_unrelated_server() {
    if windows::require_unelevated().is_err() {
        return;
    }
    for (browser, id) in [
        ("Chrome", option_env!("FLOWGO_CHROME_EXTENSION_ID")),
        ("Edge", option_env!("FLOWGO_EDGE_EXTENSION_ID")),
    ] {
        let id = id.unwrap_or("dcmhmjlioionjpocfddeclepbeldakoc");
        relay(
            browser,
            [
                format!("chrome-extension://{id}/"),
                "--parent-window=0".into(),
            ],
        );
    }
    let manifest = std::env::temp_dir().join("firefox-host.json");
    relay(
        "Firefox",
        [
            manifest.to_str().unwrap().into(),
            "tabs@flowgo.local".into(),
        ],
    );
}

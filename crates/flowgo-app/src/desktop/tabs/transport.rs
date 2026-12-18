//! Length-prefixed local Native Messaging. The host and desktop are the same
//! executable, and both ends verify the Windows user and interactive logon.
use super::{Browser, Command, Event, Message, Port, Tab};
use flowgo_core::Ticket;
use flowgo_platform::windows::{self, LocalListener};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::File,
    io::{self, Read, Write},
    path::Path,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
const DEVELOPMENT_ID: &str = "dcmhmjlioionjpocfddeclepbeldakoc";

pub(super) fn store_id(browser: Browser) -> Option<&'static str> {
    match browser {
        Browser::Chrome => option_env!("FLOWGO_CHROME_EXTENSION_ID"),
        Browser::Edge => option_env!("FLOWGO_EDGE_EXTENSION_ID"),
        Browser::Firefox => None,
    }
}

fn chromium_origin(id: &str) -> Option<String> {
    (id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b)))
        .then(|| format!("chrome-extension://{id}/"))
}

pub(super) fn origin(browser: Browser) -> Option<String> {
    if browser == Browser::Firefox {
        return None;
    }
    chromium_origin(store_id(browser).unwrap_or(DEVELOPMENT_ID))
}
pub(super) const ADDON: &str = "tabs@flowgo.local";
const MAX: usize = 256 * 1024;
const TICK: Duration = Duration::from_millis(80);
#[cfg(test)]
mod tests;
pub(super) const PAIR_WINDOW: Duration = Duration::from_secs(120);

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn disconnected() -> io::Error {
    io::ErrorKind::BrokenPipe.into()
}
fn tag(code: &str) -> io::Result<String> {
    if !matches!(code.len(), 16 | 64) || !code.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    Ok(format!("{:x}", Sha256::digest(format!("flowGo/tabs/v1/{code}")))[..32].to_owned())
}
struct Pipe {
    file: File,
    buffer: Vec<u8>,
}
impl Pipe {
    fn new(file: File) -> Self {
        Self {
            file,
            buffer: vec![],
        }
    }
    fn receive(&mut self, max: usize) -> io::Result<Option<Vec<u8>>> {
        let mut chunk = [0u8; 16384];
        loop {
            if self.buffer.len() >= 4 {
                let size = u32::from_le_bytes(self.buffer[..4].try_into().unwrap()) as usize;
                if size == 0 || size > max {
                    return Err(invalid());
                }
                if self.buffer.len() >= 4 + size {
                    let tail = self.buffer.split_off(4 + size);
                    let mut frame = std::mem::replace(&mut self.buffer, tail);
                    frame.drain(..4);
                    return Ok(Some(frame));
                }
            }
            if !windows::local_pipe_ready(&self.file)? {
                return Ok(None);
            }
            match self.file.read(&mut chunk) {
                Ok(0) => return Err(disconnected()),
                Ok(n) => self.buffer.extend_from_slice(&chunk[..n]),
                Err(e)
                    if e.kind() == io::ErrorKind::WouldBlock || e.raw_os_error() == Some(232) =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(e),
            }
        }
    }
    fn send(&mut self, data: &[u8]) -> io::Result<()> {
        let start = Instant::now();
        for mut part in [&(data.len() as u32).to_le_bytes()[..], data] {
            while !part.is_empty() {
                if start.elapsed() > Duration::from_secs(4) {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                match self.file.write(&part[..part.len().min(16384)]) {
                    Ok(0) => thread::sleep(Duration::from_millis(8)),
                    Ok(n) => part = &part[n..],
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(8))
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }
}

fn native_frame(max: usize) -> io::Result<Vec<u8>> {
    let mut size = [0u8; 4];
    let mut input = io::stdin().lock();
    input.read_exact(&mut size)?;
    let n = u32::from_le_bytes(size) as usize;
    if !(1..=max).contains(&n) {
        return Err(invalid());
    }
    let mut data = vec![0; n];
    input.read_exact(&mut data)?;
    Ok(data)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    code: String,
    browser: Browser,
    protocol: u8,
}
impl Hello {
    fn decode(frame: &[u8]) -> io::Result<Self> {
        let hello: Self = serde_json::from_slice(frame)?;
        if !matches!(hello.protocol, 2 | 3) || (hello.protocol == 2 && hello.code.len() != 16) {
            return Err(invalid());
        }
        Ok(hello)
    }
}
pub(crate) fn native_host() -> Option<io::Result<()>> {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    let [origin, extra] = args.as_slice() else {
        return None;
    };
    let gecko = extra == ADDON
        && Path::new(origin).is_absolute()
        && Path::new(origin)
            .file_name()
            .is_some_and(|n| n == "firefox-host.json");
    let chrome = [Browser::Chrome, Browser::Edge]
        .into_iter()
        .any(|b| self::origin(b).is_some_and(|s| origin == s.as_str()))
        && extra
            .to_str()?
            .strip_prefix("--parent-window=")
            .is_some_and(|v| v.parse::<u64>().is_ok());
    if !gecko && !chrome {
        return None;
    }
    std::panic::set_hook(Box::new(|_| {}));
    Some(relay(if gecko { None } else { Some(origin.to_str()?) }))
}
fn relay(caller: Option<&str>) -> io::Result<()> {
    windows::require_unelevated()?;
    let first = native_frame(256)?;
    let hello = Hello::decode(&first)?;
    if (hello.browser == Browser::Firefox) != caller.is_none()
        || origin(hello.browser).as_deref() != caller
    {
        return Err(invalid());
    }
    let mut file = Pipe::new(windows::connect_local(&tag(&hello.code)?)?);
    file.send(&first)?;
    // Blocking stdin is isolated so that revoking a grant can end the host
    // even when the extension is waiting for the next command.
    let (tx, rx) = mpsc::sync_channel(2);
    thread::Builder::new()
        .name("flowgo-tab-input".into())
        .spawn(move || {
            while let Ok(frame) = native_frame(MAX) {
                if tx.send(frame).is_err() {
                    break;
                }
            }
        })?;
    loop {
        match rx.recv_timeout(TICK) {
            Ok(data) => file.send(&data)?,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
        if let Some(data) = file.receive(512)? {
            let mut out = io::stdout().lock();
            out.write_all(&(data.len() as u32).to_le_bytes())?;
            out.write_all(&data)?;
            out.flush()?;
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum Incoming {
    Snapshot { tabs: Vec<Tab>, partial: bool },
    Activated { token: String, ok: bool },
    Alive,
    Revoke,
}

struct PendingSwitch {
    tab: Tab,
    sent: Instant,
    invalidated: bool,
}
pub(super) fn listen(
    code: String,
    since: Instant,
    browser: Browser,
    id: String,
    port: Port,
    ticket: Ticket,
) -> io::Result<mpsc::SyncSender<Command>> {
    windows::require_unelevated()?;
    let listener = LocalListener::bind(&tag(&code)?)?;
    let (tx, rx) = mpsc::sync_channel(4);
    thread::Builder::new()
        .name("flowgo-tab-source".into())
        .spawn(move || {
            let notify = |event| -> io::Result<()> {
                if !ticket.current() {
                    return Err(disconnected());
                }
                port.tx
                    .send(Message::BrowserTabs(id.clone(), event))
                    .map_err(|_| disconnected())?;
                port.wake.wake();
                Ok(())
            };
            let _ = run(
                listener,
                &code,
                since + PAIR_WINDOW,
                browser,
                &ticket,
                rx,
                notify,
            );
            let _ = notify(Event::Closed);
        })?;
    Ok(tx)
}
fn run(
    mut listener: LocalListener,
    code: &str,
    deadline: Instant,
    browser: Browser,
    ticket: &Ticket,
    commands: mpsc::Receiver<Command>,
    notify: impl Fn(Event) -> io::Result<()>,
) -> io::Result<()> {
    // Only the interactive code expires. A trusted listener still limits each hello.
    let expired = || code.len() == 16 && Instant::now() >= deadline;
    let mut pipe = loop {
        if !ticket.current() || expired() {
            return Err(disconnected());
        }
        if let Some(file) = listener.accept()? {
            break Pipe::new(file);
        }
        thread::sleep(TICK);
    };
    drop(listener);
    let connected = Instant::now();
    let protocol = loop {
        if !ticket.current() || expired() || connected.elapsed() >= Duration::from_secs(4) {
            return Err(disconnected());
        }
        if let Some(frame) = pipe.receive(256)? {
            let hello = Hello::decode(&frame)?;
            if hello.code != code || hello.browser != browser || expired() {
                return Err(invalid());
            }
            break hello.protocol;
        }
        thread::sleep(TICK);
    };
    let mut ready = serde_json::json!({"op":"ready"});
    if protocol == 3 && code.len() == 16 {
        let (tx, rx) = mpsc::sync_channel(1);
        notify(Event::Trust(tx))?;
        let key = rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| disconnected())?;
        ready["key"] = key.into();
    }
    notify(Event::Ready)?;
    if !ticket.current() {
        return Err(disconnected());
    }
    pipe.send(&serde_json::to_vec(&ready)?)?;
    let mut heard = Instant::now();
    let mut ping = heard;
    let mut snapshot_due = Some(heard);
    // Share the last complete list with the UI. It may have queued a switch
    // before it handled the snapshot already received on this pipe.
    let mut latest: std::sync::Arc<[Tab]> = Default::default();
    let mut switching: Option<PendingSwitch> = None;
    loop {
        if heard.elapsed() > Duration::from_secs(55)
            || snapshot_due.is_some_and(|d| d.elapsed() > Duration::from_secs(12))
            || switching
                .as_ref()
                .is_some_and(|pending| pending.sent.elapsed() > Duration::from_secs(10))
        {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if ping.elapsed() > Duration::from_secs(20) {
            pipe.send(br#"{"op":"ping"}"#)?;
            ping = Instant::now();
        }
        if let Some(frame) = pipe.receive(MAX)? {
            heard = Instant::now();
            match serde_json::from_slice(&frame)? {
                Incoming::Snapshot { tabs, partial } => {
                    if !Tab::valid(&tabs) {
                        return Err(invalid());
                    }
                    snapshot_due = None;
                    latest = tabs.into();
                    if let Some(pending) = &mut switching {
                        // Once lost, the old selection cannot be revived by a
                        // later snapshot reusing the same token or position.
                        pending.invalidated |= !latest.contains(&pending.tab);
                    }
                    notify(Event::Snapshot(latest.clone(), partial))?;
                }
                Incoming::Activated { token, ok } => {
                    let pending = switching.take().ok_or_else(invalid)?;
                    if pending.tab.token != token {
                        return Err(invalid());
                    }
                    notify(Event::Activated(ok && !pending.invalidated))?;
                }
                Incoming::Alive => (),
                Incoming::Revoke if protocol == 3 => {
                    notify(Event::Revoke)?;
                    return Ok(());
                }
                Incoming::Revoke => return Err(invalid()),
            }
        }
        match commands.recv_timeout(TICK) {
            Ok(cmd) => {
                let message = match cmd {
                    Command::Revoke => {
                        if protocol == 3 {
                            pipe.send(br#"{"op":"revoke"}"#)?;
                        }
                        break;
                    }
                    _ if !ticket.current() => break,
                    Command::Refresh => {
                        snapshot_due = Some(Instant::now());
                        serde_json::json!({"op":"refresh"})
                    }
                    Command::Select(tab) => {
                        if switching.is_some() {
                            return Err(invalid());
                        }
                        if !latest.contains(&tab) {
                            notify(Event::Activated(false))?;
                            continue;
                        }
                        let message = serde_json::json!({"op":"select","token":tab.token});
                        switching = Some(PendingSwitch {
                            tab,
                            sent: Instant::now(),
                            invalidated: false,
                        });
                        message
                    }
                };
                pipe.send(&serde_json::to_vec(&message)?)?;
            }
            Err(mpsc::RecvTimeoutError::Timeout) if ticket.current() => (),
            _ => break,
        }
    }
    Ok(())
}

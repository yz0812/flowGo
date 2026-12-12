use super::{Host, MAX_REQUEST, TICK, tag};
use crate::{Client, wire};
use flowgo_platform::windows::connect_local;
use serde_json::Value;
use std::{
    env,
    fs::File,
    io::{self, BufRead, Read, Write},
    path::Path,
    sync::mpsc::{self, TryRecvError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use uuid::Uuid;
const MAX_REPLY: usize = 3 * 1024 * 1024;
#[cfg(test)]
mod tests;

struct Channel {
    file: File,
    buffer: Vec<u8>,
}
impl Channel {
    fn new(file: File) -> Self {
        Self {
            file,
            buffer: vec![],
        }
    }
    fn read(&mut self, max: usize) -> io::Result<Option<Vec<u8>>> {
        let mut bytes = [0u8; 16384];
        loop {
            if let Some(end) = self.buffer.iter().position(|b| *b == b'\n') {
                if end > max {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                let mut line = self.buffer.drain(..=end).collect::<Vec<_>>();
                line.pop();
                return Ok(Some(line));
            }
            if self.buffer.len() > max {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if !flowgo_platform::windows::local_pipe_ready(&self.file)? {
                return Ok(None);
            }
            match self.file.read(&mut bytes) {
                Ok(0) => return Err(io::ErrorKind::BrokenPipe.into()),
                Ok(n) => self.buffer.extend_from_slice(&bytes[..n]),
                Err(e)
                    if e.raw_os_error() == Some(232) || e.kind() == io::ErrorKind::WouldBlock =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(e),
            }
        }
    }
    fn wait(&mut self, max: usize, active: impl Fn() -> bool) -> io::Result<Vec<u8>> {
        let start = Instant::now();
        while active() && start.elapsed() < Duration::from_secs(3) {
            if let Some(line) = self.read(max)? {
                return Ok(line);
            }
            thread::sleep(TICK);
        }
        Err(io::ErrorKind::TimedOut.into())
    }
    fn send(&mut self, line: &[u8], active: impl Fn() -> bool) -> io::Result<()> {
        let start = Instant::now();
        for mut bytes in [line, &b"\n"[..]] {
            while !bytes.is_empty() {
                if !active() || start.elapsed() > Duration::from_secs(4) {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                match self.file.write(&bytes[..bytes.len().min(16384)]) {
                    Ok(0) => thread::sleep(TICK),
                    Ok(n) => bytes = &bytes[n..],
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(TICK),
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }
}

struct Session<'a> {
    host: &'a Host,
    client: Client,
    prefix: String,
    jobs: Vec<JoinHandle<()>>,
}
impl Drop for Session<'_> {
    fn drop(&mut self) {
        while self.jobs.iter().any(|t| !t.is_finished()) {
            self.host.registry.cancel_channel(self.client, &self.prefix);
            thread::sleep(TICK);
        }
    }
}

pub(super) fn serve(host: &Host, file: File) -> io::Result<()> {
    let mut pipe = Channel::new(file);
    let key = pipe.wait(80, || host.active())?;
    let Ok(client) = host
        .registry
        .authenticate(std::str::from_utf8(&key).unwrap_or(""))
    else {
        pipe.send(b"denied", || host.active())?;
        return Ok(());
    };
    drop(key);
    let mut session = Session {
        host,
        client,
        prefix: format!("{}:", Uuid::new_v4()),
        jobs: Vec::new(),
    };
    let active = || host.active() && host.registry.grant(client).is_some();
    pipe.send(b"ok", active)?;
    let (tx, rx) = mpsc::sync_channel::<Value>(8);
    let mut initialized = false;
    while active() {
        while let Ok(reply) = rx.try_recv() {
            pipe.send(reply.to_string().as_bytes(), active)?;
        }
        let Some(line) = pipe.read(MAX_REQUEST)? else {
            thread::sleep(TICK);
            continue;
        };
        let value = match wire::parse(&line) {
            Ok(v) => v,
            Err(e) => {
                pipe.send(e.to_string().as_bytes(), active)?;
                continue;
            }
        };
        session.jobs.retain(|j| !j.is_finished());
        if value["method"] == "tools/call" && initialized && session.jobs.len() < 4 {
            let registry = host.registry.clone();
            let prefix = session.prefix.clone();
            let tx = tx.clone();
            session.jobs.push(
                thread::Builder::new()
                    .name("mcp-call".into())
                    .spawn(move || {
                        if let Some(reply) = registry.dispatch(client, &prefix, &value) {
                            let _ = tx.try_send(reply);
                        }
                    })?,
            );
        } else {
            let init = value["method"] == "initialize";
            let reply = if !init && !initialized && value["method"] != "ping" {
                Some(wire::problem(-32002, "NOT_INITIALIZED"))
            } else if value["method"] == "tools/call" {
                Some(wire::problem(-32000, "BUSY"))
            } else {
                host.registry.dispatch(client, &session.prefix, &value)
            };
            if let Some(mut result) = reply {
                if init {
                    initialized = result.get("result").is_some();
                }
                if result["id"].is_null() && value["id"].is_number() {
                    result["id"] = value["id"].clone();
                }
                pipe.send(result.to_string().as_bytes(), active)?;
            }
        }
    }
    Ok(())
}

fn connect(private: &Path, key: &str) -> io::Result<Channel> {
    if key.len() != 67 || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut pipe = Channel::new(connect_local(&tag(private))?);
    pipe.send(key.as_bytes(), || true)?;
    if pipe.wait(12, || true)? != b"ok" {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(pipe)
}

/// A separate invocation forwards stdin only. The desktop must already be running.
pub fn forward_stdio(private: &Path) -> io::Result<()> {
    let key = env::var("FLOWGO_MCP_TOKEN").unwrap_or_default();
    let mut pipe=connect(private,&key).map_err(|_|io::Error::other(
        "请启动同一用户的普通权限 flowGo，在 MCP 设置启用 stdio，并指定有效的 FLOWGO_MCP_TOKEN。"))?;
    drop(key);
    let (tx, rx) = mpsc::sync_channel(4);
    thread::Builder::new()
        .name("mcp-stdin".into())
        .spawn(move || {
            let mut input = io::stdin().lock();
            loop {
                let mut line = Vec::new();
                let Ok(n) = input
                    .by_ref()
                    .take(MAX_REQUEST as u64 + 2)
                    .read_until(b'\n', &mut line)
                else {
                    break;
                };
                if n == 0 || n > MAX_REQUEST + 1 {
                    break;
                }
                while matches!(line.last(), Some(b'\n' | b'\r')) {
                    line.pop();
                }
                if tx.send(line).is_err() {
                    break;
                }
            }
        })?;
    let mut output = io::stdout().lock();
    loop {
        match rx.try_recv() {
            Ok(bytes) => pipe.send(&bytes, || true)?,
            Err(TryRecvError::Disconnected) => return Ok(()),
            Err(TryRecvError::Empty) => (),
        }
        match pipe.read(MAX_REPLY) {
            Ok(Some(reply)) => {
                output.write_all(&reply)?;
                output.write_all(b"\n")?;
                output.flush()?;
            }
            Ok(None) => thread::sleep(TICK),
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
            Err(e) => return Err(e),
        }
    }
}

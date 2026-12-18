//! Owned by the desktop. No autostart, auto-indexing, or independent daemon.
use crate::Registry;
use flowgo_platform::windows::LocalListener;
use sha2::{Digest, Sha256};
use std::{
    io,
    net::{Ipv4Addr, TcpListener},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
mod http;
mod pipe;
pub use pipe::forward_stdio;

const MAX_REQUEST: usize = 65536;
const TICK: Duration = Duration::from_millis(12);
const MAX_CONNECTIONS: usize = 16;
fn tag(private: &Path) -> String {
    let digest = Sha256::digest(private.as_os_str().as_encoded_bytes());
    format!("{digest:x}")[..32].to_owned()
}
#[derive(Clone)]
struct Host {
    registry: Registry,
    stop: Arc<AtomicBool>,
}
impl Host {
    fn active(&self) -> bool {
        !self.stop.load(Ordering::Acquire)
    }
    fn listen(&self, http: Option<TcpListener>, mut local: Option<LocalListener>) {
        let mut threads: Vec<JoinHandle<()>> = Vec::new();
        while self.active() {
            threads.retain(|t| !t.is_finished());
            if threads.len() < MAX_CONNECTIONS
                && let Some(socket) = &http
                && let Ok((stream, peer)) = socket.accept()
                && peer.ip().is_loopback()
            {
                let host = self.clone();
                if let Ok(t) = thread::Builder::new()
                    .name("mcp-http".into())
                    .spawn(move || {
                        let _ = http::serve(&host, stream);
                    })
                {
                    threads.push(t);
                }
            }
            if threads.len() < MAX_CONNECTIONS
                && let Some(listener) = local.as_mut()
                && let Ok(Some(file)) = listener.accept()
            {
                let host = self.clone();
                if let Ok(t) = thread::Builder::new()
                    .name("mcp-pipe".into())
                    .spawn(move || {
                        let _ = pipe::serve(&host, file);
                    })
                {
                    threads.push(t);
                }
            }
            thread::sleep(TICK);
        }
        drop((http, local));
        for t in threads {
            let _ = t.join();
        }
    }
}

pub struct Server {
    host: Host,
    thread: Option<JoinHandle<()>>,
    port: Option<u16>,
    pipe: bool,
}
impl Server {
    pub fn start(registry: &Registry, port: Option<u16>, stdio: Option<&Path>) -> io::Result<Self> {
        if port.is_none() && stdio.is_none() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let listener = port
            .map(|p| TcpListener::bind((Ipv4Addr::LOCALHOST, p)))
            .transpose()?;
        let port = if let Some(l) = &listener {
            l.set_nonblocking(true)?;
            Some(l.local_addr()?.port())
        } else {
            None
        };
        let local = stdio.map(|p| LocalListener::bind_mcp(&tag(p))).transpose()?;
        let host = Host {
            registry: registry.clone(),
            stop: Arc::default(),
        };
        let worker = host.clone();
        registry.online()?;
        let thread = thread::Builder::new()
            .name("mcp-local".into())
            .spawn(move || worker.listen(listener, local))
            .inspect_err(|_| registry.offline())?;
        Ok(Self {
            host,
            thread: Some(thread),
            port,
            pipe: stdio.is_some(),
        })
    }
    pub fn port(&self) -> Option<u16> {
        self.port
    }
    pub fn stdio(&self) -> bool {
        self.pipe
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.host.stop.store(true, Ordering::Release);
        self.host.registry.offline();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

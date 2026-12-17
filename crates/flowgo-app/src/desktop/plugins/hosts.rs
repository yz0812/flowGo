//! Adapters from the WASM and stdio runtimes to the desktop `Host` trait.
use super::Host;
use flowgo_core::Preferences;
use flowgo_plugin::{Item, Manifest, Query, Reply};
use flowgo_plugin_rpc::{RpcHost, RuntimePaths};
use flowgo_plugin_wasm::WasmHost;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    thread,
    time::Duration,
};

/// Stdio processes idle longer than this are shut down.
const IDLE: Duration = Duration::from_secs(10 * 60);

pub(in crate::desktop) struct Wasm {
    host: WasmHost,
    /// `flowgo-wasmc.exe` next to the running executable or in `<data>/tools`. Without it
    /// only plugins that were already precompiled can run.
    wasmc: Option<PathBuf>,
    /// Serializes precompilation so install and a first query never compile twice.
    compiling: Mutex<()>,
}

impl Wasm {
    pub fn new(root: &Path, english: bool) -> Option<Self> {
        let locale = if english { "en-US" } else { "zh-CN" };
        let host = WasmHost::new(root.join("plugin-cache"), root.join("plugin-data"), locale.into()).ok()?;
        let beside = std::env::current_exe()
            .ok()
            .and_then(|p| Some(p.parent()?.join("flowgo-wasmc.exe")));
        let wasmc = beside
            .into_iter()
            .chain([root.join("tools").join("flowgo-wasmc.exe")])
            .find(|p| p.is_file());
        Some(Self {
            host,
            wasmc,
            compiling: Mutex::new(()),
        })
    }

    fn ensure(&self, dir: &Path, m: &Manifest) -> Result<(), String> {
        if self.host.cached(m, dir).is_some() {
            return Ok(());
        }
        let _guard = self.compiling.lock().unwrap_or_else(|e| e.into_inner());
        if self.host.cached(m, dir).is_some() {
            return Ok(());
        }
        let wasmc = self
            .wasmc
            .as_deref()
            .ok_or("缺少 flowgo-wasmc.exe，无法编译 WASM 插件")?;
        self.host.precompile(wasmc, dir, m).map(|_| ()).map_err(|e| e.to_string())
    }
}

impl Host for Wasm {
    fn query(&self, dir: &Path, m: &Manifest, q: &Query, timeout: Duration) -> Result<Vec<Item>, String> {
        self.ensure(dir, m)?;
        self.host.query(dir, m, q, timeout).map_err(|e| e.to_string())
    }
    fn action(
        &self,
        dir: &Path,
        m: &Manifest,
        feature: &str,
        id: &str,
        value: &str,
        timeout: Duration,
    ) -> Result<Reply, String> {
        self.ensure(dir, m)?;
        self.host
            .action(dir, m, feature, id, value, timeout)
            .map_err(|e| e.to_string())
    }
    fn prepare(&self, dir: &Path, m: &Manifest) -> Result<(), String> {
        self.ensure(dir, m)
    }
    fn unload(&self, id: &str) {
        self.host.unload(id)
    }
    fn status(&self, id: &str) -> Option<String> {
        self.host.last_error(id)
    }
}

pub(in crate::desktop) struct Rpc {
    host: Arc<RpcHost>,
}

fn paths(p: &Preferences) -> RuntimePaths {
    RuntimePaths {
        node: p.plugins.node.clone(),
        python: p.plugins.python.clone(),
    }
}

impl Rpc {
    pub fn new(root: &Path, p: &Preferences) -> Self {
        let host = Arc::new(RpcHost::new(root.join("plugin-data"), paths(p)));
        let weak: Weak<RpcHost> = Arc::downgrade(&host);
        let _ = thread::Builder::new()
            .name("flowgo-plugin-reaper".into())
            .spawn(move || {
                loop {
                    thread::sleep(Duration::from_secs(60));
                    let Some(host) = weak.upgrade() else { break };
                    host.reap_idle(IDLE);
                }
            });
        Self { host }
    }
}

impl Drop for Rpc {
    fn drop(&mut self) {
        self.host.stop_all();
    }
}

impl Host for Rpc {
    fn query(&self, dir: &Path, m: &Manifest, q: &Query, timeout: Duration) -> Result<Vec<Item>, String> {
        self.host.query(dir, m, q, timeout).map_err(|e| e.to_string())
    }
    fn action(
        &self,
        dir: &Path,
        m: &Manifest,
        feature: &str,
        id: &str,
        value: &str,
        timeout: Duration,
    ) -> Result<Reply, String> {
        self.host
            .action(dir, m, feature, id, value, timeout)
            .map_err(|e| e.to_string())
    }
    fn configure(&self, p: &Preferences) {
        self.host.set_paths(paths(p));
    }
    fn unload(&self, id: &str) {
        self.host.stop(id)
    }
    fn status(&self, id: &str) -> Option<String> {
        self.host.last_error(id)
    }
}

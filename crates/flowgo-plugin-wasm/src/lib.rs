//! flowGo 外部插件的「WASM 组件快速通道」宿主。
//!
//! # 架构
//! - 插件是实现 `wit/plugin.wit` 中 `plugin` world 的 WebAssembly 组件（`plugin.wasm`）。
//! - 安装时由独立的 `flowgo-wasmc` 可执行文件（带 cranelift）把组件预编译成 `.cwasm`
//!   写入缓存目录；本 crate 只依赖 wasmtime 运行时（不带编译器、WASI、async），
//!   体积增量很小。
//! - 每个插件一个常驻 `Store` + 实例，用互斥锁串行化调用；用 epoch 中断实现超时；
//!   trap 后丢弃实例，连续 3 次 trap/超时后禁用该插件，直到 [`WasmHost::unload`]。
//!
//! # 缓存兼容性
//! `Engine::precompile_compatibility_hash` 只有在开启编译器 feature 时才可用，宿主拿不到，
//! 因此缓存文件名中的兼容哈希由 [`compat_key`] 计算：wasmtime 版本、[`engine_config`] 的修订号、
//! 目标架构/系统。真正的 ISA/tunables 兼容性由 wasmtime 在反序列化时再校验一次，
//! 不兼容会返回 [`Error::Load`]，此时重新调用 [`WasmHost::precompile`] 即可。
mod convert;
mod kv;

use flowgo_plugin::{Item, Manifest, Query, Reply, Runtime};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder, Trap, WasmFeatures};

pub use kv::{MAX_BYTES as KV_MAX_BYTES, MAX_KEYS as KV_MAX_KEYS};

pub(crate) mod bindings {
    wasmtime::component::bindgen!({
        world: "plugin",
        path: "wit",
    });
}

use bindings::flowgo::plugin::host as wit_host;
use bindings::{Plugin, PluginPre};

/// 与 `Cargo.toml` 中固定的 wasmtime 版本一致（`=51.0.1`）。升级 wasmtime 时同步修改。
pub const WASMTIME_VERSION: &str = "51.0.1";
/// [`engine_config`] 的修订号：修改引擎配置时加一，使旧缓存失效。
pub const CONFIG_REVISION: u32 = 1;
/// 预编译输入（组件）的大小上限。
pub const MAX_WASM: u64 = 32 * 1024 * 1024;
/// 每个插件实例的线性内存上限。
pub const MAX_MEMORY: usize = 64 * 1024 * 1024;
/// epoch 线程的节拍。
pub const TICK: Duration = Duration::from_millis(10);
/// 连续 trap/超时达到该次数后禁用插件。
pub const MAX_STRIKES: u32 = 3;
const MAX_LOGS: usize = 50;
const MAX_LOG_LEN: usize = 2048;

/// 宿主与 `flowgo-wasmc` 共用的引擎配置。
///
/// wasmc 在此配置上不做任何修改即可产出宿主可加载的产物：两边的 wasm feature 集合都在这里显式固定，
/// 不依赖 wasmtime 编译期 feature 推导的默认值。
pub fn engine_config() -> Config {
    let mut c = Config::new();
    c.epoch_interruption(true);
    // 回溯细节默认读取环境变量，这里固定关闭，避免运行环境影响行为。
    c.wasm_backtrace_details(wasmtime::WasmBacktraceDetails::Disable);
    // 插件只需要 MVP + 常见的稳定提案（多返回值、批量内存、引用类型、SIMD、尾调用等），
    // 关闭线程、GC、异常、memory64、多内存、栈切换、组件异步等用不到的提案。
    let off = WasmFeatures::THREADS
        | WasmFeatures::SHARED_EVERYTHING_THREADS
        | WasmFeatures::GC
        | WasmFeatures::GC_TYPES
        | WasmFeatures::FUNCTION_REFERENCES
        | WasmFeatures::EXCEPTIONS
        | WasmFeatures::LEGACY_EXCEPTIONS
        | WasmFeatures::MEMORY64
        | WasmFeatures::MULTI_MEMORY
        | WasmFeatures::STACK_SWITCHING
        | WasmFeatures::CUSTOM_PAGE_SIZES
        | WasmFeatures::WIDE_ARITHMETIC
        | WasmFeatures::RELAXED_SIMD
        | WasmFeatures::CM_ASYNC
        | WasmFeatures::CM_ASYNC_STACKFUL
        | WasmFeatures::CM_MORE_ASYNC_BUILTINS
        | WasmFeatures::CM_THREADING
        | WasmFeatures::CM_ERROR_CONTEXT
        | WasmFeatures::CM_GC
        | WasmFeatures::CM64;
    c.wasm_features(off, false);
    c.wasm_component_model(true);
    c
}

/// 缓存兼容键（FNV-1a 64），参与缓存文件名。见 crate 文档「缓存兼容性」。
pub fn compat_key() -> u64 {
    let s = format!(
        "wasmtime={WASMTIME_VERSION};rev={CONFIG_REVISION};arch={};os={};ptr={}",
        std::env::consts::ARCH,
        std::env::consts::OS,
        usize::BITS
    );
    fnv(s.as_bytes())
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// 调用超过时限被 epoch 中断。
    Timeout,
    /// 插件执行时 trap（panic、越界、内存超限等）。
    Trap(String),
    /// 预编译失败。
    Compile(String),
    /// 缓存缺失、损坏或与当前引擎不兼容，或实例化前的链接失败。
    Load(String),
    /// 连续失败后被禁用，直到 unload。
    Disabled(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout => f.write_str("插件执行超时"),
            Self::Trap(m) => write!(f, "插件执行出错：{m}"),
            Self::Compile(m) => write!(f, "插件编译失败：{m}"),
            Self::Load(m) => write!(f, "插件加载失败：{m}"),
            Self::Disabled(m) => write!(f, "插件已被停用：{m}"),
        }
    }
}

impl std::error::Error for Error {}

/// Store 中的宿主状态，实现 `host` 接口。
struct State {
    limits: StoreLimits,
    locale: String,
    logs: Arc<Mutex<VecDeque<String>>>,
    kv: kv::Kv,
}

impl wit_host::Host for State {
    fn log(&mut self, level: wit_host::Level, message: String) {
        let tag = match level {
            wit_host::Level::Info => "INFO",
            wit_host::Level::Warn => "WARN",
            wit_host::Level::Error => "ERROR",
        };
        let mut line = format!("[{tag}] {message}");
        if line.len() > MAX_LOG_LEN {
            let mut end = MAX_LOG_LEN;
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            line.truncate(end);
            line.push('…');
        }
        push_log(&self.logs, line);
    }

    fn now_ms(&mut self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64)
    }

    fn locale(&mut self) -> String {
        self.locale.clone()
    }

    fn kv_get(&mut self, key: String) -> Option<String> {
        self.kv.get(&key)
    }

    fn kv_set(&mut self, key: String, value: String) -> bool {
        self.kv.set(&key, &value)
    }
}

impl bindings::flowgo::plugin::types::Host for State {}

fn push_log(logs: &Mutex<VecDeque<String>>, line: String) {
    let mut logs = lock(logs);
    if logs.len() >= MAX_LOGS {
        logs.pop_front();
    }
    logs.push_back(line);
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 已实例化的插件。
struct Live {
    store: Store<State>,
    bindings: Plugin,
}

/// 单个插件的运行状态。
struct Slot {
    /// 当前加载的 `.cwasm`；插件升级后路径变化会触发重新加载。
    path: Option<PathBuf>,
    pre: Option<PluginPre<State>>,
    live: Option<Live>,
    strikes: u32,
    disabled: Option<String>,
    last_error: Option<String>,
    logs: Arc<Mutex<VecDeque<String>>>,
}

impl Slot {
    fn new() -> Self {
        Self {
            path: None,
            pre: None,
            live: None,
            strikes: 0,
            disabled: None,
            last_error: None,
            logs: Arc::default(),
        }
    }
}

/// WASM 插件宿主。`Send + Sync`，可在多个后台线程共享。
pub struct WasmHost {
    engine: Engine,
    linker: Linker<State>,
    cache_dir: PathBuf,
    data_root: PathBuf,
    locale: String,
    slots: Mutex<HashMap<String, Arc<Mutex<Slot>>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for WasmHost {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// 插件 id 会拼进路径，这里再做一次防御性校验（manifest 校验之外）。
fn safe_id(id: &str) -> Result<&str, Error> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_'));
    if ok {
        Ok(id)
    } else {
        Err(Error::Load(format!("插件 id 无效：{id}")))
    }
}

/// 入口 wasm 的「大小 + 修改时间」指纹。
fn stamp(entry: &Path) -> Option<u64> {
    let meta = std::fs::metadata(entry).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut buf = meta.len().to_le_bytes().to_vec();
    buf.extend_from_slice(&mtime.to_le_bytes());
    Some(fnv(&buf))
}

fn describe(e: &wasmtime::Error) -> String {
    format!("{e:?}")
}

/// 把调用失败分类为超时或 trap。
fn classify(e: &wasmtime::Error) -> Error {
    if e.downcast_ref::<Trap>() == Some(&Trap::Interrupt) {
        Error::Timeout
    } else {
        Error::Trap(describe(e))
    }
}

/// epoch 截止时间：ceil(timeout / TICK)，至少 1 个节拍。
fn ticks(timeout: Duration) -> u64 {
    let t = TICK.as_nanos();
    (timeout.as_nanos().div_ceil(t)).max(1) as u64
}

impl WasmHost {
    /// 创建宿主并启动 epoch 线程（每 10ms 推进一次 epoch）。
    pub fn new(cache_dir: PathBuf, data_root: PathBuf, locale: String) -> Result<Self, Error> {
        let engine = Engine::new(&engine_config()).map_err(|e| Error::Load(describe(&e)))?;
        let mut linker = Linker::new(&engine);
        Plugin::add_to_linker::<_, HasSelf<_>>(&mut linker, |s| s)
            .map_err(|e| Error::Load(describe(&e)))?;

        let stop = Arc::new(AtomicBool::new(false));
        let weak = engine.weak();
        let flag = stop.clone();
        std::thread::Builder::new()
            .name("flowgo-wasm-epoch".into())
            .spawn(move || {
                // 按实际流逝时间补齐节拍：Windows 下 sleep 精度约 15.6ms，
                // 直接每次 +1 会让超时变长约 1.5 倍。
                let start = Instant::now();
                let mut done: u128 = 0;
                while !flag.load(Ordering::Relaxed) {
                    std::thread::sleep(TICK);
                    let Some(engine) = weak.upgrade() else { break };
                    let due = start.elapsed().as_nanos() / TICK.as_nanos();
                    while done < due {
                        engine.increment_epoch();
                        done += 1;
                    }
                }
            })
            .map_err(|e| Error::Load(format!("无法启动 epoch 线程：{e}")))?;

        Ok(Self {
            engine,
            linker,
            cache_dir,
            data_root,
            locale,
            slots: Mutex::default(),
            stop,
        })
    }

    /// `cache_dir/<plugin-id>/<wasm 指纹>-<兼容键>.cwasm`。
    fn cache_path(&self, manifest: &Manifest, dir: &Path) -> Option<PathBuf> {
        let id = safe_id(&manifest.id).ok()?;
        let stamp = stamp(&manifest.entry(dir))?;
        Some(
            self.cache_dir
                .join(id)
                .join(format!("{stamp:016x}-{:016x}.cwasm", compat_key())),
        )
    }

    /// 缓存存在且未过期（wasm 大小、修改时间、兼容键都一致）时返回 `.cwasm` 路径。
    pub fn cached(&self, manifest: &Manifest, dir: &Path) -> Option<PathBuf> {
        self.cache_path(manifest, dir).filter(|p| p.is_file())
    }

    /// 安装时调用：执行 `wasmc` 把 `dir/main` 编译到缓存，返回 `.cwasm` 路径；已存在且兼容则直接返回。
    pub fn precompile(&self, wasmc: &Path, dir: &Path, manifest: &Manifest) -> Result<PathBuf, Error> {
        if manifest.runtime != Runtime::Wasm {
            return Err(Error::Compile("插件运行时不是 wasm".into()));
        }
        let id = safe_id(&manifest.id).map_err(|_| Error::Compile(format!("插件 id 无效：{}", manifest.id)))?;
        let entry = manifest.entry(dir);
        let meta = std::fs::metadata(&entry)
            .map_err(|_| Error::Compile(format!("找不到入口文件 {}", entry.display())))?;
        if meta.len() > MAX_WASM {
            return Err(Error::Compile("入口文件超过 32 MiB".into()));
        }
        let out = self
            .cache_path(manifest, dir)
            .ok_or_else(|| Error::Compile("无法读取入口文件信息".into()))?;
        if out.is_file() {
            return Ok(out);
        }
        let parent = out.parent().expect("缓存路径必有父目录");
        std::fs::create_dir_all(parent)
            .map_err(|e| Error::Compile(format!("无法创建缓存目录：{e}")))?;

        let mut cmd = Command::new(wasmc);
        cmd.arg(&entry).arg(&out);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let output = cmd
            .output()
            .map_err(|e| Error::Compile(format!("无法运行 {}：{e}", wasmc.display())))?;
        if !output.status.success() {
            let msg = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let msg = if msg.is_empty() {
                format!("flowgo-wasmc 退出码 {:?}", output.status.code())
            } else {
                msg
            };
            let err = Error::Compile(msg);
            self.record_error(id, &err);
            return Err(err);
        }
        if !out.is_file() {
            return Err(Error::Compile("flowgo-wasmc 没有生成输出文件".into()));
        }
        // 清理同一插件的旧缓存；正在被映射的文件删除会失败，忽略即可，下次安装再清。
        if let Ok(entries) = std::fs::read_dir(parent) {
            for e in entries.flatten() {
                // 另一个 wasmc 进程可能正在写入 `.tmp-<pid>`，不能删除。
                let in_progress = e.file_name().to_str().is_some_and(|n| n.contains(".tmp-"));
                if e.path() != out && !in_progress {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        Ok(out)
    }

    fn slot(&self, id: &str) -> Arc<Mutex<Slot>> {
        lock(&self.slots)
            .entry(id.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(Slot::new())))
            .clone()
    }

    fn record_error(&self, id: &str, err: &Error) {
        lock(&self.slot(id)).last_error = Some(err.to_string());
    }

    /// 确保插件已实例化并初始化，然后在实例上执行 `f`。处理超时、trap、禁用等记账。
    fn with_instance<R>(
        &self,
        dir: &Path,
        manifest: &Manifest,
        timeout: Duration,
        f: impl FnOnce(&mut Live) -> wasmtime::Result<R>,
    ) -> Result<R, Error> {
        let id = safe_id(&manifest.id)?;
        let slot = self.slot(id);
        let mut slot = lock(&slot);
        if let Some(reason) = &slot.disabled {
            return Err(Error::Disabled(reason.clone()));
        }
        let result = self.run(&mut slot, id, dir, manifest, timeout, f);
        match &result {
            Ok(_) => slot.strikes = 0,
            Err(e) => {
                slot.last_error = Some(e.to_string());
                if matches!(e, Error::Timeout | Error::Trap(_)) {
                    // trap 后实例状态不可信，丢弃；下次调用重新实例化。
                    slot.live = None;
                    slot.strikes += 1;
                    if slot.strikes >= MAX_STRIKES {
                        let reason = format!("连续 {} 次执行失败，最后一次：{e}", slot.strikes);
                        push_log(&slot.logs, format!("[HOST] {reason}"));
                        slot.disabled = Some(reason);
                    }
                }
            }
        }
        result
    }

    fn run<R>(
        &self,
        slot: &mut Slot,
        id: &str,
        dir: &Path,
        manifest: &Manifest,
        timeout: Duration,
        f: impl FnOnce(&mut Live) -> wasmtime::Result<R>,
    ) -> Result<R, Error> {
        let path = self
            .cached(manifest, dir)
            .ok_or_else(|| Error::Load("没有可用的预编译缓存，请重新安装插件".into()))?;
        if slot.path.as_ref() != Some(&path) {
            slot.pre = None;
            slot.live = None;
            slot.path = None;
        }
        if slot.pre.is_none() {
            // SAFETY: `deserialize_file` 会把文件映射为可执行代码，前提是文件确实由 wasmtime
            // 产出且未被篡改。这里的 `.cwasm` 只由本机的 flowgo-wasmc 用相同的 `engine_config()`
            // 写入 flowGo 私有缓存目录（文件名带 wasm 指纹与兼容键），不接受插件包或网络提供的
            // 预编译文件；wasmtime 还会校验头部、版本、目标与编译选项，损坏的文件返回错误。
            let component = unsafe { Component::deserialize_file(&self.engine, &path) }
                .map_err(|e| Error::Load(describe(&e)))?;
            let pre = self
                .linker
                .instantiate_pre(&component)
                .and_then(PluginPre::new)
                .map_err(|e| Error::Load(describe(&e)))?;
            slot.pre = Some(pre);
            slot.path = Some(path);
        }
        if slot.live.is_none() {
            let state = State {
                limits: StoreLimitsBuilder::new()
                    .memory_size(MAX_MEMORY)
                    .memories(4)
                    .tables(16)
                    .table_elements(100_000)
                    .instances(32)
                    .build(),
                locale: self.locale.clone(),
                logs: slot.logs.clone(),
                kv: kv::Kv::new(self.data_root.join(id).join("kv.json")),
            };
            let mut store = Store::new(&self.engine, state);
            store.limiter(|s| &mut s.limits);
            store.set_epoch_deadline(ticks(timeout));
            let pre = slot.pre.as_ref().expect("上面已经加载");
            let bindings = pre.instantiate(&mut store).map_err(|e| classify(&e))?;
            store.set_epoch_deadline(ticks(timeout));
            match bindings.call_init(&mut store, "{}") {
                Ok(Ok(())) => {}
                Ok(Err(msg)) => return Err(Error::Load(format!("init 返回错误：{msg}"))),
                Err(e) => return Err(classify(&e)),
            }
            slot.live = Some(Live { store, bindings });
        }
        let live = slot.live.as_mut().expect("上面已经实例化");
        live.store.set_epoch_deadline(ticks(timeout));
        f(live).map_err(|e| classify(&e))
    }

    /// 阻塞调用插件的 `query`（主程序在后台线程调用）。结果截断到 `MAX_ITEMS`。
    pub fn query(
        &self,
        dir: &Path,
        manifest: &Manifest,
        q: &Query,
        timeout: Duration,
    ) -> Result<Vec<Item>, Error> {
        let wq = convert::query_to_wit(q);
        self.with_instance(dir, manifest, timeout, |live| {
            live.bindings.call_query(&mut live.store, &wq)
        })
        .map(convert::items_from_wit)
    }

    /// 阻塞调用插件的 `action` 回调。
    pub fn action(
        &self,
        dir: &Path,
        manifest: &Manifest,
        feature: &str,
        id: &str,
        value: &str,
        timeout: Duration,
    ) -> Result<Reply, Error> {
        self.with_instance(dir, manifest, timeout, |live| {
            live.bindings.call_action(&mut live.store, feature, id, value)
        })
        .map(convert::reply_from_wit)
    }

    /// 释放实例、日志与禁用状态。
    pub fn unload(&self, plugin_id: &str) {
        lock(&self.slots).remove(plugin_id);
    }

    /// `host.log` 记录的最近 50 条日志（旧到新）。
    pub fn logs(&self, plugin_id: &str) -> Vec<String> {
        let slot = lock(&self.slots).get(plugin_id).cloned();
        slot.map(|s| {
            let logs = lock(&s).logs.clone();
            lock(&logs).iter().cloned().collect()
        })
        .unwrap_or_default()
    }

    pub fn last_error(&self, plugin_id: &str) -> Option<String> {
        let slot = lock(&self.slots).get(plugin_id).cloned();
        slot.and_then(|s| lock(&s).last_error.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn host_is_send_sync() {
        assert_send_sync::<WasmHost>();
        assert_send_sync::<Error>();
    }

    #[test]
    fn deadline_ticks() {
        assert_eq!(ticks(Duration::ZERO), 1);
        assert_eq!(ticks(Duration::from_millis(1)), 1);
        assert_eq!(ticks(Duration::from_millis(10)), 1);
        assert_eq!(ticks(Duration::from_millis(11)), 2);
        assert_eq!(ticks(Duration::from_millis(50)), 5);
    }

    #[test]
    fn engine_config_is_valid_without_compiler() {
        Engine::new(&engine_config()).unwrap();
        assert_ne!(compat_key(), 0);
    }

    #[test]
    fn rejects_unsafe_ids() {
        assert!(safe_id("com.flowgo.hello-wasm").is_ok());
        for bad in ["", "../x", "a/b", "A", "a:b", ".x"] {
            assert!(safe_id(bad).is_err(), "{bad}");
        }
    }
}

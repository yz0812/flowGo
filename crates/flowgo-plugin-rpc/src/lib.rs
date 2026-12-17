//! flowGo 外部插件的 stdio JSON-RPC 进程宿主。
//!
//! [`RpcHost`] 为每个 `node` / `python` / `executable` 插件维护一个常驻子进程，
//! 按下面的协议通过 stdin/stdout 交换按行分帧的 JSON-RPC 2.0 消息。所有调用都是
//! 阻塞的，主程序应在后台线程中调用；内部只用标准库线程与 `mpsc`，不依赖异步运行时。
//!
//! 协议消息直接序列化 [`flowgo_plugin::Query`]、[`flowgo_plugin::Item`]、
//! [`flowgo_plugin::Reply`] 等结构。
//!
#![doc = include_str!("../PROTOCOL.md")]

#[cfg(windows)]
mod job;
#[cfg(test)]
mod tests;

use flowgo_plugin::{API_VERSION, Item, MAX_ITEMS, Manifest, Query, Reply, Runtime};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    ffi::OsString,
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

/// 单行消息上限（不含换行符）。
pub const MAX_LINE: usize = 1 << 20;
/// 同一请求无响应超过此时长即结束插件进程。
pub const HARD_LIMIT: Duration = Duration::from_secs(2);
/// `initialize` 的等待时长（独立于调用方传入的超时，覆盖 Node / Python 冷启动）。
const INIT_TIMEOUT: Duration = Duration::from_secs(5);
/// 发送 `shutdown` 并关闭 stdin 后等待进程自行退出的时长。
const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);
/// 连续崩溃后的重启退避。
const BACKOFF: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(5),
    Duration::from_secs(30),
];
const MAX_LOGS: usize = 50;
const MAX_LOG_CHARS: usize = 1000;
const STDERR_TAIL: usize = 4096;
const LOCALE: &str = "zh-CN";
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 运行时解释器路径。为 `None` 时在 PATH 中查找。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RuntimePaths {
    pub node: Option<PathBuf>,
    pub python: Option<PathBuf>,
}

#[derive(Debug)]
pub enum Error {
    /// 调用超时，或被同一插件更新的 query 取消。
    Timeout,
    /// 进程意外退出、被结束，或处于崩溃退避期。
    Crashed(String),
    /// 插件输出不符合协议（非 JSON、超长行、结果结构不对）。
    Protocol(String),
    /// 无法启动进程（找不到运行时、入口文件，或不是进程插件）。
    Spawn(String),
    /// 插件返回了 JSON-RPC `error` 对象。
    Plugin(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout => f.write_str("插件响应超时"),
            Self::Crashed(m) => write!(f, "插件进程异常：{m}"),
            Self::Protocol(m) => write!(f, "插件协议错误：{m}"),
            Self::Spawn(m) => write!(f, "无法启动插件：{m}"),
            Self::Plugin(m) => write!(f, "插件返回错误：{m}"),
        }
    }
}

impl std::error::Error for Error {}

type Answer = Result<Value, Error>;

/// 进程结束的原因。
#[derive(Clone, Debug)]
enum Exit {
    /// 宿主主动停止（stop / reap / drop），不算错误。
    Stopped,
    /// 宿主因请求卡死而结束进程：记录错误，但不计入崩溃退避。
    Killed(String),
    /// 意外退出或启动失败：计入崩溃退避。
    Crashed(String),
    /// 协议错误：计入崩溃退避。
    Protocol(String),
}

impl Exit {
    fn counts(&self) -> bool {
        matches!(self, Self::Crashed(_) | Self::Protocol(_))
    }
    fn error(&self) -> Error {
        match self {
            Self::Stopped => Error::Crashed("插件已停止".into()),
            Self::Killed(m) | Self::Crashed(m) => Error::Crashed(m.clone()),
            Self::Protocol(m) => Error::Protocol(m.clone()),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 跨进程重启保留的插件信息（日志、最近错误）。
#[derive(Default)]
struct Meta {
    logs: Mutex<VecDeque<String>>,
    last_error: Mutex<Option<String>>,
}

impl Meta {
    fn log(&self, level: &str, message: &str) {
        let level = match level {
            "warn" | "error" => level,
            _ => "info",
        };
        let mut text: String = message.chars().take(MAX_LOG_CHARS).collect();
        if text.len() < message.len() {
            text.push('…');
        }
        let line = format!(
            "{} [{level}] {text}",
            chrono::Local::now().format("%H:%M:%S")
        );
        let mut logs = lock(&self.logs);
        if logs.len() >= MAX_LOGS {
            logs.pop_front();
        }
        logs.push_back(line);
    }
    fn fail(&self, error: &Error) {
        *lock(&self.last_error) = Some(error.to_string());
    }
}

#[derive(Default)]
struct Pending {
    waiters: HashMap<u64, Sender<Answer>>,
    /// 进程已结束，不再接受新请求。
    closed: bool,
}

#[derive(Default)]
struct Tail {
    bytes: VecDeque<u8>,
    done: bool,
}

/// 进程与读线程共享的状态。
struct Shared {
    #[cfg_attr(not(test), allow(dead_code))]
    pid: u32,
    child: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
    pending: Mutex<Pending>,
    /// 宿主主动结束进程前写入的原因；读线程在 EOF 时优先采用。
    intent: Mutex<Option<Exit>>,
    death: Mutex<Option<(Instant, Exit)>>,
    stderr: Mutex<Tail>,
    meta: Arc<Meta>,
}

impl Shared {
    fn register(&self, id: u64) -> Result<Receiver<Answer>, Error> {
        let mut p = lock(&self.pending);
        if p.closed {
            return Err(self.death_error());
        }
        let (tx, rx) = mpsc::channel();
        p.waiters.insert(id, tx);
        Ok(rx)
    }
    fn unregister(&self, id: u64) -> Option<Sender<Answer>> {
        lock(&self.pending).waiters.remove(&id)
    }
    fn is_pending(&self, id: u64) -> bool {
        lock(&self.pending).waiters.contains_key(&id)
    }
    fn busy(&self) -> bool {
        !lock(&self.pending).waiters.is_empty()
    }
    fn death(&self) -> Option<(Instant, Exit)> {
        lock(&self.death).clone()
    }
    fn death_error(&self) -> Error {
        self.death()
            .map(|(_, e)| e.error())
            .unwrap_or_else(|| Error::Crashed("插件进程已结束".into()))
    }
    fn write(&self, msg: &Value) -> io::Result<()> {
        let mut line = serde_json::to_vec(msg)?;
        line.push(b'\n');
        let mut stdin = lock(&self.stdin);
        let pipe = stdin.as_mut().ok_or(io::ErrorKind::BrokenPipe)?;
        pipe.write_all(&line)?;
        pipe.flush()
    }
    fn notify(&self, method: &str, params: Option<Value>) {
        let mut msg = json!({"jsonrpc": "2.0", "method": method});
        if let Some(p) = params {
            msg["params"] = p;
        }
        let _ = self.write(&msg);
    }
    fn close_stdin(&self) {
        lock(&self.stdin).take();
    }
    fn set_intent(&self, exit: Exit) {
        lock(&self.intent).get_or_insert(exit);
    }
    fn kill(&self, exit: Exit) {
        self.set_intent(exit);
        let _ = lock(&self.child).kill();
    }
    /// 等待进程退出直到 `deadline`，返回是否已退出。
    fn wait_exit(&self, deadline: Instant) -> Option<std::process::ExitStatus> {
        loop {
            if let Ok(Some(status)) = lock(&self.child).try_wait() {
                return Some(status);
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// 发送请求并返回等待响应的接收端。
    fn request(&self, id: u64, method: &str, params: Value) -> Result<Receiver<Answer>, Error> {
        let rx = self.register(id)?;
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if let Err(e) = self.write(&msg) {
            self.unregister(id);
            // 写失败通常意味着进程刚退出：稍等读线程记录退出原因，带上退出码与 stderr。
            let deadline = Instant::now() + Duration::from_millis(500);
            while Instant::now() < deadline {
                if self.death().is_some() {
                    return Err(self.death_error());
                }
                thread::sleep(Duration::from_millis(10));
            }
            return Err(Error::Crashed(format!("无法写入插件输入：{e}")));
        }
        Ok(rx)
    }

    fn dispatch(&self, msg: Value) {
        let Value::Object(mut m) = msg else { return };
        if let Some(method) = m.get("method").and_then(Value::as_str) {
            if method == "log" && !m.contains_key("id") {
                let p = m.get("params");
                let field = |k| {
                    p.and_then(|p| p.get(k))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                };
                self.meta.log(field("level"), field("message"));
            }
            return;
        }
        let Some(id) = m.get("id").and_then(Value::as_u64) else {
            return;
        };
        let answer = if let Some(e) = m.get("error") {
            let message = e
                .get("message")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or("未知错误");
            Err(Error::Plugin(message.chars().take(MAX_LOG_CHARS).collect()))
        } else if let Some(result) = m.remove("result") {
            Ok(result)
        } else {
            return;
        };
        if let Some(tx) = self.unregister(id) {
            let _ = tx.send(answer);
        }
    }

    /// 读线程收尾：确定退出原因，唤醒所有等待者。
    fn finish(&self) {
        let status = self.wait_exit(Instant::now() + Duration::from_millis(300));
        let exit = lock(&self.intent).clone().unwrap_or_else(|| {
            // 给 stderr 线程一点时间读完崩溃信息。
            let deadline = Instant::now() + Duration::from_millis(200);
            while !lock(&self.stderr).done && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            let mut text = match status.and_then(|s| s.code()) {
                Some(code) => format!("插件进程已退出（退出码 {code}）"),
                None => "插件进程已退出".to_string(),
            };
            let tail = lock(&self.stderr).bytes.iter().copied().collect::<Vec<_>>();
            if let Some(summary) = stderr_summary(&String::from_utf8_lossy(&tail)) {
                text.push('：');
                text.push_str(&summary);
            }
            Exit::Crashed(text)
        });
        if !matches!(exit, Exit::Stopped) {
            self.meta.fail(&exit.error());
        }
        *lock(&self.death) = Some((Instant::now(), exit.clone()));
        let waiters = {
            let mut p = lock(&self.pending);
            p.closed = true;
            std::mem::take(&mut p.waiters)
        };
        for tx in waiters.into_values() {
            let _ = tx.send(Err(exit.error()));
        }
    }
}

/// 从 stderr 尾部提取一行崩溃摘要：优先取最后一条异常行（Node 的 `Error: ...`、
/// Python 的 `ValueError: ...`），否则取最后 300 个字符。
fn stderr_summary(tail: &str) -> Option<String> {
    let tail = tail.trim();
    if tail.is_empty() {
        return None;
    }
    let line = tail
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| (l.contains("Error") || l.contains("Exception")) && !l.starts_with("at "));
    let text = match line {
        Some(l) => l.chars().take(300).collect(),
        None => {
            let skip = tail.chars().count().saturating_sub(300);
            tail.chars().skip(skip).collect()
        }
    };
    Some(text)
}

fn read_loop(shared: Arc<Shared>, out: ChildStdout) {
    let mut reader = BufReader::with_capacity(64 << 10, out);
    let mut buf = Vec::new();
    let protocol = loop {
        buf.clear();
        match (&mut reader)
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut buf)
        {
            Ok(0) | Err(_) => break None,
            Ok(_) => {}
        }
        if buf.last() == Some(&b'\n') {
            buf.pop();
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
        } else if buf.len() > MAX_LINE {
            break Some("单行输出超过 1 MiB 上限".to_string());
        }
        if buf.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        match serde_json::from_slice::<Value>(&buf) {
            Ok(msg) => shared.dispatch(msg),
            Err(_) => {
                let text = String::from_utf8_lossy(&buf);
                let preview: String = text.chars().take(80).collect();
                break Some(format!("stdout 输出了非 JSON 内容：{preview}"));
            }
        }
    };
    if let Some(message) = protocol {
        shared.kill(Exit::Protocol(message));
    }
    shared.finish();
}

fn stderr_loop(shared: Arc<Shared>, mut err: ChildStderr) {
    let mut chunk = [0u8; 1024];
    while let Ok(n @ 1..) = err.read(&mut chunk) {
        let mut tail = lock(&shared.stderr);
        tail.bytes.extend(&chunk[..n]);
        let extra = tail.bytes.len().saturating_sub(STDERR_TAIL);
        tail.bytes.drain(..extra);
    }
    lock(&shared.stderr).done = true;
}

/// 宿主持有的进程句柄。丢弃即结束进程（Job Object 句柄随之关闭，连同子进程）。
struct Proc {
    shared: Arc<Shared>,
    #[cfg(windows)]
    _job: Option<std::os::windows::io::OwnedHandle>,
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.shared.kill(Exit::Stopped);
    }
}

#[derive(Default)]
struct State {
    proc: Option<Proc>,
    crashes: u32,
    retry_at: Option<Instant>,
    /// 尚未返回的最新 query 的请求 id。
    current_query: Option<u64>,
    last_used: Option<Instant>,
}

impl State {
    fn crashed(&mut self, at: Instant) {
        self.crashes += 1;
        let step = (self.crashes as usize - 1).min(BACKOFF.len() - 1);
        self.retry_at = Some(at + BACKOFF[step]);
    }
    /// 回收已结束的进程，并按退出原因更新退避状态。
    fn reconcile(&mut self) {
        let Some(death) = self.proc.as_ref().and_then(|p| p.shared.death()) else {
            return;
        };
        self.proc = None;
        self.current_query = None;
        if death.1.counts() {
            self.crashed(death.0);
        }
    }
}

#[derive(Default)]
struct Slot {
    meta: Arc<Meta>,
    state: Mutex<State>,
}

/// 外部进程插件宿主。`Send + Sync`，可在多个后台线程间共享。
pub struct RpcHost {
    data_root: PathBuf,
    paths: Mutex<RuntimePaths>,
    slots: Mutex<HashMap<String, Arc<Slot>>>,
    next_id: AtomicU64,
    #[cfg(test)]
    spawns: std::sync::atomic::AtomicUsize,
}

#[derive(Deserialize)]
struct Items {
    #[serde(default)]
    items: Vec<Item>,
}

impl RpcHost {
    /// `data_root/<plugin-id>/` 作为插件的 dataDir，按需创建。
    pub fn new(data_root: PathBuf, paths: RuntimePaths) -> Self {
        Self {
            data_root,
            paths: Mutex::new(paths),
            slots: Mutex::default(),
            next_id: AtomicU64::new(1),
            #[cfg(test)]
            spawns: Default::default(),
        }
    }

    /// 更新运行时路径。已在运行的进程不受影响，下次重启时生效。
    pub fn set_paths(&self, paths: RuntimePaths) {
        *lock(&self.paths) = paths;
    }

    /// 阻塞查询。进程不存在则惰性启动并先 initialize。
    pub fn query(
        &self,
        dir: &Path,
        manifest: &Manifest,
        q: &Query,
        timeout: Duration,
    ) -> Result<Vec<Item>, Error> {
        let params = serde_json::to_value(q).map_err(|e| Error::Protocol(e.to_string()))?;
        let value = self.call(dir, manifest, "query", params, timeout, true)?;
        let mut items = if value.is_null() {
            Vec::new()
        } else {
            serde_json::from_value::<Items>(value)
                .map_err(|e| self.protocol(&manifest.id, format!("query 结果格式错误：{e}")))?
                .items
        };
        items.truncate(MAX_ITEMS);
        Ok(items)
    }

    /// 阻塞执行 `kind:"plugin"` 动作回调。
    pub fn action(
        &self,
        dir: &Path,
        manifest: &Manifest,
        feature: &str,
        id: &str,
        value: &str,
        timeout: Duration,
    ) -> Result<Reply, Error> {
        let params = json!({"feature": feature, "id": id, "value": value});
        let value = self.call(dir, manifest, "action", params, timeout, false)?;
        let mut reply = if value.is_null() {
            Reply::default()
        } else {
            serde_json::from_value::<Reply>(value)
                .map_err(|e| self.protocol(&manifest.id, format!("action 结果格式错误：{e}")))?
        };
        reply.items.truncate(MAX_ITEMS);
        Ok(reply)
    }

    /// 发送 shutdown 并结束进程。崩溃计数一并清零。
    pub fn stop(&self, plugin_id: &str) {
        let slot = lock(&self.slots).get(plugin_id).cloned();
        if let Some(proc) = slot.and_then(|s| Self::detach(&s)) {
            shutdown(vec![proc]);
        }
    }

    pub fn stop_all(&self) {
        let slots: Vec<_> = lock(&self.slots).values().cloned().collect();
        shutdown(slots.iter().filter_map(|s| Self::detach(s)).collect());
    }

    /// 结束超过 `idle` 未使用且没有进行中请求的进程。
    pub fn reap_idle(&self, idle: Duration) {
        let slots: Vec<_> = lock(&self.slots).values().cloned().collect();
        let procs = slots
            .iter()
            .filter_map(|s| {
                let mut st = lock(&s.state);
                let p = st.proc.as_ref()?;
                let stale = st.last_used.is_none_or(|t| t.elapsed() >= idle);
                if !stale || p.shared.busy() {
                    return None;
                }
                st.current_query = None;
                st.proc.take()
            })
            .collect();
        shutdown(procs);
    }

    /// 插件最近 50 条 `log` 通知，格式为 `HH:MM:SS [level] message`。
    pub fn logs(&self, plugin_id: &str) -> Vec<String> {
        let slot = lock(&self.slots).get(plugin_id).cloned();
        slot.map(|s| lock(&s.meta.logs).iter().cloned().collect())
            .unwrap_or_default()
    }

    /// 最近一次失败的描述（超时不记录；成功调用不会清除）。
    pub fn last_error(&self, plugin_id: &str) -> Option<String> {
        let slot = lock(&self.slots).get(plugin_id).cloned();
        slot.and_then(|s| lock(&s.meta.last_error).clone())
    }

    fn slot(&self, id: &str) -> Arc<Slot> {
        lock(&self.slots).entry(id.to_string()).or_default().clone()
    }

    fn detach(slot: &Slot) -> Option<Proc> {
        let mut st = lock(&slot.state);
        st.crashes = 0;
        st.retry_at = None;
        st.current_query = None;
        st.proc.take()
    }

    fn protocol(&self, plugin_id: &str, message: String) -> Error {
        let e = Error::Protocol(message);
        if let Some(s) = lock(&self.slots).get(plugin_id) {
            s.meta.fail(&e);
        }
        e
    }

    fn call(
        &self,
        dir: &Path,
        manifest: &Manifest,
        method: &str,
        params: Value,
        timeout: Duration,
        is_query: bool,
    ) -> Result<Value, Error> {
        if !matches!(
            manifest.runtime,
            Runtime::Node | Runtime::Python | Runtime::Executable
        ) {
            return Err(Error::Spawn("不是进程插件".into()));
        }
        let slot = self.slot(&manifest.id);
        let result = self.call_slot(&slot, dir, manifest, method, params, timeout, is_query);
        if let Err(e) = &result
            && !matches!(e, Error::Timeout)
        {
            slot.meta.fail(e);
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn call_slot(
        &self,
        slot: &Slot,
        dir: &Path,
        manifest: &Manifest,
        method: &str,
        params: Value,
        timeout: Duration,
        is_query: bool,
    ) -> Result<Value, Error> {
        let (shared, id, sent, rx) = {
            let mut st = lock(&slot.state);
            st.last_used = Some(Instant::now());
            st.reconcile();
            if st.proc.is_none() {
                self.start(&mut st, slot, dir, manifest)?;
            }
            let shared = st
                .proc
                .as_ref()
                .map(|p| p.shared.clone())
                .expect("进程刚启动");
            if is_query
                && let Some(old) = st.current_query.take()
                && let Some(tx) = shared.unregister(old)
            {
                let _ = tx.send(Err(Error::Timeout));
                shared.notify("$/cancelRequest", Some(json!({"id": old})));
            }
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let sent = Instant::now();
            let rx = shared.request(id, method, params)?;
            if is_query {
                st.current_query = Some(id);
            }
            (shared, id, sent, rx)
        };
        let result = match rx.recv_timeout(timeout) {
            Ok(answer) => answer,
            Err(RecvTimeoutError::Timeout) => {
                arm_watchdog(&shared, id, sent, method);
                Err(Error::Timeout)
            }
            Err(RecvTimeoutError::Disconnected) => Err(shared.death_error()),
        };
        let mut st = lock(&slot.state);
        st.last_used = Some(Instant::now());
        if !matches!(result, Err(Error::Timeout)) && st.current_query == Some(id) {
            st.current_query = None;
        }
        if result.is_ok() {
            st.crashes = 0;
            st.retry_at = None;
        }
        result
    }

    /// 启动进程并完成 initialize。调用方持有该插件的状态锁。
    fn start(
        &self,
        st: &mut State,
        slot: &Slot,
        dir: &Path,
        manifest: &Manifest,
    ) -> Result<(), Error> {
        if let Some(at) = st.retry_at
            && Instant::now() < at
        {
            let secs = at
                .saturating_duration_since(Instant::now())
                .as_secs_f32()
                .ceil();
            let last = lock(&slot.meta.last_error).clone().unwrap_or_default();
            return Err(Error::Crashed(format!(
                "连续崩溃 {} 次，{secs} 秒后自动重试（{last}）",
                st.crashes
            )));
        }
        let (proc, data_dir) = self.spawn(dir, manifest, &slot.meta)?;
        let shared = proc.shared.clone();
        st.proc = Some(proc);
        let params = json!({
            "api": API_VERSION,
            "hostVersion": env!("CARGO_PKG_VERSION"),
            "locale": LOCALE,
            "dataDir": data_dir,
        });
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let answer = shared.request(id, "initialize", params).and_then(|rx| {
            match rx.recv_timeout(INIT_TIMEOUT) {
                Ok(answer) => answer,
                Err(RecvTimeoutError::Timeout) => Err(Error::Timeout),
                Err(RecvTimeoutError::Disconnected) => Err(shared.death_error()),
            }
        });
        let Err(e) = answer else { return Ok(()) };
        if shared.death().is_some() {
            st.reconcile();
        } else {
            let reason = match &e {
                Error::Timeout => "initialize 超过 5 秒未响应".to_string(),
                other => format!("initialize 失败：{other}"),
            };
            shared.kill(Exit::Crashed(reason));
            st.proc = None;
            st.current_query = None;
            st.crashed(Instant::now());
        }
        Err(e)
    }

    fn spawn(&self, dir: &Path, m: &Manifest, meta: &Arc<Meta>) -> Result<(Proc, PathBuf), Error> {
        if m.id.is_empty() || m.id.contains(['/', '\\', ':']) || m.id.contains("..") {
            return Err(Error::Spawn(format!("插件 id 无效：{}", m.id)));
        }
        let dir =
            std::path::absolute(dir).map_err(|e| Error::Spawn(format!("插件目录无效：{e}")))?;
        let entry = dir.join(&m.main);
        if m.main.is_empty() || !entry.is_file() {
            return Err(Error::Spawn(format!("找不到入口文件 {}", entry.display())));
        }
        let data_dir = self.data_root.join(&m.id);
        std::fs::create_dir_all(&data_dir)
            .map_err(|e| Error::Spawn(format!("无法创建数据目录 {}：{e}", data_dir.display())))?;
        let paths = lock(&self.paths).clone();
        let os = |s: &str| OsString::from(s);
        let candidates: Vec<(OsString, Vec<OsString>)> = match m.runtime {
            Runtime::Node => vec![(
                paths
                    .node
                    .map_or_else(|| os("node.exe"), PathBuf::into_os_string),
                vec![entry.into_os_string()],
            )],
            Runtime::Python => match paths.python {
                Some(p) => vec![(p.into_os_string(), vec![os("-u"), entry.into_os_string()])],
                None => vec![
                    (
                        os("python.exe"),
                        vec![os("-u"), entry.clone().into_os_string()],
                    ),
                    (
                        os("py.exe"),
                        vec![os("-3"), os("-u"), entry.into_os_string()],
                    ),
                ],
            },
            Runtime::Executable => vec![(entry.into_os_string(), vec![])],
            Runtime::Wasm | Runtime::Builtin => return Err(Error::Spawn("不是进程插件".into())),
        };
        let mut failure = String::new();
        for (program, args) in candidates {
            let mut cmd = Command::new(&program);
            cmd.args(&args)
                .current_dir(&dir)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            #[cfg(windows)]
            std::os::windows::process::CommandExt::creation_flags(&mut cmd, CREATE_NO_WINDOW);
            match cmd.spawn() {
                Ok(child) => return Ok((self.attach(child, &m.id, meta), data_dir)),
                Err(e) => {
                    let program = program.to_string_lossy();
                    failure = if e.kind() == io::ErrorKind::NotFound {
                        format!(
                            "找不到 {program}（{} 运行时未安装或不在 PATH 中）",
                            m.runtime.label()
                        )
                    } else {
                        format!("{program}：{e}")
                    };
                    if e.kind() != io::ErrorKind::NotFound {
                        break;
                    }
                }
            }
        }
        Err(Error::Spawn(failure))
    }

    fn attach(&self, mut child: Child, plugin_id: &str, meta: &Arc<Meta>) -> Proc {
        #[cfg(test)]
        self.spawns.fetch_add(1, Ordering::Relaxed);
        #[cfg(windows)]
        let job = job::kill_on_close(&child).ok();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("stdout 已设为管道");
        let stderr = child.stderr.take().expect("stderr 已设为管道");
        let shared = Arc::new(Shared {
            pid: child.id(),
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            pending: Mutex::default(),
            intent: Mutex::default(),
            death: Mutex::default(),
            stderr: Mutex::default(),
            meta: meta.clone(),
        });
        let name = format!("plugin-rpc:{plugin_id}");
        let s = shared.clone();
        let spawned = thread::Builder::new()
            .name(name.clone())
            .spawn(move || stderr_loop(s, stderr));
        if spawned.is_err() {
            lock(&shared.stderr).done = true;
        }
        let s = shared.clone();
        if thread::Builder::new()
            .name(name)
            .spawn(move || read_loop(s, stdout))
            .is_err()
        {
            // 没有读线程就无法通信：结束进程并直接标记死亡。
            shared.kill(Exit::Crashed("无法创建读线程".into()));
            shared.finish();
        }
        Proc {
            shared,
            #[cfg(windows)]
            _job: job,
        }
    }

    #[cfg(test)]
    fn pid(&self, plugin_id: &str) -> Option<u32> {
        let slot = lock(&self.slots).get(plugin_id).cloned()?;
        let st = lock(&slot.state);
        st.proc
            .as_ref()
            .filter(|p| p.shared.death().is_none())
            .map(|p| p.shared.pid)
    }
}

impl Drop for RpcHost {
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// 超时后的硬上限检查：请求发出 2 秒后仍未响应则结束进程（下次调用时重启）。
fn arm_watchdog(shared: &Arc<Shared>, id: u64, sent: Instant, method: &str) {
    let reason = format!(
        "{method} 请求超过 {} 秒未响应，已结束插件进程",
        HARD_LIMIT.as_secs()
    );
    let check = move |s: &Shared| {
        if s.is_pending(id) {
            s.kill(Exit::Killed(reason));
        }
    };
    let elapsed = sent.elapsed();
    if elapsed >= HARD_LIMIT {
        check(shared);
        return;
    }
    let weak = Arc::downgrade(shared);
    let _ = thread::Builder::new()
        .name("plugin-rpc-watchdog".into())
        .spawn(move || {
            thread::sleep(HARD_LIMIT - elapsed);
            if let Some(s) = weak.upgrade() {
                check(&s);
            }
        });
}

/// 先礼后兵：发送 shutdown、关闭 stdin，最多等待 500ms，然后丢弃（结束）进程。
fn shutdown(procs: Vec<Proc>) {
    if procs.is_empty() {
        return;
    }
    for p in &procs {
        p.shared.set_intent(Exit::Stopped);
        p.shared.notify("shutdown", None);
        p.shared.close_stdin();
    }
    let deadline = Instant::now() + SHUTDOWN_GRACE;
    for p in &procs {
        p.shared.wait_exit(deadline);
    }
    drop(procs);
}

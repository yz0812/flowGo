//! 集成测试：使用 examples/plugins/hello-node 和临时构造的问题插件。
//! 本机找不到 node / python 时对应测试打印提示并跳过。
use super::*;
use flowgo_plugin::{ActionKind, Mode};
use std::sync::atomic::AtomicUsize;

fn quiet(cmd: &mut Command) -> &mut Command {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(cmd, CREATE_NO_WINDOW);
    cmd
}

fn has(program: &str) -> bool {
    quiet(Command::new(program).arg("--version"))
        .status()
        .is_ok_and(|s| s.success())
}

macro_rules! need {
    ($program:literal) => {
        if !has($program) {
            eprintln!("跳过：本机找不到 {}", $program);
            return;
        }
    };
}

fn temp_dir(name: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "flowgo-rpc-{name}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn host(name: &str) -> RpcHost {
    RpcHost::new(temp_dir(&format!("{name}-data")), RuntimePaths::default())
}

fn hello() -> (PathBuf, Manifest) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins/hello-node");
    let manifest = Manifest::load(&dir).expect("示例插件 plugin.json 有效");
    (dir, manifest)
}

/// 构造一个临时插件目录。
fn script(name: &str, runtime: &str, main: &str, code: &str) -> (PathBuf, Manifest) {
    let dir = temp_dir(name);
    let manifest = format!(
        r#"{{"id":"com.test.{name}","name":"{name}","api":1,"runtime":"{runtime}","main":"{main}",
            "features":[{{"code":"t","cmds":["t"]}}]}}"#
    );
    std::fs::write(dir.join("plugin.json"), manifest).unwrap();
    std::fs::write(dir.join(main), code).unwrap();
    let manifest = Manifest::load(&dir).unwrap();
    (dir, manifest)
}

fn node_script(name: &str, code: &str) -> (PathBuf, Manifest) {
    script(name, "node", "main.js", code)
}

/// 只响应 initialize、从不响应其他请求的插件。
const SILENT: &str = r#"
const rl = require('readline').createInterface({ input: process.stdin });
rl.on('line', (l) => {
  const m = JSON.parse(l);
  if (m.method === 'initialize') process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: m.id, result: {} }) + '\n');
});
rl.on('close', () => process.exit(0));
"#;

fn query(feature: &str, keyword: &str, text: &str, mode: Mode) -> Query {
    Query {
        feature: feature.into(),
        keyword: keyword.into(),
        text: text.into(),
        mode,
    }
}

fn kw(text: &str) -> Query {
    query("hello", "hello", text, Mode::Keyword)
}

const T: Duration = Duration::from_secs(3);

#[cfg(windows)]
fn alive(pid: u32) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, STILL_ACTIVE},
        System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    // SAFETY: 句柄在使用后立即关闭。
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        ok && code == STILL_ACTIVE as u32
    }
}

fn wait_dead(pid: u32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if !alive(pid) {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    false
}

fn wait_log(host: &RpcHost, id: &str, needle: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if host.logs(id).iter().any(|l| l.contains(needle)) {
            return true;
        }
        thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn rejects_non_process_plugins() {
    let (dir, mut manifest) = hello();
    let host = host("wasm");
    for runtime in [Runtime::Wasm, Runtime::Builtin] {
        manifest.runtime = runtime;
        let e = host.query(&dir, &manifest, &kw("x"), T).unwrap_err();
        assert!(matches!(&e, Error::Spawn(m) if m == "不是进程插件"), "{e}");
    }
}

#[test]
fn keyword_query_and_logs() {
    need!("node");
    let (dir, manifest) = hello();
    let host = host("keyword");
    let items = host.query(&dir, &manifest, &kw("abc"), T).unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].title, "你好，abc！");
    assert_eq!(items[0].actions[0].kind, ActionKind::Copy);
    assert_eq!(items[0].actions[0].value, "你好，abc！");
    assert_eq!(items[1].title, "cba");
    // 第二次调用复用同一进程。
    let pid = host.pid(&manifest.id).unwrap();
    let items = host.query(&dir, &manifest, &kw("你好世界"), T).unwrap();
    assert_eq!(items[1].title, "界世好你");
    assert_eq!(host.pid(&manifest.id), Some(pid));
    assert_eq!(host.spawns.load(Ordering::Relaxed), 1);
    assert!(
        wait_log(&host, &manifest.id, "[info] hello-node 已初始化"),
        "{:?}",
        host.logs(&manifest.id)
    );
    assert!(host.data_root.join(&manifest.id).is_dir());
    assert!(host.last_error(&manifest.id).is_none());
    drop(host);
    assert!(wait_dead(pid), "drop 后进程仍在运行");
}

#[test]
fn regex_query_and_action_callback() {
    need!("node");
    let (dir, manifest) = hello();
    let host = host("regex");
    let items = host
        .query(
            &dir,
            &manifest,
            &query("ip4", "", "192.168.1.1", Mode::Regex),
            T,
        )
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].title, "这是一个 IPv4 地址：192.168.1.1");
    let action = &items[0].actions[0];
    assert_eq!(
        (action.kind, action.id.as_str()),
        (ActionKind::Plugin, "classify")
    );

    let reply = host
        .action(&dir, &manifest, "ip4", &action.id, &action.value, T)
        .unwrap();
    assert!(reply.items[0].title.contains("私网"), "{:?}", reply);
    assert!(!reply.hide);
    let reply = host
        .action(&dir, &manifest, "ip4", "classify", "8.8.8.8", T)
        .unwrap();
    assert!(reply.items[0].title.contains("公网"), "{:?}", reply);

    let e = host
        .action(&dir, &manifest, "ip4", "nope", "1", T)
        .unwrap_err();
    assert!(
        matches!(&e, Error::Plugin(m) if m.contains("未知动作")),
        "{e}"
    );
    assert!(host.last_error(&manifest.id).unwrap().contains("未知动作"));
    // 插件错误不影响进程。
    assert_eq!(host.spawns.load(Ordering::Relaxed), 1);
    let pid = host.pid(&manifest.id).unwrap();
    drop(host);
    assert!(wait_dead(pid));
}

#[test]
fn newer_query_cancels_older() {
    need!("node");
    let (dir, manifest) = hello();
    let host = Arc::new(host("cancel"));
    host.query(&dir, &manifest, &kw("warmup"), T).unwrap();

    let (h, d, m) = (host.clone(), dir.clone(), manifest.clone());
    let slow = thread::spawn(move || {
        let start = Instant::now();
        (
            h.query(&d, &m, &kw("slow abc"), Duration::from_millis(1500)),
            start.elapsed(),
        )
    });
    thread::sleep(Duration::from_millis(200));
    let items = host.query(&dir, &manifest, &kw("fast"), T).unwrap();
    assert_eq!(items[0].title, "你好，fast！");
    let (old, elapsed) = slow.join().unwrap();
    assert!(matches!(old, Err(Error::Timeout)), "{old:?}");
    assert!(
        elapsed < Duration::from_millis(900),
        "旧查询没有立即返回：{elapsed:?}"
    );
    assert!(
        wait_log(&host, &manifest.id, "已取消"),
        "{:?}",
        host.logs(&manifest.id)
    );
    // 取消不算错误，进程也没有重启。
    assert!(host.last_error(&manifest.id).is_none());
    assert_eq!(host.spawns.load(Ordering::Relaxed), 1);
    let pid = host.pid(&manifest.id).unwrap();
    drop(host);
    assert!(wait_dead(pid));
}

#[test]
fn timeout_then_hard_limit_restart() {
    need!("node");
    let (dir, manifest) = node_script("silent", SILENT);
    let host = host("silent");
    let start = Instant::now();
    let e = host
        .query(&dir, &manifest, &kw("x"), Duration::from_millis(300))
        .unwrap_err();
    assert!(matches!(e, Error::Timeout), "{e}");
    assert!(start.elapsed() < Duration::from_secs(1));
    // 超时不杀进程。
    let pid = host.pid(&manifest.id).expect("超时后进程应仍在运行");
    assert!(alive(pid));
    assert!(host.last_error(&manifest.id).is_none());
    // 超过 2 秒硬上限后被结束。
    thread::sleep(Duration::from_millis(1800));
    assert!(wait_dead(pid), "硬上限后进程仍在运行");
    let error = host.last_error(&manifest.id).unwrap();
    assert!(error.contains("2 秒"), "{error}");
    // 下次调用立即重启（不计入崩溃退避）。
    let e = host
        .query(&dir, &manifest, &kw("y"), Duration::from_millis(300))
        .unwrap_err();
    assert!(matches!(e, Error::Timeout), "{e}");
    assert_eq!(host.spawns.load(Ordering::Relaxed), 2);
    let pid2 = host.pid(&manifest.id).unwrap();
    assert_ne!(pid, pid2);
    drop(host);
    assert!(wait_dead(pid2));
}

#[test]
fn timeout_beyond_hard_limit_kills_immediately() {
    need!("node");
    let (dir, manifest) = node_script("silent2", SILENT);
    let host = host("silent2");
    let e = host
        .action(&dir, &manifest, "t", "a", "b", Duration::from_millis(2100))
        .unwrap_err();
    assert!(matches!(e, Error::Timeout), "{e}");
    assert!(
        host.pid(&manifest.id).is_none() || {
            thread::sleep(Duration::from_millis(500));
            host.pid(&manifest.id).is_none()
        }
    );
    assert!(
        host.last_error(&manifest.id)
            .unwrap()
            .contains("action 请求超过 2 秒")
    );
}

#[test]
fn crash_backoff() {
    need!("node");
    let (dir, manifest) = node_script("exit", "process.exit(3);");
    let host = host("exit");
    let e = host.query(&dir, &manifest, &kw("x"), T).unwrap_err();
    assert!(
        matches!(&e, Error::Crashed(m) if m.contains("退出码 3")),
        "{e}"
    );
    assert_eq!(host.spawns.load(Ordering::Relaxed), 1);
    // 退避期（1 秒）内直接失败，不启动进程。
    let start = Instant::now();
    let e = host.query(&dir, &manifest, &kw("x"), T).unwrap_err();
    assert!(start.elapsed() < Duration::from_millis(100));
    assert!(
        matches!(&e, Error::Crashed(m) if m.contains("秒后自动重试")),
        "{e}"
    );
    assert_eq!(host.spawns.load(Ordering::Relaxed), 1);
    // 1 秒后重试，再次崩溃，进入 5 秒退避。
    thread::sleep(Duration::from_millis(1100));
    let e = host.query(&dir, &manifest, &kw("x"), T).unwrap_err();
    assert!(matches!(e, Error::Crashed(_)), "{e}");
    assert_eq!(host.spawns.load(Ordering::Relaxed), 2);
    thread::sleep(Duration::from_millis(1100));
    let e = host.query(&dir, &manifest, &kw("x"), T).unwrap_err();
    assert!(
        matches!(&e, Error::Crashed(m) if m.contains("连续崩溃 2 次")),
        "{e}"
    );
    assert_eq!(host.spawns.load(Ordering::Relaxed), 2);
    // stop 清零崩溃计数，可以立即重启。
    host.stop(&manifest.id);
    let _ = host.query(&dir, &manifest, &kw("x"), T);
    assert_eq!(host.spawns.load(Ordering::Relaxed), 3);
}

#[test]
fn crash_reports_stderr() {
    need!("node");
    let (dir, manifest) = node_script("throw", "throw new Error('boom-from-plugin');");
    let host = host("throw");
    let e = host.query(&dir, &manifest, &kw("x"), T).unwrap_err();
    assert!(
        matches!(&e, Error::Crashed(m) if m.contains("boom-from-plugin")),
        "{e}"
    );
    assert!(
        host.last_error(&manifest.id)
            .unwrap()
            .contains("boom-from-plugin")
    );
}

#[test]
fn non_json_output_is_protocol_error() {
    need!("node");
    let (dir, manifest) = node_script(
        "garbage",
        "console.log('hello, not json'); setInterval(() => {}, 1000);",
    );
    let host = host("garbage");
    let e = host.query(&dir, &manifest, &kw("x"), T).unwrap_err();
    assert!(
        matches!(&e, Error::Protocol(m) if m.contains("非 JSON")),
        "{e}"
    );
    assert!(host.pid(&manifest.id).is_none());
    assert!(host.last_error(&manifest.id).unwrap().contains("协议错误"));
}

#[test]
fn overlong_line_is_protocol_error() {
    need!("node");
    let code = "process.stdout.write('\"' + 'x'.repeat(1536 * 1024) + '\"\\n'); setInterval(() => {}, 1000);";
    let (dir, manifest) = node_script("long", code);
    let host = host("long");
    let e = host.query(&dir, &manifest, &kw("x"), T).unwrap_err();
    assert!(
        matches!(&e, Error::Protocol(m) if m.contains("1 MiB")),
        "{e}"
    );
}

#[test]
fn bad_result_shape_is_protocol_error() {
    need!("node");
    let code = r#"
const rl = require('readline').createInterface({ input: process.stdin });
rl.on('line', (l) => {
  const m = JSON.parse(l);
  const result = m.method === 'query' ? { items: 'oops' } : {};
  process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: m.id, result }) + '\n');
});
rl.on('close', () => process.exit(0));
"#;
    let (dir, manifest) = node_script("shape", code);
    let host = host("shape");
    let e = host.query(&dir, &manifest, &kw("x"), T).unwrap_err();
    assert!(
        matches!(&e, Error::Protocol(m) if m.contains("格式错误")),
        "{e}"
    );
    // 结构错误不结束进程。
    assert!(host.pid(&manifest.id).is_some());
}

#[test]
fn items_are_truncated() {
    need!("node");
    let code = r#"
const rl = require('readline').createInterface({ input: process.stdin });
rl.on('line', (l) => {
  const m = JSON.parse(l);
  const result = m.method === 'query'
    ? { items: Array.from({ length: 100 }, (_, i) => ({ title: 'item ' + i })) } : null;
  process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: m.id, result }) + '\n');
});
"#;
    let (dir, manifest) = node_script("many", code);
    let host = host("many");
    let items = host.query(&dir, &manifest, &kw("x"), T).unwrap();
    assert_eq!(items.len(), MAX_ITEMS);
    assert_eq!(items[0].title, "item 0");
}

#[test]
fn reap_idle_and_stop() {
    need!("node");
    let (dir, manifest) = hello();
    let host = host("reap");
    host.query(&dir, &manifest, &kw("a"), T).unwrap();
    let pid = host.pid(&manifest.id).unwrap();
    host.reap_idle(Duration::from_secs(600));
    assert_eq!(host.pid(&manifest.id), Some(pid));
    host.reap_idle(Duration::ZERO);
    assert!(host.pid(&manifest.id).is_none());
    assert!(wait_dead(pid));
    // 正常停止不记为错误，日志保留。
    assert!(host.last_error(&manifest.id).is_none());
    assert!(!host.logs(&manifest.id).is_empty());
    // 再次调用自动重启。
    host.query(&dir, &manifest, &kw("b"), T).unwrap();
    let pid2 = host.pid(&manifest.id).unwrap();
    host.stop(&manifest.id);
    assert!(host.pid(&manifest.id).is_none());
    assert!(wait_dead(pid2));
}

#[test]
fn missing_runtime_is_spawn_error() {
    let (dir, manifest) = hello();
    let host = RpcHost::new(
        temp_dir("noruntime-data"),
        RuntimePaths {
            node: Some(PathBuf::from(r"C:\definitely\missing\node.exe")),
            python: None,
        },
    );
    let e = host.query(&dir, &manifest, &kw("x"), T).unwrap_err();
    assert!(
        matches!(&e, Error::Spawn(m) if m.contains("Node.js")),
        "{e}"
    );
}

#[test]
fn python_runtime() {
    need!("python");
    let code = r#"
import sys, json
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m:
        continue
    if m["method"] == "query":
        r = {"items": [{"title": "py:" + m["params"]["text"]}]}
    else:
        r = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}) + "\n")
    sys.stdout.flush()
"#;
    let (dir, manifest) = script("python", "python", "main.py", code);
    let host = host("python");
    let items = host.query(&dir, &manifest, &kw("abc"), T).unwrap();
    assert_eq!(items[0].title, "py:abc");
    let pid = host.pid(&manifest.id).unwrap();
    drop(host);
    assert!(wait_dead(pid));
}

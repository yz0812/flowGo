//! 端到端测试：用真实的 `flowgo-wasmc` 可执行文件预编译 `examples/plugins/hello-wasm`，
//! 再通过 `WasmHost` 调用。
use flowgo_plugin::{ActionKind, Manifest, Mode, Query};
use flowgo_plugin_wasm::{Error, WasmHost};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(5);
const ID: &str = "com.flowgo.hello-wasm";

fn example() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/plugins/hello-wasm")
}

fn wasmc() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_flowgo-wasmc"))
}

struct Env {
    root: PathBuf,
    dir: PathBuf,
    manifest: Manifest,
    host: WasmHost,
}

impl Env {
    fn host(&self) -> WasmHost {
        WasmHost::new(self.root.join("cache"), self.root.join("data"), "zh-CN".into()).unwrap()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// 把示例插件复制到独立的临时目录，并预编译。
fn setup(name: &str) -> Env {
    let root = std::env::temp_dir().join(format!("flowgo-wasm-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("plugin");
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["plugin.json", "plugin.wasm"] {
        std::fs::copy(example().join(f), dir.join(f)).unwrap();
    }
    let manifest = Manifest::load(&dir).unwrap();
    let host = WasmHost::new(root.join("cache"), root.join("data"), "zh-CN".into()).unwrap();
    let path = host.precompile(&wasmc(), &dir, &manifest).unwrap();
    assert!(path.is_file());
    Env {
        root,
        dir,
        manifest,
        host,
    }
}

fn q(feature: &str, keyword: &str, text: &str, mode: Mode) -> Query {
    Query {
        feature: feature.into(),
        keyword: keyword.into(),
        text: text.into(),
        mode,
    }
}

fn rev(env: &Env, host: &WasmHost, text: &str) -> Result<Vec<flowgo_plugin::Item>, Error> {
    host.query(&env.dir, &env.manifest, &q("rev", "rev", text, Mode::Keyword), TIMEOUT)
}

fn calls(item: &flowgo_plugin::Item) -> u64 {
    item.subtitle.rsplit("calls=").next().unwrap().parse().unwrap()
}

#[test]
fn precompile_is_cached() {
    let env = setup("cache");
    let first = env.host.cached(&env.manifest, &env.dir).unwrap();
    let started = Instant::now();
    let again = env.host.precompile(&wasmc(), &env.dir, &env.manifest).unwrap();
    assert_eq!(first, again);
    assert!(started.elapsed() < Duration::from_millis(500), "已缓存时不应重新编译");
}

#[test]
fn keyword_query_and_action() {
    let env = setup("keyword");
    let items = rev(&env, &env.host, "abc 你好").unwrap();
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item.title, "好你 cba");
    assert_eq!(item.icon.as_deref(), Some("pen"));
    assert_eq!(item.score, 80);
    assert_eq!(item.actions.len(), 2);
    assert_eq!(item.actions[0].kind, ActionKind::Copy);
    assert_eq!(item.actions[0].value, "好你 cba");
    assert_eq!(item.actions[1].kind, ActionKind::Plugin);
    assert_eq!(item.actions[1].id, "upper");

    let reply = env
        .host
        .action(&env.dir, &env.manifest, "rev", "upper", "cba", TIMEOUT)
        .unwrap();
    assert!(reply.hide);
    assert!(reply.items.is_empty());
    assert_eq!(reply.copy.as_deref(), Some("CBA"));

    assert!(rev(&env, &env.host, "   ").unwrap().is_empty());
    assert!(env.host.last_error(ID).is_none());
}

#[test]
fn over_query() {
    let env = setup("over");
    let items = env
        .host
        .query(&env.dir, &env.manifest, &q("count", "", "你好a", Mode::Over), TIMEOUT)
        .unwrap();
    assert_eq!(items[0].title, "3 个字符 · 7 字节");
    assert_eq!(items[0].icon, None);
    assert_eq!(items[0].actions[0].value, "3");
}

#[test]
fn kv_persists_across_unload() {
    let env = setup("kv");
    assert_eq!(calls(&rev(&env, &env.host, "a").unwrap()[0]), 1);
    assert_eq!(calls(&rev(&env, &env.host, "a").unwrap()[0]), 2);
    env.host.unload(ID);
    assert_eq!(calls(&rev(&env, &env.host, "a").unwrap()[0]), 3);
    // 新的宿主（模拟重启）也能读到。
    let host = env.host();
    assert_eq!(calls(&rev(&env, &host, "a").unwrap()[0]), 4);
    let kv = std::fs::read_to_string(env.root.join("data").join(ID).join("kv.json")).unwrap();
    assert!(kv.contains("\"calls\":\"4\""), "{kv}");
}

#[test]
fn logs_are_recorded() {
    let env = setup("logs");
    assert!(env.host.logs(ID).is_empty());
    rev(&env, &env.host, "x").unwrap();
    let logs = env.host.logs(ID);
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert!(logs[0].starts_with("[INFO] hello-wasm 已初始化"), "{logs:?}");
    assert!(logs[0].contains("config={}"), "{logs:?}");
    assert!(logs[0].contains("locale=zh-CN"), "{logs:?}");
    // 实例复用：再次调用不会重复 init。
    rev(&env, &env.host, "x").unwrap();
    assert_eq!(env.host.logs(ID).len(), 1);
}

#[test]
fn timeout_then_disable() {
    let env = setup("timeout");
    let loop_q = q("loop", "loop", "", Mode::Keyword);
    let short = Duration::from_millis(50);
    // 先预热，使计时只包含执行本身。
    rev(&env, &env.host, "warm").unwrap();

    let started = Instant::now();
    let err = env.host.query(&env.dir, &env.manifest, &loop_q, short).unwrap_err();
    let elapsed = started.elapsed();
    assert_eq!(err, Error::Timeout);
    println!("loop 在 {elapsed:?} 后被中断（时限 50ms）");
    assert!(elapsed < Duration::from_millis(500), "{elapsed:?}");
    assert!(env.host.last_error(ID).unwrap().contains("超时"));

    // trap 后实例被丢弃，下一次调用重新实例化并成功，连续失败计数清零。
    assert_eq!(rev(&env, &env.host, "ok").unwrap()[0].title, "ko");

    for _ in 0..3 {
        let err = env.host.query(&env.dir, &env.manifest, &loop_q, short).unwrap_err();
        assert_eq!(err, Error::Timeout);
    }
    let err = rev(&env, &env.host, "ok").unwrap_err();
    assert!(matches!(err, Error::Disabled(_)), "{err:?}");
    assert!(err.to_string().contains("停用"));
    assert!(env.host.logs(ID).iter().any(|l| l.starts_with("[HOST]")));

    env.host.unload(ID);
    assert_eq!(rev(&env, &env.host, "ok").unwrap()[0].title, "ko");
}

#[test]
fn corrupt_cache_is_load_error() {
    let env = setup("corrupt");
    let path = env.host.cached(&env.manifest, &env.dir).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    let half = bytes.len() / 2;
    bytes.truncate(half);
    std::fs::write(&path, &bytes).unwrap();
    let err = rev(&env, &env.host, "a").unwrap_err();
    assert!(matches!(err, Error::Load(_)), "{err:?}");
    std::fs::write(&path, b"not a cwasm").unwrap();
    let err = rev(&env, &env.host, "a").unwrap_err();
    assert!(matches!(err, Error::Load(_)), "{err:?}");
    // 加载失败不计入连续失败，不会停用。
    let err = rev(&env, &env.host, "a").unwrap_err();
    assert!(matches!(err, Error::Load(_)), "{err:?}");
}

#[test]
fn compat_key_change_invalidates_cache() {
    let env = setup("compat");
    let path = env.host.cached(&env.manifest, &env.dir).unwrap();
    // 文件名为 `<wasm 指纹>-<兼容键>.cwasm`；改掉兼容键部分模拟 wasmtime/配置升级。
    let name = path.file_name().unwrap().to_str().unwrap().to_string();
    let (stamp, _) = name.split_once('-').unwrap();
    std::fs::rename(&path, path.with_file_name(format!("{stamp}-0123456789abcdef.cwasm"))).unwrap();
    assert_eq!(env.host.cached(&env.manifest, &env.dir), None);
    assert!(matches!(rev(&env, &env.host, "a"), Err(Error::Load(_))));
    // 重新预编译即可恢复，并清理旧文件。
    let again = env.host.precompile(&wasmc(), &env.dir, &env.manifest).unwrap();
    assert_eq!(again, path);
    assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    assert!(rev(&env, &env.host, "a").is_ok());
}

#[test]
fn wasm_change_invalidates_cache() {
    let env = setup("stamp");
    assert!(env.host.cached(&env.manifest, &env.dir).is_some());
    // 插件升级：入口文件大小变化。
    let mut bytes = std::fs::read(env.dir.join("plugin.wasm")).unwrap();
    bytes.extend_from_slice(&[0, 4, 3, b'p', b'a', b'd']); // 追加一个自定义段
    std::fs::write(env.dir.join("plugin.wasm"), &bytes).unwrap();
    assert_eq!(env.host.cached(&env.manifest, &env.dir), None);
}

#[test]
fn precompile_rejects_core_module() {
    let env = setup("core");
    std::fs::write(env.dir.join("plugin.wasm"), [0, b'a', b's', b'm', 1, 0, 0, 0]).unwrap();
    let err = env.host.precompile(&wasmc(), &env.dir, &env.manifest).unwrap_err();
    match err {
        Error::Compile(msg) => assert!(msg.contains("核心"), "{msg}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn query_latency() {
    let env = setup("perf");
    let started = Instant::now();
    rev(&env, &env.host, "warm").unwrap();
    let first = started.elapsed();
    let n = 2000;
    let started = Instant::now();
    for i in 0..n {
        let items = env
            .host
            .query(
                &env.dir,
                &env.manifest,
                &q("count", "", &format!("文本 {i}"), Mode::Over),
                TIMEOUT,
            )
            .unwrap();
        assert_eq!(items.len(), 1);
    }
    let per = started.elapsed() / n;
    println!("首次调用（反序列化 + 实例化 + init + query）：{first:?}；实例复用后单次 query：{per:?}");
}

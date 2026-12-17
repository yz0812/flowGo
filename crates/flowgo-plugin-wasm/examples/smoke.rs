//! 冒烟测试：用「不带编译器」的宿主加载 flowgo-wasmc 产出的缓存并调用插件。
//!
//! ```text
//! cargo build -p flowgo-wasmc
//! cargo run -p flowgo-plugin-wasm --example smoke -- <flowgo-wasmc.exe> <插件目录> [关键字] [文本]
//! ```
//! 单独 `-p flowgo-plugin-wasm` 构建时 wasmtime 不含 cranelift，可验证预编译产物的兼容性。
use flowgo_plugin::{Manifest, Mode, Query};
use flowgo_plugin_wasm::WasmHost;
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [wasmc, dir, rest @ ..] = args.as_slice() else {
        eprintln!("用法：smoke <flowgo-wasmc> <插件目录> [feature] [文本]");
        std::process::exit(2);
    };
    let dir = PathBuf::from(dir);
    let feature = rest.first().map_or("rev", String::as_str);
    let text = rest.get(1).map_or("hello 世界", String::as_str);
    let manifest = Manifest::load(&dir).expect("plugin.json");
    let base = std::env::temp_dir().join("flowgo-wasm-smoke");
    let host = WasmHost::new(base.join("cache"), base.join("data"), "zh-CN".into()).unwrap();
    let t = Instant::now();
    let path = host.precompile(wasmc.as_ref(), &dir, &manifest).unwrap();
    println!("预编译：{} ({:?})", path.display(), t.elapsed());
    let q = Query {
        feature: feature.into(),
        keyword: feature.into(),
        text: text.into(),
        mode: Mode::Keyword,
    };
    let t = Instant::now();
    let items = host.query(&dir, &manifest, &q, Duration::from_secs(1));
    println!("首次 query（{:?}）：{items:?}", t.elapsed());
    let n = 2000;
    let t = Instant::now();
    for _ in 0..n {
        host.query(&dir, &manifest, &q, Duration::from_secs(1)).unwrap();
    }
    println!("复用实例单次 query：{:?}", t.elapsed() / n);
    println!("日志：{:?}", host.logs(&manifest.id));
}

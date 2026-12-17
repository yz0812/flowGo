//! `flowgo-wasmc`：把 flowGo WASM 组件插件预编译为 `.cwasm`。
//!
//! 用法：`flowgo-wasmc <input.wasm> <output.cwasm>`。安装插件时由主程序通过
//! `flowgo_plugin_wasm::WasmHost::precompile` 调用，产物写入 flowGo 私有缓存目录。
//!
//! # 为什么是独立可执行文件
//! 主程序只链接 wasmtime 运行时（`flowgo-plugin-wasm`，不带编译器），把 cranelift 放在这个
//! 单独的可执行文件里，主程序体积只增加运行时部分。两边使用同一个 wasmtime 版本和同一个
//! [`flowgo_plugin_wasm::engine_config`]，因此这里产出的文件宿主可以直接加载。
//!
//! # 构建注意
//! cargo 会在同一次构建中统一同一依赖的 feature：
//! - 单独 `cargo build --bin flowgo`（或 `-p flowgo-app`）时，主程序里的 wasmtime 不含 cranelift；
//! - `cargo build --workspace` 会因 feature 统一把 cranelift 也编进主程序（功能正确但体积变大）。
//!
//! 发布构建应分别构建：`cargo build --release -p flowgo-app` 与
//! `cargo build --release -p flowgo-wasmc`。
use wasmtime::Engine;

/// 输入组件的大小上限。
pub const MAX_INPUT: usize = flowgo_plugin_wasm::MAX_WASM as usize;

/// wasm 二进制头部中的 layer 字段：0 = 核心模块，1 = 组件。
fn layer(input: &[u8]) -> Option<u16> {
    (input.len() >= 8 && &input[..4] == b"\0asm").then(|| u16::from_le_bytes([input[6], input[7]]))
}

/// 把组件字节预编译为 `.cwasm` 字节。
pub fn compile(input: &[u8]) -> Result<Vec<u8>, String> {
    if input.len() > MAX_INPUT {
        return Err("输入超过 32 MiB".into());
    }
    match layer(input) {
        Some(1) => {}
        Some(0) => {
            return Err(
                "输入是核心 WebAssembly 模块，不是组件；请先用 `wasm-tools component new` 生成组件".into(),
            );
        }
        _ => return Err("输入不是 WebAssembly 二进制组件".into()),
    }
    let engine = Engine::new(&flowgo_plugin_wasm::engine_config()).map_err(|e| format!("{e:?}"))?;
    engine
        .precompile_component(input)
        .map_err(|e| format!("组件编译失败：{e:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_core_modules_and_garbage() {
        let core = [0, b'a', b's', b'm', 1, 0, 0, 0];
        assert!(compile(&core).unwrap_err().contains("核心"));
        assert!(compile(b"hello").unwrap_err().contains("不是"));
        assert!(compile(&vec![0u8; MAX_INPUT + 1]).unwrap_err().contains("32 MiB"));
    }
}

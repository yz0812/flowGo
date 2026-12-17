//! flowGo WASM 组件插件示例。
//!
//! - `rev <文本>`：返回反转后的文本，回车复制；第二个动作回调插件转大写。
//! - 任意文本（over）：返回字符数和字节数。
//! - `loop`：故意死循环，用于测试宿主的 epoch 超时。
//!
//! `rev` 每次调用用 `kv-get`/`kv-set` 累加调用次数（`calls`），init 时写一条日志。
wit_bindgen::generate!({
    world: "plugin",
    path: "../../../crates/flowgo-plugin-wasm/wit",
});

use flowgo::plugin::host::{self, Level};
use flowgo::plugin::types::{ActionKind, ItemAction};

struct Hello;

fn action(kind: ActionKind, id: &str, value: &str) -> ItemAction {
    ItemAction {
        kind,
        id: id.into(),
        value: value.into(),
    }
}

/// 读取并递增持久化的调用计数。
fn bump() -> u64 {
    let n = host::kv_get("calls")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
        + 1;
    if !host::kv_set("calls", &n.to_string()) {
        host::log(Level::Warn, "kv-set 失败");
    }
    n
}

impl Guest for Hello {
    fn init(config: String) -> Result<(), String> {
        host::log(
            Level::Info,
            &format!("hello-wasm 已初始化，config={config}，locale={}", host::locale()),
        );
        Ok(())
    }

    fn query(q: Query) -> Vec<Item> {
        match q.feature.as_str() {
            "rev" => {
                let n = bump();
                let text = q.text.trim();
                if text.is_empty() {
                    return vec![];
                }
                let rev: String = text.chars().rev().collect();
                vec![Item {
                    title: rev.clone(),
                    subtitle: format!("反转文本 · calls={n}"),
                    icon: Some("pen".into()),
                    score: 80,
                    actions: vec![
                        action(ActionKind::Copy, "", &rev),
                        action(ActionKind::Plugin, "upper", &rev),
                    ],
                }]
            }
            "count" => {
                // 不访问 kv：用于测量纯调用开销。
                let chars = q.text.chars().count();
                let bytes = q.text.len();
                vec![Item {
                    title: format!("{chars} 个字符 · {bytes} 字节"),
                    subtitle: "字符统计".into(),
                    icon: None,
                    score: 10,
                    actions: vec![action(ActionKind::Copy, "", &chars.to_string())],
                }]
            }
            "loop" => {
                let start = host::now_ms();
                host::log(Level::Warn, &format!("进入死循环 @ {start}"));
                #[allow(clippy::empty_loop)]
                loop {}
            }
            _ => vec![],
        }
    }

    fn action(feature: String, id: String, value: String) -> Reply {
        match (feature.as_str(), id.as_str()) {
            ("rev", "upper") => Reply {
                items: vec![],
                hide: true,
                copy: Some(value.to_uppercase()),
            },
            _ => Reply {
                items: vec![],
                hide: false,
                copy: None,
            },
        }
    }
}

export!(Hello);

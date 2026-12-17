//! WIT 生成类型与 `flowgo_plugin` 结构之间的转换。
//!
//! 所有转换都用「不带 `..` 的解构」和穷尽 `match` 书写：任何一边增删字段或枚举分支，
//! 这里都会编译失败，从而保证 `wit/plugin.wit` 与 Rust 结构逐字段一致。
//!
//! 反向转换（宿主 → 插件方向的 records、插件 → 宿主方向的 query）只在测试中用于往返校验。
#![cfg_attr(not(test), allow(dead_code))]
use crate::bindings::flowgo::plugin::types as wit;
use flowgo_plugin as p;

pub(crate) fn mode_to_wit(m: p::Mode) -> wit::Mode {
    match m {
        p::Mode::Keyword => wit::Mode::Keyword,
        p::Mode::Regex => wit::Mode::Regex,
        p::Mode::Over => wit::Mode::Over,
        p::Mode::Direct => wit::Mode::Direct,
    }
}

pub(crate) fn mode_from_wit(m: wit::Mode) -> p::Mode {
    match m {
        wit::Mode::Keyword => p::Mode::Keyword,
        wit::Mode::Regex => p::Mode::Regex,
        wit::Mode::Over => p::Mode::Over,
        wit::Mode::Direct => p::Mode::Direct,
    }
}

pub(crate) fn query_to_wit(q: &p::Query) -> wit::Query {
    let p::Query {
        feature,
        keyword,
        text,
        mode,
    } = q;
    wit::Query {
        feature: feature.clone(),
        keyword: keyword.clone(),
        text: text.clone(),
        mode: mode_to_wit(*mode),
    }
}

pub(crate) fn query_from_wit(q: wit::Query) -> p::Query {
    let wit::Query {
        feature,
        keyword,
        text,
        mode,
    } = q;
    p::Query {
        feature,
        keyword,
        text,
        mode: mode_from_wit(mode),
    }
}

pub(crate) fn kind_to_wit(k: p::ActionKind) -> wit::ActionKind {
    match k {
        p::ActionKind::Copy => wit::ActionKind::Copy,
        p::ActionKind::Paste => wit::ActionKind::Paste,
        p::ActionKind::Open => wit::ActionKind::Open,
        p::ActionKind::Plugin => wit::ActionKind::Plugin,
    }
}

pub(crate) fn kind_from_wit(k: wit::ActionKind) -> p::ActionKind {
    match k {
        wit::ActionKind::Copy => p::ActionKind::Copy,
        wit::ActionKind::Paste => p::ActionKind::Paste,
        wit::ActionKind::Open => p::ActionKind::Open,
        wit::ActionKind::Plugin => p::ActionKind::Plugin,
    }
}

pub(crate) fn action_to_wit(a: p::ItemAction) -> wit::ItemAction {
    let p::ItemAction { kind, id, value } = a;
    wit::ItemAction {
        kind: kind_to_wit(kind),
        id,
        value,
    }
}

pub(crate) fn action_from_wit(a: wit::ItemAction) -> p::ItemAction {
    let wit::ItemAction { kind, id, value } = a;
    p::ItemAction {
        kind: kind_from_wit(kind),
        id,
        value,
    }
}

pub(crate) fn item_to_wit(i: p::Item) -> wit::Item {
    let p::Item {
        title,
        subtitle,
        icon,
        score,
        actions,
    } = i;
    wit::Item {
        title,
        subtitle,
        icon,
        score,
        actions: actions.into_iter().map(action_to_wit).collect(),
    }
}

pub(crate) fn item_from_wit(i: wit::Item) -> p::Item {
    let wit::Item {
        title,
        subtitle,
        icon,
        score,
        actions,
    } = i;
    p::Item {
        title,
        subtitle,
        icon,
        score,
        actions: actions.into_iter().map(action_from_wit).collect(),
    }
}

/// 结果列表：截断到 `MAX_ITEMS`。
pub(crate) fn items_from_wit(items: Vec<wit::Item>) -> Vec<p::Item> {
    items
        .into_iter()
        .take(p::MAX_ITEMS)
        .map(item_from_wit)
        .collect()
}

pub(crate) fn reply_to_wit(r: p::Reply) -> wit::Reply {
    let p::Reply { items, hide, copy } = r;
    wit::Reply {
        items: items.into_iter().map(item_to_wit).collect(),
        hide,
        copy,
    }
}

pub(crate) fn reply_from_wit(r: wit::Reply) -> p::Reply {
    let wit::Reply { items, hide, copy } = r;
    p::Reply {
        items: items_from_wit(items),
        hide,
        copy,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(n: u8) -> p::Item {
        p::Item {
            title: format!("标题{n}"),
            subtitle: format!("副标题{n}"),
            icon: (n % 2 == 0).then(|| "clock".to_string()),
            score: n,
            actions: [
                p::ActionKind::Copy,
                p::ActionKind::Paste,
                p::ActionKind::Open,
                p::ActionKind::Plugin,
            ]
            .into_iter()
            .map(|kind| p::ItemAction {
                kind,
                id: format!("id-{n}-{kind:?}"),
                value: format!("v-{n}"),
            })
            .collect(),
        }
    }

    /// 往返转换覆盖每个字段和每个枚举分支，保证 WIT 与 Rust 结构一一对应。
    #[test]
    fn wit_records_round_trip_every_field() {
        for mode in [p::Mode::Keyword, p::Mode::Regex, p::Mode::Over, p::Mode::Direct] {
            let q = p::Query {
                feature: "f".into(),
                keyword: "k".into(),
                text: "文本 text".into(),
                mode,
            };
            assert_eq!(query_from_wit(query_to_wit(&q)), q);
        }
        for n in 0..=3 {
            let item = sample(n);
            assert_eq!(item_from_wit(item_to_wit(item.clone())), item);
        }
        for copy in [None, Some("复制".to_string())] {
            for hide in [false, true] {
                let r = p::Reply {
                    items: vec![sample(1), sample(2)],
                    hide,
                    copy: copy.clone(),
                };
                assert_eq!(reply_from_wit(reply_to_wit(r.clone())), r);
            }
        }
    }

    #[test]
    fn items_are_truncated() {
        let many: Vec<_> = (0..p::MAX_ITEMS + 10)
            .map(|i| item_to_wit(sample((i % 200) as u8)))
            .collect();
        assert_eq!(items_from_wit(many).len(), p::MAX_ITEMS);
    }
}

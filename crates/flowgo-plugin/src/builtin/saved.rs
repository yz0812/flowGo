//! Snippets and workspaces saved in settings. Workspaces only return a callback:
//! the desktop owns the reviewed launch pipeline and runs them.
use crate::{Context, Item, ItemAction, Manifest, Plugin, Query};

fn matches(name: &str, filter: &str) -> bool {
    filter.is_empty() || name.to_lowercase().contains(filter)
}

pub struct Snippets {
    manifest: Manifest,
}
impl Snippets {
    pub fn new() -> Self {
        Self {
            manifest: Manifest::builtin(
                super::SNIPPET,
                "片段",
                "sn 后接名称，回车把片段粘贴到之前的窗口；也可直接输入片段名称。在设置中管理",
                &[("snippet", "文本片段", &["sn", "片段"])],
            ),
        }
    }
    fn items(&self, filter: &str, score: u8, cx: &Context) -> Vec<Item> {
        cx.prefs
            .plugins
            .snippets
            .iter()
            .filter(|s| matches(&s.name, filter) || (score > 30 && s.text.to_lowercase().contains(filter)))
            .take(30)
            .map(|s| {
                let preview: String = s.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
                Item::new(
                    s.name.clone(),
                    format!("{} · {preview}", cx.l("片段 · 回车粘贴", "Snippet · Enter to paste")),
                    ItemAction::paste(s.text.clone()),
                )
                .icon("pen")
                .score(score)
            })
            .collect()
    }
}
impl Plugin for Snippets {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    fn query(&self, q: &Query, cx: &Context) -> Vec<Item> {
        self.items(&q.text.trim().to_lowercase(), 80, cx)
    }
    fn direct(&self, input: &str, cx: &Context) -> Vec<Item> {
        if input.chars().count() < 2 {
            return vec![];
        }
        let lower = input.to_lowercase();
        self.items(&lower, 20, cx)
            .into_iter()
            .filter(|i| i.title.to_lowercase().starts_with(&lower))
            .collect()
    }
}

pub struct Workspaces {
    manifest: Manifest,
}
impl Workspaces {
    pub fn new() -> Self {
        Self {
            manifest: Manifest::builtin(
                super::WORKSPACE,
                "工作空间",
                "ws 后接名称，依次启动工作空间中的应用；也可直接输入工作空间名称。在设置中编辑",
                &[("workspace", "工作空间", &["ws", "工作空间"])],
            ),
        }
    }
    fn items(&self, filter: &str, score: u8, cx: &Context) -> Vec<Item> {
        cx.prefs
            .plugins
            .workspaces
            .iter()
            .filter(|(name, _)| matches(name, filter))
            .take(30)
            .map(|(name, steps)| {
                let sub = if cx.english {
                    format!("Workspace · {} step(s) · Enter to run", steps.len())
                } else {
                    format!("工作空间 · {} 个步骤 · 回车依次启动", steps.len())
                };
                Item::new(name.clone(), sub, ItemAction::callback("run", name.clone()))
                    .icon("plugin")
                    .score(score)
            })
            .collect()
    }
}
impl Plugin for Workspaces {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    fn query(&self, q: &Query, cx: &Context) -> Vec<Item> {
        self.items(&q.text.trim().to_lowercase(), 80, cx)
    }
    fn direct(&self, input: &str, cx: &Context) -> Vec<Item> {
        if input.chars().count() < 2 {
            return vec![];
        }
        let lower = input.to_lowercase();
        self.items(&lower, 20, cx)
            .into_iter()
            .filter(|i| i.title.to_lowercase().starts_with(&lower))
            .collect()
    }
}

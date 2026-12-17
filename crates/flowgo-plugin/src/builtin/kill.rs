use crate::{Context, Item, ItemAction, Manifest, Plugin, Query, Reply};
use flowgo_platform::windows::processes;
use std::collections::BTreeMap;

pub struct Kill {
    manifest: Manifest,
}
impl Kill {
    pub fn new() -> Self {
        Self {
            manifest: Manifest::builtin(
                super::KILL,
                "结束进程",
                "kill 后接进程名，回车确认后结束当前会话中同名的全部进程。系统关键进程和 flowGo 自身不会列出",
                &[("kill", "结束进程", &["kill", "结束进程"])],
            ),
        }
    }
}
impl Plugin for Kill {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    fn query(&self, q: &Query, cx: &Context) -> Vec<Item> {
        let Ok(list) = processes::processes() else {
            return vec![];
        };
        let filter = q.text.trim().to_lowercase();
        let mut groups: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        for p in list {
            if filter.is_empty() || p.name.to_lowercase().contains(&filter) {
                groups.entry(p.name).or_default().push(p.pid);
            }
        }
        let mut items: Vec<Item> = groups
            .into_iter()
            .map(|(name, pids)| {
                let lower = name.to_lowercase();
                let score = if lower == filter || lower.trim_end_matches(".exe") == filter {
                    95
                } else if lower.starts_with(&filter) {
                    85
                } else {
                    70
                };
                let pid_list = pids.iter().take(5).map(u32::to_string).collect::<Vec<_>>().join(", ");
                let sub = if cx.english {
                    format!("{} process(es) · PID {pid_list} · Enter to confirm", pids.len())
                } else {
                    format!("{} 个进程 · PID {pid_list} · 回车后确认结束", pids.len())
                };
                Item::new(format!("{} {name}", cx.l("结束", "End")), sub, ItemAction::callback("kill", name))
                    .icon("terminal")
                    .score(score)
            })
            .collect();
        items.sort_by_key(|i| std::cmp::Reverse(i.score));
        items.truncate(30);
        items
    }
    /// The host must confirm with the user before calling this.
    fn action(&self, _feature: &str, id: &str, value: &str, cx: &Context) -> Reply {
        if id != "kill" {
            return Reply::default();
        }
        let Ok(list) = processes::processes() else {
            return Reply::default();
        };
        let mut ended = 0;
        let mut failed = 0;
        for p in list.iter().filter(|p| p.name.eq_ignore_ascii_case(value)) {
            match processes::terminate(p.pid, &p.name) {
                Ok(()) => ended += 1,
                Err(_) => failed += 1,
            }
        }
        let text = if cx.english {
            format!("Ended {ended} process(es), {failed} failed")
        } else {
            format!("已结束 {ended} 个进程，失败 {failed} 个")
        };
        Reply {
            items: vec![Item::new(text, value, ItemAction::copy("")).icon("terminal")],
            hide: failed == 0,
            copy: None,
        }
    }
}

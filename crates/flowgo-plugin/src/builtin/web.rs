use super::percent_encode;
use crate::{Context, Item, ItemAction, Manifest, Plugin, Query};

pub struct Web {
    manifest: Manifest,
}
impl Web {
    pub fn new() -> Self {
        Self {
            manifest: Manifest::builtin(
                super::WEB,
                "网页搜索",
                "g/bd/bing/gh/wiki 后接搜索词，在默认浏览器打开。快捷词可在设置中编辑",
                &[("search", "网页搜索快捷词", &[])],
            ),
        }
    }
}
impl Plugin for Web {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    fn keywords(&self, cx: &Context) -> Vec<(String, String)> {
        cx.prefs
            .plugins
            .web_shortcuts()
            .into_iter()
            .map(|s| ("search".to_string(), s.keyword))
            .collect()
    }
    fn query(&self, q: &Query, cx: &Context) -> Vec<Item> {
        let Some(s) = cx
            .prefs
            .plugins
            .web_shortcuts()
            .into_iter()
            .find(|s| s.keyword.eq_ignore_ascii_case(&q.keyword))
        else {
            return vec![];
        };
        if q.text.trim().is_empty() {
            return vec![
                Item::new(
                    format!("{} {}", cx.l("搜索", "Search"), s.name),
                    cx.l("在关键字后输入搜索词", "Type search words after the keyword"),
                    ItemAction::copy(""),
                )
                .icon("globe")
                .score(40),
            ];
        }
        let url = s.url.replace("{q}", &percent_encode(q.text.trim()));
        vec![
            Item::new(
                format!("{} {} · {}", cx.l("在", "Search"), s.name, q.text.trim()),
                cx.l("使用默认浏览器打开", "Open in the default browser"),
                ItemAction::open(url),
            )
            .icon("globe")
            .score(95),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::{Destination as D, Preferences};
    #[test]
    fn encodes_and_respects_custom_tables() {
        let mut p = Preferences::default();
        let r = crate::Registry::with_builtins();
        let cx = Context { prefs: &p, english: false };
        let d = r.dispatch("g rust 语言", &cx);
        assert_eq!(
            d.top[0].destination,
            D::Website("https://www.google.com/search?q=rust%20%E8%AF%AD%E8%A8%80".into())
        );
        p.plugins.web = Some(vec![flowgo_core::plugins::WebShortcut {
            keyword: "ddg".into(),
            name: "DuckDuckGo".into(),
            url: "https://duckduckgo.com/?q={q}".into(),
        }]);
        let cx = Context { prefs: &p, english: false };
        assert!(r.dispatch("g rust", &cx).top.is_empty());
        assert!(r.dispatch("ddg rust", &cx).exclusive);
    }
}

//! Local suggestion rows are transient. Typing a command cannot launch a program.
use super::*;
use flowgo_tools::Tool;

fn entry(tool: Tool, label: Label) -> Target {
    Target::new(
        format!("temporary:tool:{}", tool.key()),
        format!("{} · {}", label(tool.name()), label("本地工具")),
        Glyph::Calculator,
        D::Tool,
        label(tool.hint()),
    )
}

pub(super) fn command(text: &str, p: &Preferences, label: Label) -> Matches {
    let name = text.split_whitespace().next().unwrap_or("tools");
    if !p.modules.tools {
        return warning("本地工具已关闭，可在设置的功能模块页开启。");
    }
    if let Some(tool) = Tool::named(name) {
        one(entry(tool, label))
    } else {
        warning("未找到该工具，输入 :tools 查看本地工具。")
    }
}

pub(super) fn augment(items: &mut Vec<Target>, raw: &str, p: &Preferences, label: Label) {
    if !p.modules.tools {
        return;
    }
    if let Some(tool) = Tool::named(raw.trim()) {
        items.push(entry(tool, label));
        return;
    }
    if !p.modules.suggestions || raw.contains(" -- ") {
        return;
    }
    if let Some(t) = items.first_mut().filter(|t| t.id == "temporary:url") {
        t.id = "temporary:suggest:url".into();
        t.title = raw.split(['?', '#']).next().unwrap_or(raw).into();
        t.keywords = label("使用默认浏览器打开 · 仅在确认后访问").into();
        return;
    }
    // Calculations, timestamps and conversions are offered by built-in plugins.
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_tools_and_suggestions_obey_flags_scopes_and_exact_aliases() {
        let mut prefs = Preferences::default();
        let catalog = Catalog::new([Target::new(
            "target",
            "应用",
            Glyph::Application,
            D::Program("app.exe".into()),
            "",
        )]);
        let query = |s: &str, p: &Preferences| catalog.query(s, p, 0);
        let t = query(":json  {\"a\": 1}", &prefs);
        assert_eq!(t.items[0].destination, D::Tool);
        assert!(!t.items[0].persistent());
        assert_eq!(query(":tools", &prefs).items[0].id, "temporary:tool:json");
        assert_eq!(query("二维码", &prefs).items[0].id, "temporary:tool:qr");
        // Direct recognition moved to the built-in time plugin.
        assert!(query("1700000000", &prefs).items.is_empty());
        assert_eq!(
            query("https://example.invalid/%20?q=test", &prefs).items[0].title,
            "https://example.invalid/%20"
        );
        prefs
            .aliases
            .insert("1700000000".into(), vec!["target".into()]);
        assert_eq!(query("1700000000", &prefs).items[0].id, "target");
        assert_eq!(query(":time", &prefs).items.len(), 1);
        prefs.modules.tools = false;
        assert!(query(":time", &prefs).items.is_empty());
        assert!(query("二维码", &prefs).items.is_empty());
    }
}

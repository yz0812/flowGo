use super::*;
use std::time::Duration;
pub(super) fn panel(key: &str, input: &str) -> Screens {
    let mut view = Screens::new(&format!(":{key} {input}"));
    let entry = Target::new(
        format!("temporary:tool:{key}"),
        flowgo_ui::language::tr("本地工具"),
        G::Calculator,
        D::Tool,
        "",
    );
    view.launcher.results = Results {
        items: vec![entry.clone()],
        ..Default::default()
    };
    assert!(view.launcher.open_tool(&entry, &view.prefs));
    view
}
pub(super) fn suggestions() -> Screens {
    let mut view = Screens::new("1700000000");
    let s = flowgo_tools::suggest(&view.launcher.query).unwrap();
    view.launcher.results = Results {
        items: vec![
            Target::new(
                "temporary:suggest:time",
                &s.result,
                G::Calculator,
                D::Copy(s.result.clone()),
                format!(
                    "{}  {}",
                    flowgo_ui::language::tr(s.hint),
                    s.local_time.unwrap()
                ),
            ),
            Target::new(
                "temporary:file:f",
                "1700000000_日志归档.txt",
                G::File,
                D::Document(r"D:\Samples\项目甲\日志归档.txt".into()),
                "",
            ),
            Target::new(
                "temporary:file:g",
                "基准时间样本 1700000000.json",
                G::File,
                D::Document(r"D:\Samples\项目甲\时间样本.json".into()),
                "",
            ),
            Target::new(
                "temporary:tool:time",
                format!(
                    "{} · {}",
                    flowgo_ui::language::tr("时间与日期"),
                    flowgo_ui::language::tr("本地工具")
                ),
                G::Calculator,
                D::Tool,
                "",
            ),
        ],
        source: Some(flowgo_ui::language::tr("普通搜索就绪")),
        ..Default::default()
    };
    view
}
pub(super) fn render(dark: bool, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
    for (name, mut view) in [
        ("local-suggestions", suggestions()),
        (
            "local-tools",
            panel(
                "json",
                r#"{"app":"flowGo","offline":true,"modules":["time","json","color"],"limit":3}"#,
            ),
        ),
        ("local-color", panel("color", "#00652C")),
        ("local-error", panel("json", "{\n  \"sample\": nope\n}")),
        ("local-qr", panel("qr", "https://example.invalid/flowgo")),
    ] {
        let mut ctx = Context::new(palette(dark));
        let h = if name == "local-suggestions" {
            458.
        } else {
            680.
        };
        let w = if name == "local-suggestions" {
            720.
        } else {
            920.
        };
        let mut surface = Offscreen::new(w, h, scale)?;
        for _ in 0..7 {
            ctx.frame(&mut surface, &mut view);
            if name == "local-qr" {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        save(&surface, &format!("{name}-{}", scale * 100.))?;
    }
    let mut prefs = PreferencesScreen {
        guide: Guide::new(&Preferences::default()),
        settings: Settings::default(),
        wizard: false,
        applications: vec![],
        reports: vec![],
        rescanning: None,
        hotkey_status: flowgo_ui::settings::HotkeyStatus::Active,
    };
    prefs.settings.page = 9;
    let mut ctx = Context::new(palette(dark));
    let mut surface = Offscreen::new(1020., 700., scale)?;
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut prefs);
    }
    save(&surface, &format!("modules-{}", scale * 100.))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::Key;
    #[test]
    fn tool_owns_input_and_escape_returns_without_executing_or_restoring_text() {
        let mut view = panel("json", r#"{"sample": 4}"#);
        let mut ctx = Context::new(palette(false));
        let mut surface = Offscreen::new(920., 680., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut view);
        }
        assert_eq!(view.launcher.height(&view.prefs), 680);
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut surface, &mut view);
        assert!(view.intent.is_none());
        ctx.input.preedit = "xu".into();
        ctx.input.push_key(Key::Escape);
        ctx.frame(&mut surface, &mut view);
        assert_eq!(view.launcher.height(&view.prefs), 680);
        ctx.input.preedit.clear();
        ctx.frame(&mut surface, &mut view);
        ctx.input.push_key(Key::Escape);
        ctx.frame(&mut surface, &mut view);
        assert_ne!(view.launcher.height(&view.prefs), 680);
        assert!(view.intent.is_none() && view.launcher.query.starts_with(":json"));
        view.launcher.suspend(Instant::now(), true);
        assert!(view.launcher.query.is_empty());
    }
    #[test]
    fn dragging_a_corner_reports_the_held_edge_until_release() {
        let mut view = panel("json", "{}");
        let mut ctx = Context::new(palette(false));
        let mut surface = Offscreen::new(920., 680., 1.).unwrap();
        let mut at = |pos, pressed, down, released| {
            ctx.input.pointer = Some(pos);
            for first in [true, false] {
                ctx.input.pressed = first && pressed;
                ctx.input.released = first && released;
                ctx.input.down = down;
                ctx.frame(&mut surface, &mut view);
            }
            view.launcher.tool_resize()
        };
        for (pos, edge) in [
            ((917., 677.), (1, 1)),
            ((2., 300.), (-1, 0)),
            ((400., 2.), (0, -1)),
            ((3., 677.), (-1, 1)),
        ] {
            assert_eq!(at(pos, false, false, false), None);
            assert_eq!(at(pos, true, true, false), Some(edge));
            // The pointer may leave the window while the button is held.
            let outside = (1000., 720.);
            assert_eq!(at(outside, false, true, false), Some(edge));
            assert_eq!(at(outside, false, false, true), None);
        }
        assert_eq!(at((500., 300.), true, true, false), None);
    }
    #[test]
    fn suggestion_is_transient_and_disabled_modules_cannot_reopen() {
        let mut app = suggestions();
        let item = app.launcher.results.items[0].clone();
        assert!(app.launcher.open_tool(&item, &app.prefs));
        app.launcher.suspend(Instant::now(), true);
        assert!(app.launcher.query.is_empty());
        app.prefs.modules.suggestions = false;
        assert!(!app.launcher.open_tool(&item, &app.prefs));
        app.prefs.modules.tools = false;
        assert!(!app.launcher.open_tool(
            &Target::new("temporary:tool:json", "JSON", G::Calculator, D::Tool, ""),
            &app.prefs
        ));
    }
}

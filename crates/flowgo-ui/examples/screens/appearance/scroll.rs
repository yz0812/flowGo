//! Audit clipped matrix controls by scrolling the same offscreen view.
use super::*;

// Leave the heading and the fixed action bar out of the scrollable region.
// The extra pixel belongs to the divider.
fn footer(frame: &str) -> f64 {
    if frame.contains("-mcp-auth-") {
        61.
    } else if frame.contains("-restore-points-") || frame.contains("-recovery-points-") {
        63.
    } else if frame.contains("-repair-") {
        57.
    } else if frame.contains("-folder-rule-") || frame.contains("-folder-invalid-") {
        56.
    } else if frame.contains("-aliases-") || frame.contains("-quick-") {
        55.
    } else if frame.contains("-launch-")
        || frame.contains("-dynamic-")
        || frame.contains("-environment-")
    {
        53.
    } else {
        0.
    }
}

pub(super) fn record(
    ctx: &mut Context,
    surface: &mut Offscreen,
    view: &mut impl App,
    frame: &str,
    size: (f32, f32),
    controls: &mut [serde_json::Value],
) -> io::Result<()> {
    let (w, h) = size;
    let bottom = h as f64 - footer(frame);
    let split = frame.starts_with("accent-en-review-");
    let top = if split { 196. } else { 96. };
    let tree = ctx.accessibility();
    let mut pending: Vec<_> = tree
        .nodes
        .iter()
        .filter(|(_, n)| interactive(n.role()))
        .enumerate()
        .filter(|(_, (_, n))| n.bounds().is_some_and(|r| r.y1 > bottom || r.y0 < 0.))
        .collect();
    if pending.is_empty() {
        return Ok(());
    }
    let mut count = 0;
    for step in 1..=24 {
        // Stay clear of nested lists and the vertical scrollbar.
        // Batch review has separate scrolling for the checkboxes and the detail pane.
        let list = split
            && pending
                .iter()
                .any(|(_, (_, n))| n.bounds().unwrap().x0 < 430.);
        ctx.input.pointer = Some((if list { 330. } else { w - 18. }, h - 120.));
        ctx.input.scroll = 136.;
        for _ in 0..4 {
            ctx.frame(surface, view);
        }
        let now = ctx.accessibility();
        let before = count;
        pending.retain(|&(index, (id, initial))| {
            let Some((_, node)) = now.nodes.iter().find(|(key, _)| key == id) else {
                return true;
            };
            assert_eq!(node.label(), initial.label(), "{frame}: different control");
            assert_eq!(node.role(), initial.role(), "{frame}: different role");
            let Some(r) = node.bounds() else {
                return true;
            };
            // The fixed footer (and navigation rail) never moves with the form.
            // A row behind it shifts upward even when its initial y is in the window.
            if step == 1
                && initial
                    .bounds()
                    .is_some_and(|b| b.y0 >= 0. && b.y1 <= h as f64 && b.y0 == r.y0)
            {
                return false;
            }
            if r.x0 < 0.
                || r.x1 > w as f64
                || r.y0 < top
                || r.y1 > bottom
                || r.y0 >= r.y1
                || r.x0 >= r.x1
            {
                return true;
            }
            count += 1;
            controls[index]["scroll"] = serde_json::json!({
                "step":step, "viewport":[top,bottom], "rect":[r.x0,r.y0,r.x1,r.y1]
            });
            false
        });
        if count != before {
            save(surface, &format!("scroll-{step}-{frame}"))?;
        }
        if pending.is_empty() {
            if count > 0 {
                println!("{frame} reached={count} steps={step}");
            }
            return Ok(());
        }
    }
    let missing: Vec<_> = pending
        .iter()
        .map(|(_, (_, n))| (n.label(), n.bounds()))
        .collect();
    Err(io::Error::other(format!(
        "{frame}: unreachable {missing:?}"
    )))
}

#[test]
fn authorization_tool_columns_align_and_tab_keeps_the_focused_checkbox_visible() {
    use cpui::accesskit::Role;
    use flowgo_mcp::{EXTRA, NAMES};
    let labels: Vec<_> = EXTRA.into_iter().chain(NAMES).collect();
    for (w, h) in [(780., 500.), (1000., 720.)] {
        for (theme, scale) in [
            (palette(false), 1.),
            (palette(true), 1.5),
            (contrast::theme(false), 2.),
            (contrast::theme(true), 1.),
        ] {
            let mut ctx = Context::new(theme);
            ctx.set_locale(flowgo_ui::language::locale());
            let mut surface = Offscreen::new(w, h, scale).unwrap();
            let mut view = app_page(&Preferences::default(), "mcp-auth");
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut view);
            }
            let tree = ctx.accessibility();
            let cells: Vec<_> = tree
                .nodes
                .iter()
                .filter(|(_, n)| n.role() == Role::CheckBox)
                .map(|(_, n)| (n.label().unwrap(), n.bounds().unwrap()))
                .collect();
            assert_eq!(
                cells.iter().map(|(key, _)| *key).collect::<Vec<_>>(),
                labels
            );
            for pair in cells.chunks_exact(2) {
                let (left, right) = (pair[0].1, pair[1].1);
                assert!(
                    (left.y0 - right.y0).abs() <= 1. && right.x0 >= f64::from(w) / 2.,
                    "{w} {pair:?}"
                );
                assert!(
                    (left.x0 - cells[0].1.x0).abs() <= 1. && (right.x0 - cells[1].1.x0).abs() <= 1.,
                    "{w} {pair:?}"
                );
            }
            let mut advance = |shift| {
                ctx.input.shift = shift;
                ctx.input.push_key(cpui::Key::Tab);
                for _ in 0..3 {
                    ctx.frame(&mut surface, &mut view);
                }
                let state = ctx.accessibility();
                let (_, node) = state
                    .nodes
                    .iter()
                    .find(|(id, _)| *id == state.focus)
                    .expect("Tab must land on a named control");
                let r = node.bounds().unwrap();
                if node.role() != Role::Button {
                    assert!(
                        r.y0 >= 73. && r.y1 <= f64::from(h) - 61.,
                        "focus hidden {w} {:?} {r:?}",
                        node.label()
                    );
                }
                (node.role(), node.label().unwrap().to_owned())
            };
            let back = advance(false);
            assert_eq!(back.0, Role::Button);
            let before_tools = [
                Role::TextInput,
                Role::RadioButton,
                Role::Switch,
                Role::Switch,
                Role::Switch,
                Role::RadioButton,
                Role::Switch,
                Role::Switch,
                Role::Switch,
                Role::Switch,
                Role::Switch,
                Role::Switch,
                Role::Switch,
                Role::Button,
            ];
            for role in before_tools {
                assert_eq!(advance(false).0, role);
            }
            for &name in &labels {
                assert_eq!(advance(false), (Role::CheckBox, name.into()));
            }
            assert_eq!(advance(false), back);
            for &name in labels.iter().rev() {
                assert_eq!(advance(true), (Role::CheckBox, name.into()));
            }
            for role in before_tools.into_iter().rev() {
                assert_eq!(advance(true).0, role);
            }
            assert_eq!(advance(true), back);
        }
    }
}

#[test]
fn authorization_tabs_through_long_root_list_and_changed_permissions_without_issuing() {
    use cpui::{Key, accesskit::Role};
    use flowgo_ui::language::tr;

    let mut p = Preferences::default();
    p.files.enabled = true;
    for i in 0..14 {
        p.files.roots.push(flowgo_core::index::Root {
            path: format!(r"D:\Fixtures\Sample{i:02}").into(),
            identity: format!("dir:test-{i}"),
            alias: format!("sample-{i}"),
        });
    }
    let mut view = app_page(&p, "mcp-auth");
    let mut surface = Offscreen::new(780., 500., 1.5).unwrap();
    let mut ctx = Context::new(palette(true));
    ctx.set_locale(flowgo_ui::language::locale());
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut view);
    }
    let mut press = |key, text: &str| {
        if let Some(key) = key {
            ctx.input.push_key(key);
        }
        ctx.input.text.push_str(text);
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut view);
        }
        let tree = ctx.accessibility();
        let (_, node) = tree.nodes.iter().find(|(id, _)| *id == tree.focus).unwrap();
        let r = node.bounds().unwrap();
        if node.role() != Role::Button {
            assert!(
                r.y0 >= 73. && r.y1 <= 439.,
                "clipped {:?} {r:?}",
                node.label()
            );
        }
        node.label().unwrap().to_owned()
    };
    let tab = Some(Key::Tab);
    let space = Some(Key::Space);
    let back = press(tab, "");
    assert_eq!(press(tab, ""), tr("客户端名称"));
    press(None, "Fixture");
    assert_eq!(press(tab, ""), tr("自定义"));
    for root in &p.files.roots {
        assert_eq!(press(tab, ""), root.path.to_string_lossy());
    }
    press(space, "");
    assert_eq!(press(tab, ""), tr("目录名称权限"));
    assert_eq!(press(tab, ""), tr("正文权限"));
    assert_eq!(press(tab, ""), tr("索引变更历史权限"));
    press(space, "");
    assert_eq!(press(tab, ""), tr("允许"));
    assert_eq!(press(Some(Key::Left), ""), tr("逐次审核"));
    for label in [
        "读取设置",
        "修改设置",
        "查看应用与普通别名",
        "改名、隐藏和恢复",
        "管理普通别名",
        "查看收藏",
        "增删和排序收藏",
    ] {
        assert_eq!(press(tab, ""), tr(label));
    }
    assert_eq!(press(tab, ""), tr("取消全选"));
    assert_eq!(press(space, ""), tr("全选"));
    assert_eq!(press(space, ""), tr("取消全选"));
    for name in flowgo_mcp::EXTRA.into_iter().chain(flowgo_mcp::NAMES) {
        if name == "index_changes" {
            continue;
        }
        assert_eq!(press(tab, ""), name);
    }
    // Focus the enabled footer button, but do not activate it.
    assert_eq!(press(tab, ""), tr("生成一次凭据"));
    assert_eq!(press(tab, ""), back);
    assert_eq!(view.settings.draft.files, p.files);
}

#[test]
fn software_grant_reaches_every_permission_without_a_folder() {
    use cpui::Key;
    use flowgo_ui::language::tr;
    for (width, height, scale) in [(780., 500., 1.), (1000., 720., 1.5)] {
        let mut view = app_page(&Preferences::default(), "mcp-auth");
        let mut surface = Offscreen::new(width, height, scale).unwrap();
        let mut ctx = Context::new(palette(false));
        ctx.set_locale(flowgo_ui::language::locale());
        // Finish the slide-in animation before checking focused control bounds.
        let start = std::time::Instant::now() - std::time::Duration::from_millis(300);
        for frame in 0..4 {
            ctx.input.time = Some(start + std::time::Duration::from_millis(frame * 100));
            ctx.frame(&mut surface, &mut view);
        }
        let mut press = |key: Option<Key>, text: &str| {
            if let Some(k) = key {
                ctx.input.push_key(k);
            }
            ctx.input.text.push_str(text);
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut view);
            }
            let tree = ctx.accessibility();
            let node = &tree
                .nodes
                .iter()
                .find(|(id, _)| *id == tree.focus)
                .unwrap()
                .1;
            let rect = node.bounds().unwrap();
            assert!(rect.x0 >= 0. && rect.x1 <= f64::from(width));
            if node.role() != cpui::accesskit::Role::Button {
                assert!(
                    rect.y0 >= 73. && rect.y1 <= f64::from(height) - 61.,
                    "{:?} {rect:?}",
                    node.label()
                );
            }
            node.label().unwrap().to_owned()
        };
        let tab = Some(Key::Tab);
        let back = press(tab, "");
        assert_eq!(press(tab, ""), tr("客户端名称"));
        press(None, "Agent");
        assert_eq!(press(tab, ""), tr("自定义"));
        assert_eq!(press(Some(Key::Left), ""), tr("软件管理"));
        for label in [
            "读取设置",
            "修改设置",
            "查看应用与普通别名",
            "改名、隐藏和恢复",
            "管理普通别名",
            "查看收藏",
            "增删和排序收藏",
            "生成一次凭据",
        ] {
            assert_eq!(press(tab, ""), tr(label));
        }
        assert_eq!(press(tab, ""), back);
    }
}

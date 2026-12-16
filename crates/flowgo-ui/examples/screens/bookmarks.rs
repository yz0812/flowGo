use super::*;
use flowgo_core::bookmarks::{Browser, Grant};

fn results() -> Screens {
    let mut view = Screens::new("bm 设计");
    view.launcher.results = Results {
        items: [
            (
                "组件设计规范与交互指南",
                "design.example.invalid  ·  Edge · 工作账号",
            ),
            (
                "组件设计规范与交互指南（个人草稿）",
                "design.example.invalid  ·  Chrome · 设计空间",
            ),
            (
                "设计评审看板与版本里程碑",
                "board.example.invalid  ·  Edge · 个人账号",
            ),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (title, subtitle))| {
            Target::new(
                format!("temporary:bookmark:{i}"),
                title,
                G::Globe,
                D::Bookmark,
                subtitle,
            )
        })
        .collect(),
        source: Some("书签范围 · 已隐藏网址参数"),
        ..Default::default()
    };
    view
}

pub(super) fn render(dark: bool, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
    let mut view = results();
    let mut surface = Offscreen::new(720., view.launcher.height(&view.prefs) as f32, scale)?;
    let mut ctx = Context::new(palette(dark));
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut view);
    }
    save(&surface, &format!("bookmark-results-{}", scale * 100.))?;

    let mut p = Preferences::default();
    add_sources(&mut p);
    for (w, h, private) in [(1000., 720., false), (780., 500., true)] {
        p.private = private;
        let mut prefs = PreferencesScreen {
            guide: Guide::new(&p),
            settings: Settings::for_prefs(&p),
            wizard: false,
            applications: vec![],
            reports: vec![],
            rescanning: None,
            hotkey_status: flowgo_ui::settings::HotkeyStatus::Active,
        };
        prefs.settings.open_bookmarks();
        let mut ctx = Context::new(palette(dark));
        let mut surface = Offscreen::new(w, h, scale)?;
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut prefs);
        }
        save(&surface, &format!("bookmark-settings-{w}-{}", scale * 100.))?;
    }
    Ok(())
}

pub(super) fn add_sources(p: &mut Preferences) {
    p.bookmarks.enabled = true;
    for (browser, profile, id) in [
        (Browser::Edge, "工作账号", "a"),
        (Browser::Chrome, "设计空间", "b"),
    ] {
        p.bookmarks.sources.push(Grant {
            browser,
            profile: profile.into(),
            directory: format!("dir:{}", id.repeat(40)),
            path: PathBuf::from(format!(
                r"D:\Sample\{}\User Data\Profile 1\Bookmarks",
                browser.name()
            )),
        });
    }
}

#[test]
fn copy_is_explicit_and_bookmark_query_is_forgotten_on_hide() {
    let mut app = results();
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(720., 340., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut app);
    }
    assert!(app.intent.is_none());
    ctx.input.push_key(cpui::Key::Right);
    ctx.frame(&mut surface, &mut app);
    assert!(app.launcher.selected_text().is_none());
    ctx.input.push_key(cpui::Key::Copy);
    ctx.frame(&mut surface, &mut app);
    assert_eq!(
        app.intent,
        Some(Intent::Act(flowgo_ui::launcher::Action::Copy, 0))
    );
    app.launcher.suspend(Instant::now(), true);
    assert!(app.launcher.query.is_empty());
    assert!(app.launcher.results.items.is_empty());
}

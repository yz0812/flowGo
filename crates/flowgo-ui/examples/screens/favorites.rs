use super::*;

pub(super) fn example() -> Screens {
    let mut view = Screens::new("");
    let p = &mut view.prefs;
    p.favorites = view.launcher.results.items[..6]
        .iter()
        .map(|t| t.id.clone())
        .collect();
    p.collection.set_group(None, "日常").unwrap();
    p.collection.set_group(None, "开发").unwrap();
    p.label_favorite("explorer", "项目目录", "开发").unwrap();
    p.label_favorite("notepad", "会议笔记", "日常").unwrap();
    p.label_favorite("terminal", "开发终端", "开发").unwrap();
    for item in &mut view.launcher.results.items {
        *item = p.collection.decorate(item.clone());
    }
    view
}

pub(super) fn render(dark: bool, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
    for width in [flowgo_ui::WIDTH as f32, 540.] {
        let mut view = example();
        let mut ctx = Context::new(palette(dark));
        let mut surface = Offscreen::new(
            width,
            view.launcher.height_for(&view.prefs, width as i32) as f32,
            scale,
        )?;
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut view);
        }
        save(
            &surface,
            &format!("favorites-home-{width}-{}", scale * 100.),
        )?;
    }
    for (w, h) in [(1000., 720.), (780., 500.)] {
        for edit in [false, true] {
            let mut p = Preferences {
                favorites: [
                    "explorer",
                    "app:0",
                    "notepad",
                    "calculator",
                    "app:1",
                    "settings",
                    "missing",
                ]
                .map(String::from)
                .into(),
                ..Default::default()
            };
            for g in ["日常", "开发", "工具"] {
                p.collection.set_group(None, g).unwrap();
            }
            p.label_favorite("app:0", "工作终端", "开发").unwrap();
            p.label_favorite("missing", "旧版编辑器", "工具").unwrap();
            p.label_favorite("notepad", "会议笔记", "日常").unwrap();
            let mut prefs = PreferencesScreen {
                guide: Guide::new(&p),
                settings: Settings::for_prefs(&p),
                wizard: false,
                applications: applications(),
                reports: vec![],
                rescanning: None,
                hotkey_status: flowgo_ui::settings::HotkeyStatus::Active,
            };
            prefs
                .settings
                .open_favorites(edit.then(|| "app:0".to_string()));
            let mut ctx = Context::new(palette(dark));
            let mut surface = Offscreen::new(w, h, scale)?;
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut prefs);
            }
            save(&surface, &format!("favorites-{edit}-{w}-{}", scale * 100.))?;
        }
    }
    Ok(())
}

#[test]
fn favorite_edit_is_a_non_launching_action() {
    let mut app = example();
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(flowgo_ui::WIDTH as f32, 500., 1.).unwrap();
    for _ in 0..3 {
        ctx.frame(&mut surface, &mut app);
    }
    ctx.input.push_shortcut(Shortcut::command('k'));
    ctx.frame(&mut surface, &mut app);
    ctx.frame(&mut surface, &mut app);
    ctx.input.text.push_str("编辑收藏");
    ctx.frame(&mut surface, &mut app);
    ctx.input.push_key(cpui::Key::Enter);
    ctx.frame(&mut surface, &mut app);
    assert_eq!(
        app.intent,
        Some(Intent::Act(flowgo_ui::launcher::Action::EditFavorite, 0))
    );
}

#[test]
fn tile_drops_never_open_the_target() {
    for (end, expected) in [
        (
            (180., 160.),
            Some(Intent::MoveFavorite("explorer".into(), "terminal".into())),
        ),
        (
            (158., 96.),
            Some(Intent::AssignFavorite("explorer".into(), "日常".into())),
        ),
        ((10., 380.), None),
    ] {
        let mut app = example();
        let mut ctx = Context::new(palette(false));
        let mut surface = Offscreen::new(flowgo_ui::WIDTH as f32, 454., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut app);
        }
        ctx.input.pointer = Some((62., 160.));
        ctx.frame(&mut surface, &mut app);
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut surface, &mut app);
        for at in [(78., 162.), end, end] {
            ctx.input.pointer = Some(at);
            ctx.frame(&mut surface, &mut app);
        }
        assert!(app.intent.is_none());
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut surface, &mut app);
        ctx.frame(&mut surface, &mut app);
        assert_eq!(app.intent, expected);
    }
}

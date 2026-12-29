use super::*;
use flowgo_core::search::Group;

#[test]
fn filter_tabs_stay_in_place_across_result_changes() {
    let mut app = Screens::new("控制面板");
    app.prefs.search.windows = true;
    app.launcher.replace(results(), false);
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(flowgo_ui::WIDTH as f32, 552., 2.).unwrap();
    let bounds = |ctx: &mut Context| {
        let tree = ctx.accessibility();
        ["全部", "应用", "文件夹", "文件", "窗口", "设置"].map(|label| {
            tree.nodes
                .iter()
                .find_map(|(_, node)| {
                    let rect = node.bounds()?;
                    (node.value() == Some(flowgo_ui::language::tr(label))
                        && rect.y0 >= 52.
                        && rect.y1 <= 86.)
                        .then_some(rect)
                })
                .unwrap_or_else(|| panic!("missing filter {label}"))
        })
    };
    for _ in 0..3 {
        ctx.frame(&mut surface, &mut app);
    }
    let initial = bounds(&mut ctx);
    for i in [1, 2, 3, 4, 5, 0] {
        let rect = initial[i];
        let before = app.launcher.effective_query().into_owned();
        ctx.input.pointer = Some((
            (rect.x0 + rect.x1) as f32 / 2.,
            (rect.y0 + rect.y1) as f32 / 2.,
        ));
        ctx.frame(&mut surface, &mut app);
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut surface, &mut app);
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut surface, &mut app);
        assert_ne!(app.launcher.effective_query(), before);
        app.launcher.replace(
            if i == 0 {
                results()
            } else {
                Results::default()
            },
            false,
        );
        for _ in 0..3 {
            ctx.frame(&mut surface, &mut app);
        }
        assert_eq!(bounds(&mut ctx), initial);
    }
}

#[test]
fn window_filter_follows_search_preferences_and_preserves_the_query() {
    use cpui::Key;

    for width in [480., 640.] {
        let mut app = Screens::new("ko");
        let mut ctx = Context::new(palette(false));
        let mut surface = Offscreen::new(width, 480., 1.).unwrap();
        let window_tab = |ctx: &mut Context| {
            ctx.accessibility().nodes.iter().any(|(_, node)| {
                node.value() == Some(flowgo_ui::language::tr("窗口"))
                    && node.bounds().is_some_and(|r| r.y0 >= 52. && r.y1 <= 86.)
            })
        };
        for _ in 0..3 {
            ctx.frame(&mut surface, &mut app);
        }
        assert!(!window_tab(&mut ctx));
        for expected in ["app ko", "d ko", "f ko", "set ko"] {
            ctx.input.push_key(Key::Tab);
            ctx.frame(&mut surface, &mut app);
            assert_eq!(app.launcher.effective_query(), expected);
        }
        ctx.input.shift = true;
        ctx.input.push_key(Key::Tab);
        ctx.frame(&mut surface, &mut app);
        assert_eq!(app.launcher.effective_query(), "f ko");
        ctx.input.shift = false;
        app.prefs.search.windows = true;
        ctx.input.push_key(Key::Tab);
        ctx.frame(&mut surface, &mut app);
        assert_eq!(app.launcher.effective_query(), "w ko");
        if width == 640. {
            assert!(window_tab(&mut ctx));
        }
        app.prefs.search.windows = false;
        ctx.frame(&mut surface, &mut app);
        assert_eq!(app.launcher.effective_query(), "ko");
        assert!(!window_tab(&mut ctx));
    }
}

fn results() -> Results {
    let items = vec![
        Target::new(
            "app:sample",
            "合成终端 SynthTerm",
            G::Terminal,
            D::Program(r"C:\Program Files\SynthTerm\2.4.1\SynthTerm.exe".into()),
            "",
        ),
        Target::new(
            "temporary:file:doc",
            "终端启动配置说明.txt",
            G::File,
            D::Document(r"D:\Samples\项目甲\docs\终端启动配置说明.txt".into()),
            "",
        ),
        Target::new(
            "temporary:window:sample",
            "合成终端 — 本地会话",
            G::Application,
            D::Window,
            "SynthTerm.exe",
        ),
        Target::new(
            "temporary:file:dir",
            "终端插件目录",
            G::Folder,
            D::Folder(r"D:\Tools\SynthTerm\plugins".into()),
            "",
        ),
        Target::new(
            "temporary:file:config",
            "term_keymap.json",
            G::File,
            D::Document(r"D:\Tools\SynthTerm\settings\term_keymap.json".into()),
            "",
        ),
    ];
    Results {
        items,
        groups: [
            (0, 2, "最佳匹配"),
            (2, 1, "窗口"),
            (3, 1, "文件夹"),
            (4, 1, "文件"),
        ]
        .map(|(start, count, label)| Group {
            start,
            count,
            label,
        })
        .to_vec(),
        source: Some("普通搜索就绪"),
        ..Default::default()
    }
}

pub(super) fn render(dark: bool, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
    let mut app = Screens::new("term");
    app.prefs.search.windows = true;
    app.launcher.replace(results(), false);
    let file = r"C:\Users\demo\AppData\Local\workspace\sample-workstation.json";
    let mut path = Screens::new(file);
    path.launcher.replace(
        Results {
            items: vec![Target::new(
                "temporary:path:demo",
                "sample-workstation.json",
                G::File,
                D::Document(file.into()),
                "",
            )],
            source: Some("Tab 补全 · Ctrl+Enter 定位"),
            ..Default::default()
        },
        false,
    );
    let height = path.launcher.height(&path.prefs) as f32;
    let mut prefs = PreferencesScreen {
        guide: Guide::new(&Preferences::default()),
        settings: Settings::default(),
        wizard: false,
        applications: vec![],
        reports: vec![],
        rescanning: None,
        hotkey_status: flowgo_ui::settings::HotkeyStatus::Active,
    };
    prefs.settings.page = 8;
    prefs.settings.draft.search.windows = true;
    for (name, w, h) in [
        ("mixed-results", flowgo_ui::WIDTH as f32, 552.),
        ("path-result", flowgo_ui::WIDTH as f32, height),
        ("mixed-settings", 1020., 700.),
        ("mixed-settings-small", 780., 520.),
    ] {
        let mut surface = Offscreen::new(w, h, scale)?;
        let mut ctx = Context::new(palette(dark));
        for _ in 0..6 {
            if name == "mixed-results" {
                ctx.frame(&mut surface, &mut app);
            } else if name == "path-result" {
                ctx.frame(&mut surface, &mut path);
            } else {
                ctx.frame(&mut surface, &mut prefs);
            }
        }
        save(&surface, &format!("{name}-{}", scale * 100.))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::Key;
    use flowgo_actions::Action;

    #[test]
    fn late_sections_do_not_steal_a_menu_selection_or_batch() {
        let mut app = Screens::new("term");
        let mut page = results();
        page.items.truncate(2);
        page.groups.clear();
        app.launcher.replace(page, false);
        let mut surface = Offscreen::new(flowgo_ui::WIDTH as f32, 552., 1.).unwrap();
        let mut ctx = Context::new(palette(false));
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut app);
        }
        ctx.input.push_key(Key::Down);
        ctx.frame(&mut surface, &mut app);
        assert_eq!(app.launcher.selected, 1);
        ctx.input.push_shortcut(Shortcut::command('k'));
        ctx.frame(&mut surface, &mut app);
        assert!(app.launcher.menu_open());
        let mut late = results();
        late.items.swap(1, 4);
        app.launcher.supplement(late, None);
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut app);
        }
        assert_eq!(app.launcher.selected, 4);
        assert!(app.launcher.menu_open());
        app.launcher.close_menu();
        app.launcher.batch.toggle(4);
        app.launcher.supplement(results(), None);
        assert_eq!(app.launcher.selected, 1);
        assert!(app.launcher.batch.rows.contains(&1));
        app.launcher.batch.clear();
        app.launcher.preview.open = true;
        app.launcher.supplement(
            Results {
                items: vec![results().items.remove(1)],
                ..Default::default()
            },
            None,
        );
        assert!(app.launcher.preview.open);
        app.launcher.preview.open = false;
        app.launcher.supplement(
            Results {
                items: vec![results().items.remove(0)],
                ..Default::default()
            },
            None,
        );
        assert!(app.launcher.results.require_choice);
        app.launcher.replace(Results::default(), true);
        app.launcher.supplement(results(), None);
        assert!(app.launcher.results.require_choice);
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut surface, &mut app);
        assert!(app.intent.is_none());
    }

    #[test]
    fn right_clicking_a_scrolled_result_keeps_it_in_place() {
        let page = |count: usize| Results {
            items: (0..count)
                .map(|i| {
                    Target::new(
                        format!("temporary:file:{i}"),
                        format!("sample-{i:02}.txt"),
                        G::File,
                        D::Document(format!(r"D:\Samples\sample-{i:02}.txt").into()),
                        "",
                    )
                })
                .collect(),
            groups: vec![
                Group {
                    start: 0,
                    count: 1,
                    label: "最佳匹配",
                },
                Group {
                    start: 1,
                    count: count - 1,
                    label: "文件",
                },
            ],
            source: Some("普通搜索就绪"),
            ..Default::default()
        };
        let mut app = Screens::new("sample");
        app.launcher.replace(page(24), false);
        let height = app.launcher.height(&app.prefs) as f32;
        let mut surface = Offscreen::new(flowgo_ui::WIDTH as f32, height, 1.).unwrap();
        let mut ctx = Context::new(palette(false));
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut app);
        }
        let row = |ctx: &mut Context, name: &str| {
            ctx.accessibility()
                .nodes
                .iter()
                .find_map(|(_, node)| (node.value() == Some(name)).then(|| node.bounds())?)
                .unwrap_or_else(|| panic!("{name} is not laid out"))
        };
        ctx.input.pointer = Some((200., 300.));
        ctx.input.scroll = 420.;
        for _ in 0..30 {
            ctx.frame(&mut surface, &mut app);
        }
        ctx.input.pointer = Some((201., 300.));
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut app);
        }
        let index = app.launcher.selected;
        let name = format!("sample-{index:02}.txt");
        assert!(index > 8, "the list did not scroll: {index}");
        let before = row(&mut ctx, &name);
        ctx.input.secondary = true;
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut app);
        }
        assert!(app.launcher.menu_open());
        assert_eq!(app.launcher.selected, index);
        assert_eq!(app.launcher.height(&app.prefs) as f32, height);
        assert_eq!(row(&mut ctx, &name), before);
        // Late results grow the list without moving the chosen row.
        app.launcher.supplement(page(27), None);
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut app);
        }
        assert_eq!(row(&mut ctx, &name), before);
        ctx.input.push_key(Key::Escape);
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut app);
        }
        assert!(!app.launcher.menu_open());
        assert_eq!(row(&mut ctx, &name), before);
    }

    #[test]
    fn right_clicking_the_search_box_opens_no_edit_menu_and_keeps_typing() {
        // Empty minimal home, ordinary search and parameter input. The recalled
        // query stays selected under the click, so typing replaces it.
        for (query, typed) in [("", "x"), ("sample", "x"), ("gh ", "gh x")] {
            let mut app = Screens::new(query);
            app.prefs.home = flowgo_core::Home::Minimal;
            let height = app.launcher.height(&app.prefs) as f32;
            let mut surface = Offscreen::new(flowgo_ui::WIDTH as f32, height, 1.).unwrap();
            let mut ctx = Context::new(palette(false));
            ctx.input.pointer = Some((300., 33.));
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut app);
            }
            // A second press must not bring the menu back either.
            for _ in 0..2 {
                ctx.input.secondary = true;
                for _ in 0..12 {
                    ctx.frame(&mut surface, &mut app);
                    let tree = ctx.accessibility();
                    assert!(
                        !tree
                            .nodes
                            .iter()
                            .any(|(_, node)| format!("{:?}", node.role()).starts_with("Menu")),
                        "an edit menu opened for {query:?}"
                    );
                }
            }
            assert!(!app.launcher.menu_open());
            ctx.input.text = "x".into();
            ctx.frame(&mut surface, &mut app);
            assert_eq!(app.launcher.query, typed);
        }
    }

    #[test]
    fn a_catalog_refresh_cannot_replace_the_previewed_file_with_another_target() {
        let mut app = Screens::new("term");
        app.launcher.replace(results(), false);
        app.launcher.selected = 1;
        app.launcher.preview.open = true;
        app.launcher.replace(
            Results {
                items: vec![results().items.remove(0)],
                ..Default::default()
            },
            true,
        );
        assert!(app.launcher.results.require_choice);
        app.launcher.replace(
            Results {
                items: vec![results().items.remove(0)],
                ..Default::default()
            },
            true,
        );
        assert!(app.launcher.results.require_choice);
        app.launcher.replace(results(), false);
        assert!(!app.launcher.results.require_choice);
    }

    #[test]
    fn headings_do_not_consume_shortcuts_and_window_queries_expire() {
        let mut app = Screens::new("term");
        app.launcher.replace(results(), false);
        let mut surface = Offscreen::new(flowgo_ui::WIDTH as f32, 552., 1.).unwrap();
        let mut ctx = Context::new(palette(false));
        for _ in 0..5 {
            ctx.frame(&mut surface, &mut app);
        }
        for _ in 0..2 {
            ctx.input.push_key(Key::Down);
            ctx.frame(&mut surface, &mut app);
        }
        assert_eq!(
            app.launcher.results.items[app.launcher.selected].destination,
            D::Window
        );
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut surface, &mut app);
        assert_eq!(app.intent.take(), Some(Intent::Act(Action::Open, 2)));
        app.launcher.prefill("w sample".into());
        app.launcher.suspend(Instant::now(), true);
        assert!(app.launcher.results.items.is_empty() && app.launcher.query.is_empty());
    }

    #[test]
    fn hover_selects_in_one_frame_and_folder_rows_keep_constant_layout() {
        let mut items = vec![Target::new(
            "app:wechat",
            "微信",
            G::Application,
            D::Link(r"C:\ProgramData\Microsoft\Windows\Start Menu\WeChat.lnk".into()),
            "",
        )];
        let parents: Vec<String> = (0..8).map(|i| format!(r"C:\Samples\dir-{i}")).collect();
        for (i, parent) in parents.iter().enumerate() {
            items.push(Target::new(
                format!("temporary:file:{i}"),
                "wx",
                G::Folder,
                D::Folder(format!(r"{parent}\wx").into()),
                "",
            ));
        }
        let mut app = Screens::new("wx");
        app.launcher.replace(
            Results {
                items,
                groups: vec![
                    Group {
                        start: 0,
                        count: 1,
                        label: "最佳匹配",
                    },
                    Group {
                        start: 1,
                        count: 8,
                        label: "文件夹",
                    },
                ],
                source: Some("普通搜索就绪"),
                ..Default::default()
            },
            false,
        );
        let height = app.launcher.height(&app.prefs) as f32;
        let mut surface = Offscreen::new(flowgo_ui::WIDTH as f32, height, 1.).unwrap();
        let mut ctx = Context::new(palette(false));
        let start = Instant::now();
        ctx.input.pointer = Some((5., 5.));
        for frame in 0..4 {
            ctx.input.time = Some(start + std::time::Duration::from_millis(frame * 100));
            ctx.frame(&mut surface, &mut app);
        }
        let node_bounds = |ctx: &mut Context, text: &str| {
            ctx.accessibility()
                .nodes
                .iter()
                .find_map(|(_, node)| (node.value() == Some(text)).then(|| node.bounds())?)
        };
        let title_ys = |ctx: &mut Context| {
            let mut ys: Vec<_> = ctx
                .accessibility()
                .nodes
                .iter()
                .filter_map(|(_, node)| {
                    (node.value() == Some("wx"))
                        .then(|| node.bounds())
                        .flatten()
                        .map(|r| r.y0)
                })
                .collect();
            ys.sort_by(f64::total_cmp);
            ys
        };
        // Every visible folder row renders its parent path even when unselected.
        let mut path_rects = Vec::new();
        for parent in &parents[..5] {
            let rect = node_bounds(&mut ctx, parent)
                .unwrap_or_else(|| panic!("missing parent path {parent}"));
            path_rects.push(rect);
        }
        let before_ys = title_ys(&mut ctx);
        assert!(before_ys.len() >= 5);

        // Move pointer to the first folder row and verify single-frame switch.
        let row1 = path_rects[0];
        ctx.input.time = Some(start + std::time::Duration::from_millis(416));
        ctx.input.pointer = Some(((row1.x0 + row1.x1) as f32 / 2., row1.y0 as f32));
        let out1 = ctx.frame(&mut surface, &mut app);
        assert_eq!(app.launcher.selected, 1);
        assert!(!out1.repaint);
        assert_eq!(title_ys(&mut ctx), before_ys);

        // Move pointer to the second folder row and verify single-frame switch.
        let row2 = path_rects[1];
        ctx.input.time = Some(start + std::time::Duration::from_millis(432));
        ctx.input.pointer = Some(((row2.x0 + row2.x1) as f32 / 2., row2.y0 as f32));
        let out2 = ctx.frame(&mut surface, &mut app);
        assert_eq!(app.launcher.selected, 2);
        assert!(!out2.repaint);
        assert_eq!(title_ys(&mut ctx), before_ys);
    }
}

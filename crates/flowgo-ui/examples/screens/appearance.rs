use super::*;
use flowgo_core::{Accent, Appearance};
use flowgo_ui::settings::McpPage;

fn fixture_for(p: &Preferences) -> PreferencesScreen {
    let mut settings = Settings::for_prefs(p);
    settings.page = 1;
    settings.windows_accent = Some(0x0078d4);
    PreferencesScreen {
        guide: Guide::new(p),
        settings,
        wizard: false,
        applications: applications(),
        reports: reports(),
        rescanning: None,
    }
}

struct Sample {
    theme: cpui::Theme,
    label: String,
    scale: f32,
}
impl Sample {
    fn capture(
        &self,
        page: &str,
        size: (f32, f32),
        view: &mut impl App,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut ctx = Context::new(self.theme);
        ctx.set_locale(flowgo_ui::language::locale());
        let mut surface = Offscreen::new(size.0, size.1, self.scale)?;
        for _ in 0..4 {
            ctx.frame(&mut surface, view);
        }
        if page == "menu" || page == "en-menu" {
            ctx.input.shortcuts.push(Shortcut::command('k'));
            for _ in 0..4 {
                ctx.frame(&mut surface, view);
            }
        }
        if page.starts_with("en-") {
            check_accessibility(&ctx, page);
        }
        save(
            &surface,
            &format!("accent-{page}-{}-{}", self.label, self.scale * 100.),
        )?;
        Ok(())
    }
}

// Check the actual tree after layout, including controls whose placeholder has disappeared.
fn check_accessibility(ctx: &Context, page: &str) {
    use cpui::accesskit::Role;
    let tree = ctx.accessibility();
    for (_, node) in &tree.nodes {
        if matches!(
            node.role(),
            Role::Button
                | Role::TextInput
                | Role::RadioGroup
                | Role::RadioButton
                | Role::CheckBox
                | Role::Switch
                | Role::ComboBox
                | Role::ColumnHeader
                | Role::Splitter
        ) {
            assert!(
                node.label().is_some_and(|label| !label.trim().is_empty()),
                "{page}: unnamed {:?} at {:?}",
                node.role(),
                node.bounds()
            );
        }
    }
    let expected = match page {
        "en-home" => "File Explorer",
        "en-tools-error" => "Invalid JSON · Line 2",
        "en-suggestions" => "Local time",
        "en-clipboard" => "Clipboard image",
        "en-menu" => "Search actions",
        "en-files" => "Search files",
        _ => return,
    };
    assert!(
        tree.nodes
            .iter()
            .any(|(_, node)| [node.label(), node.value()]
                .into_iter()
                .flatten()
                .any(|s| s.contains(expected))),
        "{page}: missing {expected}"
    );
}

fn check_live_language() -> Result<(), Box<dyn std::error::Error>> {
    use flowgo_ui::language;
    let mut files = contrast::files();
    let mut launcher = Screens::new("工作区 测试");
    let selected = files.browser.selected;
    let query = files.browser.request.input.clone();
    let mut file_ctx = Context::new(palette(false));
    let mut launcher_ctx = Context::new(palette(false));
    for (english, scale) in [
        (false, 1.),
        (true, 1.25),
        (true, 1.5),
        (false, 2.),
        (true, 1.),
    ] {
        language::set_english(english);
        file_ctx.set_locale(language::locale());
        launcher_ctx.set_locale(language::locale());
        let mut large = Offscreen::new(1120., 720., scale)?;
        let mut small = Offscreen::new(720., 478., scale)?;
        for _ in 0..4 {
            file_ctx.frame(&mut large, &mut files);
            launcher_ctx.frame(&mut small, &mut launcher);
        }
        assert_eq!(files.browser.selected, selected);
        assert_eq!(files.browser.request.input, query);
        assert_eq!(launcher.launcher.query, "工作区 测试");
        for (ctx, label, value) in [
            (&file_ctx, "搜索文件", query.as_str()),
            (&launcher_ctx, "搜索应用、文件或命令", "工作区 测试"),
        ] {
            assert!(
                ctx.accessibility()
                    .nodes
                    .iter()
                    .any(|(_, node)| node.label() == Some(language::tr(label))
                        && node.value() == Some(value)),
                "Missing {label} at scale {scale}, English={english}"
            );
        }
    }
    Ok(())
}

pub(super) fn language_screens() -> Result<(), Box<dyn std::error::Error>> {
    use flowgo_core::Language;
    use flowgo_ui::language;
    check_live_language()?;
    language::set_english(true);
    let p = Preferences {
        language: Language::English,
        ..Default::default()
    };
    for (dark, scale) in [(false, 1.), (true, 1.5), (false, 2.)] {
        let sample = Sample {
            theme: palette(dark),
            label: if dark { "dark".into() } else { "light".into() },
            scale,
        };
        for step in 0..5 {
            let mut view = fixture_for(&p);
            view.wizard = true;
            view.guide.step = step;
            sample.capture(&format!("en-guide{step}"), (720., 494.), &mut view)?;
        }
        for page in 0..11 {
            let mut view = fixture_for(&p);
            view.settings.page = page;
            sample.capture(&format!("en-page{page}"), (1000., 720.), &mut view)?;
            if page < 2 {
                sample.capture(&format!("en-narrow{page}"), (780., 500.), &mut view)?;
            }
        }
        sample.capture("en-clipboard", (720., 360.), &mut clipboard::results())?;
        sample.capture("en-suggestions", (720., 458.), &mut tools::suggestions())?;
        sample.capture(
            "en-tools-error",
            (720., 530.),
            &mut tools::panel("json", "{\n  \"sample\": nope\n}"),
        )?;
        sample.capture(
            "en-tools-color",
            (720., 530.),
            &mut tools::panel("color", "#00652C"),
        )?;
        sample.capture("en-home", (720., 478.), &mut Screens::new(""))?;
        sample.capture("en-menu", (720., 460.), &mut choice_fixture())?;
        sample.capture("en-files", (1120., 720.), &mut contrast::files())?;
        let mut disabled = FilesScreen {
            browser: Default::default(),
            prefs: p.clone(),
            view: Default::default(),
        };
        sample.capture("en-disabled", (820., 490.), &mut disabled)?;
        for size in [(1000., 720.), (780., 500.)] {
            for (mode, name, preview) in recovery::cases() {
                let mut view = recovery::fixture(mode);
                if let Some(choice) = preview {
                    assert!(view.settings.preview_recovery(choice));
                }
                sample.capture(&format!("en-recovery-{name}-{}", size.0), size, &mut view)?;
            }
            for name in ["logs", "report"] {
                let mut view = diagnostics::fixture(name == "report");
                sample.capture(&format!("en-{name}-{}", size.0), size, &mut view)?;
            }
            for page in [
                "overview",
                "rules",
                "review",
                "evidence",
                "versions",
                "usage",
                "repair",
                "launch",
                "dynamic",
                "environment",
                "policy",
                "aliases",
                "quick",
                "arguments",
                "favorites",
                "favorite-edit",
                "bookmarks",
                "clipboard",
                "clipboard-clear",
                "mcp-auth",
                "mcp-diagnostics",
                "folder-rule",
                "folder-invalid",
                "single-empty",
                "single-checked",
                "single-duplicate",
                "sources-status",
                "update-pending",
                "update-missing",
                "update-untrusted",
                "update-integrity",
                "update-version",
                "update-portable",
                "update-ready",
            ] {
                let mut view = app_page(&p, page);
                sample.capture(&format!("en-{page}-{}", size.0), size, &mut view)?;
            }
        }
    }
    Ok(())
}

fn app_page(p: &Preferences, page: &str) -> PreferencesScreen {
    let mut view = fixture_for(p);
    let settings = &mut view.settings;
    settings.page = 5;
    let first = &mut view.applications[0];
    match page {
        "folder-rule" | "folder-invalid" => {
            let root = PathBuf::from(r"D:\Tools\项目甲");
            settings.draft.folders.push(root.clone());
            settings.draft.folder_rules.insert(
                root.clone(),
                flowgo_core::applications::FolderRule {
                    name: "开发工具".into(),
                    template: if page == "folder-invalid" {
                        "{unknown}"
                    } else {
                        "{name} · {folder}"
                    }
                    .into(),
                    ..Default::default()
                },
            );
            settings.edit_folder(Some(&root));
        }
        "sources-status" => status_fixture(&mut view),
        "single-empty" => settings.open_single_app(),
        "single-checked" | "single-duplicate" => {
            if page == "single-duplicate" {
                settings.draft.manual_apps.insert(
                    first.target.id.clone(),
                    r"D:\Tools\项目甲\SynthTerm\sterm.exe".into(),
                );
            }
            single_fixture(&mut view);
        }
        case if case.starts_with("update-") => version::update_fixture(settings, &case[7..]),
        "aliases" => {
            let id = profile_fixture(&mut settings.draft, first);
            settings
                .draft
                .aliases
                .insert("term".into(), vec!["app:0".into(), "app:1".into()]);
            settings.open_alias_bindings("term", Some(&id));
        }
        "quick" | "arguments" => {
            first.program = r"D:\Samples\SynthTerm.exe".into();
            first.target.destination = D::Program(first.program.clone());
            first.arguments.clear();
            let p = &mut settings.draft;
            p.aliases.insert("vm".into(), vec![first.target.id.clone()]);
            if page == "arguments" {
                p.parameter_aliases
                    .insert("vm".into(), first.target.id.clone());
            }
            settings.open_alias_bindings("vm", None);
        }
        "favorites" | "favorite-edit" => {
            let p = &mut settings.draft;
            p.favorites = ["app:0", "notepad", "app:1", "missing"]
                .map(String::from)
                .into();
            p.collection.set_group(None, "开发").unwrap();
            p.label_favorite("app:0", "工作终端", "开发").unwrap();
            p.label_favorite("missing", "旧版编辑器", "").unwrap();
            settings.open_favorites((page == "favorite-edit").then(|| "app:0".into()));
        }
        "bookmarks" => {
            bookmarks::add_sources(&mut settings.draft);
            settings.open_bookmarks();
        }
        "clipboard" | "clipboard-clear" => {
            settings.draft.clipboard.history = true;
            settings.open_clipboard(page == "clipboard-clear");
        }
        "mcp-auth" => settings.open_mcp(McpPage::Authorization),
        "mcp-diagnostics" => settings.open_mcp(McpPage::Diagnostics),
        "rules" => {
            use flowgo_core::applications::{Condition, DisplayRule, Visibility};
            settings.draft.display_rules = vec![DisplayRule {
                name: "隐藏临时工具".into(),
                enabled: true,
                condition: Condition::Wildcard("*_tmp.exe".into()),
                action: Visibility::Hide,
                expires: None,
            }]
            .try_into()
            .unwrap();
            settings.open_display_rules(Some(0));
        }
        "overview" => {
            settings.open_overview();
            settings.update_runtime(flowgo_ui::settings::RuntimeSnapshot {
                memory: Some((71303168, 38510592)),
                cpu: Some(0.8),
                wake: Some(std::time::Duration::from_millis(14)),
                query: Some((std::time::Duration::from_millis(9), 18)),
                app_cache: Some(11_400_008),
                index_cache: Some(7_000_009),
            });
        }
        "review" => {
            settings.draft.discovery = flowgo_core::Discovery::Review;
            settings.start_batch_review();
        }
        "repair" => {
            let mut moved = view.applications[4].clone();
            settings.start_repair(&moved.target.id);
            moved.health = Health::Available;
            moved.program = PathBuf::from(r"D:\Tools\项目甲\CalcPro\calcpro.exe");
            moved.target.id = "app:moved".into();
            moved.target.destination = D::Program(moved.program.clone());
            settings.located(Ok(moved));
        }
        "usage" => {
            settings
                .draft
                .record_success(&first.target.id, flowgo_core::now());
            settings.open_app_usage(first);
            let ticket = settings.begin_measurement(first).unwrap();
            settings.finish_measurement(
                &ticket,
                Ok(flowgo_core::applications::DirectoryUsage {
                    directories: 18,
                    files: 412,
                    bytes: 193567130,
                    skipped: 2,
                    errors: 0,
                }),
            );
        }
        "versions" => {
            for (app, version) in view.applications.iter_mut().zip(["2.4.1", "2.3.0"]) {
                app.metadata.company = "Sample".into();
                app.metadata.version = version.into();
                app.arguments.clear();
                app.program = PathBuf::from(r"C:\Program Files\SynthTerm")
                    .join(version)
                    .join("sterm.exe");
                app.target.destination = D::Program(app.program.clone());
                app.sources[0].kind = flowgo_core::applications::SourceKind::ProgramFiles;
                app.sources[0].path = app.program.clone();
            }
            settings.open_versions(&view.applications[0], &view.applications);
        }
        "launch" | "dynamic" | "environment" | "policy" => {
            first.target.destination = D::Program(first.program.clone());
            first.arguments.clear();
            let id = profile_fixture(&mut settings.draft, first);
            let tab = match page {
                "environment" => {
                    group_fixture(&mut settings.draft, &id);
                    LaunchTab::Environment
                }
                "policy" => LaunchTab::Policy,
                "dynamic" => {
                    let profile = settings.draft.launch_profiles.get_mut(&id).unwrap();
                    profile.dynamic = true;
                    profile.arguments = vec!["--query={query}".into(), "{app_dir}".into()];
                    LaunchTab::Basic
                }
                _ => LaunchTab::Basic,
            };
            settings.open_launch_profiles(first, Some(&id), None, tab);
        }
        "evidence" => settings.open_app_evidence(&first.target.id),
        _ => unreachable!(),
    }
    view
}

impl Sample {
    fn details(&self, p: &Preferences) -> Result<(), Box<dyn std::error::Error>> {
        for step in 1..5 {
            let mut view = fixture_for(p);
            view.wizard = true;
            view.guide.step = step;
            self.capture(&format!("guide{}", step + 1), (720., 494.), &mut view)?;
        }
        for page in [
            "favorites",
            "sources-status",
            "single",
            "evidence",
            "usage",
            "rules",
            "versions",
            "launch",
            "environment",
            "policy",
            "bookmarks",
            "clipboard",
            "clipboard-clear",
            "mcp-auth",
            "mcp-diagnostics",
            "overview",
            "logs",
            "report",
            "recovery",
            "update",
            "portable",
        ] {
            let mut view = fixture_for(p);
            let settings = &mut view.settings;
            let first = &view.applications[0];
            match page {
                "favorites" => settings.open_favorites(None),
                "sources-status" => settings.open_source_status(),
                "single" => settings.open_single_app(),
                "evidence" => settings.open_app_evidence(&first.target.id),
                "usage" => settings.open_app_usage(first),
                "rules" => settings.open_display_rules(None),
                "versions" => settings.open_versions(first, &view.applications),
                "launch" | "environment" | "policy" => {
                    let id = profile_fixture(&mut settings.draft, first);
                    let tab = match page {
                        "environment" => LaunchTab::Environment,
                        "policy" => LaunchTab::Policy,
                        _ => LaunchTab::Basic,
                    };
                    settings.open_launch_profiles(first, Some(&id), None, tab);
                }
                "bookmarks" => settings.open_bookmarks(),
                "clipboard" | "clipboard-clear" => {
                    settings.draft.clipboard.history = true;
                    settings.open_clipboard(page == "clipboard-clear");
                }
                "mcp-auth" => settings.open_mcp(McpPage::Authorization),
                "mcp-diagnostics" => settings.open_mcp(McpPage::Diagnostics),
                "overview" => settings.open_overview(),
                "logs" | "report" => view = diagnostics::fixture(page == "report"),
                "recovery" => view = recovery::fixture(flowgo_core::recovery::Mode::Corrupt),
                "update" => settings
                    .check_update(r"D:\Demo\setup.exe".into(), Some(Err("更新包未通过验证。"))),
                "portable" => {
                    settings.portable = true;
                    settings.review_display(
                        r"D:\Demo".into(),
                        Some(flowgo_core::portable::DisplayProfile {
                            appearance: Appearance::Dark,
                            home: flowgo_core::Home::List,
                            hide_on_blur: false,
                        }),
                    );
                }
                _ => unreachable!(),
            }
            self.capture(&format!("detail-{page}"), (1000., 720.), &mut view)?;
        }
        Ok(())
    }
}

pub(super) fn render(details: bool) -> Result<(), Box<dyn std::error::Error>> {
    for (appearance, mode) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
        for (accent, color) in [(Accent::Indigo, "indigo"), (Accent::Green, "green")] {
            let p = Preferences {
                appearance,
                accent,
                ..Default::default()
            };
            let theme = flowgo_ui::accent_themes(Default::default(), accent)
                [usize::from(appearance == Appearance::Dark)];
            for scale in [1., 1.5, 2.] {
                let sample = Sample {
                    theme,
                    label: format!("{mode}-{color}"),
                    scale,
                };
                if details {
                    sample.details(&p)?;
                    continue;
                }
                let mut guide = fixture_for(&p);
                guide.wizard = true;
                sample.capture("guide", (720., 494.), &mut guide)?;
                sample.capture("home", (720., 478.), &mut Screens::new(""))?;
                for (page, name) in [
                    "general", "settings", "layout", "sources", "privacy", "apps", "index", "mcp",
                    "search", "modules", "version",
                ]
                .into_iter()
                .enumerate()
                {
                    let mut view = fixture_for(&p);
                    view.settings.page = page;
                    sample.capture(name, (1000., 720.), &mut view)?;
                }
                sample.capture("narrow", (780., 500.), &mut fixture_for(&p))?;
                let mut launcher = Screens::new("记");
                sample.capture(
                    "results",
                    (720., launcher.launcher.height(&p) as f32),
                    &mut launcher,
                )?;
                sample.capture("menu", (720., 460.), &mut choice_fixture())?;
                sample.capture("files", (1120., 720.), &mut contrast::files())?;
            }
        }
    }
    Ok(())
}

#[test]
fn changing_system_colors_and_scale_preserves_live_file_selection() {
    use flowgo_platform::windows::VisualSettings;
    let mut view = contrast::files();
    let mut ctx = Context::new(palette(false));
    ctx.set_appearance(cpui::Appearance::System);
    let query = view.browser.request.input.clone();
    let selected = view.browser.selected;
    let mut previous = None;
    for (scale, dark, rgb) in [
        (1., false, 0x3857c8),
        (1.5, true, 0x3857c8),
        (2., true, 0x0078d4),
        (1., false, 0x7b42bc),
    ] {
        let themes = flowgo_ui::accent_themes(
            VisualSettings {
                accent: Some(rgb),
                reduce_motion: true,
                contrast: None,
            },
            Accent::Windows,
        );
        ctx.set_system_dark(dark);
        ctx.set_themes(themes[0], themes[1]);
        let mut surface = Offscreen::new(1120., 720., scale).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut view);
        }
        let expected = themes[usize::from(dark)].accent;
        assert_eq!(ctx.theme().accent, expected);
        assert_ne!(previous, Some(expected));
        previous = Some(expected);
        assert_eq!(view.browser.request.input, query);
        assert_eq!(view.browser.selected, selected);
    }
}

#[test]
fn mouse_and_keyboard_change_preview_without_touching_saved_appearance() {
    let saved = Preferences::default();
    let mut view = fixture_for(&saved);
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(1000., 720., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut view);
    }
    click(&mut ctx, &mut surface, &mut view, 480., 273.);
    assert_eq!(
        view.settings.appearance_preview(),
        Some((Appearance::System, Accent::Indigo))
    );
    ctx.input.push_key(cpui::Key::Tab);
    ctx.frame(&mut surface, &mut view);
    ctx.input.push_key(cpui::Key::Enter);
    ctx.frame(&mut surface, &mut view);
    assert_eq!(
        view.settings.appearance_preview(),
        Some((Appearance::System, Accent::Violet))
    );
    click(&mut ctx, &mut surface, &mut view, 884., 690.);
    assert_eq!(view.settings.appearance_preview(), None);
    assert_eq!(view.settings.draft, saved);
}

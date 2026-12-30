use super::*;
use flowgo_core::{Accent, Appearance};
use flowgo_ui::settings::McpPage;

#[path = "appearance/scroll.rs"]
mod scroll;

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
        hotkey_status: flowgo_ui::settings::HotkeyStatus::Active,
    }
}

struct Sample {
    theme: cpui::Theme,
    label: String,
    scale: f32,
}

struct GuideFeedback {
    flow: Guide,
    saved: Preferences,
    status: flowgo_ui::settings::HotkeyStatus,
    applied: Option<Preferences>,
}
impl App for GuideFeedback {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if let Some(next) = self.flow.show(ui, self.status, &self.saved) {
            self.applied = Some(next);
        }
    }
}

fn guide_feedback(denied: bool) -> GuideFeedback {
    use flowgo_ui::settings::HotkeyStatus;
    let saved = Preferences::default();
    let mut flow = Guide::new(&saved);
    if denied {
        flow.step = 2;
        let path = format!(r"D:\{}Demo", "Sample Folder\\".repeat(12));
        flow.draft.folders.push(path.clone().into());
        flow.error = Some(if flowgo_ui::language::english() {
            format!("Access denied. Choose a readable folder or remove it. {path}")
        } else {
            format!("无法读取目录，请重新选择可访问的目录或移除该项。{path}")
        });
    }
    GuideFeedback {
        flow,
        saved,
        applied: None,
        status: if denied {
            HotkeyStatus::Active
        } else {
            HotkeyStatus::Unavailable
        },
    }
}

pub(super) fn journal_status() -> Result<(), Box<dyn std::error::Error>> {
    use flowgo_files::{Coverage, FileView, Phase};
    use flowgo_ui::language;
    struct JournalScreen(PreferencesScreen, FileView);
    impl App for JournalScreen {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.show_with_files(ui, &self.1);
        }
    }
    let mut p = Preferences::default();
    p.files.enabled = true;
    p.files.use_journal = true;
    let (root, hits) = file_sample();
    let entries = std::sync::Arc::new(
        hits.into_iter()
            .map(|hit| {
                (
                    hit.path.strip_prefix(&root.path).unwrap().to_path_buf(),
                    hit.entry,
                )
            })
            .collect::<flowgo_files::Snapshot>(),
    );
    p.files.roots.push(root.clone());
    for english in [false, true] {
        language::set_english(english);
        let lang = if english { "en" } else { "zh" };
        for (case, phase, watching, expected) in [
            (
                "paused-return",
                Phase::Paused,
                false,
                if english {
                    "Resume indexing to verify this folder"
                } else {
                    "恢复索引并核对目录后再显示结果"
                },
            ),
            (
                "read",
                Phase::CatchingUp,
                true,
                if english {
                    "Catching up on changes · Batches read 128"
                } else {
                    "正在追赶变更日志 · 已读取 128 批"
                },
            ),
            (
                "notify",
                Phase::Ready,
                true,
                if english {
                    "USN fallback to directory notifications"
                } else {
                    "USN 已回退到目录通知"
                },
            ),
            (
                "sweep",
                Phase::Ready,
                false,
                if english {
                    "USN fallback to scheduled scans"
                } else {
                    "USN 已回退到定时对账"
                },
            ),
        ] {
            for (width, height) in [(780., 500.), (1000., 720.)] {
                for (dark, scale) in [(false, 1.), (true, 1.5), (false, 2.)] {
                    let mut view = JournalScreen(fixture_for(&p), FileView::default());
                    view.0.settings.page = 6;
                    view.1.coverage.push(Coverage {
                        root: root.clone(),
                        phase,
                        watching,
                        verified: phase != Phase::Paused,
                        visited: if phase == Phase::CatchingUp {
                            128
                        } else {
                            entries.len()
                        },
                        updated: 1,
                        entries: entries.clone(),
                    });
                    let mut ctx = Context::new(palette(dark));
                    ctx.set_locale(language::locale());
                    let mut surface = Offscreen::new(width, height, scale)?;
                    for _ in 0..4 {
                        ctx.frame(&mut surface, &mut view);
                    }
                    let name = format!("journal-{lang}-{case}-{width}-{}", scale * 100.);
                    let mut visible = false;
                    for _ in 0..12 {
                        let tree = ctx.accessibility();
                        if tree.nodes.iter().any(|(_, n)| {
                            [n.label(), n.value()]
                                .into_iter()
                                .flatten()
                                .any(|v| v.contains(expected))
                                && n.bounds().is_some_and(|r| {
                                    r.y0 >= 80.
                                        && r.y1 <= f64::from(height)
                                        && r.x0 >= 220.
                                        && r.x1 <= f64::from(width)
                                        && r.y1 > r.y0
                                        && r.x1 > r.x0
                                })
                        }) {
                            visible = true;
                            break;
                        }
                        ctx.input.pointer = Some((400., 300.));
                        ctx.input.scroll = 95.;
                        for _ in 0..4 {
                            ctx.frame(&mut surface, &mut view);
                        }
                    }
                    save(&surface, &name)?;
                    assert!(visible, "{name}: missing or unreachable {expected}");
                    check_accessibility(&ctx, &name);
                }
            }
        }
    }
    Ok(())
}

// Reuse the exact matrix fixtures when iterating on version and update pages.
fn include_page(page: &str) -> bool {
    if std::env::args().any(|arg| arg == "--general-matrix") {
        return matches!(
            page,
            "general"
                | "en-page0"
                | "en-narrow0"
                | "detail-rules"
                | "detail-rules-populated"
                | "en-rules-1000"
                | "en-rules-780"
        );
    }
    if std::env::args().any(|arg| arg == "--scroll-matrix") {
        return matches!(
            page,
            "sources"
                | "privacy"
                | "detail-mcp-auth"
                | "restore-points"
                | "en-page3"
                | "en-page4"
                | "en-narrow0"
                | "en-mcp-auth-1000"
                | "en-folder-rule-1000"
                | "en-folder-invalid-1000"
        ) || page.starts_with("en-") && page.ends_with("-780");
    }
    if std::env::args().any(|arg| arg == "--guide-matrix") {
        return page.starts_with("guide") || page.starts_with("en-guide");
    }
    !std::env::args().any(|arg| arg == "--version-matrix")
        || matches!(
            page,
            "version" | "detail-update" | "detail-portable" | "en-page10"
        )
        || page.starts_with("update-")
        || page.starts_with("en-update-")
}

impl Sample {
    fn capture(
        &self,
        page: &str,
        size: (f32, f32),
        view: &mut impl App,
    ) -> Result<(), Box<dyn std::error::Error>> {
        if !include_page(page) {
            return Ok(());
        }
        let mut ctx = Context::new(self.theme);
        ctx.set_locale(flowgo_ui::language::locale());
        let mut fonts = cpui::FontSet::default();
        fonts.ui = flowgo_ui::ui_fonts(&[]);
        let mut surface = Offscreen::with_fonts(size.0, size.1, self.scale, &fonts)?;
        for _ in 0..4 {
            ctx.frame(&mut surface, view);
        }
        if page == "menu" || page == "en-menu" {
            ctx.input.shortcuts.push(Shortcut::command('k'));
            for _ in 0..4 {
                ctx.frame(&mut surface, view);
            }
        }
        let frame = format!("accent-{page}-{}-{}", self.label, self.scale * 100.);
        capture_frame(&mut ctx, &mut surface, view, page, &frame, size)?;
        if page == "general" || page == "en-page0" {
            check_general(&ctx, false);
            toggle_language(&mut ctx, &mut surface, view, true);
            check_general(&ctx, true);
            capture_frame(
                &mut ctx,
                &mut surface,
                view,
                page,
                &format!("collapsed-{frame}"),
                size,
            )?;
            toggle_language(&mut ctx, &mut surface, view, false);
            check_general(&ctx, false);
        } else if matches!(page, "detail-rules" | "detail-rules-populated") {
            for label in ["取消", "保存"] {
                check_center(&ctx, label, 637.578125);
            }
        }
        Ok(())
    }
}

fn toggle_language(
    ctx: &mut Context,
    surface: &mut Offscreen,
    view: &mut impl App,
    collapse: bool,
) {
    let label = flowgo_ui::language::tr(if collapse {
        "收起语言选项"
    } else {
        "界面语言 / Language"
    });
    let r = ctx
        .accessibility()
        .nodes
        .iter()
        .find_map(|(_, node)| {
            (node.label() == Some(label) && node.role() == cpui::accesskit::Role::Button)
                .then(|| node.bounds())
                .flatten()
        })
        .expect("missing language toggle");
    click(
        ctx,
        surface,
        view,
        ((r.x0 + r.x1) / 2.) as f32,
        ((r.y0 + r.y1) / 2.) as f32,
    );
    for _ in 0..3 {
        ctx.frame(surface, view);
    }
}

// Vertical centers in logical pixels from the 1000 × 720 design windows.
fn check_center(ctx: &Context, label: &str, expected: f64) {
    let tree = ctx.accessibility();
    let mut matches = tree
        .nodes
        .iter()
        .filter(|(_, n)| interactive(n.role()) && n.label() == Some(label));
    let rect = matches
        .next()
        .and_then(|(_, n)| n.bounds())
        .unwrap_or_else(|| panic!("missing {label}"));
    assert!(matches.next().is_none(), "duplicate {label}");
    let actual = (rect.y0 + rect.y1) / 2.;
    assert!(
        (actual - expected).abs() <= 2.,
        "{label}: expected {expected}, got {actual}"
    );
}

fn check_general(ctx: &Context, collapsed: bool) {
    use flowgo_ui::language::tr;
    if collapsed {
        assert!(
            !ctx.accessibility()
                .nodes
                .iter()
                .any(|(_, n)| n.label() == Some("English"))
        );
        for (label, y) in [
            ("保存更改", 42.),
            ("Windows 开机自启动", 166.),
            ("失去焦点时自动隐藏", 239.),
            ("打开引导", 353.),
            ("恢复默认", 426.),
        ] {
            check_center(ctx, tr(label), y);
        }
    } else {
        check_center(ctx, tr("保存更改"), 42.);
        for label in [tr("跟随系统"), "简体中文", "English"] {
            check_center(ctx, label, 156.);
        }
        for (i, label) in [
            "Windows 开机自启动",
            "失去焦点时自动隐藏",
            "打开引导",
            "彻底退出 flowGo",
        ]
        .iter()
        .enumerate()
        {
            check_center(ctx, tr(label), 252. + 63. * i as f64);
        }
    }
}

fn open_close_confirmation(ctx: &mut Context, surface: &mut Offscreen, view: &mut Screens) {
    let tree = ctx.accessibility();
    let mut rows: Vec<_> = tree
        .nodes
        .iter()
        .filter_map(|(_, n)| {
            (n.role() == cpui::accesskit::Role::Button && n.label() == Some("关闭"))
                .then(|| n.bounds())
                .flatten()
        })
        .collect();
    rows.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    assert_eq!(rows.len(), 3, "one close button for each sample window");
    for pair in rows.windows(2) {
        assert!(pair[0].y1 < pair[1].y0 && (pair[0].x0 - pair[1].x0).abs() < 1.);
    }
    let r = rows[1];
    let (x, y) = ((r.x0 + r.x1) as f32 / 2., (r.y0 + r.y1) as f32 / 2.);
    assert!(x > 0. && x < 720. && y > 0. && y < 460.);
    click(ctx, surface, view, x, y);
    assert_eq!(view.launcher.picker_selection(), Some(1));
    assert!(
        ctx.accessibility()
            .nodes
            .iter()
            .any(|(_, n)| n.label() == Some("确认关闭"))
    );
}

#[cfg(test)]
fn focused_edit(ctx: &Context) -> String {
    let tree = ctx.accessibility();
    let (_, node) = tree
        .nodes
        .iter()
        .find(|(id, _)| *id == tree.focus)
        .expect("focus must be in the current tree");
    assert_eq!(node.role(), cpui::accesskit::Role::TextInput);
    node.label()
        .expect("focused edit must have a label")
        .to_string()
}

fn interactive(role: cpui::accesskit::Role) -> bool {
    use cpui::accesskit::Role;
    matches!(
        role,
        Role::Button
            | Role::TextInput
            | Role::RadioGroup
            | Role::RadioButton
            | Role::CheckBox
            | Role::Switch
            | Role::ComboBox
            | Role::ColumnHeader
            | Role::Splitter
    )
}

// Record logical coordinates from the frame that was actually rendered. These
// fixtures contain synthetic values only. Never serialize text input contents.
fn capture_frame(
    ctx: &mut Context,
    surface: &mut Offscreen,
    view: &mut impl App,
    page: &str,
    frame: &str,
    size: (f32, f32),
) -> io::Result<()> {
    check_accessibility(ctx, page);
    let tree = ctx.accessibility();
    let mut controls = Vec::new();
    for (id, node) in &tree.nodes {
        if !interactive(node.role()) {
            continue;
        }
        let bounds = node.bounds().map(|r| [r.x0, r.y0, r.x1, r.y1]);
        controls.push(serde_json::json!({
            "role":format!("{:?}", node.role()),
            "label":node.label(),
            "focus":*id == tree.focus,
            "rect":bounds
        }));
    }
    save(surface, frame)?;
    scroll::record(ctx, surface, view, frame, size, &mut controls)?;
    let mut data = serde_json::json!({"frame":frame,"size":size,"controls":controls});
    if page.starts_with("guide") || page.starts_with("en-guide") {
        let texts: Vec<_> = tree
            .nodes
            .iter()
            .filter_map(|(_, node)| {
                if interactive(node.role()) {
                    return None;
                }
                let text = node.label().or_else(|| node.value())?;
                let r = node.bounds()?;
                Some(serde_json::json!({"text":text,"rect":[r.x0,r.y0,r.x1,r.y1]}))
            })
            .collect();
        data["guide_text"] = texts.into();
    }
    fs::write(
        format!("target/screens/{frame}.layout.json"),
        serde_json::to_vec(&data)?,
    )
}

// Check the actual tree after layout, including controls whose placeholder has disappeared.
fn check_accessibility(ctx: &Context, page: &str) {
    let tree = ctx.accessibility();
    for (_, node) in &tree.nodes {
        if interactive(node.role()) {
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
    let mut variants = contrast_samples();
    if !std::env::args().any(|arg| arg == "--language-contrast") {
        variants.extend(normal_samples());
    }
    for (mut p, sample) in variants {
        p.language = Language::English;
        for (case, denied) in [
            ("en-guide-key-conflict", false),
            ("en-guide-perm-denied", true),
        ] {
            sample.capture(case, (720., 494.), &mut guide_feedback(denied))?;
        }
        for step in 0..5 {
            let mut view = fixture_for(&p);
            view.wizard = true;
            view.guide.step = step;
            sample.capture(&format!("en-guide{step}"), (720., 494.), &mut view)?;
        }
        for page in 0..12 {
            let mut view = fixture_for(&p);
            view.settings.page = page;
            sample.capture(&format!("en-page{page}"), (1000., 720.), &mut view)?;
            if page < 2 || page == flowgo_ui::settings::PAGE_HOTKEYS {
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
            settings.show_pending_apps();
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
    fn settings_pages(&self, p: &Preferences) -> Result<(), Box<dyn std::error::Error>> {
        let mut guide = fixture_for(p);
        guide.wizard = true;
        self.capture("guide", (720., 494.), &mut guide)?;
        for (page, name) in [
            "general", "settings", "layout", "sources", "privacy", "apps", "index", "mcp",
            "search", "modules", "version", "hotkeys",
        ]
        .into_iter()
        .enumerate()
        {
            let mut view = fixture_for(p);
            view.settings.page = page;
            self.capture(name, (1000., 720.), &mut view)?;
        }
        self.capture("narrow", (780., 500.), &mut fixture_for(p))?;
        Ok(())
    }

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
            "rules-populated",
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
                "rules-populated" => populated_rules(&mut view),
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
                // The high-contrast recovery fixture already has a gallery entry.
                "recovery" if self.label.starts_with("hc-") => continue,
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

pub(super) fn render_overlays() -> Result<(), Box<dyn std::error::Error>> {
    use flowgo_core::recovery::Mode;
    flowgo_ui::language::set_english(false);

    fn batch_confirm_fixture() -> Screens {
        let mut app = batch::shortcut();
        app.launcher.batch.rows.extend([0, 1]);
        app.launcher.selected = 2;
        app.launcher.batch.plan = Some(batch::confirmation());
        app
    }

    fn capture_overlay<A: App>(
        sample: &Sample,
        name: &str,
        size: (f32, f32),
        view: &mut A,
        prepare: impl FnOnce(&mut Context, &mut Offscreen, &mut A),
    ) -> Result<(), Box<dyn std::error::Error>> {
        if !include_page(name) {
            return Ok(());
        }
        let mut ctx = Context::new(sample.theme);
        ctx.set_locale(flowgo_ui::language::locale());
        let mut surface = Offscreen::new(size.0, size.1, sample.scale)?;
        for _ in 0..4 {
            ctx.frame(&mut surface, view);
        }
        prepare(&mut ctx, &mut surface, view);
        let frame = format!("overlay-{name}-{}-{}", sample.label, sample.scale * 100.);
        capture_frame(&mut ctx, &mut surface, view, name, &frame, size)?;
        Ok(())
    }

    for (appearance, mode) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
        for (accent, color) in [
            (Accent::Green, "green"),
            (Accent::Indigo, "indigo"),
            (Accent::Green, "hc"),
        ] {
            let dark = appearance == Appearance::Dark;
            let theme = if color == "hc" {
                contrast::theme(dark)
            } else {
                flowgo_ui::accent_themes(Default::default(), accent)[usize::from(dark)]
            };
            for scale in [1., 1.5, 2.] {
                let sample = Sample {
                    theme,
                    label: if color == "hc" {
                        format!("hc-{mode}")
                    } else {
                        format!("{mode}-{color}")
                    },
                    scale,
                };
                capture_overlay(
                    &sample,
                    "window-picker",
                    (720., 460.),
                    &mut window_fixture(),
                    |_, _, _| {},
                )?;
                for (case, denied) in [("guide-key-conflict", false), ("guide-perm-denied", true)] {
                    capture_overlay(
                        &sample,
                        case,
                        (720., 494.),
                        &mut guide_feedback(denied),
                        |_, _, _| {},
                    )?;
                }
                capture_overlay(
                    &sample,
                    "window-confirm",
                    (720., 460.),
                    &mut window_fixture(),
                    open_close_confirmation,
                )?;
                capture_overlay(
                    &sample,
                    "directory-error",
                    (720., 260.),
                    &mut directory_fixture(2),
                    |_, _, _| {},
                )?;
                capture_overlay(
                    &sample,
                    "batch-confirm",
                    (720., 460.),
                    &mut batch_confirm_fixture(),
                    |_, _, _| {},
                )?;
                capture_overlay(
                    &sample,
                    "inline-preview",
                    (780., 500.),
                    &mut preview::inline_preview(),
                    |_, _, _| {},
                )?;
                capture_overlay(
                    &sample,
                    "favorite-edit",
                    (720., 478.),
                    &mut favorites::example(),
                    |_, _, _| {},
                )?;
                for case in [
                    "pending",
                    "missing",
                    "untrusted",
                    "integrity",
                    "version",
                    "ready",
                    "portable",
                ] {
                    let mut view = fixture_for(&Preferences {
                        appearance,
                        accent,
                        ..Default::default()
                    });
                    view.settings.page = 10;
                    version::update_fixture(&mut view.settings, case);
                    capture_overlay(
                        &sample,
                        &format!("update-{case}"),
                        (780., 500.),
                        &mut view,
                        |_, _, _| {},
                    )?;
                }
                for (mode, name, choice) in recovery::cases() {
                    let mut view = recovery::fixture(mode);
                    if let Some(choice) = choice {
                        assert!(view.settings.preview_recovery(choice));
                    }
                    capture_overlay(
                        &sample,
                        &format!("restore-{name}"),
                        (780., 500.),
                        &mut view,
                        |_, _, _| {},
                    )?;
                }
                for (state, name) in [(0, "directory-list"), (1, "directory-query")] {
                    capture_overlay(
                        &sample,
                        name,
                        (720., 460.),
                        &mut directory_fixture(state),
                        |_, _, _| {},
                    )?;
                }
                let mut empty =
                    Screens::new("未收录的工具名称与很长的中文检索内容".repeat(4).as_str());
                capture_overlay(
                    &sample,
                    "empty-long-query",
                    (720., 320.),
                    &mut empty,
                    |_, _, _| {},
                )?;
            }
        }
    }

    for (prefs, sample) in contrast_samples() {
        sample.settings_pages(&prefs)?;
        sample.details(&prefs)?;
        capture_overlay(
            &sample,
            "home",
            (720., 478.),
            &mut Screens::new(""),
            |_, _, _| {},
        )?;
        let mut results = Screens::new("记");
        let h = results.launcher.height(&results.prefs) as f32;
        capture_overlay(&sample, "results", (720., h), &mut results, |_, _, _| {})?;
        capture_overlay(
            &sample,
            "menu",
            (720., 460.),
            &mut choice_fixture(),
            |ctx, surface, view| {
                ctx.input.shortcuts.push(Shortcut::command('k'));
                for _ in 0..4 {
                    ctx.frame(surface, view);
                }
            },
        )?;
        capture_overlay(
            &sample,
            "files",
            (1120., 720.),
            &mut contrast::files(),
            |_, _, _| {},
        )?;
        capture_overlay(
            &sample,
            "recovery",
            (1000., 720.),
            &mut recovery::fixture(Mode::Corrupt),
            |_, _, _| {},
        )?;
    }
    Ok(())
}

fn contrast_samples() -> Vec<(Preferences, Sample)> {
    let mut variants = Vec::with_capacity(6);
    for (dark, mode) in [(false, "hc-light"), (true, "hc-dark")] {
        let theme = contrast::theme(dark);
        for scale in [1., 1.5, 2.] {
            let sample = Sample {
                theme,
                label: mode.into(),
                scale,
            };
            let prefs = Preferences {
                appearance: if dark {
                    Appearance::Dark
                } else {
                    Appearance::Light
                },
                accent: Accent::Green,
                ..Default::default()
            };
            variants.push((prefs, sample));
        }
    }
    variants
}

// Use the same preference values and actual CPUI theme for both languages.
fn normal_samples() -> Vec<(Preferences, Sample)> {
    let mut variants = Vec::with_capacity(12);
    for (appearance, mode) in [(Appearance::Light, "light"), (Appearance::Dark, "dark")] {
        for (accent, color) in [(Accent::Indigo, "indigo"), (Accent::Green, "green")] {
            let theme = flowgo_ui::accent_themes(Default::default(), accent)
                [usize::from(appearance == Appearance::Dark)];
            for scale in [1., 1.5, 2.] {
                let sample = Sample {
                    theme,
                    label: format!("{mode}-{color}"),
                    scale,
                };
                variants.push((
                    Preferences {
                        appearance,
                        accent,
                        ..Default::default()
                    },
                    sample,
                ));
            }
        }
    }
    variants
}

pub(super) fn render(details: bool) -> Result<(), Box<dyn std::error::Error>> {
    for (p, sample) in normal_samples() {
        if std::env::args().any(|arg| arg == "--settings-sample")
            && (sample.label != "light-green" || sample.scale != 1.)
        {
            continue;
        }
        if details {
            sample.details(&p)?;
            continue;
        }
        sample.settings_pages(&p)?;
        sample.capture("home", (720., 478.), &mut Screens::new(""))?;
        let mut launcher = Screens::new("记");
        sample.capture(
            "results",
            (720., launcher.launcher.height(&p) as f32),
            &mut launcher,
        )?;
        sample.capture("menu", (720., 460.), &mut choice_fixture())?;
        sample.capture("files", (1120., 720.), &mut contrast::files())?;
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
fn appearance_preview_paints_search_and_results() {
    for dark in [false, true] {
        for (w, h) in [(1000., 720.), (780., 500.)] {
            let mut view = fixture_for(&Preferences::default());
            let mut ctx = Context::new(palette(dark));
            let mut surface = Offscreen::new(w, h, 1.).unwrap();
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut view);
            }
            let tree = ctx.accessibility();
            let stage_anchor = tree
                .nodes
                .iter()
                .find_map(|(_, n)| {
                    (n.label() == Some(flowgo_ui::language::tr("编辑样式")))
                        .then(|| n.bounds())
                        .flatten()
                })
                .expect("missing edit style toggle");
            assert!(
                stage_anchor.y0 >= 50. && stage_anchor.y1 <= 160.,
                "preview stage not above the fold at {w}x{h}: {stage_anchor:?}"
            );
            let image = surface.snapshot();
            // Sample the launcher search head and first active result row inside the top preview stage.
            let x_start = if w >= 900. { 380 } else { 280 };
            let x_end = (w as usize).saturating_sub(140);
            let y_head = (stage_anchor.y1 as usize) + 28;
            let y_row = (stage_anchor.y1 as usize) + 86;
            for (name, y) in [("search head", y_head), ("first row", y_row)] {
                let colors = image
                    .pixels
                    .chunks_exact(w as usize)
                    .skip(y)
                    .take(28)
                    .flat_map(|row| &row[x_start..x_end])
                    .collect::<std::collections::HashSet<_>>();
                assert!(
                    colors.len() > 8,
                    "empty preview {name} at y={y}, w={w}, h={h}, dark={dark}, anchor={stage_anchor:?}, unique={}",
                    colors.len()
                );
            }
        }
    }
    // High contrast and Clear preset (larger fonts) also render without collapsing.
    for theme in [contrast::theme(false), contrast::theme(true)] {
        let mut p = Preferences::default();
        flowgo_ui::settings::StylePatch::CLEAR.apply_to(&mut p.layout.style);
        let mut view = fixture_for(&p);
        let mut ctx = Context::new(theme);
        let mut surface = Offscreen::new(1000., 720., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut view);
        }
        let image = surface.snapshot();
        let colors = image
            .pixels
            .chunks_exact(1000)
            .skip(140)
            .take(120)
            .flat_map(|row| &row[360..760])
            .collect::<std::collections::HashSet<_>>();
        assert!(colors.len() > 4, "empty high-contrast preview");
    }
}

#[test]
fn mouse_and_keyboard_change_preview_without_touching_saved_appearance() {
    use flowgo_ui::settings::AppearancePatch;
    let saved = Preferences::default();
    let mut view = fixture_for(&saved);
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(1000., 720., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut view);
    }
    let click_label =
        |ctx: &mut Context, surface: &mut Offscreen, view: &mut PreferencesScreen, label: &str| {
            let r = ctx
                .accessibility()
                .nodes
                .iter()
                .find_map(|(_, n)| {
                    (interactive(n.role()) && n.label() == Some(label))
                        .then(|| n.bounds())
                        .flatten()
                })
                .unwrap_or_else(|| panic!("missing control {label}"));
            click(
                ctx,
                surface,
                view,
                ((r.x0 + r.x1) / 2.) as f32,
                ((r.y0 + r.y1) / 2.) as f32,
            );
            for _ in 0..3 {
                ctx.frame(surface, view);
            }
        };
    // Open the style editor via its toggle button, verify focus moves to input font size,
    // and Escape collapses it back to the toggle button while preserving draft.
    click_label(&mut ctx, &mut surface, &mut view, "编辑样式");
    let focused_node = |ctx: &Context| {
        let tree = ctx.accessibility();
        tree.nodes
            .iter()
            .find(|(id, _)| *id == tree.focus)
            .and_then(|(_, n)| n.label())
            .map(str::to_owned)
    };
    assert_eq!(focused_node(&ctx).as_deref(), Some("输入字号"));
    ctx.input.push_key(cpui::Key::Escape);
    for _ in 0..3 {
        ctx.frame(&mut surface, &mut view);
    }
    assert_eq!(focused_node(&ctx).as_deref(), Some("编辑样式"));

    // Selecting Indigo updates the live preview without touching saved preferences.
    click_label(&mut ctx, &mut surface, &mut view, "靛蓝");
    let mut expected = AppearancePatch::from_prefs(&saved);
    expected.accent = Accent::Indigo;
    assert_eq!(view.settings.appearance_preview(), Some(expected));
    click_label(&mut ctx, &mut surface, &mut view, "取消");
    assert_eq!(view.settings.appearance_preview(), None);
    assert_eq!(view.settings.draft, saved);
}

#[test]
fn appearance_stage_renders_real_wallpaper_pixels_and_keeps_controls_visible() {
    let (ww, wh) = (960u32, 540u32);
    let mut pixels = Vec::with_capacity(ww as usize * wh as usize * 4);
    for y in 0..wh {
        for x in 0..ww {
            let r = 20u8.saturating_add((x * 160 / ww) as u8);
            let g = 60u8.saturating_add((y * 140 / wh) as u8);
            let b = 210u8;
            pixels.extend_from_slice(&[r, g, b, 255]);
        }
    }
    let bitmap = cpui::Bitmap::from_rgba(ww, wh, pixels).unwrap();
    let mut view = fixture_for(&Preferences::default());
    view.settings.wallpaper = Some(flowgo_ui::settings::StageWallpaper::Image(bitmap));
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(1000., 720., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut view);
    }
    let image = surface.snapshot();
    // Sample left gutter of the preview stage (outside the centered launcher shell).
    let mut bluish = 0;
    for row in image.pixels.chunks_exact(1000).skip(150).take(120) {
        for &px in &row[250..310] {
            let [b, g, r, _] = px.to_le_bytes();
            if b > 170 && b > r.saturating_add(40) && g >= 50 {
                bluish += 1;
            }
        }
    }
    assert!(
        bluish > 500,
        "expected wallpaper pixels inside preview stage, found {bluish}"
    );
    // Ensure all key controls stay strictly inside the 1000px window (no horizontal overflow).
    let tree = ctx.accessibility();
    for label in ["编辑样式", "取消", "保存"] {
        let bounds = tree
            .nodes
            .iter()
            .find_map(|(_, n)| {
                (n.label() == Some(flowgo_ui::language::tr(label)))
                    .then(|| n.bounds())
                    .flatten()
            })
            .unwrap_or_else(|| panic!("missing {label} over wallpaper"));
        assert!(
            bounds.x1 <= 1000.,
            "{label} overflowed window right edge: {bounds:?}"
        );
    }
}

#[test]
fn appearance_pages_pass_layout_accessibility_and_scroll_checks() {
    use cpui::accesskit::Role;
    use flowgo_ui::language;
    let prev_en = language::english();
    for english in [false, true] {
        language::set_english(english);
        for (theme, scale) in [
            (palette(false), 1.),
            (palette(true), 1.5),
            (contrast::theme(false), 2.),
            (contrast::theme(true), 1.),
        ] {
            for (w, h) in [(780., 500.), (1000., 720.), (1160., 720.)] {
                let mut fonts = cpui::FontSet::default();
                fonts.ui = flowgo_ui::ui_fonts(&[]);
                let mut surface = Offscreen::with_fonts(w, h, scale, &fonts).unwrap();
                for page in ["appearance", "appearance-editor"] {
                    let p = Preferences::default();
                    let mut view = fixture_for(&p);
                    if page == "appearance-editor" {
                        view.settings.open_appearance_editor();
                    }
                    let mut ctx = Context::new(theme);
                    ctx.set_locale(language::locale());
                    for _ in 0..4 {
                        ctx.frame(&mut surface, &mut view);
                    }
                    check_accessibility(&ctx, page);
                    let tree = ctx.accessibility();
                    let rail = if english { 239. } else { 212. };
                    let mut targets = Vec::new();
                    for (id, n) in &tree.nodes {
                        if !interactive(n.role()) || n.role() == Role::RadioGroup {
                            continue;
                        }
                        let r = n.bounds().unwrap();
                        if r.x0 < rail {
                            continue;
                        }
                        let label = n.label().unwrap();
                        assert!(
                            r.x1 <= w as f64 + 0.5 && r.x1 > r.x0 && r.y1 > r.y0,
                            "{page} {label} en={english} size={w}x{h} scale={scale} {r:?}"
                        );
                        targets.push((*id, label.to_owned(), r));
                    }
                    assert!(!targets.is_empty(), "{page}");
                    let bottom = h as f64 - 55.;
                    let buttons = ["取消", "保存"];
                    let pinned = |name: &str| buttons.iter().any(|key| language::tr(key) == name);
                    let mut last = rail;
                    for button in buttons {
                        let (_, _, rect) = targets
                            .iter()
                            .find(|(_, name, _)| name == language::tr(button))
                            .unwrap_or_else(|| panic!("{page} missing footer {button}"));
                        assert!(
                            rect.y0 >= bottom && rect.y1 <= h as f64 + 0.5 && rect.x0 >= last,
                            "{page} footer {button} en={english} size={w}x{h} scale={scale} {rect:?}"
                        );
                        last = rect.x1;
                    }
                    targets.retain(|(_, name, _)| !pinned(name));
                    for (i, (_, label, r)) in targets.iter().enumerate() {
                        for (_, other, s) in &targets[..i] {
                            assert!(
                                r.x1 <= s.x0 + 0.5
                                    || r.x0 >= s.x1 - 0.5
                                    || r.y1 <= s.y0 + 0.5
                                    || r.y0 >= s.y1 - 0.5,
                                "{page} en={english} size={w}x{h} scale={scale} {label} {r:?} overlaps {other} {s:?}"
                            );
                        }
                    }
                    targets.retain(|(_, _, r)| r.y1 > bottom);
                    for _ in 0..16 {
                        if targets.is_empty() {
                            break;
                        }
                        ctx.input.pointer = Some((w - 34., h - 112.));
                        ctx.input.scroll = 120.;
                        for _ in 0..4 {
                            ctx.frame(&mut surface, &mut view);
                        }
                        let tree = ctx.accessibility();
                        targets.retain(|(id, label, _)| {
                            !tree.nodes.iter().any(|(key, n)| {
                                key == id
                                    && n.label() == Some(label.as_str())
                                    && n.bounds().is_some_and(|r| r.y0 >= 70. && r.y1 <= bottom)
                            })
                        });
                    }
                    assert!(
                        targets.is_empty(),
                        "{page} en={english} size={w}x{h} scale={scale} unreachable {targets:?}"
                    );
                }
            }
        }
    }
    language::set_english(prev_en);
}

#[test]
fn home_layout_rows_accept_clicks_across_their_width() {
    use flowgo_core::Home;
    let mut view = fixture_for(&Preferences::default());
    view.settings.page = 2;
    view.settings.draft.home = Home::Minimal;
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(1000., 720., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut view);
    }
    let rows: Vec<_> = ctx
        .accessibility()
        .nodes
        .into_iter()
        .filter(|(_, node)| node.role() == cpui::accesskit::Role::RadioButton)
        .map(|(_, node)| node.bounds().unwrap())
        .collect();
    assert_eq!(rows.len(), 3);
    for (row, (x, dy, expected)) in rows.iter().zip([
        (280., -10., Home::Grid),
        (300., 10., Home::List),
        (720., 0., Home::Minimal),
    ]) {
        let y = ((row.y0 + row.y1) / 2.) as f32;
        click(&mut ctx, &mut surface, &mut view, x, y + dy);
        assert_eq!(view.settings.draft.home, expected);
    }
}

#[test]
fn home_width_buttons_adjust_and_reset_the_draft() {
    let mut view = fixture_for(&Preferences::default());
    view.settings.page = 2;
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(1000., 720., 1.).unwrap();
    for (label, expected) in [("减小宽度", 540), ("恢复默认", 560), ("增大宽度", 580)] {
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut view);
        }
        let rect = ctx.accessibility().nodes.iter()
            .find(|(_, n)| n.label() == Some(flowgo_ui::language::tr(label)))
            .and_then(|(_, n)| n.bounds()).unwrap();
        click(
            &mut ctx,
            &mut surface,
            &mut view,
            ((rect.x0 + rect.x1) / 2.) as f32,
            ((rect.y0 + rect.y1) / 2.) as f32,
        );
        assert_eq!(view.settings.draft.layout.width, expected);
    }
}

#[test]
fn search_match_mode_buttons_change_only_the_mode() {
    use flowgo_core::search::MatchMode;
    let mut prefs = Preferences::default();
    let mut view = fixture_for(&prefs);
    view.settings.page = 8;
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(780., 500., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut view);
    }
    assert_eq!(view.settings.draft.search.match_mode, MatchMode::Strict);
    for (label, mode) in [("宽松", MatchMode::Relaxed), ("严格", MatchMode::Strict)] {
        let rect = ctx
            .accessibility()
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(flowgo_ui::language::tr(label)))
            .and_then(|(_, n)| n.bounds())
            .unwrap();
        click(
            &mut ctx,
            &mut surface,
            &mut view,
            ((rect.x0 + rect.x1) / 2.) as f32,
            ((rect.y0 + rect.y1) / 2.) as f32,
        );
        prefs.search.match_mode = mode;
        assert_eq!(view.settings.draft.search, prefs.search);
    }
}

#[test]
fn hovering_window_search_label_keeps_description_visible() {
    let mut view = fixture_for(&Preferences::default());
    view.settings.page = 8;
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(1000., 720., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut view);
    }
    let label = flowgo_ui::language::tr("按标题和程序查找窗口");
    let rect = ctx
        .accessibility()
        .nodes
        .iter()
        .find(|(_, n)| n.value() == Some(label))
        .and_then(|(_, n)| n.bounds())
        .unwrap();
    let x = rect.x0 as usize;
    let y = rect.y1 as usize;
    let before = surface.snapshot().pixels.to_vec();
    ctx.input.pointer = Some((rect.x0 as f32 + 20., rect.y0 as f32 + 8.));
    let start = Instant::now();
    for ms in [0, 50, 300, 600] {
        ctx.input.time = Some(start + std::time::Duration::from_millis(ms));
        ctx.frame(&mut surface, &mut view);
    }
    let after = surface.snapshot();
    for row in y..y + 30 {
        let i = row * 1000 + x;
        assert!(before[i..i + 240] == after.pixels[i..i + 240]);
    }
}

#[test]
fn narrow_settings_scroll_reaches_controls_below_the_fold() {
    // Track individual nodes, including controls with the same translated label.
    for (theme, scale) in [
        (palette(false), 1.),
        (palette(true), 1.5),
        (contrast::theme(false), 2.),
        (contrast::theme(true), 1.),
    ] {
        for page in 0..12 {
            let mut view = fixture_for(&Preferences::default());
            view.settings.page = page;
            let mut ctx = Context::new(theme);
            let mut surface = Offscreen::new(780., 500., scale).unwrap();
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut view);
            }
            // The navigation rail and content pane have independent scroll offsets.
            let rail_bottom = if page == 3 { 440. } else { 488. };
            for (x, top, bottom) in [(110., 58., rail_bottom), (340., 84., 500.)] {
                let mut pending: Vec<_> = ctx
                    .accessibility()
                    .nodes
                    .into_iter()
                    .filter(|(_, n)| {
                        interactive(n.role())
                            && n.bounds()
                                .is_some_and(|r| (r.x0 < 220.) == (x < 220.) && r.y1 > bottom)
                    })
                    .map(|(id, n)| (id, n.label().unwrap().to_owned()))
                    .collect();
                for _ in 0..16 {
                    if pending.is_empty() {
                        break;
                    }
                    // App Manager has independent list and details scroll panes.
                    let tree = ctx.accessibility();
                    let target_x = tree
                        .nodes
                        .iter()
                        .find_map(|(key, n)| (*key == pending[0].0).then(|| n.bounds()).flatten())
                        .map_or(x, |r| ((r.x0 + r.x1) / 2.) as f32);
                    ctx.input.pointer = Some((target_x, 300.));
                    ctx.input.scroll = 140.;
                    for _ in 0..4 {
                        ctx.frame(&mut surface, &mut view);
                    }
                    let tree = ctx.accessibility();
                    pending.retain(|(id, name)| {
                        !tree.nodes.iter().any(|(key, n)| {
                            id == key
                                && n.label() == Some(name.as_str())
                                && n.bounds().is_some_and(|r| {
                                    r.x0 >= 0. && r.x1 <= 780. && r.y0 >= top && r.y1 <= bottom
                                })
                        })
                    });
                }
                assert!(
                    pending.is_empty(),
                    "page={page}, scale={scale}, pane={x}, unreachable={pending:?}"
                );
            }
            let tree = ctx.accessibility();
            let rect = tree
                .nodes
                .iter()
                .find_map(|(_, n)| {
                    (n.label() == Some(flowgo_ui::language::tr("查看版本")))
                        .then(|| n.bounds())
                        .flatten()
                })
                .unwrap();
            click(
                &mut ctx,
                &mut surface,
                &mut view,
                (rect.x0 + rect.x1) as f32 / 2.,
                (rect.y0 + rect.y1) as f32 / 2.,
            );
            assert_eq!(view.settings.page, 10, "navigation was obscured at {scale}");
        }
    }
}

#[test]
fn overlays_preserve_focus_escape_narrow_layout_and_contrast() {
    flowgo_ui::language::set_english(false);
    for theme in [
        palette(false),
        palette(true),
        contrast::theme(false),
        contrast::theme(true),
    ] {
        for scale in [1., 1.5, 2.] {
            let mut ctx = Context::new(theme);
            let mut win_surface = Offscreen::new(720., 460., scale).unwrap();
            let mut win = window_fixture();
            for _ in 0..4 {
                ctx.frame(&mut win_surface, &mut win);
            }
            assert_eq!(focused_edit(&ctx), "筛选窗口");
            open_close_confirmation(&mut ctx, &mut win_surface, &mut win);
            assert_eq!(win.launcher.picker_selection(), Some(1));
            check_accessibility(&ctx, "window-confirm");
            ctx.input.push_key(cpui::Key::Escape);
            ctx.frame(&mut win_surface, &mut win);
            assert_eq!(win.intent, None);
            for _ in 0..3 {
                ctx.frame(&mut win_surface, &mut win);
            }
            assert_eq!(focused_edit(&ctx), "筛选窗口");
            assert_eq!(win.launcher.picker_selection(), Some(1));
            ctx.input.push_key(cpui::Key::Escape);
            ctx.frame(&mut win_surface, &mut win);
            assert_eq!(
                win.intent,
                Some(Intent::Window(flowgo_ui::launcher::WindowAction::Back))
            );

            let mut dir_ctx = Context::new(theme);
            let mut dir_surface = Offscreen::new(720., 260., scale).unwrap();
            let mut dir = directory_fixture(2);
            for _ in 0..4 {
                dir_ctx.frame(&mut dir_surface, &mut dir);
            }
            check_accessibility(&dir_ctx, "directory-error");
            assert!(
                dir_ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .any(|(_, n)| n.label().is_some_and(|l| l.contains("文件索引设置")))
            );

            let mut menu_ctx = Context::new(theme);
            let mut menu_surface = Offscreen::new(720., 460., scale).unwrap();
            let mut menu = choice_fixture();
            menu.launcher.selected = 1;
            for _ in 0..4 {
                menu_ctx.frame(&mut menu_surface, &mut menu);
            }
            let original = focused_edit(&menu_ctx);
            menu_ctx.input.shortcuts.push(Shortcut::command('k'));
            for _ in 0..4 {
                menu_ctx.frame(&mut menu_surface, &mut menu);
            }
            check_accessibility(&menu_ctx, "menu");
            assert_eq!(focused_edit(&menu_ctx), "搜索操作");
            menu_ctx.input.push_key(cpui::Key::Escape);
            menu_ctx.frame(&mut menu_surface, &mut menu);
            for _ in 0..3 {
                menu_ctx.frame(&mut menu_surface, &mut menu);
            }
            assert_eq!(focused_edit(&menu_ctx), original);
            assert_eq!(menu.launcher.selected, 1);
            assert_eq!(menu.intent, None);

            let mut prev_ctx = Context::new(theme);
            let mut prev_surface = Offscreen::new(780., 500., scale).unwrap();
            let mut prev = preview::inline_preview();
            for _ in 0..4 {
                prev_ctx.frame(&mut prev_surface, &mut prev);
            }
            check_accessibility(&prev_ctx, "inline-preview");
            let file_query = prev.browser.request.input.clone();
            let file_selection = prev.browser.selected;
            assert!(file_selection.is_some() && prev.browser.preview.open);
            prev_ctx.input.push_key(cpui::Key::Escape);
            for _ in 0..4 {
                prev_ctx.frame(&mut prev_surface, &mut prev);
            }
            assert!(!prev.browser.preview.open);
            assert_eq!(focused_edit(&prev_ctx), "搜索文件");
            assert_eq!(prev.browser.request.input, file_query);
            assert_eq!(prev.browser.selected, file_selection);
            prev_ctx.input.shortcuts.push(Shortcut::command('m'));
            prev_ctx.frame(&mut prev_surface, &mut prev);
            assert!(prev.browser.batch.active());
            prev_ctx.input.push_key(cpui::Key::Escape);
            for _ in 0..4 {
                prev_ctx.frame(&mut prev_surface, &mut prev);
            }
            assert!(!prev.browser.batch.active());
            assert_eq!(focused_edit(&prev_ctx), "搜索文件");
            assert_eq!(prev.browser.request.input, file_query);
            assert_eq!(prev.browser.selected, file_selection);
        }
    }
}

#[test]
fn nested_actions_escape_one_layer_and_restore_the_original_search() {
    flowgo_ui::language::set_english(false);
    for theme in [
        palette(false),
        palette(true),
        contrast::theme(false),
        contrast::theme(true),
    ] {
        for scale in [1., 1.5, 2.] {
            for (action, label) in [(1, "‹  返回操作菜单"), (8, "启动参数")] {
                let mut ctx = Context::new(theme);
                let mut surface = Offscreen::new(720., 460., scale).unwrap();
                let mut view = choice_fixture();
                for _ in 0..4 {
                    ctx.frame(&mut surface, &mut view);
                }
                let search = focused_edit(&ctx);
                let id = view.launcher.results.items[view.launcher.selected]
                    .id
                    .clone();
                enter_action(&mut ctx, &mut surface, &mut view, action);
                let tree = ctx.accessibility();
                assert!(
                    tree.nodes.iter().any(|(_, n)| n.label() == Some(label)),
                    "{label}"
                );
                if action == 8 {
                    assert_eq!(focused_edit(&ctx), label);
                }
                for (still_open, focus) in [(true, "搜索操作"), (false, search.as_str())] {
                    ctx.input.push_key(cpui::Key::Escape);
                    for _ in 0..4 {
                        ctx.frame(&mut surface, &mut view);
                    }
                    assert_eq!(view.launcher.menu_open(), still_open);
                    assert_eq!(focused_edit(&ctx), focus);
                    assert_eq!(view.launcher.query, "SynthTerm");
                    assert_eq!(view.launcher.results.items[view.launcher.selected].id, id);
                    assert_eq!(view.intent, None);
                }
            }
        }
    }
}
#[cfg(test)]
fn guide_themes() -> [cpui::Theme; 4] {
    [
        palette(false),
        palette(true),
        contrast::theme(false),
        contrast::theme(true),
    ]
}

#[test]
fn guide_header_drags_the_window_but_body_and_footer_do_not() {
    let mut surface = Offscreen::new(720., 494., 1.25).unwrap();
    for (x, y, draggable) in [(360., 35., true), (360., 200., false), (660., 462., false)] {
        let mut ctx = Context::new(palette(false));
        let mut view = guide_feedback(false);
        ctx.input.pointer = Some((x, y));
        ctx.frame(&mut surface, &mut view);
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut surface, &mut view);
        ctx.input.pointer = Some((x + 20., y));
        assert_eq!(ctx.frame(&mut surface, &mut view).drag_window, draggable);
        assert_eq!(view.flow.step, 0);
        assert!(view.applied.is_none());
    }
}

#[test]
fn guide_card_labels_whitespace_and_keyboard_edit_only_the_draft() {
    use flowgo_core::{Discovery, Home};
    flowgo_ui::language::set_english(false);
    for theme in guide_themes() {
        for scale in [1., 1.5, 2.] {
            let mut ctx = Context::new(theme);
            let mut surface = Offscreen::new(720., 494., scale).unwrap();
            let mut view = guide_feedback(false);
            view.flow.step = 1;
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut view);
            }
            for (dx, y) in [(35., 174.), (190., 215.), (42., 196.)] {
                for (x, mode) in [(255., Home::List), (477., Home::Minimal), (33., Home::Grid)] {
                    click(&mut ctx, &mut surface, &mut view, x + dx, y);
                    assert_eq!(view.flow.draft.home, mode, "x={} y={y}", x + dx);
                }
            }
            click(&mut ctx, &mut surface, &mut view, 660., 462.);
            assert_eq!(view.flow.step, 2);
            for (dx, dy) in [(35., 22.), (300., 54.), (42., 44.)] {
                for (x, y, mode) in [
                    (33., 152., Discovery::Basic),
                    (33., 228., Discovery::Review),
                    (365., 228., Discovery::Custom),
                    (365., 152., Discovery::Smart),
                ] {
                    click(&mut ctx, &mut surface, &mut view, x + dx, y + dy);
                    assert_eq!(view.flow.draft.discovery, mode, "x={} y={}", x + dx, y + dy);
                }
            }
            assert_eq!(view.saved, Preferences::default());
            assert!(view.applied.is_none());
            let mut ctx = Context::new(theme);
            view.flow.step = 1;
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut view);
            }
            for key in [cpui::Key::Tab, cpui::Key::Down, cpui::Key::Enter] {
                ctx.input.push_key(key);
                ctx.frame(&mut surface, &mut view);
            }
            assert!(view.applied.is_none());
            assert_eq!(view.flow.draft.home, Home::List);
            for _ in 0..4 {
                click(&mut ctx, &mut surface, &mut view, 660., 462.);
            }
            let applied = view.applied.unwrap();
            assert!(applied.onboarded);
            assert_eq!(applied.home, Home::List);
            assert_eq!(applied.discovery, Discovery::Smart);
        }
    }
}

#[test]
fn guide_feedback_keeps_controls_reachable_and_skip_discards_edits() {
    flowgo_ui::language::set_english(false);
    for theme in guide_themes() {
        for scale in [1., 1.5, 2.] {
            let mut surface = Offscreen::new(720., 494., scale).unwrap();
            for denied in [false, true] {
                let mut ctx = Context::new(theme);
                let mut view = guide_feedback(denied);
                for _ in 0..4 {
                    ctx.frame(&mut surface, &mut view);
                }
                if denied {
                    let tree = ctx.accessibility();
                    let switch = tree
                        .nodes
                        .iter()
                        .find(|(_, n)| n.label() == Some("从已授权索引发现便携应用"))
                        .unwrap()
                        .1
                        .bounds()
                        .unwrap();
                    assert!(switch.y1 <= 380.);
                    let old = view.flow.draft.indexed_apps;
                    click(
                        &mut ctx,
                        &mut surface,
                        &mut view,
                        649.,
                        ((switch.y0 + switch.y1) / 2.) as f32,
                    );
                    assert_ne!(view.flow.draft.indexed_apps, old);
                } else {
                    click(&mut ctx, &mut surface, &mut view, 360., 283.);
                    assert!(view.flow.changing);
                }
                let step = view.flow.step;
                click(&mut ctx, &mut surface, &mut view, 660., 462.);
                assert_eq!(view.flow.step, step + 1);
                click(&mut ctx, &mut surface, &mut view, 580., 462.);
                assert_eq!(view.flow.step, step);
                assert!(view.applied.is_none());
                click(&mut ctx, &mut surface, &mut view, 50., 462.);
                assert_eq!(view.applied, Some(view.saved.skip_onboarding()));
            }
        }
    }
}

// Run both locales in a dedicated process. Language is process-wide.
pub(super) fn settings_check() -> Result<(), Box<dyn std::error::Error>> {
    use cpui::accesskit::Role;
    use flowgo_ui::language;
    let mut frames = 0;
    for english in [false, true] {
        language::set_english(english);
        for (theme, scale) in [
            (palette(false), 1.),
            (palette(true), 1.5),
            (contrast::theme(false), 2.),
            (contrast::theme(true), 1.),
        ] {
            for (w, h) in [(780., 500.), (1000., 720.)] {
                let mut fonts = cpui::FontSet::default();
                fonts.ui = flowgo_ui::ui_fonts(&[]);
                let mut surface = Offscreen::with_fonts(w, h, scale, &fonts)?;
                for page in [
                    "general",
                    "general-collapsed",
                    "appearance",
                    "appearance-editor",
                    "hotkeys",
                    "hotkeys-conflict",
                    "evidence",
                    "usage",
                    "versions",
                    "rules",
                    "rules-populated",
                    "launch",
                    "environment",
                    "policy",
                    "mcp-diagnostics",
                    "sources-status",
                    "single-empty",
                ] {
                    let p = Preferences::default();
                    let mut view = if page.starts_with("general") {
                        let mut v = fixture_for(&p);
                        v.settings.page = 0;
                        v
                    } else if page == "appearance" {
                        fixture_for(&p)
                    } else if page == "appearance-editor" {
                        let mut v = fixture_for(&p);
                        v.settings.open_appearance_editor();
                        v
                    } else if page == "hotkeys" {
                        let mut v = fixture_for(&p);
                        v.settings.page = flowgo_ui::settings::PAGE_HOTKEYS;
                        v
                    } else if page == "hotkeys-conflict" {
                        let mut v = fixture_for(&p);
                        v.settings.page = flowgo_ui::settings::PAGE_HOTKEYS;
                        v.hotkey_status = flowgo_ui::settings::HotkeyStatus::Unavailable;
                        v.settings
                            .set_hotkey_conflict(Some(flowgo_core::hotkeys::HotkeySlot::Launcher));
                        v.settings.error =
                            Some(language::hotkey_conflict_startup_msg("Alt + Space"));
                        v
                    } else if page == "rules-populated" {
                        let mut v = fixture_for(&p);
                        populated_rules(&mut v);
                        v
                    } else {
                        app_page(&p, page)
                    };
                    let mut ctx = Context::new(theme);
                    ctx.set_locale(language::locale());
                    for _ in 0..4 {
                        ctx.frame(&mut surface, &mut view);
                    }
                    if page == "general-collapsed" {
                        toggle_language(&mut ctx, &mut surface, &mut view, true);
                        assert_eq!(view.settings.draft, p);
                    }
                    if w == 1000. && page.starts_with("general") {
                        check_general(&ctx, page == "general-collapsed");
                    }
                    check_accessibility(&ctx, page);
                    let tree = ctx.accessibility();
                    let rail = if english { 239. } else { 212. };
                    let mut targets = Vec::new();
                    for (id, n) in &tree.nodes {
                        if !interactive(n.role()) || n.role() == Role::RadioGroup {
                            continue;
                        }
                        let r = n.bounds().unwrap();
                        if r.x0 < rail {
                            continue;
                        }
                        let label = n.label().unwrap();
                        assert!(
                            r.x1 <= w as f64 && r.x1 > r.x0 && r.y1 > r.y0,
                            "{page} {label} english={english} width={w} {r:?}"
                        );
                        targets.push((*id, label, r));
                    }
                    assert!(!targets.is_empty(), "{page}");
                    // AccessKit also exposes scrolled-out rows behind the fixed footer.
                    let (buttons, height): (&[&str], f64) = match page {
                        "appearance" | "appearance-editor" => (&["取消", "保存"], 55.),
                        "launch" | "environment" | "policy" => (&["测试启动", "取消", "保存"], 52.),
                        "single-empty" => (&["取消", "确认添加"], 55.),
                        "versions" => (&["取消", "保存"], 55.),
                        _ => (&[], 0.),
                    };
                    let bottom = h as f64 - height;
                    let pinned = |name: &str| buttons.iter().any(|key| language::tr(key) == name);
                    let mut last = rail;
                    for button in buttons {
                        let (_, _, rect) = targets
                            .iter()
                            .find(|(_, name, _)| *name == language::tr(button))
                            .unwrap();
                        assert!(
                            rect.y0 >= bottom && rect.y1 <= h as f64 && rect.x0 >= last,
                            "{page} footer {button} {rect:?}"
                        );
                        last = rect.x1;
                    }
                    targets.retain(|(_, name, _)| !pinned(name));
                    for (i, (_, label, r)) in targets.iter().enumerate() {
                        for (_, other, s) in &targets[..i] {
                            assert!(
                                r.x1 <= s.x0 || r.x0 >= s.x1 || r.y1 <= s.y0 || r.y0 >= s.y1,
                                "{page} english={english} width={w} {label} {r:?} overlaps {other} {s:?}"
                            );
                        }
                    }
                    targets.retain(|(_, _, r)| r.y1 > bottom);
                    for _ in 0..12 {
                        if targets.is_empty() {
                            break;
                        }
                        ctx.input.pointer = Some((w - 34., h - 112.));
                        ctx.input.scroll = 100.;
                        for _ in 0..4 {
                            ctx.frame(&mut surface, &mut view);
                        }
                        let tree = ctx.accessibility();
                        targets.retain(|(id, label, _)| {
                            !tree.nodes.iter().any(|(key, n)| {
                                key == id
                                    && n.label() == Some(*label)
                                    && n.bounds().is_some_and(|r| r.y0 >= 70. && r.y1 <= bottom)
                            })
                        });
                    }
                    assert!(
                        targets.is_empty(),
                        "{page} english={english} width={w} unreachable {targets:?}"
                    );
                    frames += 1;
                }
            }
        }
    }
    println!("Verified {frames} settings layouts and scrolling");
    Ok(())
}

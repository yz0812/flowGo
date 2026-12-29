//! Deterministic UI fixtures, no system enumeration, hotkeys or action dispatch.
use cpui::{App, Context, Offscreen, Shortcut, Ui};
use flowgo_core::applications::{Application, Health, Source};
use flowgo_core::{Destination as D, Glyph as G, Preferences, Target};
use flowgo_ui::settings::{Guide, LaunchTab, Settings, Status};
use flowgo_ui::{
    launcher::{Intent, Launcher, PickerMode, Results, WindowRow},
    palette,
};
use std::{fs, io, path::PathBuf, time::Instant};

fn fixture(query: &str) -> Results {
    let names = [
        ("explorer", "资源管理器", G::Folder),
        ("terminal", "终端", G::Terminal),
        ("notepad", "记事本", G::Pen),
        ("calculator", "计算器", G::Calculator),
        ("paint", "画图", G::Palette),
        ("settings", "设置", G::Settings),
        ("downloads", "下载", G::Download),
        ("plan", "项目计划.txt", G::File),
        ("snip", "截图工具", G::Scissors),
        ("notes", "便笺", G::Pen),
        ("work", "工作笔记.txt", G::File),
        ("meet", "会议记录", G::Folder),
    ];
    let items = names
        .into_iter()
        .take(if query.is_empty() { 9 } else { 12 })
        .filter(|(_, s, _)| {
            query.is_empty() || s.contains(query) || (*s == "便笺" && query == "记")
        })
        .map(|(id, title, glyph)| {
            let path = PathBuf::from(r"D:\Workspace").join(title);
            let dest = match glyph {
                G::Folder | G::Download => D::Folder(path),
                G::File => D::Document(path),
                G::Settings => D::Settings,
                _ => D::Program(PathBuf::from(format!(r"C:\Windows\System32\{id}.exe"))),
            };
            Target::new(id, flowgo_ui::language::tr(title), glyph, dest, "")
        })
        .collect();
    Results {
        items,
        tiles: if query.is_empty() { 6 } else { 0 },
        ..Default::default()
    }
}
#[derive(Default)]
struct Screens {
    launcher: Launcher,
    prefs: Preferences,
    intent: Option<Intent>,
    apps: Vec<Application>,
}
impl Screens {
    fn new(query: &str) -> Self {
        let mut app = Self::default();
        app.launcher.query = query.to_owned();
        app.launcher.resume(Instant::now());
        app.launcher.replace(fixture(query), false);
        app
    }
}
impl App for Screens {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        // A settling layout pass may follow the input pass in the same frame.
        if let Some(intent) = self.launcher.show_with_apps(
            ui,
            &self.prefs,
            flowgo_platform::windows::KeyboardFrame::Interrupted,
            &self.apps,
            fixture,
        ) {
            self.intent = Some(intent);
        }
    }
}

fn save(surface: &Offscreen, name: &str) -> io::Result<()> {
    let img = surface.snapshot();
    let pixels: Vec<_> = img
        .pixels
        .iter()
        .flat_map(|p| {
            let [b, g, r, _] = p.to_le_bytes();
            [r, g, b, 255]
        })
        .collect();
    fs::write(
        format!("target/screens/{name}.png"),
        cpui_render::png::encode(img.width, img.height, &pixels),
    )
}
struct PreferencesScreen {
    guide: Guide,
    settings: Settings,
    wizard: bool,
    applications: Vec<Application>,
    reports: Vec<flowgo_core::applications::SourceReport>,
    rescanning: Option<flowgo_core::applications::SourceKey>,
    hotkey_status: flowgo_ui::settings::HotkeyStatus,
}
fn applications() -> Vec<Application> {
    [
        "合成终端 SynthTerm",
        "记事本 NovaPad",
        "轻剪贴板 ClipBox",
        "画板 PaintBox",
        "科学计算器 CalcPro",
        "阅读器 Reader",
    ]
    .iter()
    .enumerate()
    .map(|(i, title)| {
        let root = PathBuf::from(if i == 0 {
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs"
        } else {
            r"D:\便携工具"
        });
        let path = root.join(if i == 0 {
            "SynthTerm.lnk".to_string()
        } else {
            format!("{title}.exe")
        });
        let program = if i == 0 {
            PathBuf::from(r"C:\Program Files\SynthTerm\sterm.exe")
        } else {
            path.clone()
        };
        let dest = if i == 0 {
            D::Link(path.clone())
        } else {
            D::Program(path.clone())
        };
        Application {
            metadata: flowgo_core::applications::AppMetadata {
                product: "SynthTerm Desktop".into(),
                first_seen: flowgo_core::now(),
                company: String::new(),
                version: "2.4.1.4102".into(),
                reason: "开始菜单快捷方式指向此程序",
            },
            program_id: Some(format!("app:{i}")),
            target: Target::new(format!("app:{i}"), *title, G::Application, dest, ""),
            program,
            sources: vec![Source {
                kind: flowgo_core::applications::SourceKind::Folder,
                root,
                path,
            }],
            arguments: if i == 0 {
                "--profile=default --reuse-tab".into()
            } else {
                String::new()
            },
            elevated: false,
            working_dir: PathBuf::new(),
            changed: i == 3,
            health: if i == 4 {
                Health::Missing
            } else {
                Health::Available
            },
            recommended: true,
        }
    })
    .collect()
}
fn group_fixture(p: &mut Preferences, id: &str) {
    use flowgo_core::launch::*;
    let key = EnvironmentGroup::new_id();
    let mut shared = EnvironmentGroup {
        name: "项目开发".into(),
        ..Default::default()
    };
    shared.environment.variables = vec![
        Variable {
            name: "PROJECT_ENV".into(),
            value: Some("alpha-dev".into()),
        },
        Variable {
            name: "LOG_FORMAT".into(),
            value: Some("compact".into()),
        },
    ];
    shared.environment.prepend = vec![r"D:\Tools\项目甲\bin".into()];
    p.save_group(key.clone(), shared).unwrap();
    let mut other = EnvironmentGroup {
        name: "测试环境".into(),
        ..Default::default()
    };
    other.environment.variables.push(Variable {
        name: "STAGE".into(),
        value: Some("test".into()),
    });
    p.save_group(EnvironmentGroup::new_id(), other).unwrap();
    let env = &mut p.launch_profiles.get_mut(id).unwrap().environment;
    env.group = Some(key);
    env.variables.remove(1);
    env.credentials.push(CredentialRef {
        name: "DEMO_AUTH".into(),
        reference: "demo-local".into(),
    });
}

fn profile_fixture(p: &mut Preferences, app: &Application) -> String {
    use flowgo_core::launch::*;
    let id = new_id();
    let profile = LaunchProfile {
        dynamic: false,
        application: app.target.id.clone(),
        program_id: app.program_id.clone().unwrap(),
        name: "项目甲工作区".into(),
        arguments: vec![
            "--profile=Project Alpha".into(),
            "--workdir".into(),
            r"D:\Work\项目甲 资料".into(),
            "--reuse-tab".into(),
        ],
        working_dir: Some(r"D:\Work\项目甲 资料".into()),
        environment: ProcessEnvironment {
            variables: vec![
                Variable {
                    name: "APP_THEME".into(),
                    value: Some("forest-light".into()),
                },
                Variable {
                    name: "PROJECT_PROFILE".into(),
                    value: Some("alpha-local".into()),
                },
                Variable {
                    name: "LEGACY_LOG_PIPE".into(),
                    value: None,
                },
            ],
            prepend: vec![
                r"D:\Tools\项目甲\bin".into(),
                r"C:\Tools\SynthTerm\plugins".into(),
            ],
            append: vec![r"D:\Archive\SDK_tools\cli".into()],
            ..Default::default()
        },
        independent: true,
        policy: Default::default(),
    };
    p.approved_apps.insert(app.target.id.clone());
    p.aliases.insert("terma".into(), vec![id.clone()]);
    p.toggle_favorite(&id);
    let other = new_id();
    p.aliases.insert("termd".into(), vec![other.clone()]);
    p.launch_profiles.insert(
        other,
        LaunchProfile {
            name: "离线调试模式".into(),
            arguments: vec!["--offline".into(), "--debug".into()],
            independent: false,
            ..profile.clone()
        },
    );
    p.launch_profiles.insert(id.clone(), profile);
    id
}
fn single_fixture(app: &mut PreferencesScreen) {
    app.settings.draft.discovery = flowgo_core::Discovery::Review;
    app.settings.open_single_app();
    let mut a = app.applications.remove(0);
    a.program = r"D:\Tools\项目甲\SynthTerm\sterm.exe".into();
    a.target.destination = D::Program(a.program.clone());
    a.sources = vec![Source {
        root: a.program.clone(),
        path: a.program.clone(),
        kind: flowgo_core::applications::SourceKind::Manual,
    }];
    a.arguments.clear();
    app.settings.inspected_single(Ok(a));
}

fn status_fixture(app: &mut PreferencesScreen) {
    use flowgo_core::applications::{FolderRule, SourceKind as K, SourceReport};
    app.settings.open_source_status();
    app.reports.clear();
    for (kind, root, name, entries, errors, limited) in [
        (
            K::Shortcuts,
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs",
            "",
            148,
            0,
            false,
        ),
        (K::Shortcuts, r"C:\Demo\Desktop", "", 14, 0, false),
        (K::Registered, "App Paths", "", 68, 0, false),
        (K::Folder, r"D:\Tools", "便携工具目录", 32, 0, false),
        (K::Folder, r"E:\Offline\项目甲", "离线工具箱", 0, 1, false),
        (K::Folder, r"D:\Archive", "历史工具归档", 500, 0, true),
        (K::Folder, r"D:\Manual", "手动维护目录", 9, 0, false),
        (K::System, "", "", 8, 0, false),
        (K::Indexed, r"D:\Project", "", 14, 0, false),
    ] {
        if kind == K::Folder {
            app.settings.draft.folders.push(root.into());
            app.settings.draft.folder_rules.insert(
                root.into(),
                FolderRule {
                    name: name.into(),
                    track: name != "手动维护目录",
                    ..Default::default()
                },
            );
        }
        app.reports.push(SourceReport {
            first_error: None,
            elapsed: Some(std::time::Duration::from_millis(32)),
            kind,
            root: root.into(),
            entries,
            errors,
            limited,
            refreshed: flowgo_core::now().saturating_sub(120),
        });
    }
    app.rescanning = Some((K::Shortcuts, r"C:\Demo\Desktop".into()));
}

fn reports() -> Vec<flowgo_core::applications::SourceReport> {
    use flowgo_core::applications::{SourceKind, SourceReport};
    SourceKind::SWITCHES
        .into_iter()
        .zip([64, 42, 19, 6, 112, 19, 50, 9, 11, 6, 8])
        .map(|(kind, entries)| SourceReport {
            kind,
            entries,
            refreshed: flowgo_core::now().saturating_sub(120),
            ..Default::default()
        })
        .collect()
}
impl App for PreferencesScreen {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.show_with_files(ui, &Default::default());
    }
}
impl PreferencesScreen {
    fn show_with_files(&mut self, ui: &mut Ui<'_>, files: &flowgo_files::FileView) {
        if self.wizard {
            self.guide
                .show(ui, self.hotkey_status, &self.settings.draft);
        } else {
            let builtins = fixture("");
            self.settings.show(
                ui,
                Status {
                    clipboard: flowgo_core::clipboard::Status {
                        count: if self.settings.draft.clipboard.history {
                            148
                        } else {
                            0
                        },
                        image_bytes: 13_002_342,
                        listening: self.settings.draft.clipboard.history
                            && !self.settings.draft.clipboard.paused
                            && !self.settings.draft.private,
                        error: None,
                        suggestion: true,
                    },
                    bookmarks: &[
                        flowgo_core::bookmarks::State::Ready(184),
                        flowgo_core::bookmarks::State::Ready(92),
                    ],
                    mcp: &flowgo_mcp::Registry::new(PathBuf::from(r"D:\fixture\data")),
                    server: None,
                    index_error: None,
                    files,
                    paused: files
                        .coverage
                        .iter()
                        .any(|c| c.phase == flowgo_files::Phase::Paused),
                    count: 142,
                    detail: Default::default(),
                    log_failed: false,
                    dropped: 0,
                    hotkey: self.hotkey_status,
                    hotkey_slots: [
                        self.hotkey_status,
                        flowgo_ui::settings::HotkeyStatus::Unbound,
                        flowgo_ui::settings::HotkeyStatus::Unbound,
                    ],
                    monitors: &[],
                    elevated: false,
                    read_only: self.settings.protected_start(),
                    damaged: self.settings.protected_start(),
                    level: None,
                    favorite_target: &|id| {
                        builtins.items.iter().find(|t| t.id == id).or_else(|| {
                            self.applications
                                .iter()
                                .find(|a| a.target.id == id)
                                .map(|a| &a.target)
                        })
                    },
                    programs: &[
                        ("explorer".into(), flowgo_ui::language::tr("资源管理器").into()),
                        ("calculator".into(), flowgo_ui::language::tr("计算器").into()),
                        ("settings".into(), flowgo_ui::language::tr("设置").into()),
                        (
                            "notepad".to_owned(),
                            flowgo_ui::language::tr("记事本").to_owned(),
                        ),
                        ("app:0".into(), "合成终端 SynthTerm".into()),
                        ("app:1".into(), "便携终端".into()),
                    ],
                    applications: &self.applications,
                    reports: &self.reports,
                    indexed_busy: false,
                    plugins: &[],
                    plugin_problems: &[],
                    scanning: self.rescanning.is_some(),
                    rescanning: self.rescanning.as_ref(),
                },
            );
        }
    }
}
fn choice_fixture() -> Screens {
    let mut view = Screens::new("SynthTerm");
    let mut app = applications().remove(0);
    app.program = r"C:\Program Files\SynthTerm\2.4.1\SynthTerm.exe".into();
    app.target.destination = D::Program(app.program.clone());
    app.arguments.clear();
    profile_fixture(&mut view.prefs, &app);
    view.launcher.results.items = vec![
        app.launch_target(&view.prefs),
        Target::new(
            "portable",
            "SynthTerm 便携版",
            G::Application,
            D::Program(r"D:\Tools\Portable\sterm.exe".into()),
            "",
        ),
        Target::new(
            "config",
            "SynthTerm_config.json",
            G::File,
            D::Document(r"D:\Workspace\SynthTerm_config.json".into()),
            "",
        ),
        Target::new(
            "log",
            "项目甲终端日志.log",
            G::File,
            D::Document(r"D:\Work\项目甲\logs\launch.log".into()),
            "",
        ),
        Target::new(
            "web",
            format!("{} “SynthTerm”", flowgo_ui::language::tr("网页搜索")),
            G::Globe,
            D::Website("https://example.org/".into()),
            "",
        ),
    ];
    view
}

fn directory_fixture(state: usize) -> Screens {
    use flowgo_core::index::Root;
    use flowgo_ui::launcher::Directory;
    let mut app = Screens::new(["@work", "@work 合同", "@missing"][state]);
    let root = Root {
        path: r"D:\Samples\工作资料".into(),
        alias: "work".into(),
        identity: "dir:work".into(),
    };
    app.prefs.files.enabled = true;
    app.prefs.files.roots.push(root.clone());
    let results = match state {
        0 => Results {
            items: vec![root.launcher_target()],
            directory: Some(Directory::Open(root)),
            ..Default::default()
        },
        1 => {
            let items = [
                ("2026年度合作合同_定稿.docx", "商务法务"),
                (
                    "技术服务合同模板.pdf",
                    r"部门共享\文档管理\历史资料\年度归档\商务支持\合同审批\正式版本\模板库",
                ),
                ("合同归档", "归档目录"),
            ]
            .iter()
            .enumerate()
            .map(|(i, (name, dir))| {
                let path = root.path.join(dir).join(name);
                let (icon, dest) = if i == 2 {
                    (G::Folder, D::Folder(path))
                } else {
                    (G::File, D::Document(path))
                };
                Target::new(format!("temporary:file:{i}"), *name, icon, dest, "")
            })
            .collect();
            Results {
                items,
                directory: Some(Directory::Search(root)),
                ..Default::default()
            }
        }
        _ => Results::directory_error("未找到目录别名 @missing".into()),
    };
    app.launcher.replace(results, false);
    app
}
fn directory_screens() -> Result<(), Box<dyn std::error::Error>> {
    for (i, name) in ["directory-alias", "directory-search", "directory-missing"]
        .iter()
        .enumerate()
    {
        for (dark, scale) in [(false, 1.), (true, 1.5), (false, 2.)] {
            let mut app = directory_fixture(i);
            let mut ctx = Context::new(palette(dark));
            let mut surface = Offscreen::new(
                flowgo_ui::WIDTH as f32,
                app.launcher.height(&app.prefs) as f32,
                scale,
            )?;
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut app);
            }
            save(&surface, &format!("{name}-{}", scale * 100.))?;
        }
    }
    Ok(())
}

fn window_fixture() -> Screens {
    let mut a = choice_fixture();
    a.launcher.open_picker(
        None,
        "合成终端 SynthTerm".into(),
        vec![
            WindowRow {
                title: "项目甲 · 编辑器".into(),
                screen: Some(1),
                minimized: false,
                recent: true,
                profile: Some("项目甲工作区".into()),
                directory: Some(r"D:\Work\项目甲".into()),
            },
            WindowRow {
                title: "离线测试 · 终端".into(),
                screen: Some(2),
                minimized: true,
                recent: false,
                profile: Some("离线调试模式".into()),
                directory: Some(r"D:\Sandbox\beta".into()),
            },
            WindowRow {
                title: "命令提示符".into(),
                screen: Some(1),
                minimized: false,
                recent: false,
                profile: None,
                directory: None,
            },
        ],
        PickerMode::Profiles,
        Some(0),
    );
    a
}
fn click(ctx: &mut Context, surface: &mut Offscreen, app: &mut impl App, x: f32, y: f32) {
    ctx.input.pointer = Some((x, y));
    ctx.frame(surface, app);
    ctx.input.pressed = true;
    ctx.input.down = true;
    ctx.frame(surface, app);
    ctx.input.down = false;
    ctx.input.released = true;
    ctx.frame(surface, app);
    ctx.frame(surface, app);
}

fn enter_action(ctx: &mut Context, surface: &mut Offscreen, view: &mut Screens, n: usize) {
    for _ in 0..3 {
        ctx.frame(surface, view);
    }
    ctx.input.shortcuts.push(Shortcut::command('k'));
    ctx.frame(surface, view);
    for _ in 0..n {
        ctx.input.push_key(cpui::Key::Down);
        ctx.frame(surface, view);
    }
    ctx.input.push_key(cpui::Key::Enter);
    for _ in 0..3 {
        ctx.frame(surface, view);
    }
    assert!(view.launcher.menu_open());
    assert_eq!(view.intent, None);
}

#[path = "screens/appearance.rs"]
mod appearance;
#[path = "screens/batch.rs"]
mod batch;
#[path = "screens/bookmarks.rs"]
mod bookmarks;
#[path = "screens/browse.rs"]
mod browse;
#[path = "screens/clipboard.rs"]
mod clipboard;
#[path = "screens/contrast.rs"]
mod contrast;
#[path = "screens/diagnostics.rs"]
mod diagnostics;
#[path = "screens/favorites.rs"]
mod favorites;
#[path = "screens/mixed.rs"]
mod mixed;
#[path = "screens/preview.rs"]
mod preview;
#[path = "screens/quick.rs"]
mod quick;
#[path = "screens/recovery.rs"]
mod recovery;
#[path = "screens/tools.rs"]
mod tools;
#[path = "screens/version.rs"]
mod version;

fn populated_rules(app: &mut PreferencesScreen) {
    use flowgo_core::applications::{Condition, DisplayRule, Visibility};
    for (a, name) in app
        .applications
        .iter_mut()
        .zip(["build", "pack", "sign", "lint"])
    {
        a.target.title = format!("{name}_tmp.exe");
        a.program = PathBuf::from(r"D:\Tools\构建").join(&a.target.title);
        a.target.destination = D::Program(a.program.clone());
    }
    app.applications[5].program = r"D:\Tools\项目甲\Scripts\deploy.exe".into();
    app.settings.draft.display_rules = vec![
        DisplayRule {
            name: "隐藏构建临时工具".into(),
            enabled: true,
            condition: Condition::Wildcard("*_tmp.exe".into()),
            action: Visibility::Hide,
            expires: Some(flowgo_core::now() + 18 * 86400),
        },
        DisplayRule {
            name: "显示项目甲专属脚本".into(),
            enabled: true,
            condition: Condition::Directory(r"D:\Tools\项目甲\Scripts".into()),
            action: Visibility::Show,
            expires: None,
        },
        DisplayRule {
            name: "隐藏旧版终端调试器".into(),
            enabled: false,
            condition: Condition::Regex(r"^sterm_dbg_v[0-9]+\.exe$".into()),
            action: Visibility::Hide,
            expires: Some(flowgo_core::now() + 80 * 86400),
        },
    ]
    .try_into()
    .unwrap();
    app.settings.open_display_rules(Some(0));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all("target/screens")?;
    if std::env::args().any(|arg| arg == "--settings-check") {
        return appearance::settings_check();
    }
    if std::env::args().any(|arg| arg == "--settings-sample") {
        appearance::render(false)?;
        return appearance::render(true);
    }
    if std::env::args().any(|arg| {
        matches!(
            arg.as_str(),
            "--general-matrix" | "--version-matrix" | "--guide-matrix" | "--scroll-matrix"
        )
    }) {
        appearance::render(false)?;
        appearance::render(true)?;
        appearance::render_overlays()?;
        return appearance::language_screens();
    }
    if std::env::args().any(|arg| arg == "--journal-status") {
        return appearance::journal_status();
    }
    if std::env::args().any(|arg| matches!(arg.as_str(), "--language" | "--language-contrast")) {
        return appearance::language_screens();
    }
    if std::env::args().any(|arg| arg == "--appearance-overlays") {
        return appearance::render_overlays();
    }
    if let Some(arg) =
        std::env::args().find(|arg| matches!(arg.as_str(), "--appearance" | "--appearance-details"))
    {
        return appearance::render(arg == "--appearance-details");
    }
    if std::env::args().any(|arg| arg == "--version-page") {
        for english in [false, true] {
            flowgo_ui::language::set_english(english);
            for (dark, scale) in [(false, 1.), (true, 1.5), (false, 2.)] {
                version::render(dark, scale)?;
            }
        }
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--contrast") {
        return contrast::render();
    }
    if std::env::args().any(|arg| arg == "--recovery") {
        for (dark, scale) in [(false, 1.), (true, 1.5), (false, 2.)] {
            recovery::render(dark, scale)?;
        }
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--diagnostics") {
        for (dark, scale) in [(false, 1.), (true, 1.5), (false, 2.)] {
            diagnostics::render(dark, scale)?;
        }
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--favorites") {
        for (dark, scale) in [(false, 1.), (true, 1.5), (false, 2.)] {
            favorites::render(dark, scale)?;
        }
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--clipboard") {
        for (dark, scale) in [(false, 1.), (true, 1.5), (false, 2.)] {
            clipboard::render(dark, scale)?;
        }
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--bookmarks") {
        for (dark, scale) in [(false, 1.), (true, 1.5), (false, 2.)] {
            bookmarks::render(dark, scale)?;
        }
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--tools") {
        for (dark, scale) in [(false, 1.), (true, 1.5), (false, 2.)] {
            tools::render(dark, scale)?;
        }
        return Ok(());
    }
    for (dark, scale) in [(false, 1.), (true, 1.5), (false, 2.)] {
        mixed::render(dark, scale)?;
        if std::env::args().any(|arg| arg == "--mixed") {
            continue;
        }
        browse::render(dark, scale)?;
        batch::render(dark, scale)?;
        preview::render(dark, scale)?;
    }
    if std::env::args().any(|arg| arg == "--previews" || arg == "--mixed") {
        return Ok(());
    }
    directory_screens()?;
    for (dark, scale) in [(false, 1.), (true, 1.5), (false, 2.)] {
        quick::render(dark, scale)?;
        for (name, query, height) in [
            ("github-scope", "gh rust cpui", 442.),
            ("parameter-scope", "vm --project \"Demo App\"", 218.),
        ] {
            let mut view = Screens::default();
            let mut program = applications().remove(0);
            program.program = r"D:\Samples\SynthTerm.exe".into();
            program.target.destination = D::Program(program.program.clone());
            let id = program.target.id.clone();
            view.prefs.aliases.insert("vm".into(), vec![id.clone()]);
            view.prefs.parameter_aliases.insert("vm".into(), id);
            view.launcher.query = query.into();
            let target = if name == "github-scope" {
                Target::new(
                    "temporary:web",
                    "搜索 GitHub · rust cpui",
                    G::Globe,
                    D::Website("https://github.com/search?q=rust%20cpui".into()),
                    "",
                )
            } else {
                program.launch_target(&view.prefs)
            };
            view.launcher.replace(
                Results {
                    items: vec![target],
                    ..Default::default()
                },
                false,
            );
            assert_eq!(view.launcher.height(&view.prefs), height as i32);
            let mut ctx = Context::new(palette(dark));
            let mut canvas = Offscreen::new(720., height, scale)?;
            for _ in 0..4 {
                ctx.frame(&mut canvas, &mut view);
            }
            save(&canvas, &format!("{name}-{}", scale * 100.))?;
        }
        let mut menu = choice_fixture();
        let mut context = Context::new(palette(dark));
        let mut canvas = Offscreen::new(720., 460., scale)?;
        for _ in 0..3 {
            context.frame(&mut canvas, &mut menu);
        }
        context.input.shortcuts.push(Shortcut::command('k'));
        for _ in 0..4 {
            context.frame(&mut canvas, &mut menu);
        }
        save(&canvas, &format!("window-actions-{}", scale * 100.))?;
        let mut picker = window_fixture();
        let mut context = Context::new(palette(dark));
        let mut canvas = Offscreen::new(720., 442., scale)?;
        for _ in 0..4 {
            context.frame(&mut canvas, &mut picker);
        }
        save(&canvas, &format!("window-picker-{}", scale * 100.))?;
        click(&mut context, &mut canvas, &mut picker, 661., 261.);
        save(&canvas, &format!("window-confirm-{}", scale * 100.))?;
        let mut alias = choice_fixture();
        alias.launcher.prefill("term".into());
        let sample = applications().remove(0);
        let id = &alias.prefs.aliases["terma"][0];
        let entry = alias.prefs.launch_profiles[id]
            .target(id, &sample, &alias.prefs)
            .unwrap();
        alias.launcher.results.items.truncate(2);
        alias.launcher.results.items.push(entry);
        alias.launcher.results.exact_alias = true;
        alias.launcher.results.require_choice = true;
        alias.launcher.results.warning =
            Some("别名匹配多个目标，请先按方向键或点选目标，再按回车。".into());
        let mut context = Context::new(palette(dark));
        let mut panel = Offscreen::new(720., alias.launcher.height(&alias.prefs) as f32, scale)?;
        for _ in 0..4 {
            context.frame(&mut panel, &mut alias);
        }
        save(&panel, &format!("choose-alias-{}", scale * 100.))?;
        let mut app = choice_fixture();
        let mut ctx = Context::new(palette(dark));
        let mut surface = Offscreen::new(720., 442., scale)?;
        enter_action(&mut ctx, &mut surface, &mut app, 1);
        save(&surface, &format!("choose-launch-{}", scale * 100.))?;
    }
    file_screens()?;
    for (name, query) in [
        ("home", ""),
        ("search", "记"),
        ("actions", "记"),
        ("empty", "无匹配"),
    ] {
        for (dark, scale) in [
            (false, 1.0),
            (true, 1.0),
            (false, 1.25),
            (true, 1.5),
            (false, 2.0),
        ] {
            let mut app = Screens::new(query);
            let mut ctx = Context::new(palette(dark));
            let mut surface = Offscreen::new(
                flowgo_ui::WIDTH as f32,
                app.launcher.height(&app.prefs) as f32,
                scale,
            )?;
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut app);
            }
            if name == "actions" {
                ctx.input.shortcuts.push(Shortcut::command('k'));
                for _ in 0..4 {
                    ctx.frame(&mut surface, &mut app);
                }
                assert!(app.launcher.menu_open());
            }
            save(
                &surface,
                &format!(
                    "{name}-{}-{}",
                    if dark { "dark" } else { "light" },
                    scale * 100.
                ),
            )?;
        }
    }
    for wizard in [true, false] {
        for i in 0..if wizard { 5 } else { 54 } {
            for (dark, scale) in [(false, 1.), (true, 1.5), (false, 2.)] {
                let mut app = PreferencesScreen {
                    guide: Guide::new(&Preferences::default()),
                    settings: Settings::default(),
                    wizard,
                    applications: applications(),
                    reports: reports(),
                    rescanning: None,
                    hotkey_status: flowgo_ui::settings::HotkeyStatus::Active,
                };
                if i == 5 {
                    app.settings.draft.hidden_apps.insert("app:5".into());
                    for (n, a) in ["term", "np", "clip"].iter().enumerate() {
                        app.settings
                            .draft
                            .aliases
                            .insert(a.to_string(), vec![format!("app:{n}")]);
                    }
                }
                if i == 5 {
                    app.settings
                        .draft
                        .aliases
                        .get_mut("term")
                        .unwrap()
                        .push("terminal".into());
                }
                app.guide.step = i;
                app.settings.page = i;
                if i >= 52 {
                    let sample = &mut app.applications[0];
                    sample.program = r"D:\Samples\SynthTerm.exe".into();
                    sample.target.destination = D::Program(sample.program.clone());
                    sample.arguments.clear();
                    let p = &mut app.settings.draft;
                    p.aliases
                        .insert("vm".into(), vec![sample.target.id.clone()]);
                    p.parameter_aliases
                        .insert("vm".into(), sample.target.id.clone());
                    app.settings.open_alias_bindings("vm", None);
                } else if i >= 46 {
                    let sample = &mut app.applications[0];
                    sample.program = r"C:\Program Files\SynthTerm\2.4.1\SynthTerm.exe".into();
                    sample.target.destination = D::Program(sample.program.clone());
                    sample.arguments.clear();
                    let id = profile_fixture(&mut app.settings.draft, sample);
                    group_fixture(&mut app.settings.draft, &id);
                    app.settings.open_launch_profiles(
                        sample,
                        Some(&id),
                        None,
                        LaunchTab::Environment,
                    );
                } else if i >= 42 {
                    let sample = &mut app.applications[0];
                    sample.program = r"C:\Program Files\SynthTerm\2.4.1\SynthTerm.exe".into();
                    sample.target.destination = D::Program(sample.program.clone());
                    sample.arguments.clear();
                    let id = profile_fixture(&mut app.settings.draft, sample);
                    let profile = app.settings.draft.launch_profiles.get_mut(&id).unwrap();
                    profile.dynamic = true;
                    profile.arguments = if i >= 44 {
                        vec![
                            "--text={clipboard}".into(),
                            "--tag={env:FLOWGO_SAMPLE}".into(),
                        ]
                    } else {
                        vec![
                            "--project".into(),
                            "{app_dir}".into(),
                            "--date={date}".into(),
                        ]
                    };
                    app.settings
                        .open_launch_profiles(sample, Some(&id), None, LaunchTab::Basic);
                } else if i >= 38 {
                    let sample = &mut app.applications[0];
                    sample.program = r"D:\Samples\SynthTerm.exe".into();
                    sample.target.destination = D::Program(sample.program.clone());
                    sample.arguments.clear();
                    let p = &mut app.settings.draft;
                    p.aliases
                        .insert("vm".into(), vec![sample.target.id.clone()]);
                    let name = if i >= 40 {
                        p.aliases.insert("v".into(), vec![sample.target.id.clone()]);
                        "v"
                    } else {
                        "vm"
                    };
                    app.settings.open_alias_bindings(name, None);
                } else if i == 34 || i == 35 {
                    let id = profile_fixture(&mut app.settings.draft, &app.applications[0]);
                    app.applications[1].target.title = "便携终端 SynthPortable".into();
                    app.applications[1].program = r"D:\Tools\Portable\sterm.exe".into();
                    app.settings
                        .draft
                        .aliases
                        .insert("term".into(), vec!["app:0".into(), "app:1".into()]);
                    app.settings.open_alias_bindings("term", Some(&id));
                } else if i >= 30 {
                    let sample = &mut app.applications[0];
                    sample.program = r"C:\Program Files\SynthTerm\2.4.1\SynthTerm.exe".into();
                    let id = profile_fixture(&mut app.settings.draft, sample);
                    app.settings.open_launch_profiles(
                        sample,
                        Some(&id),
                        None,
                        if i >= 36 {
                            LaunchTab::Policy
                        } else if i % 2 == 1 {
                            LaunchTab::Environment
                        } else {
                            LaunchTab::Basic
                        },
                    );
                } else if i == 28 || i == 29 {
                    single_fixture(&mut app);
                } else if i == 22 || i == 23 {
                    populated_rules(&mut app);
                } else if i == 25 {
                    app.settings.page = 5;
                } else if matches!(i, 20 | 21 | 24) {
                    let a = &app.applications[0];
                    let prefs = &mut app.settings.draft;
                    prefs
                        .aliases
                        .insert("term".into(), vec![a.target.id.clone()]);
                    prefs.record_success(&a.target.id, flowgo_core::now().saturating_sub(600));
                    prefs.history[0].count = 128;
                    prefs.private = i == 21;
                    app.settings.open_app_usage(a);
                    let ticket = app.settings.begin_measurement(a).unwrap();
                    if i != 21 {
                        app.settings.finish_measurement(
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
                } else if i == 18 {
                    use flowgo_core::applications::SourceKind as K;
                    let a = &mut app.applications[0];
                    a.sources[0].kind = K::Shortcuts;
                    a.arguments.clear();
                    for (kind, root, path) in [
                        (
                            K::ProgramFiles,
                            r"C:\Program Files",
                            r"C:\Program Files\SynthTerm\sterm.exe",
                        ),
                        (
                            K::Shortcuts,
                            r"C:\Demo\Desktop",
                            r"C:\Demo\Desktop\SynthTerm.lnk",
                        ),
                        (K::Indexed, r"D:\Backup", r"D:\Backup\SynthTerm\sterm.exe"),
                    ] {
                        a.sources.push(Source {
                            kind,
                            root: root.into(),
                            path: path.into(),
                        });
                    }
                    app.settings
                        .draft
                        .primary_sources
                        .insert(a.target.id.clone(), a.sources[0].preference_key().unwrap());
                    app.settings.open_app_evidence(&a.target.id);
                } else if i == 17 {
                    app.settings.page = 5;
                    let p = &mut app.settings.draft;
                    p.app_names
                        .insert("app:4".into(), "科学计算器 CalcPro".into());
                    p.app_names
                        .insert("app:conflict".into(), "工程计算器".into());
                    p.version_groups
                        .insert("app:4".into(), ["app:4".into(), "app:older".into()].into());
                    p.aliases.insert("calc".into(), vec!["app:4".into()]);
                    p.arguments.insert(
                        "app:4".into(),
                        vec!["--precision=high".into(), "--stay-open".into()],
                    );
                    let old = &mut app.applications[4];
                    old.program = r"C:\Program Files\CalcPro\calcpro.exe".into();
                    let mut dest = old.clone();
                    dest.health = Health::Available;
                    dest.program = r"D:\Tools\CalcPro\calcpro.exe".into();
                    dest.target.id = "app:other".into();
                    dest.target.destination = D::Program(dest.program.clone());
                    app.applications.push(dest.clone());
                    dest.program = r"D:\Portable\CalcPro_v4\calcpro.exe".into();
                    dest.target.id = "app:conflict".into();
                    dest.target.destination = D::Program(dest.program.clone());
                    app.settings.start_repair("app:4");
                    app.settings.located(Ok(dest));
                } else if i == 16 {
                    status_fixture(&mut app);
                } else if i == 15 || i == 19 {
                    use flowgo_core::applications::SourceKind;
                    let p = &mut app.settings.draft;
                    for (n, (version, alias, suffix)) in [
                        ("2.4.1", "term", "(2.4.1)"),
                        ("2.3.0", "term23", "(2.3.0)"),
                        ("2.4.1-portable", "termp", "便携版"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let a = &mut app.applications[n];
                        a.metadata.company = "Synth Labs".into();
                        a.metadata.version = version.into();
                        a.target.title = "合成终端 SynthTerm".into();
                        a.sources[0].kind = [
                            SourceKind::Shortcuts,
                            SourceKind::UserPrograms,
                            SourceKind::Folder,
                        ][n];
                        if n > 0 {
                            a.program = PathBuf::from(if n == 1 {
                                r"C:\Demo\SynthTerm\sterm.exe"
                            } else {
                                r"D:\Tools\SynthTerm\sterm.exe"
                            });
                            a.sources[0].path = a.program.clone();
                            a.sources[0].root = a.program.parent().unwrap().to_path_buf();
                            a.target.destination = D::Program(a.program.clone());
                            p.arguments.insert(
                                a.target.id.clone(),
                                vec![if n == 1 { "--legacy-gpu" } else { "--portable" }.into()],
                            );
                        }
                        p.app_names
                            .insert(a.target.id.clone(), format!("{} {suffix}", a.target.title));
                        p.aliases.insert(alias.into(), vec![a.target.id.clone()]);
                        p.version_groups
                            .entry("app:0".into())
                            .or_default()
                            .insert(a.target.id.clone());
                    }
                    if i == 19 {
                        p.version_groups.clear();
                        p.record_success("app:0", flowgo_core::now());
                        for a in &mut app.applications[..2] {
                            p.arguments.remove(&a.target.id);
                            a.arguments.clear();
                            a.program = PathBuf::from(r"C:\Program Files\SynthTerm")
                                .join(&a.metadata.version)
                                .join("sterm.exe");
                            a.target.destination = D::Program(a.program.clone());
                            a.sources[0].root = r"C:\Program Files".into();
                            a.sources[0].kind = SourceKind::ProgramFiles;
                            a.sources[0].path = a.program.clone();
                        }
                    }
                    app.settings
                        .open_versions(&app.applications[0], &app.applications);
                } else if i == 14 {
                    app.settings.draft.discovery = flowgo_core::Discovery::Review;
                    app.settings.show_pending_apps();
                    app.applications[2].elevated = true;
                } else if i == 13 {
                    let app0 = &mut app.applications[0];
                    app0.sources[0].kind = flowgo_core::applications::SourceKind::Shortcuts;
                    app0.working_dir = PathBuf::from(r"C:\Program Files\SynthTerm");
                    app0.sources.push(Source {
                        kind: flowgo_core::applications::SourceKind::ProgramFiles,
                        root: PathBuf::from(r"C:\Program Files"),
                        path: app0.program.clone(),
                    });
                    app.settings.open_app_evidence(&app0.target.id);
                } else if matches!(i, 3 | 12 | 26 | 27) {
                    let root = PathBuf::from(r"D:\Tools\项目甲");
                    app.settings.draft.discovery = flowgo_core::Discovery::Smart;
                    app.settings.draft.folders =
                        vec![root.clone(), PathBuf::from(r"D:\Tools\项目乙")];
                    app.settings.draft.folder_rules.insert(
                        root.clone(),
                        flowgo_core::applications::FolderRule {
                            name: "项目甲工具集".into(),
                            depth: 1,
                            include: "*.exe; *.lnk".into(),
                            exclude: r"*unins*; temp\*; build\*".into(),
                            ..Default::default()
                        },
                    );
                    if i == 26 || i == 27 {
                        let rule = app.settings.draft.folder_rules.get_mut(&root).unwrap();
                        rule.category = "开发工具".into();
                        rule.template = "{name} · {folder}".into();
                    }
                    if i != 3 {
                        app.settings.edit_folder(Some(&root));
                    }
                } else if i >= 9 {
                    use flowgo_ui::settings::McpPage;
                    app.settings.open_mcp(
                        [
                            McpPage::Manage,
                            McpPage::Authorization,
                            McpPage::Diagnostics,
                        ][i - 9],
                    );
                    app.settings
                        .draft
                        .files
                        .roots
                        .push(flowgo_core::index::Root {
                            path: r"D:\工作区\项目甲".into(),
                            identity: "dir:1".into(),
                            alias: "demo".into(),
                        });
                } else if i == 8 {
                    app.settings.page = 6;
                    app.settings
                        .draft
                        .files
                        .roots
                        .push(flowgo_core::index::Root {
                            path: r"D:\工作区\项目甲".into(),
                            identity: "dir:1".into(),
                            alias: "demo".into(),
                        });
                    app.settings
                        .draft
                        .files
                        .excluded
                        .push(r"D:\工作区\项目甲\build".into());
                } else if i >= 6 {
                    app.settings.page = 5;
                    app.settings
                        .draft
                        .aliases
                        .insert("calc".into(), vec!["app:4".into()]);
                    app.settings.draft.arguments.insert(
                        "app:4".into(),
                        vec!["--precision=high".into(), "--stay-open".into()],
                    );
                    app.settings.start_repair("app:4");
                    let mut moved = app.applications[4].clone();
                    moved.health = Health::Available;
                    moved.program = PathBuf::from(r"D:\Tools\项目甲\CalcPro\calcpro.exe");
                    moved.target.destination = D::Program(moved.program.clone());
                    let mut other = moved.clone();
                    other.program = PathBuf::from(r"D:\Downloads\CalcPro_v4\calcpro_new.exe");
                    other.target.destination = D::Program(other.program.clone());
                    other.target.id = "app:other".into();
                    other.program_id = Some("app:other".into());
                    if i == 6 {
                        app.settings.located(Ok(moved));
                        app.applications.push(other);
                    } else {
                        app.settings.located(Ok(other));
                    }
                }
                let mut ctx = Context::new(palette(dark));
                let (name, w, h) = if wizard {
                    ("guide", 720., 494.)
                } else if i >= 42 {
                    let name = if i >= 52 {
                        "parameter-alias"
                    } else if i >= 50 {
                        "environment-delete"
                    } else if i >= 48 {
                        "environment-editor"
                    } else if i >= 46 {
                        "environment-groups"
                    } else if i >= 44 {
                        "argument-notice"
                    } else {
                        "dynamic-arguments"
                    };
                    if i % 2 == 0 {
                        (name, 1000., 720.)
                    } else {
                        (name, 780., 500.)
                    }
                } else if i >= 38 {
                    let name = if i >= 40 {
                        "quick-blocked"
                    } else {
                        "quick-alias"
                    };
                    if i % 2 == 0 {
                        (name, 1000., 720.)
                    } else {
                        (name, 780., 500.)
                    }
                } else if i == 36 {
                    ("launch-policy", 1000., 720.)
                } else if i == 37 {
                    ("launch-policy", 780., 500.)
                } else if i == 34 {
                    ("alias-bindings", 1000., 720.)
                } else if i == 35 {
                    ("alias-bindings", 780., 500.)
                } else if i >= 32 {
                    ("launch", 780., 500.)
                } else if i >= 30 {
                    ("launch", 1000., 720.)
                } else if i == 28 {
                    ("single-app", 1000., 720.)
                } else if i == 29 {
                    ("single-app", 780., 500.)
                } else if i == 26 {
                    ("folder-display", 1000., 720.)
                } else if i == 27 {
                    ("folder-display", 780., 500.)
                } else if i == 25 {
                    ("settings", 780., 500.)
                } else if i == 24 {
                    ("app-usage", 780., 500.)
                } else if i == 23 {
                    ("app-rules", 780., 500.)
                } else if i == 22 {
                    ("app-rules", 1000., 720.)
                } else if i == 20 || i == 21 {
                    ("app-usage", 1000., 720.)
                } else if i == 19 {
                    ("auto-versions", 1000., 720.)
                } else if i == 18 {
                    ("primary-source", 1000., 720.)
                } else if i == 17 {
                    ("repair-version", 860., 726.)
                } else if i == 16 {
                    ("source-status", 1000., 720.)
                } else if i == 15 {
                    ("versions", 1000., 720.)
                } else if i == 14 {
                    ("review", 1000., 720.)
                } else if i == 13 {
                    ("evidence", 1000., 720.)
                } else if i == 12 {
                    ("folder", 1000., 720.)
                } else if i >= 9 {
                    ("mcp", 1000., 720.)
                } else if i == 8 {
                    ("index", 1000., 720.)
                } else if i >= 6 {
                    ("repair", 860., 726.)
                } else {
                    ("settings", 1000., 720.)
                };
                let mut surface = Offscreen::new(w, h, scale)?;
                for _ in 0..4 {
                    ctx.frame(&mut surface, &mut app);
                }
                if i == 38 || i == 39 {
                    click(&mut ctx, &mut surface, &mut app, w - 150., 367.);
                    ctx.input.time = Some(Instant::now() + std::time::Duration::from_millis(400));
                    ctx.frame(&mut surface, &mut app);
                }
                if (48..52).contains(&i) {
                    click(&mut ctx, &mut surface, &mut app, w - 82., 352.);
                    if i >= 50 {
                        click(&mut ctx, &mut surface, &mut app, w - 64., 196.);
                    }
                    assert!(
                        app.settings
                            .group_candidate(&app.settings.draft, i >= 50)
                            .is_ok(),
                        "环境组状态 {i}"
                    );
                }
                if matches!(i, 26 | 27 | 43 | 45 | 47 | 49 | 51) {
                    ctx.input.pointer = Some((340., 300.));
                    ctx.input.scroll = 2400.;
                    for _ in 0..4 {
                        ctx.frame(&mut surface, &mut app);
                    }
                }
                save(&surface, &format!("{name}-{i}-{}", scale * 100.))?;
            }
        }
    }
    Ok(())
}

struct FilesScreen {
    browser: flowgo_ui::files::Browser,
    prefs: Preferences,
    view: flowgo_files::FileView,
}
impl App for FilesScreen {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.browser.show(ui, &self.prefs, &self.view, false);
    }
}
fn file_sample() -> (flowgo_core::index::Root, Vec<flowgo_files::query::Hit>) {
    use flowgo_files::{Entry, query::Hit};
    use std::time::{Duration, UNIX_EPOCH};
    let root = flowgo_core::index::Root {
        path: r"D:\工作区\项目甲".into(),
        identity: "dir:test".into(),
        alias: "demo".into(),
    };
    let items = [
        "Cargo.toml",
        "flowgo.toml",
        r"src\indexer.rs",
        r"src\lib.rs",
        r"src\main.rs",
        r"crates\mcp_host.rs",
        r"src\query.rs",
        r"src\view.rs",
    ]
    .iter()
    .enumerate()
    .map(|(i, name)| Hit {
        path: root.path.join(name),
        root: root.identity.clone(),
        entry: Entry {
            number: None,
            directory: false,
            size: 1234 + 820 * i as u64,
            modified: Some(UNIX_EPOCH + Duration::from_secs(1797066000 - 3600 * i as u64)),
            created: Some(UNIX_EPOCH + Duration::from_secs(1794060000)),
            attributes: 0,
        },
    })
    .collect::<Vec<_>>();
    (root, items)
}
fn file_screens() -> Result<(), Box<dyn std::error::Error>> {
    use flowgo_files::{
        Coverage, Phase,
        query::{Hit, Page},
    };
    use std::sync::Arc;
    let (root, items) = file_sample();
    for (dark, scale) in [(false, 1.), (true, 1.5), (false, 2.)] {
        let mut launcher = Screens::new("es ext:rs;toml");
        launcher.launcher.replace(
            Results {
                items: items.iter().map(Hit::as_target).collect(),
                ..Default::default()
            },
            false,
        );
        launcher.prefs.files.enabled = true;
        launcher.prefs.files.roots.push(root.clone());
        let mut ctx = Context::new(palette(dark));
        let mut surface = Offscreen::new(
            720.,
            launcher.launcher.height(&launcher.prefs) as f32,
            scale,
        )?;
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut launcher);
        }
        save(&surface, &format!("quick-files-{}", scale * 100.))?;
        for (name, w, h, enabled) in [
            ("files", 1160., 780., true),
            ("files-off", 1160., 780., false),
            ("files-narrow", 820., 490., true),
        ] {
            let mut ctx = Context::new(palette(dark));
            let mut surface = Offscreen::new(w, h, scale)?;
            let mut screen = FilesScreen {
                browser: Default::default(),
                prefs: Default::default(),
                view: Default::default(),
            };
            screen.browser.request.input = "ext:rs;toml".into();
            if enabled {
                screen.prefs = launcher.prefs.clone();
                screen.prefs.saved_searches = ["@demo ext:rs", "dm:last7days"]
                    .into_iter()
                    .map(|input| flowgo_files::query::Request {
                        input: input.into(),
                        ..Default::default()
                    })
                    .collect();
                screen.view.coverage.push(Coverage {
                    root: root.clone(),
                    phase: Phase::Ready,
                    watching: true,
                    verified: true,
                    updated: 1,
                    visited: items.len(),
                    entries: Arc::new(
                        items
                            .iter()
                            .map(|h| (h.path.strip_prefix(&root.path).unwrap().to_owned(), h.entry))
                            .collect(),
                    ),
                });
                screen.browser.accept(Ok(Page {
                    items: items.clone(),
                    total: items.len(),
                    partial: false,
                    elapsed_ms: 4,
                    revision: 2,
                }));
                screen.browser.selected = Some(4);
                screen.browser.preview.open = true;
                let source = flowgo_ui::preview::Subject::File(items[4].clone());
                screen.browser.preview.begin(source.clone());
                screen.browser.preview.accept(&source,Ok(flowgo_files::Preview::Text{value:"use std::path::Path;\n\nfn main() {\n    let p = Path::new(\"src\");\n    println!(\"{}\", p.display());\n}".into(),encoding:"UTF-8"}));
            }
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut screen);
            }
            save(&surface, &format!("{name}-{}", scale * 100.))?;
            if name == "files" {
                screen.browser.begin(
                    flowgo_files::query::Request {
                        input: r#"@demo ext:rs content:"fn main""#.into(),
                        ..Default::default()
                    },
                    None,
                );
                for _ in 0..4 {
                    ctx.frame(&mut surface, &mut screen);
                }
                save(&surface, &format!("content-{}", scale * 100.))?;
                screen.browser.accept_text(Ok(flowgo_files::text::Report {
                    cached: 0,
                    files: 3,
                    bytes: 522,
                    skipped: 1,
                    truncated: false,
                    lines: vec![flowgo_files::text::Line {
                        path: root.path.join("src/main.rs"),
                        number: 9,
                        snippet: "fn main() {".into(),
                    }],
                }));
                for _ in 0..4 {
                    ctx.frame(&mut surface, &mut screen);
                }
                save(&surface, &format!("content-lines-{}", scale * 100.))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::Key;
    use flowgo_ui::launcher::{Action, WindowAction};
    #[test]
    fn usage_discards_stale_cancelled_and_replaced_programs() {
        let mut settings = Settings::default();
        let mut apps = applications();
        settings.open_app_usage(&apps[0]);
        assert!(settings.begin_measurement(&apps[1]).is_none());
        let old = settings.begin_measurement(&apps[0]).unwrap();
        let current = settings.begin_measurement(&apps[0]).unwrap();
        assert!(!old.current());
        settings.finish_measurement(&old, Err("stale".into()));
        settings.validate_measurement(&apps);
        assert!(current.current());
        apps[0].program_id = Some("replacement".into());
        settings.validate_measurement(&apps);
        assert!(!current.current());
        assert!(settings.begin_measurement(&apps[0]).is_none());
        settings.open_app_usage(&apps[0]);
        let changed = settings.begin_measurement(&apps[0]).unwrap();
        settings.finish_measurement(&changed, Ok(Default::default()));
        apps[0].program = PathBuf::from(r"C:\Other\app.exe");
        settings.validate_measurement(&apps);
        assert!(!changed.current());
        settings.open_app_usage(&apps[0]);
        let leaving = settings.begin_measurement(&apps[0]).unwrap();
        settings.close_app_usage();
        assert!(!leaving.current());
    }

    fn setup() -> (Context, Offscreen, Screens) {
        let mut ctx = Context::new(palette(false));
        let mut surface = Offscreen::new(720., 442., 1.).unwrap();
        let mut app = Screens::new("");
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut app);
        }
        (ctx, surface, app)
    }
    #[test]
    fn only_a_resolved_directory_can_be_opened_or_have_an_action_menu() {
        let (mut c, mut s, _) = setup();
        let mut folder = directory_fixture(0);
        for _ in 0..3 {
            c.frame(&mut s, &mut folder);
        }
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut folder);
        assert_eq!(folder.intent.take(), Some(Intent::Act(Action::Open, 0)));
        assert_eq!(folder.launcher.results.items.len(), 1);
        assert!(matches!(
            folder.launcher.results.items[0].destination,
            D::Folder(_)
        ));
        c.input.shortcuts.push(Shortcut::command('f'));
        c.frame(&mut s, &mut folder);
        assert_eq!(folder.intent.take(), Some(Intent::Files));
        let mut invalid = directory_fixture(2);
        for _ in 0..3 {
            c.frame(&mut s, &mut invalid);
        }
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut invalid);
        c.input.shortcuts.push(Shortcut::command('k'));
        c.frame(&mut s, &mut invalid);
        assert_eq!(invalid.intent, None);
        assert!(!invalid.launcher.menu_open());
        c.input.push_key(Key::Escape);
        c.frame(&mut s, &mut invalid);
        assert_eq!(invalid.launcher.query, "");
    }

    #[test]
    fn window_menu_routes_all_three_entries_and_preserves_search() {
        let (mut c, mut s, _) = setup();
        for (n, expected) in [
            (2, Action::Windows),
            (3, Action::NewWindow),
            (4, Action::Administrator),
        ] {
            let mut a = choice_fixture();
            for _ in 0..3 {
                c.frame(&mut s, &mut a);
            }
            c.input.shortcuts.push(Shortcut::command('k'));
            c.frame(&mut s, &mut a);
            for _ in 0..n {
                c.input.push_key(Key::Down);
                c.frame(&mut s, &mut a);
            }
            c.input.push_key(Key::Enter);
            c.frame(&mut s, &mut a);
            assert_eq!(a.intent.take(), Some(Intent::Act(expected, 0)));
            assert_eq!(a.launcher.query, "SynthTerm");
        }
    }
    #[test]
    fn refresh_without_a_matching_key_never_selects_a_replacement() {
        let (mut c, mut s, _) = setup();
        let mut a = window_fixture();
        for _ in 0..3 {
            c.frame(&mut s, &mut a);
        }
        a.launcher.open_picker(
            None,
            "窗口测试".into(),
            vec![WindowRow {
                title: "另一个窗口".into(),
                screen: None,
                minimized: false,
                recent: false,
                profile: None,
                directory: None,
            }],
            PickerMode::ActivateOnly,
            None,
        );
        c.input.push_key(Key::Enter);
        c.input.shortcuts.push(Shortcut::command('n'));
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, None);
        c.input.push_key(Key::Down);
        c.frame(&mut s, &mut a);
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(
            a.intent.take(),
            Some(Intent::Window(WindowAction::Activate(0)))
        );
        a.launcher
            .open_picker(None, "无窗口".into(), vec![], PickerMode::ActivateOnly, None);
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, None);
    }
    #[test]
    fn picker_filters_known_directory_and_gates_composition() {
        let (mut c, mut s, _) = setup();
        let mut a = window_fixture();
        for _ in 0..3 {
            c.frame(&mut s, &mut a);
        }
        c.input.preedit = "li".into();
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        c.input.preedit.clear();
        c.input.text = "sandbox".into();
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, None);
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(
            a.intent.take(),
            Some(Intent::Window(WindowAction::Activate(1)))
        );
        c.input.shortcuts.push(Shortcut::command('n'));
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent.take(), Some(Intent::Window(WindowAction::New)));
        c.input.push_key(Key::Escape);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent.take(), Some(Intent::Window(WindowAction::Back)));
        assert_eq!(a.launcher.query, "SynthTerm");
        a.launcher.suspend(Instant::now(), true);
        assert_eq!(a.launcher.picker_selection(), None);
    }
    #[test]
    fn close_confirmation_blocks_enter_and_new_until_cancelled() {
        let (mut c, mut s, _) = setup();
        let mut a = window_fixture();
        for _ in 0..3 {
            c.frame(&mut s, &mut a);
        }
        click(&mut c, &mut s, &mut a, 661., 261.);
        assert_eq!(a.launcher.picker_selection(), Some(1));
        c.input.push_key(Key::Enter);
        c.input.shortcuts.push(Shortcut::command('n'));
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, None);
        c.input.push_key(Key::Escape);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, None);
        click(&mut c, &mut s, &mut a, 661., 261.);
        click(&mut c, &mut s, &mut a, 649., 261.);
        assert_eq!(a.intent, Some(Intent::Window(WindowAction::Close(1))));
    }
    #[test]
    fn privileged_shortcut_never_falls_through_to_locate_or_open() {
        let (mut c, mut s, _) = setup();
        let mut a = choice_fixture();
        for _ in 0..3 {
            c.frame(&mut s, &mut a);
        }
        for i in [0, 2] {
            a.launcher.selected = i;
            c.input.command = true;
            c.input.shift = true;
            c.input.push_key(Key::Enter);
            c.frame(&mut s, &mut a);
            assert_eq!(
                a.intent.take(),
                (i == 0).then_some(Intent::Act(Action::Administrator, 0))
            );
        }
    }
    #[test]
    fn ambiguous_alias_needs_a_manual_selection_and_resets_after_refresh() {
        let (mut c, mut s, mut a) = setup();
        let choices = || Results {
            exact_alias: true,
            require_choice: true,
            warning: Some("手动选择".into()),
            ..fixture("记")
        };
        a.launcher.prefill("wx".into());
        a.launcher.replace(choices(), false);
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, None);
        c.input.shortcuts.push(Shortcut::command('k'));
        c.frame(&mut s, &mut a);
        assert!(!a.launcher.menu_open());
        c.input.push_key(Key::Down);
        c.frame(&mut s, &mut a);
        assert_eq!(a.launcher.selected, 0);
        c.input.push_key(Key::Down);
        c.frame(&mut s, &mut a);
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent.take(), Some(Intent::Act(Action::Open, 1)));
        let mut next = choices();
        next.items.remove(1);
        a.launcher.replace(next, true);
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, None);
        c.input.push_key(Key::Up);
        c.frame(&mut s, &mut a);
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent.take(), Some(Intent::Act(Action::Open, 2)));
    }
    #[test]
    fn profile_choices_support_nested_escape_enter_ime_and_management() {
        let (mut c, mut s, _) = setup();
        let mut a = choice_fixture();
        enter_action(&mut c, &mut s, &mut a, 1);
        c.input.push_key(Key::Escape);
        c.frame(&mut s, &mut a);
        assert!(a.launcher.menu_open());
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, None);
        c.input.preedit = "ji".into();
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, None);
        c.input.preedit.clear();
        c.frame(&mut s, &mut a);
        c.input.shortcuts.push(Shortcut::command('m'));
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent.take(), Some(Intent::ManageProfiles(0, None)));
        c.input.push_key(Key::Down);
        c.frame(&mut s, &mut a);
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(
            a.intent.take(),
            Some(Intent::LaunchProfile(a.prefs.aliases["termd"][0].clone()))
        );
        c.input.push_key(Key::Escape);
        c.frame(&mut s, &mut a);
        c.input.push_key(Key::Escape);
        c.frame(&mut s, &mut a);
        assert!(!a.launcher.menu_open());
        assert_eq!(a.launcher.query, "SynthTerm");
    }
    #[test]
    fn profile_menu_preserves_structured_parameters_when_saving_as_a_new_draft() {
        let (mut c, mut s, _) = setup();
        let mut a = choice_fixture();
        let id = &a.prefs.aliases["terma"][0];
        let profile = &a.prefs.launch_profiles[id];
        let expected = flowgo_actions::display_arguments(&profile.arguments);
        let app = applications().remove(0);
        a.launcher.results.items[0] = profile.target(id, &app, &a.prefs).unwrap();
        enter_action(&mut c, &mut s, &mut a, 8);
        c.input.shortcuts.push(Shortcut::command('s'));
        c.frame(&mut s, &mut a);
        assert_eq!(
            a.intent.take(),
            Some(Intent::ManageProfiles(0, Some(expected)))
        );
    }
    #[test]
    fn no_profiles_offers_management_without_starting_the_base_app() {
        let (mut c, mut s, _) = setup();
        let mut a = choice_fixture();
        a.prefs = Preferences::default();
        enter_action(&mut c, &mut s, &mut a, 1);
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, Some(Intent::ManageProfiles(0, None)));
    }
    #[test]
    fn shortcut_preserves_file_scope_and_ime_blocks_open() {
        let (mut ctx, mut surface, mut app) = setup();
        app.launcher.prefill("f @demo ext:rs".into());
        ctx.input.preedit = "ji".into();
        ctx.input.shortcuts.push(Shortcut::command('f'));
        ctx.frame(&mut surface, &mut app);
        assert_eq!(app.intent, None);
        ctx.input.preedit.clear();
        ctx.frame(&mut surface, &mut app);
        ctx.input.shortcuts.push(Shortcut::command('f'));
        ctx.frame(&mut surface, &mut app);
        assert_eq!(app.intent, Some(Intent::Files));
        let q = flowgo_files::query::Request::shortcut(&app.launcher.effective_query()).unwrap();
        assert_eq!(q.input, "@demo ext:rs");
        assert_eq!(q.category, flowgo_files::query::Category::Files);
    }
    #[test]
    fn no_accidental_launch_on_ime_commit_and_escape_unwinds() {
        let (mut c, mut s, mut a) = setup();
        c.input.preedit = "ji".into();
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, None);
        c.input.preedit.clear();
        c.input.text = "记".into();
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, None);
        assert_eq!(a.launcher.results.items.len(), 4);
        c.input.push_key(Key::Down);
        c.frame(&mut s, &mut a);
        assert_eq!(a.launcher.selected, 1);
        c.input.shortcuts.push(Shortcut::command('k'));
        c.frame(&mut s, &mut a);
        assert!(a.launcher.menu_open());
        c.input.push_key(Key::Escape);
        c.frame(&mut s, &mut a);
        assert!(!a.launcher.menu_open());
        assert_eq!(a.launcher.selected, 1);
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, Some(Intent::Act(Action::Open, 1)));
        c.input.push_key(Key::Escape);
        c.frame(&mut s, &mut a);
        assert_eq!(a.launcher.query, "");
        c.input.push_key(Key::Escape);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, Some(Intent::Hide));
    }
    #[test]
    fn tab_filters_and_escape_restores_unfiltered_home() {
        let (mut c, mut s, mut a) = setup();
        c.input.push_key(Key::Tab);
        c.frame(&mut s, &mut a);
        assert_eq!(a.launcher.effective_query(), "app ");
        c.input.push_key(Key::Escape);
        c.frame(&mut s, &mut a);
        assert_eq!(a.launcher.effective_query(), "");
        assert_eq!(a.intent, None);
    }
    #[test]
    fn second_page_shortcuts_address_the_visible_favorite() {
        let (mut c, mut s, mut a) = setup();
        a.launcher.results.tiles = 9;
        c.input.push_key(Key::Down);
        c.frame(&mut s, &mut a);
        assert_eq!(a.launcher.selected, 6);
        c.input.shortcuts.push(Shortcut::new('2').alt());
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, Some(Intent::Act(Action::Open, 7)));
    }
    #[test]
    fn grid_and_keyboard_actions() {
        let (mut c, mut s, mut a) = setup();
        c.input.push_key(Key::Right);
        c.frame(&mut s, &mut a);
        assert_eq!(a.launcher.selected, 1);
        c.input.push_key(Key::Down);
        c.frame(&mut s, &mut a);
        assert_eq!(a.launcher.selected, 7);
        c.input.shortcuts.push(Shortcut::command('k'));
        c.frame(&mut s, &mut a);
        c.input.push_key(Key::Down);
        c.frame(&mut s, &mut a);
        c.input.push_key(Key::Enter);
        c.frame(&mut s, &mut a);
        assert_eq!(a.intent, Some(Intent::Act(Action::Locate, 7)));
    }
    #[test]
    fn resume_only_ordinary_text_within_30_seconds() {
        use std::time::Duration;
        let at = Instant::now();
        for (q, restore, seconds, expected) in [
            ("记", true, 29, "记"),
            ("记", true, 31, ""),
            ("记", false, 2, ""),
            ("code -- test", true, 1, ""),
        ] {
            let mut a = Screens::new(q);
            a.launcher.suspend(at, restore);
            a.launcher.resume(at + Duration::from_secs(seconds));
            assert_eq!(a.launcher.query, expected);
        }
    }
}

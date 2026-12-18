use super::*;
use flowgo_core::{Appearance, Home, portable::DisplayProfile};
use flowgo_ui::language;

fn check_actions(ctx: &Context, case: &str, width: f32, height: f32) {
    let labels: &[&str] = match case {
        "installer-online" => &["检查更新", "下载安装包", "选择更新包", "选择目录"],
        "portable-online" => &["检查更新", "备份并更新", "使用程序目录", "选择目录"],
        "main" => &["检查更新", "使用程序目录", "选择目录"],
        "compare" => &["用本机设置覆盖文件", "取消", "使用便携设置"],
        "save" => &["取消", "保存显示设置"],
        _ => &["取消", "重新选择", "安装"],
    };
    let tree = ctx.accessibility();
    let mut bounds = Vec::new();
    for &label in labels {
        let name = language::tr(label);
        let mut nodes = tree.nodes.iter().filter_map(|(_, n)| {
            (n.role() == cpui::accesskit::Role::Button && n.label() == Some(name))
                .then(|| n.bounds())
                .flatten()
        });
        let rect = nodes
            .next()
            .unwrap_or_else(|| panic!("{case} missing {name}"));
        assert!(nodes.next().is_none(), "{case} duplicate {name}");
        assert!(
            rect.x0 >= 0.
                && rect.y0 >= 0.
                && rect.x1 <= f64::from(width)
                && rect.y1 <= f64::from(height)
                && rect.x0 < rect.x1
                && rect.y0 < rect.y1,
            "{case} {width}x{height} {name} outside viewport: {rect:?}"
        );
        bounds.push(rect);
    }
    for pair in bounds.windows(2) {
        assert!(
            pair[0].y1 <= pair[1].y0 || pair[0].x1 + 6. <= pair[1].x0,
            "{case} {width}x{height} actions overlap or changed order: {pair:?}"
        );
    }
}

pub(super) fn update_fixture(settings: &mut Settings, case: &str) {
    settings.portable = case == "portable";
    settings.publisher_pinned = true;
    let result = match case {
        "pending" => None,
        "missing" => Some(Err(
            "缺少安装文件或同目录的 .exe.json 清单，未运行任何文件。",
        )),
        _ => Some(Ok(flowgo_core::update::Verification {
            trusted: !matches!(case, "blocked" | "untrusted"),
            intact: case != "integrity",
            compatible: case != "version",
            version: [0, 1, 1],
            size: 6_500_000,
            notes: Some((
                "更新目录变更检测和高对比度界面".into(),
                "不新增访问权限".into(),
            )),
        })),
    };
    settings.check_update(r"D:\Downloads\flowGo-0.1.1-x64.exe".into(), result);
}

pub(super) fn render(dark: bool, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
    for (width, height) in [(1000., 720.), (780., 500.)] {
        for case in [
            "main",
            "installer-online",
            "portable-online",
            "compare",
            "save",
            "blocked",
            "missing",
            "ready",
        ] {
            let p = Preferences::default();
            let mut settings = Settings::for_prefs(&p);
            settings.portable = true;
            settings.page = 10;
            if case.ends_with("-online") {
                settings.portable = case == "portable-online";
                settings.set_online_update(flowgo_ui::settings::OnlineUpdate::Available(
                    "0.4.0".into(),
                ));
            } else if matches!(case, "blocked" | "missing" | "ready") {
                update_fixture(&mut settings, case);
            } else if case != "main" {
                settings.review_display(
                    r"D:\FlowGoTravel".into(),
                    (case == "compare").then_some(DisplayProfile {
                        appearance: Appearance::Dark,
                        home: Home::List,
                        hide_on_blur: false,
                    }),
                );
            }
            let mut view = PreferencesScreen {
                guide: Guide::new(&p),
                settings,
                wizard: false,
                applications: vec![],
                reports: vec![],
                rescanning: None,
                hotkey_status: flowgo_ui::settings::HotkeyStatus::Active,
            };
            let mut ctx = Context::new(palette(dark));
            ctx.set_locale(language::locale());
            let mut surface = Offscreen::new(width, height, scale)?;
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut view);
            }
            check_actions(&ctx, case, width, height);
            let prefix = if language::english() {
                "version-en"
            } else {
                "version"
            };
            save(
                &surface,
                &format!("{prefix}-{case}-{width}-{}", scale * 100.),
            )?;
        }
    }
    Ok(())
}

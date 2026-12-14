use super::*;
use flowgo_core::{Appearance, Home, portable::DisplayProfile};

pub(super) fn render(dark: bool, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
    for (width, height) in [(1000., 720.), (780., 500.)] {
        for case in ["main", "compare", "save", "blocked", "missing", "ready"] {
            let p = Preferences::default();
            let mut settings = Settings::for_prefs(&p);
            settings.portable = true;
            settings.page = 10;
            if matches!(case, "blocked" | "missing" | "ready") {
                let trusted = case == "ready";
                settings.portable = false;
                settings.publisher_pinned = true;
                let result = if case == "missing" {
                    Err("缺少安装文件或同目录的 .exe.json 清单，未运行任何文件。")
                } else {
                    Ok(flowgo_core::update::Verification {
                        trusted,
                        intact: true,
                        compatible: true,
                        version: [0, 1, 1],
                        size: 6_500_000,
                        notes: trusted.then(|| {
                            (
                                "更新目录变更检测和高对比度界面".into(),
                                "不新增访问权限".into(),
                            )
                        }),
                    })
                };
                settings.check_update(r"D:\Downloads\flowGo-0.1.1-x64.exe".into(), Some(result));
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
            };
            let mut ctx = Context::new(palette(dark));
            let mut surface = Offscreen::new(width, height, scale)?;
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut view);
            }
            save(
                &surface,
                &format!("version-{case}-{width}-{}", scale * 100.),
            )?;
        }
    }
    Ok(())
}

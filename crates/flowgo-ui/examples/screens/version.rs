use super::*;
use flowgo_core::{Appearance, Home, portable::DisplayProfile};

pub(super) fn render(dark: bool, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
    for (width, height) in [(1000., 720.), (780., 500.)] {
        for case in ["main", "compare", "save"] {
            let p = Preferences::default();
            let mut settings = Settings::for_prefs(&p);
            settings.portable = true;
            settings.page = 10;
            if case != "main" {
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

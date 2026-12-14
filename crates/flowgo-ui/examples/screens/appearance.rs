use super::*;
use flowgo_core::{Accent, Appearance};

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
        let mut surface = Offscreen::new(size.0, size.1, self.scale)?;
        for _ in 0..4 {
            ctx.frame(&mut surface, view);
        }
        if page == "menu" {
            ctx.input.shortcuts.push(Shortcut::command('k'));
            for _ in 0..4 {
                ctx.frame(&mut surface, view);
            }
        }
        save(
            &surface,
            &format!("accent-{page}-{}-{}", self.label, self.scale * 100.),
        )?;
        Ok(())
    }
}

pub(super) fn render() -> Result<(), Box<dyn std::error::Error>> {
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

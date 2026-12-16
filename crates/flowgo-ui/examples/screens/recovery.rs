use super::*;
use flowgo_core::recovery::{Mode, Summary};
use flowgo_ui::settings::RecoveryChoice as Choice;

pub(super) fn fixture(mode: Mode) -> PreferencesScreen {
    let p = Preferences::safe_start();
    let mut settings = Settings::for_prefs(&p);
    let mut rows = vec![];
    if matches!(mode, Mode::Corrupt | Mode::Normal) {
        for i in 0..5 {
            let mut item = Summary::new(&p, 1_797_000_000 - i * 86_400);
            item.aliases = 10 - i as usize;
            item.categories = 3;
            item.home = flowgo_core::Home::List;
            rows.push(item);
        }
    }
    let message = matches!(mode, Mode::Corrupt | Mode::Newer | Mode::Unavailable)
        .then(|| flowgo_ui::language::settings_load_failure("12f11b9d00104127942fb20861b77621"));
    settings.show_recovery(mode, rows, message);
    PreferencesScreen {
        guide: Guide::new(&p),
        settings,
        wizard: false,
        applications: vec![],
        reports: vec![],
        rescanning: None,
        hotkey_status: flowgo_ui::settings::HotkeyStatus::Active,
    }
}

pub(super) fn cases() -> [(Mode, &'static str, Option<Choice>); 9] {
    [
        (Mode::Normal, "normal", None),
        (Mode::Normal, "normal-review", Some(Choice::Point(0))),
        (Mode::Corrupt, "points", None),
        (Mode::Corrupt, "review", Some(Choice::Point(0))),
        (Mode::Corrupt, "basic", Some(Choice::Basic)),
        (Mode::Manual, "manual", None),
        (Mode::Unavailable, "unavailable", None),
        (Mode::Recovered, "repaired", None),
        (Mode::Newer, "newer", None),
    ]
}

pub(super) fn render(dark: bool, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
    for (width, height) in [(1000., 720.), (780., 500.)] {
        for (mode, name, preview) in cases() {
            let mut view = fixture(mode);
            if let Some(choice) = preview {
                assert!(view.settings.preview_recovery(choice));
            }
            let mut ctx = Context::new(palette(dark));
            let mut surface = Offscreen::new(width, height, scale)?;
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut view);
            }
            save(
                &surface,
                &format!("recovery-{name}-{width}-{}", scale * 100.),
            )?;
        }
    }
    Ok(())
}

#[test]
fn protected_sessions_cannot_offer_a_downgrade_or_preview_invalid_points() {
    for mode in [
        Mode::Newer,
        Mode::Manual,
        Mode::Recovered,
        Mode::Normal,
        Mode::Unavailable,
        Mode::Corrupt,
    ] {
        let mut view = fixture(mode);
        let s = &mut view.settings;
        assert_eq!(s.protected_start(), mode != Mode::Normal);
        assert!(!s.preview_recovery(Choice::Point(5)));
        assert_eq!(s.preview_recovery(Choice::Basic), mode == Mode::Corrupt);
        assert_eq!(
            s.preview_recovery(Choice::Point(0)),
            matches!(mode, Mode::Corrupt | Mode::Normal)
        );
        s.close_recovery();
        assert_eq!(s.recovery_choice(), None);
    }
}

#[test]
fn escape_backs_out_of_review_before_the_recovery_list() {
    let mut view = fixture(Mode::Corrupt);
    assert!(view.settings.preview_recovery(Choice::Point(4)));
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(780., 500., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut view);
    }
    for open in [true, false] {
        ctx.input.push_key(cpui::Key::Escape);
        ctx.frame(&mut surface, &mut view);
        ctx.frame(&mut surface, &mut view);
        assert_eq!(view.settings.recovery_choice(), None);
        assert_eq!(view.settings.recovery_open(), open);
    }
}

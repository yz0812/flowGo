use super::*;
use flowgo_core::diagnostics::{
    Code, Event, Level, Module, Stage,
    report::{Entry, Filter, Report},
};

fn snapshot() -> Report {
    let mut report = Report::empty(Filter::default(), 1_799_920_000);
    for i in 0..18 {
        let (module, stage, code) = match i % 5 {
            0 => (Module::Desktop, Stage::Register, Code::HotkeyConflict),
            1 => (Module::Action, Stage::Execute, Code::LaunchFailed),
            2 => (Module::Mcp, Stage::Authorize, Code::AccessDenied),
            3 => (Module::Index, Stage::Scan, Code::IndexFallback),
            _ => (Module::Search, Stage::Query, Code::SearchFailed),
        };
        let mut event = Event::failure(module, stage, code, Some(5));
        if i % 4 == 1 {
            event.level = Level::Warn;
        }
        if i % 4 == 2 {
            event.level = Level::Info;
            event.code = None;
            event.os_error = None;
        }
        let mut entry = Entry::new(event, report.end - i * 73);
        entry.operation = format!("{:08x}aabb4b7c9b0d{:012x}", i + 10000, i);
        report.bytes += serde_json::to_string(&entry).unwrap().len() + 1;
        report.entries.push(entry);
    }
    report.skipped = 2;
    report
}

pub(super) fn fixture(preview: bool) -> PreferencesScreen {
    let p = Preferences::default();
    let mut settings = Settings::for_prefs(&p);
    settings.open_logs();
    settings.receive_logs(Ok(snapshot()));
    if preview {
        assert!(settings.preview_report());
    }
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

pub(super) fn render(dark: bool, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
    for (width, height) in [(1000., 720.), (780., 500.)] {
        let mut overview = fixture(false);
        overview.reports = reports();
        overview.settings.open_overview();
        overview
            .settings
            .update_runtime(flowgo_ui::settings::RuntimeSnapshot {
                memory: Some((71303168, 38510592)),
                cpu: Some(0.8),
                wake: Some(std::time::Duration::from_millis(14)),
                query: Some((std::time::Duration::from_millis(9), 18)),
                app_cache: Some(11_400_008),
                index_cache: Some(7_000_009),
            });
        let mut ctx = Context::new(palette(dark));
        let mut surface = Offscreen::new(width, height, scale)?;
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut overview);
        }
        save(
            &surface,
            &format!("diagnostics-overview-{width}-{}", scale * 100.),
        )?;
        for preview in [false, true] {
            let mut view = fixture(preview);
            let mut ctx = Context::new(palette(dark));
            let mut surface = Offscreen::new(width, height, scale)?;
            for _ in 0..4 {
                ctx.frame(&mut surface, &mut view);
            }
            save(
                &surface,
                &format!("diagnostics-{preview}-{width}-{}", scale * 100.),
            )?;
        }
    }
    Ok(())
}

#[test]
fn log_preview_requires_a_fresh_query_and_explicit_save() {
    let mut view = fixture(true);
    assert!(view.settings.report_to_save().is_none());
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(780., 500., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut view);
    }
    for _ in 0..2 {
        ctx.input.push_key(cpui::Key::Escape);
        ctx.frame(&mut surface, &mut view);
        ctx.frame(&mut surface, &mut view);
        assert!(view.settings.report_to_save().is_none());
    }
    view.settings.receive_logs(Ok(snapshot()));
    assert!(!view.settings.preview_report());
    view.settings.open_logs();
    let mut stale = snapshot();
    stale.filter.operation = "abcd".into();
    view.settings.receive_logs(Ok(stale));
    assert!(!view.settings.preview_report());
    view.settings.open_logs();
    view.settings.receive_logs(Ok(snapshot()));
    assert!(view.settings.preview_report());
    view.settings.logs_cleared(true);
    assert!(!view.settings.preview_report());
}

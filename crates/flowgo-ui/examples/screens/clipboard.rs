use super::*;
use flowgo_core::clipboard::{Content, History};

pub(super) fn results() -> Screens {
    let mut view = Screens::new("clip 评审");
    view.prefs.clipboard.history = true;
    let mut history = History::default();
    history.record(
        Content::Files(vec![r"D:\Example\项目评审记录.md".into()]),
        210,
    );
    history.record(
        Content::Bitmap {
            width: 8,
            height: 8,
            pixels: vec![0; 256].into(),
        },
        260,
    );
    history.record(
        Content::Text("设计评审结论，优先处理输入焦点与窗口缩放。".into()),
        400,
    );
    view.launcher.results = Results {
        source: Some(flowgo_ui::language::tr("本机历史 · 7 天内")),
        items: flowgo_ui::launcher::clip_targets(&history, "", 510),
        ..Default::default()
    };
    view.launcher.query = "clip ".into();
    view
}
pub(super) fn render(dark: bool, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
    let mut home = Screens::new("");
    home.prefs.clipboard.suggestions = true;
    home.launcher.set_clip_suggestion("1700000000".into());
    for (name, mut view) in [("clip-results", results()), ("clip-home", home)] {
        let mut ctx = Context::new(palette(dark));
        let mut surface = Offscreen::new(720., view.launcher.height(&view.prefs) as f32, scale)?;
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut view);
        }
        save(&surface, &format!("{name}-{}", scale * 100.))?;
    }
    for (w, h, confirm) in [(1000., 720., false), (780., 500., true)] {
        let mut p = Preferences::default();
        p.clipboard.history = true;
        p.clipboard.images = true;
        p.clipboard.files = true;
        p.clipboard.excluded = vec![
            r"D:\Example\PersonalNotes.exe".into(),
            r"C:\Example\Sample.exe".into(),
        ];
        let mut prefs = PreferencesScreen {
            guide: Guide::new(&p),
            settings: Settings::for_prefs(&p),
            wizard: false,
            applications: vec![],
            reports: vec![],
            rescanning: None,
            hotkey_status: flowgo_ui::settings::HotkeyStatus::Active,
        };
        prefs.settings.open_clipboard(confirm);
        let mut ctx = Context::new(palette(dark));
        let mut surface = Offscreen::new(w, h, scale)?;
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut prefs);
        }
        save(&surface, &format!("clip-settings-{w}-{}", scale * 100.))?;
    }
    Ok(())
}

#[test]
fn history_copy_never_executes_and_hidden_content_is_not_restored() {
    let mut view = results();
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(720., 360., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut view);
    }
    assert!(view.intent.is_none());
    ctx.input.push_key(cpui::Key::Enter);
    ctx.frame(&mut surface, &mut view);
    assert_eq!(
        view.intent,
        Some(Intent::Act(flowgo_ui::launcher::Action::Open, 0))
    );
    view.launcher.suspend(Instant::now(), true);
    assert!(view.launcher.query.is_empty() && view.launcher.results.items.is_empty());
    view.launcher.set_clip_suggestion("验证码 123456".into());
    assert!(!view.launcher.has_clip_suggestion());
    view.launcher.set_clip_suggestion("1700000000".into());
    assert!(view.launcher.has_clip_suggestion());
    view.launcher.suspend(Instant::now(), true);
    assert!(!view.launcher.has_clip_suggestion());
}

#[test]
fn revoking_clipboard_access_drops_an_open_suggestion_tool() {
    let mut view = Screens::new("");
    view.prefs.clipboard.suggestions = true;
    let normal = view.launcher.height(&view.prefs);
    view.launcher.set_clip_suggestion("1700000000".into());
    view.launcher.open_clip_suggestion();
    assert_ne!(view.launcher.height(&view.prefs), normal);
    view.launcher.revoke_clip_suggestion();
    assert_eq!(view.launcher.height(&view.prefs), normal);
    assert!(!view.launcher.has_clip_suggestion());
}

#[test]
fn paste_shortcut_dispatches_only_a_guarded_target_request() {
    let mut app = results();
    let mut ctx = Context::new(palette(false));
    let mut surface = Offscreen::new(720., 340., 1.).unwrap();
    for _ in 0..4 {
        ctx.frame(&mut surface, &mut app);
    }
    ctx.input.push_shortcut(Shortcut::command('v').shift());
    ctx.input.text.push_str("ignored clipboard text");
    ctx.frame(&mut surface, &mut app);
    assert_eq!(
        app.intent,
        Some(Intent::Clip(flowgo_ui::launcher::ClipAction::Paste(0)))
    );
    assert_eq!(app.launcher.query, "clip ");
}

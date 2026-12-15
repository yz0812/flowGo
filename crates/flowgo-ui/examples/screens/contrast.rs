//! Synthetic accessibility palettes never change the host desktop.
use super::*;
use flowgo_core::recovery::Mode;
use flowgo_platform::windows::{SystemColors, VisualSettings};

pub(super) fn theme(dark: bool) -> cpui::Theme {
    let contrast = if dark {
        SystemColors {
            background: 0,
            text: 0xffffff,
            highlight: 0x00ffff,
            selected_text: 0,
            link: 0xffff00,
        }
    } else {
        SystemColors {
            background: 0xffffff,
            text: 0,
            highlight: 0x000080,
            selected_text: 0xffffff,
            link: 0x0000ff,
        }
    };
    flowgo_ui::themes(VisualSettings {
        contrast: Some(contrast),
        reduce_motion: true,
        accent: None,
    })[0]
}
pub(super) fn files() -> FilesScreen {
    let (root, items) = file_sample();
    let mut screen = FilesScreen {
        browser: Default::default(),
        prefs: Default::default(),
        view: Default::default(),
    };
    screen.prefs.files.enabled = true;
    screen.prefs.files.roots.push(root.clone());
    screen.browser.request.input = "ext:rs;toml".into();
    screen.view.coverage.push(flowgo_files::Coverage {
        entries: std::sync::Arc::new(
            items
                .iter()
                .map(|h| {
                    (
                        h.path.strip_prefix(&root.path).unwrap().to_owned(),
                        h.entry.clone(),
                    )
                })
                .collect(),
        ),
        root,
        phase: flowgo_files::Phase::Ready,
        watching: true,
        verified: true,
        updated: 1,
        visited: items.len(),
    });
    screen.browser.accept(Ok(flowgo_files::query::Page {
        total: items.len(),
        items,
        partial: false,
        elapsed_ms: 4,
        revision: 2,
    }));
    screen.browser.selected = Some(1);
    screen
}
fn snapshot(
    dark: bool,
    scale: f32,
    name: &str,
    size: (f32, f32),
    app: &mut impl App,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut ctx = Context::new(theme(dark));
    let mut surface = Offscreen::new(size.0, size.1, scale)?;
    for _ in 0..4 {
        ctx.frame(&mut surface, app);
    }
    match name {
        "launcher" => ctx.input.pointer = Some((356., 210.)),
        "files" => ctx.input.pointer = Some((290., 248.)),
        "recovery" => {
            for _ in 0..13 {
                ctx.input.push_key(cpui::Key::Tab);
                ctx.frame(&mut surface, app);
            }
        }
        _ => (),
    }
    for _ in 0..3 {
        ctx.frame(&mut surface, app);
    }
    let mode = if dark { "dark" } else { "light" };
    save(
        &surface,
        &format!("contrast-{name}-{mode}-{}", scale * 100.),
    )?;
    Ok(())
}

pub(super) fn render() -> Result<(), Box<dyn std::error::Error>> {
    for dark in [false, true] {
        for scale in [1., 1.25, 1.5, 2.] {
            let mut launcher = Screens::new("记");
            let height = launcher.launcher.height(&launcher.prefs) as f32;
            snapshot(dark, scale, "launcher", (720., height), &mut launcher)?;
            snapshot(dark, scale, "home", (720., 478.), &mut Screens::new(""))?;
            snapshot(
                dark,
                scale,
                "recovery",
                (1000., 720.),
                &mut recovery::fixture(Mode::Corrupt),
            )?;
            snapshot(
                dark,
                scale,
                "narrow",
                (780., 500.),
                &mut recovery::fixture(Mode::Newer),
            )?;
            snapshot(dark, scale, "files", (1120., 720.), &mut files())?;
        }
    }
    Ok(())
}

#[test]
fn keyboard_selection_keeps_a_visible_system_highlight_after_mouse_hover() {
    for dark in [false, true] {
        let mut app = Screens::new("记");
        let mut ctx = Context::new(theme(dark));
        let mut surface = Offscreen::new(720., 420., 1.).unwrap();
        ctx.input.pointer = Some((356., 210.));
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut app);
        }
        ctx.input.push_key(cpui::Key::Down);
        for _ in 0..3 {
            ctx.frame(&mut surface, &mut app);
        }
        let color = if dark { 0x00ffff } else { 0x000080 };
        let pixels = surface.snapshot();
        let filled = pixels
            .pixels
            .iter()
            .filter(|pixel| **pixel & 0xffffff == color)
            .count();
        assert!(
            filled > 12000,
            "selected row not painted, found {filled} pixels"
        );
        let ring = if dark { 0xffff00 } else { 0x0000ff };
        let focused = pixels
            .pixels
            .iter()
            .filter(|pixel| **pixel & 0xffffff == ring)
            .count();
        assert!(
            focused > 300,
            "missing focus border, found {focused} pixels"
        );
        assert!(app.intent.is_none());
    }
}

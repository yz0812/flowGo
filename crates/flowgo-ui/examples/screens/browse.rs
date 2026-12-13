use super::*;
use flowgo_core::index::{Folder, Request};
use flowgo_ui::browse::Location;

fn samples() -> (Screens, FilesScreen) {
    let mut files = preview::files(true);
    let root = &mut files.prefs.files.roots[0];
    root.alias = "项目甲".into();
    root.identity = "dir:sample".into();
    let loc = Location {
        parents: vec![],
        root: root.clone(),
        folder: Folder {
            relative: r"项目资料\设计".into(),
            identity: "dir:design".into(),
        },
        offset: 0,
        total: 5,
    };
    let names = [
        "界面规范",
        "图标切图",
        "启动器线框稿.fig",
        "配色与字体说明.md",
        "设计评审记录.txt",
    ];
    let page = files.browser.result.as_mut().unwrap().as_mut().unwrap();
    for (i, hit) in page.items.iter_mut().enumerate() {
        hit.path = root.path.join(&loc.folder.relative).join(names[i]);
        hit.root = root.identity.clone();
        hit.entry.directory = i < 2;
    }
    let mut app = Screens::new("");
    app.launcher.results = Results {
        items: page.items.iter().map(|h| h.as_target()).collect(),
        ..Default::default()
    };
    files.browser.request = loc.request("").bookmark();
    files.prefs.saved_searches = vec![
        files.browser.request.clone(),
        Request {
            input: "项目 ext:md".into(),
            ..Default::default()
        },
    ];
    app.launcher.location = Some(loc);
    app.prefs = files.prefs.clone();
    (app, files)
}
pub(super) fn render(dark: bool, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
    let (mut app, mut files) = samples();
    for (name, w, h) in [
        ("browse-quick", 720., 498.),
        ("browse-full", 1140., 720.),
        ("browse-narrow", 820., 490.),
    ] {
        let mut ctx = Context::new(palette(dark));
        let mut surface = Offscreen::new(w, h, scale)?;
        for _ in 0..4 {
            if name == "browse-quick" {
                ctx.frame(&mut surface, &mut app);
            } else {
                ctx.frame(&mut surface, &mut files);
            }
        }
        save(&surface, &format!("{name}-{}", scale * 100.))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::Key;
    use flowgo_ui::browse::Navigation;

    #[test]
    fn folder_search_never_becomes_a_global_command_and_escape_goes_up() {
        let (mut app, files) = samples();
        let mut ctx = Context::new(palette(false));
        let mut surface = Offscreen::new(720., 498., 1.).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut app);
        }
        ctx.input.push_shortcut(Shortcut::new(Key::Right).alt());
        ctx.frame(&mut surface, &mut app);
        assert_eq!(
            app.intent.take(),
            Some(Intent::Navigate(Navigation::Enter(0)))
        );
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut surface, &mut app);
        assert_eq!(
            app.intent.take(),
            Some(Intent::Act(flowgo_actions::Action::Open, 0))
        );
        ctx.input.push_shortcut(Shortcut::command('f'));
        ctx.frame(&mut surface, &mut app);
        assert_eq!(app.intent.take(), Some(Intent::Files));
        assert_eq!(
            app.launcher
                .location
                .as_ref()
                .unwrap()
                .request("")
                .bookmark(),
            files.browser.request
        );
        app.launcher.query = "gh rust".into();
        assert_eq!(app.launcher.effective_query(), "es gh rust");
        assert!(app.launcher.parameter_input(&app.prefs).is_none());
        ctx.input.push_key(Key::Escape);
        ctx.frame(&mut surface, &mut app);
        assert_eq!(app.intent.take(), Some(Intent::Navigate(Navigation::Up)));
        app.launcher.suspend(Instant::now(), true);
        assert!(app.launcher.query.is_empty() && app.launcher.location.is_none());
    }
}

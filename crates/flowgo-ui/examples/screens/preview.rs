use super::*;
use flowgo_files::{
    Child, DirectoryPreview, Entry, Preview, Thumbnail,
    query::{Hit, Page},
};
use flowgo_ui::preview::Subject;
use std::time::{Duration, UNIX_EPOCH};

fn hit(name: &str) -> Hit {
    Hit {
        path: PathBuf::from(r"D:\Work\演示项目").join(name),
        root: "demo".into(),
        entry: Entry {
            number: None,
            directory: name == "项目资料",
            attributes: 0,
            modified: Some(UNIX_EPOCH + Duration::from_secs(1797066000)),
            created: Some(UNIX_EPOCH + Duration::from_secs(1794060000)),
            size: if name.ends_with(".png") {
                1_468_006
            } else {
                4301
            },
        },
    }
}

fn image() -> Preview {
    let mut rgba = Vec::new();
    for y in 0..270 {
        for x in 0..480 {
            let dx = x - 354;
            let dy = y - 86;
            let d2: i32 = dx * dx + dy * dy;
            let pixel = if y > 194 + (x - 255) * (x - 255) / 680 {
                [62, 115, 78, 255]
            } else if y > 156 + (x - 340) * (x - 340) / 540 {
                [142, 181, 146, 255]
            } else if y > 130 + (x - 178) * (x - 178) / 388 {
                [189, 211, 188, 255]
            } else if d2 < 1650 {
                [255, (222 - dy / 2) as u8, 142, 255]
            } else {
                [255, (234 - y / 10) as u8, (202 - y / 4) as u8, 255]
            };
            rgba.extend(pixel);
        }
    }
    Preview::Image(Thumbnail {
        original: (1920, 1080),
        width: 480,
        height: 270,
        rgba: rgba.into(),
    })
}

pub(super) fn files(narrow: bool) -> FilesScreen {
    let names = if narrow {
        [
            "项目资料",
            "项目资料说明.txt",
            "项目资料清单.xlsx",
            "项目资料归档.zip",
            "项目资料备份.txt",
        ]
    } else {
        [
            "晨光.png",
            "晨光_深色版.png",
            "晨光主图素材.txt",
            "晨光配色说明.md",
            "晨光稿件.docx",
        ]
    };
    let mut view = FilesScreen {
        browser: Default::default(),
        prefs: Default::default(),
        view: Default::default(),
    };
    let root = flowgo_core::index::Root {
        path: r"D:\Work\演示项目".into(),
        identity: "demo".into(),
        alias: "demo".into(),
    };
    view.prefs.files.enabled = true;
    view.prefs.files.roots.push(root.clone());
    let items: Vec<_> = names.into_iter().map(hit).collect();
    view.view.coverage.push(flowgo_files::Coverage {
        root,
        phase: flowgo_files::Phase::Ready,
        verified: true,
        watching: true,
        updated: 1,
        visited: items.len(),
        entries: std::sync::Arc::new(
            items
                .iter()
                .map(|h| (PathBuf::from(h.name()), h.entry))
                .collect(),
        ),
    });
    view.browser.request.input = if narrow { "项目资料" } else { "晨光" }.into();
    view.browser.accept(Ok(Page {
        total: items.len(),
        items,
        ..Default::default()
    }));
    view
}

pub(super) fn inline_preview() -> FilesScreen {
    let mut view = files(true);
    let source = Subject::File(view.browser.hit(0).unwrap().clone());
    view.browser.preview.toggle();
    view.browser.preview.begin(source.clone());
    let listing = DirectoryPreview {
        children: [
            "01_需求文档",
            "02_原型素材",
            "项目资料清单.xlsx",
            "项目资料说明.txt",
        ]
        .into_iter()
        .enumerate()
        .map(|(i, name)| Child {
            name: name.into(),
            size: (i >= 2).then_some(if i == 2 { 43008 } else { 6554 }),
        })
        .collect(),
        directories: 4,
        files: 10,
        bytes: 134_637_158,
        partial: false,
    };
    view.browser
        .preview
        .accept(&source, Ok(Preview::Directory(listing)));
    view
}

pub(super) fn render(dark: bool, scale: f32) -> Result<(), Box<dyn std::error::Error>> {
    for (name, w, h, inline) in [
        ("preview-file", 1140., 720., false),
        ("preview-folder", 840., 560., true),
    ] {
        let mut view = files(inline);
        let mut ctx = Context::new(palette(dark));
        let mut surface = Offscreen::new(w, h, scale)?;
        let source = Subject::File(view.browser.hit(0).unwrap().clone());
        view.browser.preview.toggle();
        view.browser.preview.begin(source.clone());
        let listing = DirectoryPreview {
            children: [
                "01_需求文档",
                "02_原型素材",
                "项目资料清单.xlsx",
                "项目资料说明.txt",
            ]
            .into_iter()
            .enumerate()
            .map(|(i, name)| Child {
                name: name.into(),
                size: (i >= 2).then_some(if i == 2 { 43008 } else { 6554 }),
            })
            .collect(),
            directories: 4,
            files: 10,
            bytes: 134_637_158,
            partial: false,
        };
        view.browser.preview.accept(
            &source,
            Ok(if inline {
                Preview::Directory(listing)
            } else {
                image()
            }),
        );
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut view);
        }
        if !inline {
            let painted = surface
                .snapshot()
                .pixels
                .iter()
                .filter(|&&px| px & 0x00ff_ffff == 0x003e_734e)
                .count();
            assert!(
                painted > 1500,
                "thumbnail must be visible at {scale}x: {painted} pixels"
            );
        }
        save(&surface, &format!("{name}-{}", scale * 100.))?;
    }
    for (name, w, h, inline) in [
        ("preview-app", 1040., 442., false),
        ("preview-inline", 720., 540., true),
    ] {
        let mut ctx = Context::new(palette(dark));
        let mut surface = Offscreen::new(w, h, scale)?;
        let mut view = Screens::new(if inline { "f 项目" } else { "term" });
        let selected = hit("项目说明.txt");
        if inline {
            view.launcher.results.items = vec![
                selected.as_target(),
                hit("项目里程碑记录.md").as_target(),
                hit("项目配置模板.json").as_target(),
            ];
        } else {
            let mut app = applications().remove(0);
            app.metadata.company = "SynthLab Studio".into();
            app.program = r"C:\Program Files\SynthTerm\2.4.1\SynthTerm.exe".into();
            app.sources[0].kind = flowgo_core::applications::SourceKind::Shortcuts;
            app.target.destination = D::Program(app.program.clone());
            app.arguments.clear();
            profile_fixture(&mut view.prefs, &app);
            view.launcher.results.items = vec![
                app.launch_target(&view.prefs),
                hit("项目资料").as_target(),
                hit("晨光.png").as_target(),
                hit("终端基础配置说明.txt").as_target(),
                Target::new("set", "应用管理 · 启动配置", G::Settings, D::Settings, ""),
            ];
            view.apps.push(app);
        }
        view.launcher.preview.toggle();
        if inline {
            let source = Subject::File(selected);
            view.launcher.preview.begin(source.clone());
            view.launcher.preview.accept(&source,Ok(Preview::Text{value:"项目名称    本地工作区说明\n\n1. 当前目录包含项目开发文档与演示记录。\n2. 快捷搜索支持通过扩展名过滤文件。\n3. Ctrl+Space 可以打开或收起预览。\n4. 预览只读取文件的起始片段。".into(),encoding:"UTF-8"}));
        }
        for _ in 0..4 {
            ctx.frame(&mut surface, &mut view);
        }
        save(&surface, &format!("{name}-{}", scale * 100.))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpui::Key;

    #[test]
    fn preview_is_opt_in_and_esc_pops_the_menu_before_the_preview() {
        let mut view = Screens::new("记");
        let mut ctx = Context::new(palette(false));
        let mut surface = Offscreen::new(1040., 442., 1.).unwrap();
        for _ in 0..3 {
            ctx.frame(&mut surface, &mut view);
        }
        let key = Shortcut::command(Key::Space);
        ctx.input.preedit = "ji".into();
        ctx.input.shortcuts.push(key);
        ctx.frame(&mut surface, &mut view);
        assert!(!view.launcher.preview.open);
        ctx.input.preedit.clear();
        ctx.frame(&mut surface, &mut view);
        ctx.input.shortcuts.push(key);
        ctx.frame(&mut surface, &mut view);
        assert!(view.launcher.preview.open);
        let mut prefs = view.prefs.clone();
        for width in [480, flowgo_ui::WIDTH, 640, 960] {
            prefs.layout.width = width;
            let expanded = width + flowgo_ui::PREVIEW_WIDTH;
            assert_eq!(view.launcher.width(&prefs, expanded as f32 - 1.), width);
            assert_eq!(view.launcher.width(&prefs, expanded as f32), expanded);
        }
        ctx.input.shortcuts.push(Shortcut::command('k'));
        ctx.frame(&mut surface, &mut view);
        assert!(view.launcher.menu_open());
        ctx.input.push_key(Key::Escape);
        ctx.frame(&mut surface, &mut view);
        assert!(!view.launcher.menu_open() && view.launcher.preview.open);
        ctx.input.push_key(Key::Escape);
        ctx.frame(&mut surface, &mut view);
        assert!(!view.launcher.preview.open);
        assert_eq!(view.launcher.query, "记");
        assert_eq!(view.intent, None);
        view.prefs.shortcut = flowgo_core::Shortcut::CtrlSpace;
        ctx.input.shortcuts.push(key.shift());
        ctx.frame(&mut surface, &mut view);
        assert!(view.launcher.preview.open);
        view.launcher.suspend(Instant::now(), false);
        assert!(!view.launcher.preview.open);
    }

    #[test]
    fn file_preview_rejects_late_answers_and_clears_on_escape() {
        let mut view = files(true);
        let mut ctx = Context::new(palette(false));
        let mut surface = Offscreen::new(820., 490., 1.).unwrap();
        for _ in 0..3 {
            ctx.frame(&mut surface, &mut view);
        }
        assert!(!view.browser.preview.open);
        ctx.input.shortcuts.push(Shortcut::command(Key::Space));
        ctx.frame(&mut surface, &mut view);
        let first = Subject::File(view.browser.hit(0).unwrap().clone());
        let next = Subject::File(view.browser.hit(1).unwrap().clone());
        let pane = &mut view.browser.preview;
        assert!(pane.open);
        pane.begin(first.clone());
        pane.begin(next.clone());
        assert!(!pane.accept(&first, Ok(Preview::Properties)));
        assert!(pane.accept(&next, Ok(Preview::Properties)));
        ctx.input.push_key(Key::Escape);
        ctx.frame(&mut surface, &mut view);
        assert!(!view.browser.preview.open);
        assert!(view.browser.preview.source().is_none());
        assert!(!view.browser.preview.accept(&next, Ok(Preview::Properties)));
    }
}

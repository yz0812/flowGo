//! A preview lives only as long as its visible selection. The app owns I/O.
use crate::files::{bytes, stamp};
use crate::language::{self, tr};
use cpui::{Bitmap, Key, Shortcut, Ui};
use flowgo_core::{Destination, Preferences, Target, applications::Application, index::Root};
use flowgo_files::{DirectoryPreview, Preview, query::Hit};
use std::{io, path::Path};

#[derive(Clone, PartialEq, Eq)]
pub enum Subject {
    File(Hit),
    Root(Root),
}

impl Subject {
    pub fn path(&self) -> &Path {
        match self {
            Self::File(hit) => &hit.path,
            Self::Root(root) => &root.path,
        }
    }
}

enum Body {
    Text(String, &'static str),
    Image(Bitmap, (u32, u32)),
    Directory(DirectoryPreview),
    Properties,
    Error(&'static str),
}

#[derive(Default)]
pub struct Pane {
    pub open: bool,
    source: Option<Subject>,
    body: Option<Body>,
}

pub(crate) fn hotkey(p: &Preferences) -> &'static str {
    if p.launcher_hotkey() == flowgo_core::Shortcut::CtrlSpace.chord() {
        "Ctrl+Shift+Space"
    } else {
        "Ctrl+Space"
    }
}

pub(crate) fn pressed(ui: &mut Ui<'_>, p: &Preferences) -> bool {
    let key = Shortcut::command(Key::Space);
    ui.shortcut_pressed(
        if p.launcher_hotkey() == flowgo_core::Shortcut::CtrlSpace.chord() {
            key.shift()
        } else {
            key
        },
    )
}

impl Pane {
    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.clear();
    }
    pub fn clear(&mut self) {
        self.source = None;
        self.body = None;
    }
    pub fn source(&self) -> Option<&Subject> {
        self.source.as_ref()
    }
    pub fn begin(&mut self, subject: Subject) {
        self.source = Some(subject);
        self.body = None;
    }
    pub fn accept(&mut self, source: &Subject, value: Result<Preview, io::ErrorKind>) -> bool {
        if !self.open || self.source.as_ref() != Some(source) {
            return false;
        }
        self.body = Some(match value {
            Ok(Preview::Text { value, encoding }) => Body::Text(value, encoding),
            Ok(Preview::Image(data)) => Bitmap::from_rgba(data.width, data.height, data.rgba)
                .map_or(Body::Properties, |bitmap| {
                    Body::Image(bitmap, data.original)
                }),
            Ok(Preview::Directory(items)) => Body::Directory(items),
            Ok(Preview::Properties) => Body::Properties,
            Err(io::ErrorKind::TimedOut) => Body::Error("读取超时，已停止预览。"),
            Err(io::ErrorKind::PermissionDenied) => Body::Error("当前无权预览或文件身份已变化。"),
            Err(_) => Body::Error("无法读取，文件或目录可能已变化。"),
        });
        true
    }

    pub(crate) fn content(&mut self, ui: &mut Ui<'_>, path: &Path, width: f32, inline: bool) {
        let t = ui.theme();
        let current = self.source.as_ref().is_some_and(|s| s.path() == path);
        match self.body.as_ref().filter(|_| current) {
            None => {
                ui.text(tr("正在读取本地预览…")).muted().text_size(13);
            }
            Some(Body::Properties) => {
                ui.text(tr("仅显示属性 · 未提供内容预览"))
                    .muted()
                    .w_fill()
                    .text_size(12);
            }
            Some(Body::Error(message)) => {
                ui.text(tr(message))
                    .text_color(t.danger)
                    .w_fill()
                    .text_size(13);
                if ui.button(tr("刷新预览")).outline().small().clicked() {
                    self.clear();
                }
            }
            Some(Body::Text(value, encoding)) => {
                ui.text(language::plain_text(encoding))
                    .font_semibold()
                    .text_size(12)
                    .muted();
                ui.column()
                    .w_fill()
                    .p(10)
                    .rounded(8)
                    .bg(t.muted)
                    .children(|ui| {
                        let ext = path
                            .extension()
                            .and_then(|s| s.to_str())
                            .unwrap_or_default()
                            .to_ascii_lowercase();
                        if !value.is_empty()
                            && matches!(
                                ext.as_str(),
                                "md" | "rs" | "ts" | "js" | "py" | "go" | "json" | "cpp" | "java"
                            )
                        {
                            for line in value.lines().take(if inline { 10 } else { 80 }) {
                                let s = line.trim_start();
                                let label = ui.text(line).mono().text_size(12).w_fill();
                                if ext == "md" && s.starts_with('#') {
                                    label.font_semibold().text_color(crate::accent_text(t));
                                } else if s.starts_with("//") || s.starts_with('#') {
                                    label.muted();
                                } else if [
                                    "fn ",
                                    "pub ",
                                    "const ",
                                    "def ",
                                    "class ",
                                    "function ",
                                    "import ",
                                    "use ",
                                    "let ",
                                ]
                                .iter()
                                .any(|p| s.starts_with(p))
                                {
                                    label.text_color(crate::accent_text(t));
                                }
                            }
                            return;
                        }
                        ui.text(if value.is_empty() {
                            tr("空文件")
                        } else {
                            value
                        })
                        .mono()
                        .text_size(12)
                        .w_fill();
                    });
            }
            Some(Body::Image(bitmap, (w, h))) => {
                let (x, y) = bitmap.size();
                let max_h = if inline { 116. } else { 230. };
                let factor = (width / x as f32).min(max_h / y as f32).min(1.);
                let height = (y as f32 * factor).max(1.);
                ui.column()
                    .w_fill()
                    .h(height)
                    .rounded(8)
                    .overflow_hidden()
                    .bg(t.muted)
                    .center()
                    .children(|ui| {
                        ui.image(bitmap)
                            .size((x as f32 * factor).max(1.), height)
                            .alt(tr("本地图片缩略图"));
                    });
                ui.text(language::pixels(*w, *h))
                    .mono()
                    .text_size(12)
                    .muted();
            }
            Some(Body::Directory(items)) => {
                ui.text(language::preview_stats(
                    items.directories,
                    items.files,
                    if items.partial {
                        tr(" · 统计不完整")
                    } else {
                        ""
                    },
                ))
                .w_fill()
                .font_semibold()
                .text_size(12);
                if items.children.is_empty() {
                    ui.text(tr("暂无可预览的一级子项")).muted().text_size(12);
                }
                for child in &items.children {
                    ui.row()
                        .w_fill()
                        .h(26)
                        .px(8)
                        .gap(6)
                        .items_center()
                        .rounded(6)
                        .bg(t.muted)
                        .children(|ui| {
                            ui.text(&child.name)
                                .text_size(12)
                                .w_fill()
                                .truncate()
                                .tooltip(&child.name);
                            ui.text(child.size.map_or_else(|| tr("文件夹").into(), bytes))
                                .mono()
                                .text_size(12)
                                .muted();
                        });
                }
                ui.text(language::total_bytes(&bytes(items.bytes)))
                    .text_size(12)
                    .muted();
            }
        }
    }

    pub(crate) fn metadata(ui: &mut Ui<'_>, hit: &Hit) {
        let muted = ui.theme().muted;
        ui.column()
            .w_fill()
            .p(10)
            .gap(5)
            .rounded(8)
            .bg(muted)
            .children(|ui| {
                if !hit.entry.directory {
                    field(ui, tr("文件大小"), &bytes(hit.entry.size));
                }
                field(ui, tr("修改时间"), &stamp(hit.entry.modified));
                field(ui, tr("创建时间"), &stamp(hit.entry.created));
            });
    }

    pub(crate) fn launcher(
        &mut self,
        ui: &mut Ui<'_>,
        item: Option<&Target>,
        p: &Preferences,
        apps: &[Application],
        inline: bool,
    ) {
        let t = ui.theme();
        ui.row()
            .w_fill()
            .h(if inline { 36 } else { 44 })
            .px(14)
            .gap(9)
            .items_center()
            .bg(t.muted)
            .children(|ui| {
                ui.text(tr("预览")).font_semibold().text_size(14);
                if inline && let Some(item) = item {
                    ui.text(&item.title)
                        .text_size(13)
                        .font_semibold()
                        .truncate();
                    if let Some(path) = item.destination.path() {
                        ui.text(path.display())
                            .mono()
                            .text_size(12)
                            .muted()
                            .w_fill()
                            .truncate()
                            .tooltip(path.display());
                    } else {
                        ui.spacer();
                    }
                } else {
                    ui.spacer();
                }
                if ui
                    .button("×")
                    .ghost()
                    .small()
                    .aria_label(tr("关闭预览"))
                    .clicked()
                {
                    self.toggle();
                }
            });
        ui.scroll().fill().children(|ui| {
            ui.column().w_fill().p(14).gap(11).children(|ui| {
                let Some(item) = item else {
                    ui.text(tr("请选择要预览的项目")).text_size(13).muted();
                    return;
                };
                if matches!(
                    item.destination,
                    Destination::Program(_) | Destination::Link(_) | Destination::Packaged(_)
                ) {
                    application(ui, item, p, apps);
                    return;
                }
                if !inline {
                    ui.text(&item.title)
                        .font_semibold()
                        .text_size(14)
                        .line_clamp(2)
                        .w_fill();
                    if let Some(path) = item.destination.path() {
                        ui.text(path.display())
                            .mono()
                            .w_fill()
                            .line_clamp(3)
                            .text_size(12)
                            .muted()
                            .tooltip(path.display());
                    }
                }
                if let Some(path) = item.destination.path()
                    && self.source().is_some_and(|s| s.path() == path)
                {
                    self.content(ui, path, if inline { 600. } else { 288. }, inline);
                    if let Some(Subject::File(hit)) = self.source()
                        && hit.path == path
                    {
                        Self::metadata(ui, hit);
                    }
                } else {
                    ui.text(language::properties_only(tr(item.destination.label())))
                        .muted()
                        .text_size(13);
                }
            });
        });
        if !inline {
            ui.row()
                .w_fill()
                .h(40)
                .px(14)
                .items_center()
                .bg(t.muted)
                .children(|ui| {
                    ui.text(tr("本地只读预览")).text_size(12).muted();
                    ui.spacer();
                    ui.text(hotkey(p)).mono().text_size(12);
                });
        }
    }
}

fn field(ui: &mut Ui<'_>, label: &str, value: &str) {
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        ui.text(label).text_size(12).muted();
        ui.spacer();
        ui.text(value)
            .text_size(12)
            .mono()
            .truncate()
            .tooltip(value);
    });
}

fn application(ui: &mut Ui<'_>, item: &Target, p: &Preferences, apps: &[Application]) {
    let muted = ui.theme().muted;
    let id = p
        .launch_profiles
        .get(&item.id)
        .map_or(&item.id, |v| &v.application);
    let app = apps.iter().find(|a| a.target.id == *id);
    ui.row().w_fill().gap(12).items_center().children(|ui| {
        crate::native_icons::application(
            ui,
            Some(&app.map_or(item, |a| &a.target).destination),
            42,
        );
        ui.column().w_fill().gap(3).children(|ui| {
            ui.text(&item.title)
                .font_semibold()
                .text_size(14)
                .line_clamp(2)
                .w_fill();
            if let Some(company) = app.map(|a| &a.metadata.company).filter(|v| !v.is_empty()) {
                ui.text(company).text_size(12).muted().truncate().w_fill();
            }
        });
    });
    ui.column()
        .p(12)
        .gap(8)
        .w_fill()
        .rounded(9)
        .bg(muted)
        .children(|ui| {
            ui.text(tr("应用信息")).text_size(12).font_semibold();
            if let Some(app) = app {
                if !app.metadata.version.is_empty() {
                    field(ui, tr("版本"), &app.metadata.version);
                }
                if let Some(source) = app.sources.iter().find(|s| app.accepts_source(s, p)) {
                    field(ui, tr("来源"), tr(source.kind.label()));
                }
            }
            field(
                ui,
                tr("启动配置"),
                &language::profiles(p.profiles_for(id).count()),
            );
        });
    let program = app
        .map(|a| a.program.as_path())
        .filter(|path| path.is_absolute())
        .or_else(|| item.destination.path());
    if let Some(path) = program {
        ui.column()
            .p(12)
            .gap(6)
            .w_fill()
            .rounded(9)
            .bg(muted)
            .children(|ui| {
                ui.text(tr("本机应用路径")).text_size(12).font_semibold();
                ui.text(path.display())
                    .mono()
                    .text_size(12)
                    .w_fill()
                    .tooltip(path.display());
            });
    }
}

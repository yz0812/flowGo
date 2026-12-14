//! Scoped launcher results share keyboard navigation with the ordinary list.
use super::{Color, Destination, Icon, Response, Results, Target, Ui};
use crate::language::{self, tr};
use flowgo_core::index::Root;

#[derive(Clone)]
pub enum Directory {
    Open(Root),
    Search(Root),
    Unavailable(String),
}
impl Results {
    pub fn directory_error(message: String) -> Self {
        Self {
            directory: Some(Directory::Unavailable(message)),
            ..Default::default()
        }
    }
}

fn tag(ui: &mut Ui<'_>, label: &str) {
    let t = ui.theme();
    ui.row()
        .bg(t.secondary)
        .px(7)
        .py(2)
        .rounded(5)
        .children(|ui| {
            ui.text(label)
                .text_size(11)
                .font_semibold()
                .text_color(t.accent)
                .truncate();
        });
}

impl Directory {
    pub(super) fn hint(&self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let (chip, text) = match self {
            Self::Unavailable(_) => return,
            Self::Open(root) => (
                format!("@{}", root.alias),
                tr("回车打开目录，输入空格和关键词可在此目录内搜索。").to_owned(),
            ),
            Self::Search(root) => (
                tr("限定范围").into(),
                language::folder_scope(&root.alias, &root.path.display().to_string()),
            ),
        };
        ui.row()
            .w_fill()
            .h(34)
            .bg(t.muted)
            .px(16)
            .items_center()
            .gap(9)
            .children(|ui| {
                tag(ui, &chip);
                ui.text(&text)
                    .w_fill()
                    .truncate()
                    .text_size(12)
                    .tooltip(&text);
            });
    }

    pub(super) fn row(&self, ui: &mut Ui<'_>, item: &Target, active: bool) -> Response {
        let t = crate::contrast::selected(ui.theme(), active);
        let path = item.destination.path();
        let folder = matches!(&item.destination, Destination::Folder(_));
        let open = matches!(self, Self::Open(_));
        let ext = path
            .and_then(|p| p.extension())
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_uppercase();
        let (abbr, kind, color) = match ext.as_str() {
            _ if folder => ("DIR", tr("文件夹").into(), 0xa4530c),
            "DOCX" | "DOC" => ("DOC", tr("Word 文档").into(), 0x28579a),
            "PDF" => ("PDF", tr("PDF 文档").into(), 0xb62718),
            "" => ("", tr("文件").into(), 0x36675a),
            _ => (ext.as_str(), language::extension(&ext), 0x36675a),
        };
        ui.row()
            .h(52)
            .w_fill()
            .rounded(10)
            .items_center()
            .px(12)
            .gap(11)
            .when(active, |r| r.bg(t.secondary).border(1, t.accent))
            .when(!active, |r| r.hover(|s| s.bg(t.muted)))
            .when(!active && crate::contrast::active(t), |r| {
                r.hover(|s| s.border(1, t.border))
            })
            .children_with_response(|ui| {
                ui.with_theme(t, |ui| {
                    ui.column()
                        .size(30, 30)
                        .rounded(8)
                        .center()
                        .bg(if open || crate::contrast::active(t) {
                            t.accent
                        } else {
                            Color::hex(color)
                        })
                        .children(|ui| {
                            if open {
                                ui.icon(Icon::Folder)
                                    .size(17)
                                    .text_color(t.accent_foreground);
                            } else if abbr.is_empty() {
                                ui.icon(Icon::FileText).size(16).text_color(
                                    if crate::contrast::active(t) {
                                        t.accent_foreground
                                    } else {
                                        Color::hex(0xffffff)
                                    },
                                );
                            } else {
                                ui.text(abbr.chars().take(3).collect::<String>())
                                    .text_size(11)
                                    .font_bold()
                                    .text_color(if crate::contrast::active(t) {
                                        t.accent_foreground
                                    } else {
                                        Color::hex(0xffffff)
                                    });
                            }
                        });
                    ui.column().w_fill().gap(2).children(|ui| {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text(&item.title)
                                .font_semibold()
                                .text_size(14)
                                .truncate()
                                .tooltip(&item.title);
                            if let Self::Open(root) = self {
                                tag(ui, &format!("@{}", root.alias));
                            }
                        });
                        if let Some(dir) = if open {
                            path
                        } else {
                            path.and_then(|p| p.parent())
                        } {
                            ui.text(dir.display())
                                .text_size(12)
                                .muted()
                                .w_fill()
                                .truncate()
                                .tooltip(dir.display());
                        }
                    });
                    ui.text(&kind).text_size(12).muted().truncate();
                })
            })
            .1
    }
}

pub(super) fn problem(ui: &mut Ui<'_>, message: &str) -> bool {
    let t = ui.theme();
    let mut settings = false;
    ui.column().fill().center().children(|ui| {
        ui.row()
            .w_fill()
            .min_h(72)
            .px(16)
            .py(10)
            .items_center()
            .gap(11)
            .rounded(10)
            .bg(if crate::contrast::active(t) {
                t.surface
            } else {
                Color::hex(if t.is_dark() { 0x392224 } else { 0xfff6f5 })
            })
            .border(
                1,
                if crate::contrast::active(t) {
                    t.border
                } else {
                    Color::hex(if t.is_dark() { 0x89423b } else { 0xffb4ab })
                },
            )
            .children(|ui| {
                ui.icon(Icon::Alert).size(19).text_color(t.danger);
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.text(message)
                        .text_size(14)
                        .font_semibold()
                        .text_color(t.danger)
                        .w_fill()
                        .truncate()
                        .tooltip(message);
                    ui.text(tr("请在文件索引设置中核对目录别名。"))
                        .text_size(12)
                        .w_fill();
                });
                settings = ui.button(tr("文件索引设置")).primary().clicked();
            });
    });
    settings
}

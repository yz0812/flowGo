//! Shared rendering for the launcher and non-interactive theme samples.
use super::*;
use flowgo_core::{HomeLayout, LauncherStyle};
use std::collections::BTreeMap;

pub type IconPack = BTreeMap<String, cpui::Bitmap>;
pub const ICON_SLOTS: &[(Glyph, &str)] = &[
    (Glyph::Application, "application"),
    (Glyph::Folder, "folder"),
    (Glyph::File, "file"),
    (Glyph::Globe, "globe"),
    (Glyph::Terminal, "terminal"),
    (Glyph::Settings, "settings"),
    (Glyph::Search, "search"),
    (Glyph::Calculator, "calculator"),
    (Glyph::Download, "download"),
    (Glyph::Palette, "palette"),
    (Glyph::Scissors, "scissors"),
    (Glyph::Pen, "pen"),
];

#[derive(Clone, Copy)]
pub(super) struct Skin<'a> {
    pub style: &'a LauncherStyle,
    icons: Option<&'a IconPack>,
    pub native: Option<&'a WindowIcons>,
}
impl<'a> Skin<'a> {
    pub fn new(p: &'a Preferences, icons: &'a IconPack, native: &'a WindowIcons) -> Self {
        Self {
            style: &p.layout.style,
            icons: (!p.private).then_some(icons),
            native: Some(native),
        }
    }
    pub fn icon(self, glyph: Glyph, theme: cpui::Theme) -> Option<&'a cpui::Bitmap> {
        let pack = self.icons?;
        if pack.is_empty() || crate::contrast::active(theme) {
            return None;
        }
        let (_, key) = ICON_SLOTS.iter().find(|(g, _)| *g == glyph)?;
        pack.get(*key)
    }
    pub fn path(self) -> cpui::FontKind {
        if self.style.mono_paths {
            cpui::FontKind::Mono
        } else {
            cpui::FontKind::Ui
        }
    }
}

/// A non-interactive miniature of a real search: the chrome, rows and states
/// come from the launcher's own renderers so samples never drift from it.
pub fn theme_preview(ui: &mut Ui<'_>, layout: &HomeLayout, icons: &IconPack, theme: cpui::Theme) {
    let skin = Skin {
        style: &layout.style,
        icons: Some(icons),
        native: None,
    };
    let en = language::english();
    let (query, rows) = if en {
        (
            "doc",
            [
                (
                    "Document Editor",
                    Glyph::Pen,
                    Destination::Program(r"C:\Program Files\FlowDocs\DocEditor.exe".into()),
                ),
                (
                    "Docs",
                    Glyph::Folder,
                    Destination::Folder(r"D:\Work\Docs".into()),
                ),
                (
                    "Quarterly review.docx",
                    Glyph::File,
                    Destination::Document(r"D:\Work\Docs\Quarterly review.docx".into()),
                ),
            ],
        )
    } else {
        (
            "文稿",
            [
                (
                    "文稿编辑器",
                    Glyph::Pen,
                    Destination::Program(r"C:\Program Files\FlowDocs\DocEditor.exe".into()),
                ),
                (
                    "文稿归档",
                    Glyph::Folder,
                    Destination::Folder(r"D:\工作\文稿归档".into()),
                ),
                (
                    "季度汇报文稿.docx",
                    Glyph::File,
                    Destination::Document(r"D:\工作\文稿归档\季度汇报文稿.docx".into()),
                ),
            ],
        )
    };
    ui.with_theme(theme, |ui| {
        ui.column()
            .w_fill()
            .rounded(14)
            .border(1, theme.border)
            .bg(backdrop(theme, layout))
            .p(1)
            .overflow_hidden()
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .h(48)
                    .gap(10)
                    .px(14)
                    .bg(theme.surface)
                    .rounded_t(13)
                    .items_center()
                    .children(|ui| {
                        ui.icon(Icon::Search).size(20).text_color(theme.accent);
                        ui.row().w_fill().gap(1).items_center().children(|ui| {
                            ui.text(query).text_size(layout.style.input_size);
                            ui.column()
                                .size(2, layout.style.input_size + 4)
                                .rounded(1)
                                .bg(theme.accent)
                                .children(|_| {});
                        });
                        for icon in [Icon::Pin, Icon::Gear] {
                            ui.column().size(26, 26).rounded(7).center().children(|ui| {
                                ui.icon(icon).size(15).text_color(theme.muted_foreground);
                            });
                        }
                    });
                ui.column().w_fill().px(10).py(10).gap(4).children(|ui| {
                    for (i, (title, glyph, destination)) in rows.into_iter().enumerate() {
                        let item = Target::new("preview", title, glyph, destination, "");
                        let _ = result_row(
                            ui,
                            &item,
                            RowState {
                                active: i == 0,
                                search: true,
                                best: i == 0,
                                ..Default::default()
                            },
                            skin,
                        );
                    }
                });
            });
    });
}

pub(super) fn backdrop(t: cpui::Theme, layout: &HomeLayout) -> Color {
    if crate::contrast::active(t) {
        return t.background;
    }
    match layout.backdrop {
        1 => t.surface,
        2 => t.muted,
        _ => t.background,
    }
}

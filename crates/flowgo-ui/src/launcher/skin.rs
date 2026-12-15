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

pub fn theme_preview(ui: &mut Ui<'_>, layout: &HomeLayout, icons: &IconPack, theme: cpui::Theme) {
    let skin = Skin {
        style: &layout.style,
        icons: Some(icons),
        native: None,
    };
    let quiet = Target::new(
        "preview:doc",
        "README · 项目说明",
        Glyph::File,
        Destination::Document(r"C:\Projects\README.md".into()),
        "",
    );
    let active = Target::new(
        "preview:app",
        "flowGo · Quick Search",
        Glyph::Application,
        Destination::Program(r"C:\Apps\flowGo.exe".into()),
        "",
    );
    ui.with_theme(theme, |ui| {
        ui.column()
            .w_fill()
            .gap(4)
            .p(10)
            .border(1, theme.border)
            .rounded(12)
            .bg(backdrop(theme, layout))
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .h(36)
                    .gap(10)
                    .px(12)
                    .rounded(8)
                    .items_center()
                    .bg(theme.surface)
                    .children(|ui| {
                        ui.icon(Icon::Search).size(20).text_color(theme.accent);
                        ui.text("搜索 · Search")
                            .text_size(layout.style.input_size)
                            .truncate();
                    });
                let _ = result_row(
                    ui,
                    &active,
                    RowState {
                        active: true,
                        search: true,
                        best: true,
                        ..Default::default()
                    },
                    skin,
                );
                let _ = result_row(
                    ui,
                    &quiet,
                    RowState {
                        search: true,
                        ..Default::default()
                    },
                    skin,
                );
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

//! Shared rendering for the launcher and non-interactive theme samples.
use super::*;
use flowgo_core::{HomeLayout, LauncherStyle};
use std::collections::BTreeMap;
use std::sync::OnceLock;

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

pub(super) const SHELL_RADIUS: i32 = 20;
pub(super) const HEADER_INNER_RADIUS: i32 = 19;
pub(super) const SEARCH_HEADER_HEIGHT: i32 = 56;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StylePatch {
    pub input_size: i32,
    pub title_size: i32,
    pub weight: u16,
    pub radius: i32,
    pub mono_paths: bool,
}

impl StylePatch {
    pub const DEFAULT: Self = Self {
        input_size: 18,
        title_size: 15,
        weight: 600,
        radius: 12,
        mono_paths: false,
    };

    pub const CLEAR: Self = Self {
        input_size: 20,
        title_size: 17,
        weight: 600,
        radius: 12,
        mono_paths: false,
    };

    pub const SHARP: Self = Self {
        input_size: 18,
        title_size: 15,
        weight: 500,
        radius: 4,
        mono_paths: true,
    };

    pub fn from_style(style: &LauncherStyle) -> Self {
        Self {
            input_size: style.input_size,
            title_size: style.title_size,
            weight: style.weight,
            radius: style.radius,
            mono_paths: style.mono_paths,
        }
    }

    pub fn apply_to(self, style: &mut LauncherStyle) {
        style.input_size = self.input_size;
        style.title_size = self.title_size;
        style.weight = self.weight;
        style.radius = self.radius;
        style.mono_paths = self.mono_paths;
    }

    pub fn valid(self) -> bool {
        (16..=21).contains(&self.input_size)
            && (14..=17).contains(&self.title_size)
            && matches!(self.weight, 400 | 500 | 600 | 700)
            && matches!(self.radius, 0 | 4 | 8 | 12 | 16)
    }
}

impl Default for StylePatch {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StylePreset {
    Default,
    Clear,
    Sharp,
    Custom,
}

impl StylePreset {
    pub fn match_style(style: StylePatch) -> Self {
        match style {
            StylePatch::DEFAULT => Self::Default,
            StylePatch::CLEAR => Self::Clear,
            StylePatch::SHARP => Self::Sharp,
            _ => Self::Custom,
        }
    }

    pub fn patch(self) -> Option<StylePatch> {
        match self {
            Self::Default => Some(StylePatch::DEFAULT),
            Self::Clear => Some(StylePatch::CLEAR),
            Self::Sharp => Some(StylePatch::SHARP),
            Self::Custom => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewScene {
    #[default]
    Results,
    Empty,
}

#[derive(Clone, Copy)]
pub(super) struct Skin<'a> {
    pub style: StylePatch,
    icons: Option<&'a IconPack>,
    pub native: Option<&'a WindowIcons>,
}
impl<'a> Skin<'a> {
    pub fn with_style(
        p: &'a Preferences,
        style: StylePatch,
        icons: &'a IconPack,
        native: &'a WindowIcons,
    ) -> Self {
        Self {
            style,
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

fn empty_icons() -> &'static IconPack {
    static EMPTY_ICONS: OnceLock<IconPack> = OnceLock::new();
    EMPTY_ICONS.get_or_init(IconPack::new)
}

/// A non-interactive miniature of a real search: the chrome, rows and states
/// come from the launcher's own renderers so samples never drift from it.
pub fn theme_preview(ui: &mut Ui<'_>, layout: &HomeLayout, icons: &IconPack, theme: cpui::Theme) {
    theme_preview_stage_with_icons(
        ui,
        StylePatch::from_style(&layout.style),
        layout.backdrop,
        layout.width,
        PreviewScene::Results,
        3,
        icons,
        theme,
    );
}

pub fn theme_preview_stage(
    ui: &mut Ui<'_>,
    style: StylePatch,
    backdrop: u8,
    configured_width: i32,
    scene: PreviewScene,
    max_rows: usize,
    theme: cpui::Theme,
) {
    theme_preview_stage_with_icons(
        ui,
        style,
        backdrop,
        configured_width,
        scene,
        max_rows,
        empty_icons(),
        theme,
    );
}

#[allow(clippy::too_many_arguments)]
fn theme_preview_stage_with_icons(
    ui: &mut Ui<'_>,
    style: StylePatch,
    backdrop: u8,
    _configured_width: i32,
    scene: PreviewScene,
    max_rows: usize,
    icons: &IconPack,
    theme: cpui::Theme,
) {
    let skin = Skin {
        style,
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
    let contrast = crate::contrast::active(theme);
    let shown = if scene == PreviewScene::Results {
        max_rows.clamp(1, 3)
    } else {
        0
    };
    let shell_bg = preview_backdrop_color(theme, backdrop);
    let shell_height = 2
        + SEARCH_HEADER_HEIGHT
        + if shown > 0 {
            1 + 20 + 48 * shown as i32 + 4 * (shown as i32 - 1)
        } else {
            0
        };
    ui.with_theme(theme, |ui| {
        ui.column()
            .w_fill()
            .min_h(shell_height)
            .rounded(SHELL_RADIUS)
            .border(1, theme.border)
            .bg(shell_bg)
            .p(1)
            .when(!contrast, |c| c.shadow_md())
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .h(SEARCH_HEADER_HEIGHT)
                    .gap(12)
                    .px(16)
                    .bg(theme.surface)
                    .when(shown > 0, |r| r.rounded_t(HEADER_INNER_RADIUS))
                    .when(shown == 0, |r| r.rounded(HEADER_INNER_RADIUS))
                    .items_center()
                    .children(|ui| {
                        ui.icon(Icon::Search).size(22).text_color(theme.accent);
                        ui.row()
                            .w_fill()
                            .gap(2)
                            .items_center()
                            .overflow_hidden()
                            .children(|ui| match scene {
                                PreviewScene::Results => {
                                    ui.text(query).text_size(style.input_size).truncate();
                                    ui.column()
                                        .size(2, style.input_size + 4)
                                        .rounded(1)
                                        .bg(theme.accent)
                                        .children(|_| {});
                                }
                                PreviewScene::Empty => {
                                    ui.column()
                                        .size(2, style.input_size + 4)
                                        .rounded(1)
                                        .bg(theme.accent)
                                        .children(|_| {});
                                    ui.text(tr("搜索应用、文件或命令"))
                                        .text_size(style.input_size)
                                        .muted()
                                        .truncate();
                                }
                            });
                        ui.row().gap(6).items_center().children(|ui| {
                            for icon in [Icon::Pin, Icon::Gear] {
                                ui.column().size(28, 28).rounded(8).center().children(|ui| {
                                    ui.icon(icon).size(15).text_color(theme.muted_foreground);
                                });
                            }
                        });
                    });
                if shown > 0 {
                    ui.row().w_fill().h(1).bg(theme.border).children(|_| {});
                    ui.column().w_fill().px(10).py(10).gap(4).children(|ui| {
                        for (i, (title, glyph, destination)) in
                            rows.into_iter().take(shown).enumerate()
                        {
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
                }
            });
    });
}

pub(super) fn backdrop_color(t: cpui::Theme, backdrop: u8) -> Color {
    if crate::contrast::active(t) {
        return t.background;
    }
    match backdrop {
        1 => {
            if t.is_dark() {
                t.surface
            } else {
                Color::hex(0xf8f9fb)
            }
        }
        2 => t.muted,
        _ => t.background,
    }
}

pub(super) fn preview_backdrop_color(t: cpui::Theme, backdrop: u8) -> Color {
    if crate::contrast::active(t) {
        return t.background;
    }
    match backdrop {
        0..=2 => backdrop_color(t, backdrop),
        3 => {
            if t.is_dark() {
                Color::hex(0x1f222a).alpha(0.84)
            } else {
                Color::hex(0xf6f8fb).alpha(0.86)
            }
        }
        4 => {
            if t.is_dark() {
                Color::hex(0x262934).alpha(0.80)
            } else {
                Color::hex(0xedf2f7).alpha(0.82)
            }
        }
        _ => t.background,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_patch_validation_presets_and_apply_preserve_fonts() {
        assert!(StylePatch::DEFAULT.valid());
        assert!(StylePatch::CLEAR.valid());
        assert!(StylePatch::SHARP.valid());
        assert_eq!(
            StylePatch::DEFAULT,
            StylePatch::from_style(&LauncherStyle::default())
        );
        assert_eq!(
            StylePreset::match_style(StylePatch::DEFAULT),
            StylePreset::Default
        );
        assert_eq!(
            StylePreset::match_style(StylePatch::CLEAR),
            StylePreset::Clear
        );
        assert_eq!(
            StylePreset::match_style(StylePatch::SHARP),
            StylePreset::Sharp
        );
        let custom = StylePatch {
            radius: 16,
            ..StylePatch::DEFAULT
        };
        assert_eq!(StylePreset::match_style(custom), StylePreset::Custom);
        assert_eq!(StylePreset::Custom.patch(), None);
        assert_eq!(StylePreset::Clear.patch(), Some(StylePatch::CLEAR));
        assert!(
            !(StylePatch {
                input_size: 15,
                ..StylePatch::DEFAULT
            })
            .valid()
        );
        assert!(
            !(StylePatch {
                title_size: 18,
                ..StylePatch::DEFAULT
            })
            .valid()
        );
        assert!(
            !(StylePatch {
                weight: 450,
                ..StylePatch::DEFAULT
            })
            .valid()
        );
        assert!(
            !(StylePatch {
                radius: 6,
                ..StylePatch::DEFAULT
            })
            .valid()
        );
        let mut style = LauncherStyle {
            latin: "Inter".into(),
            cjk: "Microsoft YaHei".into(),
            mono: "Cascadia Mono".into(),
            ..LauncherStyle::default()
        };
        StylePatch::SHARP.apply_to(&mut style);
        assert_eq!(style.latin, "Inter");
        assert_eq!(style.cjk, "Microsoft YaHei");
        assert_eq!(style.mono, "Cascadia Mono");
        assert_eq!(style.weight, 500);
        assert_eq!(style.radius, 4);
        assert!(style.mono_paths);
    }

    #[test]
    fn backdrop_colors_distinguish_modes_and_respect_high_contrast() {
        for dark in [false, true] {
            let t = crate::palette(dark);
            let b0 = backdrop_color(t, 0);
            let b1 = backdrop_color(t, 1);
            let b2 = backdrop_color(t, 2);
            assert_ne!(b0, b1, "dark={dark}");
            assert_ne!(b1, b2, "dark={dark}");
            assert_ne!(b0, b2, "dark={dark}");
            assert_eq!(backdrop_color(t, 3), b0);
            assert_eq!(backdrop_color(t, 4), b0);
            assert_ne!(preview_backdrop_color(t, 3), preview_backdrop_color(t, 4));
        }
        let hc = crate::themes(flowgo_platform::windows::VisualSettings {
            contrast: Some(flowgo_platform::windows::SystemColors {
                background: 0,
                text: 0xffffff,
                highlight: 0x00ffff,
                selected_text: 0,
                link: 0xffff00,
            }),
            reduce_motion: true,
            accent: None,
        })[0];
        for choice in 0..=4 {
            assert_eq!(backdrop_color(hc, choice), hc.background);
            assert_eq!(preview_backdrop_color(hc, choice), hc.background);
        }
    }
}

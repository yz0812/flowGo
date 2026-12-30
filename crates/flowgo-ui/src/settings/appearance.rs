use super::*;
use crate::contrast::{active, display_rgb, readable, source_rgb};
pub use crate::launcher::{PreviewScene, StylePatch, StylePreset};
use flowgo_core::Accent;

const COLORS: [(Accent, &str); 5] = [
    (Accent::Green, "默认绿"),
    (Accent::Indigo, "靛蓝"),
    (Accent::Violet, "紫罗兰"),
    (Accent::Amber, "琥珀"),
    (Accent::Windows, "Windows 强调色"),
];

const INPUT_SIZES: [(i32, &str); 6] = [
    (16, "16 px"),
    (17, "17 px"),
    (18, "18 px"),
    (19, "19 px"),
    (20, "20 px"),
    (21, "21 px"),
];

const TITLE_SIZES: [(i32, &str); 4] = [
    (14, "14 px"),
    (15, "15 px"),
    (16, "16 px"),
    (17, "17 px"),
];

const WEIGHTS: [(u16, &str); 4] = [
    (400, "400 常规"),
    (500, "500 中等"),
    (600, "600 半粗"),
    (700, "700 粗体"),
];

const RADII: [(i32, &str); 5] = [
    (0, "0 px"),
    (4, "4 px"),
    (8, "8 px"),
    (12, "12 px"),
    (16, "16 px"),
];

const BACKDROPS: [(u8, &str); 5] = [
    (0, "默认"),
    (1, "表面色"),
    (2, "柔和色"),
    (3, "系统主窗口材质"),
    (4, "系统临时窗口材质"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppearancePatch {
    pub appearance: Appearance,
    pub accent: Accent,
    pub style: StylePatch,
    pub backdrop: u8,
}

impl AppearancePatch {
    pub fn from_prefs(p: &Preferences) -> Self {
        Self {
            appearance: p.appearance,
            accent: p.accent,
            style: StylePatch::from_style(&p.layout.style),
            backdrop: p.layout.backdrop,
        }
    }

    /// Merge only fields changed relative to `baseline` into the latest committed `base`.
    /// Rejects conflicting external changes to the same field instead of overwriting them silently.
    pub fn merge_diff(
        base: &Preferences,
        baseline: Self,
        values: Self,
    ) -> Result<Preferences, String> {
        let mut next = base.clone();
        let conflict = || tr("部分外观设置已在别处更新，请重新载入后再保存。").to_owned();

        if values.appearance != baseline.appearance {
            if base.appearance != baseline.appearance && base.appearance != values.appearance {
                return Err(conflict());
            }
            next.appearance = values.appearance;
        }
        if values.accent != baseline.accent {
            if base.accent != baseline.accent && base.accent != values.accent {
                return Err(conflict());
            }
            next.accent = values.accent;
        }
        if values.style.input_size != baseline.style.input_size {
            if base.layout.style.input_size != baseline.style.input_size
                && base.layout.style.input_size != values.style.input_size
            {
                return Err(conflict());
            }
            next.layout.style.input_size = values.style.input_size;
        }
        if values.style.title_size != baseline.style.title_size {
            if base.layout.style.title_size != baseline.style.title_size
                && base.layout.style.title_size != values.style.title_size
            {
                return Err(conflict());
            }
            next.layout.style.title_size = values.style.title_size;
        }
        if values.style.weight != baseline.style.weight {
            if base.layout.style.weight != baseline.style.weight
                && base.layout.style.weight != values.style.weight
            {
                return Err(conflict());
            }
            next.layout.style.weight = values.style.weight;
        }
        if values.style.radius != baseline.style.radius {
            if base.layout.style.radius != baseline.style.radius
                && base.layout.style.radius != values.style.radius
            {
                return Err(conflict());
            }
            next.layout.style.radius = values.style.radius;
        }
        if values.style.mono_paths != baseline.style.mono_paths {
            if base.layout.style.mono_paths != baseline.style.mono_paths
                && base.layout.style.mono_paths != values.style.mono_paths
            {
                return Err(conflict());
            }
            next.layout.style.mono_paths = values.style.mono_paths;
        }
        if values.backdrop != baseline.backdrop {
            if base.layout.backdrop != baseline.backdrop
                && base.layout.backdrop != values.backdrop
            {
                return Err(conflict());
            }
            next.layout.backdrop = values.backdrop;
        }

        if !next.layout.valid() {
            return Err(tr("外观参数超出允许范围，未保存。").to_owned());
        }
        Ok(next)
    }
}

#[derive(Clone, PartialEq)]
pub enum StageWallpaper {
    Image(cpui::Bitmap),
    Solid(u32),
}

/// Center-crop `source` to the target aspect ratio and resize to `(target_w, target_h)`
/// without stretching. Keeping the output width within the pane avoids expanding CPUI flex columns.
fn crop_cover(source: &cpui::Bitmap, target_w: u32, target_h: u32) -> cpui::Bitmap {
    let (sw, sh) = source.size();
    if sw == 0 || sh == 0 || target_w == 0 || target_h == 0 {
        return source.clone();
    }
    let src_ratio = sw as f64 / sh as f64;
    let dst_ratio = target_w as f64 / target_h as f64;
    let (cw, ch) = if (src_ratio - dst_ratio).abs() < 0.01 {
        (sw, sh)
    } else if src_ratio > dst_ratio {
        let cw = ((sh as f64) * dst_ratio).round().clamp(1., sw as f64) as u32;
        (cw, sh)
    } else {
        let ch = ((sw as f64) / dst_ratio).round().clamp(1., sh as f64) as u32;
        (sw, ch)
    };
    let x0 = (sw - cw) / 2;
    let y0 = (sh - ch) / 2;
    let src = source.rgba();
    let stride = sw as usize * 4;
    let mut out = vec![0u8; target_w as usize * target_h as usize * 4];
    for dy in 0..target_h {
        let sy = y0 as f64 + (dy as f64 + 0.5) * ch as f64 / target_h as f64 - 0.5;
        let sy0 = sy.floor().clamp(y0 as f64, (y0 + ch - 1) as f64) as usize;
        let sy1 = (sy0 + 1).min((y0 + ch - 1) as usize);
        let fy = (sy - sy0 as f64).clamp(0., 1.);
        for dx in 0..target_w {
            let sx = x0 as f64 + (dx as f64 + 0.5) * cw as f64 / target_w as f64 - 0.5;
            let sx0 = sx.floor().clamp(x0 as f64, (x0 + cw - 1) as f64) as usize;
            let sx1 = (sx0 + 1).min((x0 + cw - 1) as usize);
            let fx = (sx - sx0 as f64).clamp(0., 1.);
            let p00 = sy0 * stride + sx0 * 4;
            let p10 = sy0 * stride + sx1 * 4;
            let p01 = sy1 * stride + sx0 * 4;
            let p11 = sy1 * stride + sx1 * 4;
            let dst = (dy as usize * target_w as usize + dx as usize) * 4;
            for c in 0..4 {
                let top = src[p00 + c] as f64 * (1. - fx) + src[p10 + c] as f64 * fx;
                let bot = src[p01 + c] as f64 * (1. - fx) + src[p11 + c] as f64 * fx;
                out[dst + c] = (top * (1. - fy) + bot * fy).round().clamp(0., 255.) as u8;
            }
        }
    }
    cpui::Bitmap::from_rgba(target_w, target_h, out).unwrap_or_else(|| source.clone())
}

// Keep incomplete text and UI-only state out of the shared, auto-saving preferences draft.
pub(super) struct Editor {
    baseline: AppearancePatch,
    values: AppearancePatch,
    hex: String,
    invalid: bool,
    failed: Option<String>,
    scene: PreviewScene,
    editor_open: bool,
    focus_first_control: bool,
    focus_edit_toggle: bool,
    focus_retry: bool,
    cropped_wallpaper: Option<(cpui::Bitmap, u32, u32, cpui::Bitmap)>,
}

impl Editor {
    fn new(p: &Preferences, windows: Option<u32>) -> Self {
        let baseline = AppearancePatch::from_prefs(p);
        Self {
            baseline,
            values: baseline,
            hex: format!("#{:06X}", source_rgb(baseline.accent, windows)),
            invalid: false,
            failed: None,
            scene: PreviewScene::Results,
            editor_open: false,
            focus_first_control: false,
            focus_edit_toggle: false,
            focus_retry: false,
            cropped_wallpaper: None,
        }
    }

    fn dirty(&self) -> bool {
        self.values != self.baseline
    }

    fn choose(&mut self, source: Accent, windows: Option<u32>) {
        self.values.accent = source;
        self.hex = format!("#{:06X}", source_rgb(source, windows));
        self.invalid = false;
        self.failed = None;
    }

    fn edit_hex(&mut self) {
        self.failed = None;
        self.invalid = true;
        if let Some(color) = Accent::parse_hex(&self.hex) {
            self.values.accent = color;
            self.invalid = false;
        }
    }

    fn apply_preset(&mut self, preset: StylePreset) {
        if let Some(patch) = preset.patch() {
            self.values.style = patch;
            self.failed = None;
        } else if !self.editor_open {
            self.editor_open = true;
            self.focus_first_control = true;
        }
    }

    fn reset_typography(&mut self) {
        self.values.style = StylePatch::DEFAULT;
        self.failed = None;
    }

    fn save(&self, read_only: bool) -> Option<SettingEvent> {
        (!read_only && !self.invalid && self.dirty()).then_some(SettingEvent::SaveAppearance {
            baseline: self.baseline,
            values: self.values,
        })
    }

    fn colors(&mut self, ui: &mut Ui<'_>, windows: Option<u32>) {
        let t = ui.theme();
        let narrow = ui.available_width() < 620.;
        ui.row().w_fill().p(10).gap(6).children(|ui| {
            for (source, name) in COLORS {
                let name = tr(name);
                let on = !self.invalid && self.values.accent == source;
                let dot = if active(t) {
                    t.foreground
                } else {
                    Color::hex(display_rgb(source, windows, t.is_dark()))
                };
                let (clicked, response) = ui
                    .column()
                    .w_fill()
                    .h(68)
                    .rounded(9)
                    .bg(if on { t.secondary } else { t.background })
                    .border(
                        1,
                        if on {
                            crate::contrast::selected_border(t)
                        } else {
                            t.border
                        },
                    )
                    .hover(|s| s.border(1, t.ring))
                    .focus_within(|s| s.border(2, t.ring))
                    .center()
                    .children_with_response(|ui| {
                        ui.column()
                            .size(24, 24)
                            .bg(dot)
                            .rounded(12)
                            .center()
                            .children(|ui| {
                                if on {
                                    ui.icon(Icon::Check).size(16).text_color(
                                        if !active(t)
                                            && (dot == Color::hex(crate::GREEN)
                                                || dot == Color::hex(crate::DARK_GREEN))
                                        {
                                            Color::hex(0xffffff)
                                        } else if t.is_dark() {
                                            readable(dot, t.surface)
                                        } else {
                                            readable(dot, Color::hex(0xffffff))
                                        },
                                    );
                                }
                            });
                        let label = if narrow && source == Accent::Windows {
                            tr("系统色")
                        } else {
                            name
                        };
                        ui.with_theme(
                            cpui::Theme {
                                muted: t.muted.alpha(0.),
                                ..t
                            },
                            |ui| {
                                ui.button(label)
                                    .small()
                                    .ghost()
                                    .aria_label(if on {
                                        language::selected(name)
                                    } else {
                                        name.to_owned()
                                    })
                                    .clicked()
                            },
                        )
                    });
                if clicked || response.clicked() {
                    self.choose(source, windows);
                }
            }
        });
        divider(ui);
        ui.row()
            .w_fill()
            .px(15)
            .h(44)
            .gap(10)
            .items_center()
            .children(|ui| {
                ui.text(tr("自定义 HEX")).text_size(12).font_semibold();
                let input = if self.invalid {
                    cpui::Theme {
                        border: t.danger,
                        border_strong: t.danger,
                        ring: t.danger,
                        accent: t.danger,
                        ..t
                    }
                } else {
                    t
                };
                if ui.with_theme(input, |ui| {
                    ui.text_input(&mut self.hex)
                        .w(124)
                        .placeholder("#RRGGBB")
                        .aria_label(tr("自定义主题色"))
                        .changed()
                }) {
                    self.edit_hex();
                }
                if !self.invalid && !active(t) && self.failed.is_none() {
                    let [r, g, b] =
                        [t.accent.r, t.accent.g, t.accent.b].map(|c| (c * 255.).round() as u8);
                    ui.column()
                        .size(14, 14)
                        .rounded(4)
                        .bg(t.accent)
                        .children(|_| {});
                    ui.text(language::actual_color(r, g, b))
                        .text_size(12)
                        .muted();
                }
                ui.spacer();
                let reset = cpui::Theme {
                    font_size: 13.,
                    spacing: 6.5,
                    ..t
                };
                if ui.with_theme(reset, |ui| ui.button(tr("仅重置颜色")).outline().clicked()) {
                    self.choose(Accent::Green, windows);
                }
            });
        if self.invalid {
            ui.row().px(12).pb(8).children(|ui| {
                ui.text(tr("请输入 # 和六位十六进制数字，例如 #3857C8。"))
                    .text_size(12)
                    .text_color(t.danger);
            });
        } else if self.values.accent == Accent::Windows && windows.is_none() {
            ui.row().px(12).pb(8).children(|ui| {
                ui.text(tr("暂时无法读取 Windows 强调色，当前使用默认绿。"))
                    .text_size(12)
                    .muted();
            });
        }
    }

    fn style_editor_panel(&mut self, ui: &mut Ui<'_>, width: Option<i32>) {
        let t = ui.theme();
        let before = self.values.style;
        let weight_options: Vec<(u16, &str)> = WEIGHTS.iter().map(|&(v, l)| (v, tr(l))).collect();
        let container = ui.column().gap(0).bg(t.surface).border(1, t.border).rounded(10).p(1);
        let container = match width {
            Some(w) => container.w(w),
            None => container.w_fill(),
        };
        container.children(|ui| {
            ui.row()
                .w_fill()
                .px(14)
                .h(40)
                .items_center()
                .gap(8)
                .children(|ui| {
                    ui.text(tr("排版与卡片")).text_size(13).font_semibold();
                    ui.spacer();
                    if ui
                        .button(tr("重置排版"))
                        .small()
                        .ghost()
                        .disabled(self.values.style == StylePatch::DEFAULT)
                        .clicked()
                    {
                        self.reset_typography();
                    }
                });
            divider(ui);
            ui.column().w_fill().px(14).py(10).gap(8).children(|ui| {
                ui.row().w_fill().h(34).items_center().gap(8).children(|ui| {
                    ui.text(tr("输入字号")).text_size(13).w_fill();
                    let resp = ui
                        .select(&mut self.values.style.input_size, &INPUT_SIZES)
                        .small()
                        .w(112)
                        .aria_label(tr("输入字号"))
                        .response();
                    if self.focus_first_control {
                        ui.focus(&resp);
                        self.focus_first_control = false;
                    }
                });
                ui.row().w_fill().h(34).items_center().gap(8).children(|ui| {
                    ui.text(tr("标题字号")).text_size(13).w_fill();
                    ui.select(&mut self.values.style.title_size, &TITLE_SIZES)
                        .small()
                        .w(112)
                        .aria_label(tr("标题字号"));
                });
                ui.row().w_fill().h(34).items_center().gap(8).children(|ui| {
                    ui.text(tr("标题字重")).text_size(13).w_fill();
                    ui.select(&mut self.values.style.weight, &weight_options)
                        .small()
                        .w(112)
                        .aria_label(tr("标题字重"));
                });
                ui.row().w_fill().h(34).items_center().gap(8).children(|ui| {
                    ui.text(tr("卡片圆角")).text_size(13).w_fill();
                    ui.select(&mut self.values.style.radius, &RADII)
                        .small()
                        .w(112)
                        .aria_label(tr("卡片圆角"));
                });
                ui.row().w_fill().h(32).items_center().gap(8).children(|ui| {
                    ui.text(tr("路径等宽")).text_size(13).w_fill();
                    crate::toggle::switch(ui, &mut self.values.style.mono_paths)
                        .aria_label(tr("路径等宽"));
                });
            });
        });
        if self.values.style != before {
            self.failed = None;
        }
    }

    fn cached_cover(&mut self, source: &cpui::Bitmap, width: f32, height: f32) -> cpui::Bitmap {
        let qw = ((width.max(1.) / 4.).round() as u32).max(1) * 4;
        let qh = ((height.max(1.) / 4.).round() as u32).max(1) * 4;
        if let Some((cached_src, cw, ch, cropped)) = &self.cropped_wallpaper
            && cached_src == source
            && *cw == qw
            && *ch == qh
        {
            return cropped.clone();
        }
        let cropped = crop_cover(source, qw, qh);
        self.cropped_wallpaper = Some((source.clone(), qw, qh, cropped.clone()));
        cropped
    }

    #[allow(clippy::too_many_arguments)]
    fn preview_stage(
        &mut self,
        ui: &mut Ui<'_>,
        committed: &Preferences,
        stage_theme: cpui::Theme,
        wallpaper: Option<&StageWallpaper>,
        restricted: bool,
        failed_backdrop: Option<u8>,
        max_rows: usize,
    ) {
        let contrast = active(stage_theme);
        let stage_bg = if contrast {
            stage_theme.background
        } else if stage_theme.is_dark() {
            Color::hex(0x162420)
        } else {
            Color::hex(0xeaf5ef)
        };
        let stage_gradient = if stage_theme.is_dark() {
            cpui::Gradient::linear(135., Color::hex(0x162420), Color::hex(0x191d28))
        } else {
            cpui::Gradient::linear(135., Color::hex(0xeaf5ef), Color::hex(0xe8eef8))
        };
        let scene_options = [
            (PreviewScene::Results, tr("搜索结果")),
            (PreviewScene::Empty, tr("空输入")),
        ];
        // On save failure, revert the stage to committed values so it matches the live launcher.
        let shown_style = if self.failed.is_some() {
            StylePatch::from_style(&committed.layout.style)
        } else {
            self.values.style
        };
        let shown_backdrop = if self.failed.is_some() {
            committed.layout.backdrop
        } else {
            self.values.backdrop
        };
        let stage_backdrop = if restricted || failed_backdrop == Some(shown_backdrop) {
            0
        } else {
            shown_backdrop
        };
        let cfg_width = committed.layout.width;
        let rail_w = if language::english() { 239. } else { 212. };
        let pane_w = (ui.window_size().0 - rail_w - 1. - 48.).max(260.);
        let split_editor = self.editor_open && pane_w >= 860.;
        let stage_w = if split_editor {
            (pane_w - 312.).max(260.)
        } else {
            pane_w
        };
        let inner_w = (stage_w - 26.).max(260.);
        let available_shell_w = (inner_w - 8.).max(260.);
        let shell_w = available_shell_w.min(cfg_width as f32);
        let scaled = shell_w < cfg_width as f32 - 1.;
        let show_material_note = shown_backdrop >= 3 && !restricted;
        let shown_rows = if self.scene == PreviewScene::Results {
            max_rows.clamp(1, 3)
        } else {
            0
        };
        let shell_h = 2
            + 56
            + if shown_rows > 0 {
                1 + 20 + 48 * shown_rows as i32 + 4 * (shown_rows as i32 - 1)
            } else {
                0
            };
        let caption_h = if scaled || show_material_note { 10 + 24 } else { 0 };
        let stage_h = (26 + 32 + 10 + shell_h + caption_h) as f32;
        let has_wallpaper = !contrast && wallpaper.is_some();
        // Keep the decoded bitmap strictly inside the content column (allowing for a vertical scrollbar).
        let cover_w = (stage_w - 20.).clamp(240., 960.);
        let cropped = if !contrast
            && let Some(StageWallpaper::Image(bmp)) = wallpaper
        {
            Some(self.cached_cover(bmp, cover_w, stage_h))
        } else {
            None
        };
        ui.stack()
            .w_fill()
            .h(stage_h)
            .rounded(12)
            .border(1, stage_theme.border)
            .bg(stage_bg)
            .when(!contrast && wallpaper.is_none(), |c| {
                c.bg_gradient(stage_gradient)
            })
            .overflow_hidden()
            .children(|ui| {
                if let Some(bmp) = &cropped {
                    ui.image(bmp).size(cpui::Sizing::FILL, stage_h);
                } else if !contrast
                    && let Some(StageWallpaper::Solid(rgb)) = wallpaper
                {
                    ui.column()
                        .fill()
                        .bg(Color::hex(*rgb))
                        .children(|_| {});
                }
                ui.column()
                    .fill()
                    .p(12)
                    .gap(10)
                    .children(|ui| {
                        ui.row().w_fill().h(32).items_center().gap(8).children(|ui| {
                            ui.select(&mut self.scene, &scene_options)
                                .small()
                                .w(116)
                                .aria_label(tr("预览场景"));
                            ui.spacer();
                            let edit_label = tr("编辑样式");
                            let toggle_theme = cpui::Theme {
                                control_height: 30.,
                                ..stage_theme
                            };
                            let resp = ui
                                .row()
                                .rounded(8)
                                .when(has_wallpaper && !self.editor_open, |r| {
                                    r.bg(stage_theme.surface.alpha(0.94))
                                })
                                .children(|ui| {
                                    ui.with_theme(toggle_theme, |ui| {
                                        let b = ui
                                            .button(edit_label)
                                            .small()
                                            .icon(Icon::Edit)
                                            .aria_label(edit_label)
                                            .tooltip(edit_label);
                                        if self.editor_open {
                                            b.primary().response()
                                        } else {
                                            b.outline().response()
                                        }
                                    })
                                });
                            if self.focus_edit_toggle {
                                ui.focus(&resp);
                                self.focus_edit_toggle = false;
                            }
                            if resp.clicked() {
                                self.editor_open = !self.editor_open;
                                if self.editor_open {
                                    self.focus_first_control = true;
                                } else {
                                    self.focus_edit_toggle = true;
                                }
                            }
                        });
                        ui.row().w_fill().justify_center().children(|ui| {
                            ui.column().w(shell_w).children(|ui| {
                                crate::launcher::theme_preview_stage(
                                    ui,
                                    shown_style,
                                    stage_backdrop,
                                    cfg_width,
                                    self.scene,
                                    max_rows,
                                    stage_theme,
                                );
                            });
                        });
                        if scaled || show_material_note {
                            ui.row().w_fill().justify_center().children(|ui| {
                                ui.row()
                                    .h(24)
                                    .gap(10)
                                    .items_center()
                                    .when(has_wallpaper, |r| {
                                        r.px(10)
                                            .rounded(12)
                                            .bg(stage_theme.surface.alpha(0.88))
                                            .border(1, stage_theme.border.alpha(0.75))
                                    })
                                    .children(|ui| {
                                        if scaled {
                                            ui.text(language::scaled_preview(cfg_width))
                                                .text_size(12)
                                                .muted()
                                                .truncate();
                                        }
                                        if show_material_note {
                                            ui.text(tr("系统材质请在启动器中查看"))
                                                .text_size(12)
                                                .muted()
                                                .truncate();
                                        }
                                    });
                            });
                        }
                    });
            });
    }
}

impl Settings {
    pub fn appearance_preview(&self) -> Option<AppearancePatch> {
        let edit = self.look.as_ref()?;
        (self.page == 1 && edit.failed.is_none() && edit.dirty()).then_some(edit.values)
    }

    pub fn close_appearance_editor(&mut self) -> bool {
        if self.page != 1 {
            return false;
        }
        if let Some(edit) = &mut self.look
            && edit.editor_open
        {
            edit.editor_open = false;
            edit.focus_edit_toggle = true;
            return true;
        }
        false
    }

    pub fn open_appearance_editor(&mut self) {
        let windows = self.windows_accent;
        let edit = self
            .look
            .get_or_insert_with(|| Editor::new(&self.draft, windows));
        edit.editor_open = true;
        edit.focus_first_control = true;
    }

    pub fn cancel_appearance(&mut self) {
        self.look = None;
    }

    pub fn finish_appearance(&mut self, error: Option<String>) {
        self.saved = error.is_none();
        if let Some(error) = error {
            if let Some(edit) = &mut self.look {
                edit.failed = Some(error);
                edit.focus_retry = true;
            }
        } else {
            self.cancel_appearance();
        }
    }

    fn backdrop_restriction_reason(
        &self,
        theme: cpui::Theme,
        read_only: bool,
        choice: u8,
    ) -> Option<&'static str> {
        if choice < 3 {
            return None;
        }
        if active(theme) {
            Some(tr("高对比度已开启，系统材质暂不生效，已保留原偏好。"))
        } else if self.system_reduce_motion {
            Some(tr("系统减少动效已开启，系统材质暂不生效，已保留原偏好。"))
        } else if self.draft.private {
            Some(tr("隐私模式已开启，系统材质暂不生效，已保留原偏好。"))
        } else if read_only {
            Some(tr("只读模式下禁用系统材质探测，已保留原偏好。"))
        } else if self.backdrop_failed_for == Some(choice) {
            Some(tr("当前设备或窗口暂不支持该系统材质，已回退为不透明底色。"))
        } else {
            None
        }
    }

    pub(super) fn appearance_page(
        &mut self,
        ui: &mut Ui<'_>,
        read_only: bool,
    ) -> Option<SettingEvent> {
        let t = ui.theme();
        let windows = self.windows_accent;
        let restricted = active(t) || self.system_reduce_motion || self.draft.private || read_only;
        let mut edit = self
            .look
            .take()
            .unwrap_or_else(|| Editor::new(&self.draft, windows));
        if edit.values.accent == Accent::Windows && !edit.invalid {
            edit.hex = format!("#{:06X}", source_rgb(Accent::Windows, windows));
        }
        let before = (edit.values, edit.hex.clone());
        let mut cancel = false;
        let mut event = None;
        let (_, win_h) = ui.window_size();
        let max_rows = if win_h < 520. {
            1
        } else if win_h < 620. {
            2
        } else {
            3
        };
        let header_notice = if active(t) {
            Some(tr("高对比度已接管配色"))
        } else if self.system_reduce_motion {
            Some(tr("减少动效已开启"))
        } else if self.draft.private {
            Some(tr("隐私模式已关闭材质"))
        } else if read_only {
            Some(tr("只读模式，仅可预览"))
        } else if self.backdrop_failed_for.is_some() {
            Some(tr("系统材质已回退"))
        } else {
            None
        };
        let backdrop_reason =
            self.backdrop_restriction_reason(t, read_only, edit.values.backdrop);
        let backdrop_failed_for = self.backdrop_failed_for;
        let draft = &self.draft;
        let wallpaper = self.wallpaper.as_ref();
        let mut preset = StylePreset::match_style(edit.values.style);
        let preset_options = [
            (StylePreset::Default, tr("默认")),
            (StylePreset::Clear, tr("清晰")),
            (StylePreset::Sharp, tr("方正")),
            (StylePreset::Custom, tr("自定义")),
        ];
        let backdrop_options: Vec<(u8, &str)> = BACKDROPS.iter().map(|&(v, l)| (v, tr(l))).collect();
        ui.column().fill().children(|ui| {
            ui.row()
                .w_fill()
                .px(24)
                .py(11)
                .gap(12)
                .items_center()
                .children(|ui| {
                    ui.column().w_fill().gap(3).children(|ui| {
                        let caption = if active(t) {
                            tr("Windows 高对比度已开启，关闭后恢复以下选择。")
                        } else {
                            tr("设置中心 · 外观")
                        };
                        ui.text(caption).text_size(12).muted().w_fill().truncate();
                        ui.text(tr("外观")).text_size(20).font_semibold();
                    });
                    if let Some(note) = header_notice {
                        ui.row()
                            .px(10)
                            .h(26)
                            .rounded(13)
                            .bg(t.muted)
                            .border(1, t.border)
                            .items_center()
                            .children(|ui| {
                                ui.text(note).text_size(12).muted().truncate();
                            });
                    }
                });
            divider(ui);
            ui.key("appearance", |ui| {
                ui.scroll().fill().children(|ui| {
                    ui.column().w_fill().px(24).py(16).gap(14).children(|ui| {
                        let net_w = ui.available_width();
                        let stage_theme = if edit.failed.is_some() {
                            t
                        } else {
                            ui.theme()
                        };
                        if edit.editor_open && net_w >= 860. {
                            ui.row().w_fill().gap(12).items_start().children(|ui| {
                                ui.column().w_fill().children(|ui| {
                                    edit.preview_stage(
                                        ui,
                                        draft,
                                        stage_theme,
                                        wallpaper,
                                        restricted,
                                        backdrop_failed_for,
                                        max_rows,
                                    );
                                });
                                edit.style_editor_panel(ui, Some(300));
                            });
                        } else {
                            edit.preview_stage(
                                ui,
                                draft,
                                stage_theme,
                                wallpaper,
                                restricted,
                                backdrop_failed_for,
                                max_rows,
                            );
                            if edit.editor_open {
                                edit.style_editor_panel(ui, None);
                            }
                        }
                        card(ui, |ui| {
                            settings_row(
                                ui,
                                tr("启动器样式"),
                                tr("只调整排版和卡片，不覆盖主题色、材质和字体。"),
                                60,
                                |ui| {
                                    let before_preset = preset;
                                    ui.select(&mut preset, &preset_options)
                                        .w(140)
                                        .aria_label(tr("启动器样式"));
                                    if preset != before_preset {
                                        edit.apply_preset(preset);
                                    }
                                },
                            );
                        });
                        group(ui, tr("显示模式"), |ui| {
                            ui.row().w_fill().p(10).gap(8).children(|ui| {
                                for (mode, name) in [
                                    (Appearance::System, tr("跟随系统")),
                                    (Appearance::Light, tr("浅色")),
                                    (Appearance::Dark, tr("深色")),
                                ] {
                                    let on = edit.values.appearance == mode;
                                    let (_, response) = ui
                                        .row()
                                        .w_fill()
                                        .h(40)
                                        .px(10)
                                        .items_center()
                                        .rounded(8)
                                        .bg(if on { t.secondary } else { t.background })
                                        .border(
                                            1,
                                            if on {
                                                crate::contrast::selected_border(t)
                                            } else {
                                                t.border
                                            },
                                        )
                                        .focus_within(|s| s.border(2, t.ring))
                                        .children_with_response(|ui| {
                                            ui.text(name).text_size(13).text_color(if on {
                                                crate::accent_text(t)
                                            } else {
                                                t.foreground
                                            });
                                            ui.spacer();
                                            ui.radio(&mut edit.values.appearance, mode, "")
                                                .aria_label(name);
                                        });
                                    if response.clicked() {
                                        edit.values.appearance = mode;
                                    }
                                }
                            });
                        });
                        if before.0.appearance != edit.values.appearance {
                            edit.failed = None;
                        }
                        group(ui, tr("主题色"), |ui| edit.colors(ui, windows));
                        group(ui, tr("启动器窗口"), |ui| {
                            settings_row(
                                ui,
                                tr("窗口背景"),
                                tr("仅影响启动器，设置与文件窗口保持不透明背景。"),
                                60,
                                |ui| {
                                    ui.select(&mut edit.values.backdrop, &backdrop_options)
                                        .w(176)
                                        .aria_label(tr("窗口背景"));
                                },
                            );
                            if let Some(reason) = backdrop_reason {
                                ui.row().px(16).pb(10).children(|ui| {
                                    ui.text(reason).text_size(12).muted().w_fill();
                                });
                            }
                            divider(ui);
                            settings_row(
                                ui,
                                tr("窗口宽度"),
                                &language::width_entry_hint(draft.layout.width),
                                56,
                                |ui| {
                                    ui.text(&format!("{} px", draft.layout.width))
                                        .mono()
                                        .text_size(13)
                                        .muted();
                                },
                            );
                        });
                        ui.row().px(4).children(|ui| {
                            ui.text(tr(
                                "本机保存包含全部外观选项；便携导出与安全恢复仅同步显示模式和主题色。",
                            ))
                            .text_size(12)
                            .muted()
                            .w_fill();
                        });
                    });
                })
            });
            divider(ui);
            if before.0.backdrop != edit.values.backdrop {
                edit.failed = None;
            }
            let modified = before.0 != edit.values || before.1 != edit.hex;
            if modified {
                self.saved = false;
            }
            ui.row()
                .w_fill()
                .h(54)
                .px(25)
                .gap(10)
                .items_center()
                .children(|ui| {
                    if read_only {
                        ui.text(tr("只读模式，仅可预览")).text_size(12).muted();
                    } else if let Some(err) = &edit.failed {
                        ui.text(language::restored(err))
                            .text_size(12)
                            .text_color(t.danger)
                            .w_fill()
                            .truncate();
                    } else if edit.invalid {
                        ui.text(tr("主题色 HEX 格式无效，修正后才可保存。"))
                            .text_size(12)
                            .text_color(t.danger)
                            .w_fill()
                            .truncate();
                    } else if self.saved {
                        ui.text(tr("已保存"))
                            .text_size(12)
                            .text_color(crate::accent_text(t));
                    } else {
                        ui.text(tr("多窗口同步预览，离开此页将取消更改。"))
                            .text_size(12)
                            .muted()
                            .w_fill()
                            .truncate();
                    }
                    ui.spacer();
                    let footer = cpui::Theme { spacing: 7., ..t };
                    cancel = ui.with_theme(footer, |ui| ui.button(tr("取消")).outline().clicked());
                    let save = edit.save(read_only);
                    let resp = ui.with_theme(footer, |ui| {
                        ui.button(if edit.failed.is_some() {
                            tr("重试保存")
                        } else {
                            tr("保存")
                        })
                        .primary()
                        .disabled(save.is_none())
                        .response()
                    });
                    if edit.focus_retry && save.is_some() {
                        ui.focus(&resp);
                        edit.focus_retry = false;
                    }
                    if resp.clicked() {
                        event = save;
                    }
                });
        });
        if cancel {
            self.look = None;
        } else {
            self.look = Some(edit);
        }
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_input_never_commits_and_reset_keeps_mode() {
        let saved = Preferences::default();
        let baseline = AppearancePatch::from_prefs(&saved);
        let mut edit = Editor::new(&saved, None);
        edit.values.appearance = Appearance::Dark;
        edit.hex = "#aB03Fe".into();
        edit.edit_hex();
        let source = Accent::Custom([171, 3, 254]);
        let mut expected = baseline;
        expected.appearance = Appearance::Dark;
        expected.accent = source;
        assert_eq!(
            edit.save(false),
            Some(SettingEvent::SaveAppearance {
                baseline,
                values: expected,
            })
        );
        assert_eq!(edit.save(true), None);
        for value in [
            "", "aB03Fe", "#123", "#abcdef0", "#+00001", "#00000 ", "#ＦFFF", "#ff00zz",
        ] {
            edit.hex = value.into();
            edit.edit_hex();
            assert_eq!(edit.save(false), None);
            assert_eq!(edit.values.accent, source);
        }
        edit.choose(Accent::Green, None);
        expected.accent = Accent::Green;
        assert_eq!(
            edit.save(false),
            Some(SettingEvent::SaveAppearance {
                baseline,
                values: expected,
            })
        );
    }

    #[test]
    fn preset_and_typography_reset_preserve_color_mode_backdrop_and_fonts() {
        let mut saved = Preferences::default();
        saved.appearance = Appearance::Dark;
        saved.accent = Accent::Indigo;
        saved.layout.backdrop = 2;
        saved.layout.width = 640;
        saved.layout.style.latin = "Inter".into();
        saved.layout.style.cjk = "Microsoft YaHei".into();
        saved.layout.style.mono = "Cascadia Mono".into();
        let baseline = AppearancePatch::from_prefs(&saved);

        let mut edit = Editor::new(&saved, None);
        edit.apply_preset(StylePreset::Sharp);
        assert_eq!(edit.values.appearance, Appearance::Dark);
        assert_eq!(edit.values.accent, Accent::Indigo);
        assert_eq!(edit.values.backdrop, 2);
        assert_eq!(edit.values.style, StylePatch::SHARP);

        let merged = AppearancePatch::merge_diff(&saved, baseline, edit.values).unwrap();
        assert_eq!(merged.layout.style.latin, "Inter");
        assert_eq!(merged.layout.style.cjk, "Microsoft YaHei");
        assert_eq!(merged.layout.style.mono, "Cascadia Mono");
        assert_eq!(merged.layout.width, 640);
        assert_eq!(merged.layout.backdrop, 2);
        assert_eq!(merged.accent, Accent::Indigo);
        assert_eq!(merged.appearance, Appearance::Dark);

        edit.reset_typography();
        assert_eq!(edit.values.style, StylePatch::DEFAULT);
        assert_eq!(edit.values.accent, Accent::Indigo);
        assert_eq!(edit.values.appearance, Appearance::Dark);
        assert_eq!(edit.values.backdrop, 2);
        assert!(edit.save(false).is_none());

        edit.apply_preset(StylePreset::Custom);
        assert!(edit.editor_open);
        assert!(edit.focus_first_control);
    }

    #[test]
    fn merge_diff_preserves_unrelated_updates_and_rejects_same_field_conflict() {
        let initial = Preferences::default();
        let baseline = AppearancePatch::from_prefs(&initial);
        let mut values = baseline;
        values.style = StylePatch::CLEAR;
        values.backdrop = 1;

        let mut latest = initial.clone();
        latest.hotkeys_paused = true;
        latest.layout.width = 720;
        latest.accent = Accent::Violet;

        let merged = AppearancePatch::merge_diff(&latest, baseline, values).unwrap();
        assert!(merged.hotkeys_paused);
        assert_eq!(merged.layout.width, 720);
        assert_eq!(merged.accent, Accent::Violet);
        assert_eq!(merged.layout.backdrop, 1);
        assert_eq!(StylePatch::from_style(&merged.layout.style), StylePatch::CLEAR);

        // External edit on the same field (backdrop) triggers conflict protection.
        latest.layout.backdrop = 2;
        assert!(AppearancePatch::merge_diff(&latest, baseline, values).is_err());
    }

    #[test]
    fn failed_preview_keeps_retry_separate_from_auto_save() {
        let saved = Preferences::default();
        let baseline = AppearancePatch::from_prefs(&saved);
        let mut settings = Settings::for_prefs(&saved);
        settings.page = 1;
        let mut edit = Editor::new(&saved, None);
        edit.choose(Accent::Windows, Some(0x123456));
        let expected = edit.values;
        settings.look = Some(edit);
        assert_eq!(settings.appearance_preview(), Some(expected));
        settings.finish_appearance(Some("保存失败".into()));
        assert_eq!(settings.appearance_preview(), None);
        assert_eq!(settings.draft, saved);
        assert_eq!(
            settings.look.as_ref().unwrap().save(false),
            Some(SettingEvent::SaveAppearance {
                baseline,
                values: expected,
            })
        );
        settings.cancel_appearance();
        assert!(settings.look.is_none());
    }

    #[test]
    fn legacy_layout_without_style_defaults_and_diff_preserves_window_position() {
        let legacy: flowgo_core::HomeLayout =
            serde_json::from_str(r#"{"width":640,"backdrop":1}"#).unwrap();
        assert_eq!(legacy.style, flowgo_core::LauncherStyle::default());
        assert_eq!(legacy.width, 640);
        assert_eq!(legacy.backdrop, 1);

        let mut base = Preferences::default();
        base.layout = legacy;
        base.layout.style.latin = "Inter".into();
        base.layout.style.cjk = "Microsoft YaHei".into();
        base.layout.style.mono = "Cascadia Mono".into();
        base.hotkeys_paused = true;
        base.window_position.anchor = flowgo_core::WindowAnchor::Center;
        base.window_position.custom_x = 42;
        let baseline = AppearancePatch::from_prefs(&base);
        let mut values = baseline;
        values.style = StylePatch::SHARP;
        values.backdrop = 2;

        let merged = AppearancePatch::merge_diff(&base, baseline, values).unwrap();
        assert_eq!(merged.layout.width, 640);
        assert_eq!(merged.layout.backdrop, 2);
        assert_eq!(merged.layout.style.latin, "Inter");
        assert_eq!(merged.layout.style.cjk, "Microsoft YaHei");
        assert_eq!(merged.layout.style.mono, "Cascadia Mono");
        assert_eq!(StylePatch::from_style(&merged.layout.style), StylePatch::SHARP);
        assert!(merged.hotkeys_paused);
        assert_eq!(merged.window_position, base.window_position);
    }

    #[test]
    fn crop_cover_preserves_aspect_ratio_without_stretching() {
        let solid = |w: u32, h: u32| {
            cpui::Bitmap::from_rgba(w, h, vec![120u8; w as usize * h as usize * 4]).unwrap()
        };
        // Wide image cropped into a square target matches target dimensions cleanly.
        let wide = crop_cover(&solid(160, 80), 80, 80);
        assert_eq!(wide.size(), (80, 80));
        // Tall image cropped into a wide target matches target dimensions cleanly.
        let tall = crop_cover(&solid(80, 160), 160, 80);
        assert_eq!(tall.size(), (160, 80));
        // Oversized wallpaper is resized down to the requested stage size so it never overflows.
        let big = solid(960, 540);
        assert_eq!(crop_cover(&big, 700, 290).size(), (700, 290));
        // Zero target dimension falls back safely.
        assert_eq!(crop_cover(&big, 0, 180).size(), (960, 540));
        // Distinct center pixels are kept when cropping edges.
        let mut pixels = vec![0u8; 4 * 2 * 4];
        for x in 1..3 {
            for y in 0..2 {
                let idx = (y * 4 + x) * 4;
                pixels[idx..idx + 4].copy_from_slice(&[20, 180, 90, 255]);
            }
        }
        let img = cpui::Bitmap::from_rgba(4, 2, pixels).unwrap();
        let cropped = crop_cover(&img, 2, 2);
        assert_eq!(cropped.size(), (2, 2));
        assert_eq!(&cropped.rgba()[..4], &[20, 180, 90, 255]);
    }
}

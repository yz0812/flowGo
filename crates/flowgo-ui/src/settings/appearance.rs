use super::*;
use crate::contrast::{active, readable, source_rgb};
use flowgo_core::Accent;

const COLORS: [(Accent, &str); 5] = [
    (Accent::Green, "默认绿"),
    (Accent::Indigo, "靛蓝"),
    (Accent::Violet, "紫罗兰"),
    (Accent::Amber, "琥珀"),
    (Accent::Windows, "Windows 强调色"),
];

// Keep incomplete text out of the shared, auto-saving preferences draft.
pub(super) struct Editor {
    mode: Appearance,
    source: Accent,
    hex: String,
    invalid: bool,
    failed: Option<String>,
}

impl Editor {
    fn new(p: &Preferences, windows: Option<u32>) -> Self {
        Self {
            mode: p.appearance,
            source: p.accent,
            hex: format!("#{:06X}", source_rgb(p.accent, windows)),
            invalid: false,
            failed: None,
        }
    }

    fn choose(&mut self, source: Accent, windows: Option<u32>) {
        self.source = source;
        self.hex = format!("#{:06X}", source_rgb(source, windows));
        self.invalid = false;
        self.failed = None;
    }

    fn edit_hex(&mut self) {
        self.failed = None;
        self.invalid = true;
        if let Some(color) = Accent::parse_hex(&self.hex) {
            self.source = color;
            self.invalid = false;
        }
    }

    fn save(&self, read_only: bool) -> Option<SettingEvent> {
        (!read_only && !self.invalid)
            .then_some(SettingEvent::SaveAppearance(self.mode, self.source))
    }

    fn colors(&mut self, ui: &mut Ui<'_>, windows: Option<u32>) {
        let t = ui.theme();
        let narrow = ui.available_width() < 620.;
        ui.row().w_fill().p(10).gap(6).children(|ui| {
            for (source, name) in COLORS {
                let name = tr(name);
                let on = !self.invalid && self.source == source;
                let dot = if active(t) {
                    t.foreground
                } else {
                    Color::hex(source_rgb(source, windows))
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
                                        if !active(t) && dot == Color::hex(crate::GREEN) {
                                            Color::hex(0xffffff)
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
        } else if self.source == Accent::Windows && windows.is_none() {
            ui.row().px(12).pb(8).children(|ui| {
                ui.text(tr("暂时无法读取 Windows 强调色，当前使用默认绿。"))
                    .text_size(12)
                    .muted();
            });
        }
    }
}

fn preview(ui: &mut Ui<'_>) {
    let t = ui.theme();
    ui.column().w_fill().p(12).gap(8).children(|ui| {
        ui.row()
            .w_fill()
            .h(38)
            .items_center()
            .px(12)
            .gap(8)
            .bg(t.background)
            .rounded(8)
            .border(1, crate::contrast::selected_border(t))
            .children(|ui| {
                ui.icon(Icon::Search).size(16).text_color(t.accent);
                ui.text(tr("文稿")).text_size(14);
                ui.column().size(2, 16).bg(t.ring).children(|_| {});
            });
        let row = crate::contrast::selected(t, true);
        ui.row()
            .w_fill()
            .h(52)
            .items_center()
            .px(8)
            .gap(12)
            .rounded(8)
            .bg(row.secondary)
            .border(1, crate::contrast::selected_border(t))
            .children(|ui| {
                ui.column()
                    .size(3, 32)
                    .bg(row.accent)
                    .rounded(2)
                    .children(|_| {});
                ui.icon(Icon::Edit).size(16).text_color(row.accent);
                ui.column().w_fill().children(|ui| {
                    ui.text(tr("文稿编辑器"))
                        .text_size(14)
                        .font_semibold()
                        .text_color(crate::accent_text(row));
                    ui.text(r"C:\Program Files\FlowDocs\DocEditor.exe")
                        .text_size(12)
                        .text_color(row.muted_foreground)
                        .w_fill()
                        .truncate();
                });
                ui.column()
                    .size(54, 32)
                    .rounded(7)
                    .bg(t.accent)
                    .center()
                    .children(|ui| {
                        ui.text(tr("打开"))
                            .text_size(13)
                            .font_semibold()
                            .text_color(t.accent_foreground);
                    });
            });
        let (danger_bg, danger_edge) = crate::contrast::danger_surface(t);
        ui.row()
            .w_fill()
            .h(32)
            .items_center()
            .px(10)
            .rounded(7)
            .bg(danger_bg)
            .border(1, danger_edge)
            .children(|ui| {
                ui.text(tr("错误示例　无法访问目标路径，请检查本机权限。"))
                    .text_color(t.danger)
                    .text_size(12);
            });
    });
}

impl Settings {
    pub fn appearance_preview(&self) -> Option<(Appearance, Accent)> {
        let edit = self.look.as_ref()?;
        (self.page == 1 && edit.failed.is_none()).then_some((edit.mode, edit.source))
    }

    pub fn cancel_appearance(&mut self) {
        self.look = None;
    }

    pub fn finish_appearance(&mut self, error: Option<String>) {
        self.saved = error.is_none();
        if let Some(error) = error {
            if let Some(edit) = &mut self.look {
                edit.failed = Some(error);
            }
        } else {
            self.cancel_appearance();
        }
    }

    pub(super) fn appearance_page(
        &mut self,
        ui: &mut Ui<'_>,
        read_only: bool,
    ) -> Option<SettingEvent> {
        let t = ui.theme();
        let windows = self.windows_accent;
        let mut edit = self
            .look
            .take()
            .unwrap_or_else(|| Editor::new(&self.draft, windows));
        if edit.source == Accent::Windows && !edit.invalid {
            edit.hex = format!("#{:06X}", source_rgb(Accent::Windows, windows));
        }
        let before = (edit.mode, edit.hex.clone(), edit.source);
        let mut cancel = false;
        let mut event = None;
        ui.column().fill().children(|ui| {
            ui.column().w_fill().px(24).py(11).gap(3).children(|ui| {
                let caption = if active(t) {
                    tr("Windows 高对比度已开启，关闭后恢复以下选择。")
                } else {
                    tr("设置中心 · 外观")
                };
                ui.text(caption)
                    .text_size(12)
                    .muted()
                    .w_fill()
                    .truncate()
                    .tooltip(caption);
                ui.text(tr("外观")).text_size(20).font_bold();
            });
            divider(ui);
            ui.key("appearance", |ui| {
                ui.scroll().fill().children(|ui| {
                    ui.column().w_fill().px(24).py(16).gap(14).children(|ui| {
                        group(ui, tr("显示模式"), |ui| {
                            ui.row().w_fill().p(10).gap(8).children(|ui| {
                                for (mode, name) in [
                                    (Appearance::System, tr("跟随系统")),
                                    (Appearance::Light, tr("浅色")),
                                    (Appearance::Dark, tr("深色")),
                                ] {
                                    let on = edit.mode == mode;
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
                                            ui.radio(&mut edit.mode, mode, "").aria_label(name);
                                        });
                                    if response.clicked() {
                                        edit.mode = mode;
                                    }
                                }
                            });
                        });
                        if before.0 != edit.mode {
                            edit.failed = None;
                        }
                        group(ui, tr("主题色"), |ui| edit.colors(ui, windows));
                        group(ui, tr("示例预览"), preview);
                    });
                })
            });
            divider(ui);
            let modified = before.0 != edit.mode || before.1 != edit.hex || before.2 != edit.source;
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
                            .truncate()
                            .tooltip(err);
                    } else if self.saved {
                        ui.text(tr("已保存"))
                            .text_size(12)
                            .text_color(crate::accent_text(t));
                    } else {
                        ui.text(tr("多窗口同步预览，离开此页将取消更改。"))
                            .text_size(12)
                            .muted();
                    }
                    ui.spacer();
                    let footer = cpui::Theme { spacing: 7., ..t };
                    cancel = ui.with_theme(footer, |ui| ui.button(tr("取消")).outline().clicked());
                    let save = edit.save(
                        read_only
                            || (edit.mode, edit.source)
                                == (self.draft.appearance, self.draft.accent),
                    );
                    if ui.with_theme(footer, |ui| {
                        ui.button(if edit.failed.is_some() {
                            tr("重试保存")
                        } else {
                            tr("保存")
                        })
                        .primary()
                        .disabled(save.is_none())
                        .clicked()
                    }) {
                        event = save;
                    }
                });
        });
        if !cancel
            && (edit.invalid
                || edit.failed.is_some()
                || (edit.mode, edit.source) != (self.draft.appearance, self.draft.accent))
        {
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
        let mut edit = Editor::new(&Preferences::default(), None);
        edit.mode = Appearance::Dark;
        edit.hex = "#aB03Fe".into();
        edit.edit_hex();
        let source = Accent::Custom([171, 3, 254]);
        assert_eq!(
            edit.save(false),
            Some(SettingEvent::SaveAppearance(Appearance::Dark, source))
        );
        assert_eq!(edit.save(true), None);
        for value in [
            "", "aB03Fe", "#123", "#abcdef0", "#+00001", "#00000 ", "#ＦFFF", "#ff00zz",
        ] {
            edit.hex = value.into();
            edit.edit_hex();
            assert_eq!(edit.save(false), None);
            assert_eq!(edit.source, source);
        }
        edit.choose(Accent::Green, None);
        assert_eq!(
            edit.save(false),
            Some(SettingEvent::SaveAppearance(
                Appearance::Dark,
                Accent::Green
            ))
        );
    }

    #[test]
    fn failed_preview_keeps_retry_separate_from_auto_save() {
        let saved = Preferences::default();
        let mut settings = Settings::for_prefs(&saved);
        settings.page = 1;
        let mut edit = Editor::new(&saved, None);
        edit.choose(Accent::Windows, Some(0x123456));
        settings.look = Some(edit);
        assert_eq!(
            settings.appearance_preview(),
            Some((Appearance::System, Accent::Windows))
        );
        settings.finish_appearance(Some("保存失败".into()));
        assert_eq!(settings.appearance_preview(), None);
        assert_eq!(settings.draft, saved);
        assert_eq!(
            settings.look.as_ref().unwrap().save(false),
            Some(SettingEvent::SaveAppearance(
                Appearance::System,
                Accent::Windows
            ))
        );
        settings.cancel_appearance();
        assert!(settings.look.is_none());
    }
}

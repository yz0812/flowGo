use super::*;
const STEPS: [(&str, &str); 5] = [
    (
        "随时唤起 flowGo",
        "按下快捷键即可在任意桌面窗口上方打开启动器",
    ),
    ("选择首页展示模式", "随时可在设置中心切换，默认推荐收藏宫格"),
    ("应用发现与目录范围", "文件索引默认扫描全部可读固定磁盘"),
    (
        "本地数据与启动偏好",
        "收藏与使用记录只保存在本机，开机启动默认关闭",
    ),
    ("快速帮助与开始使用", "掌握三个快捷键，随时使用 flowGo"),
];
fn choice_card<T: Copy + PartialEq>(
    ui: &mut Ui<'_>,
    value: &mut T,
    option: T,
    title: &str,
    subtitle: &str,
    height: i32,
) {
    let t = ui.theme();
    let active = *value == option;
    let (_, response) = ui
        .column()
        .w_fill()
        .min_h(height)
        .px(15)
        .py(if height < 66 { 7 } else { 13 })
        .gap(4)
        .rounded(12)
        .border(1, if active { t.accent } else { t.border })
        .bg(if active { t.secondary } else { t.surface })
        .when(!active, |c| c.hover(|s| s.bg(t.muted)))
        .children_with_response(|ui| {
            ui.radio(value, option, title);
            ui.text(subtitle)
                .w_fill()
                .text_size(12)
                .line_height(16)
                .muted();
        });
    if response.clicked() {
        *value = option;
    }
}

#[derive(Default)]
pub struct Guide {
    pub portable: bool,
    pub draft: Preferences,
    pub step: usize,
    pub error: Option<String>,
    pub changing: bool,
}
impl Guide {
    pub fn new(p: &Preferences) -> Self {
        let mut draft = p.clone();
        if !draft.onboarded {
            draft.discovery = Discovery::Smart;
        }
        Self {
            draft,
            ..Default::default()
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        hotkey: HotkeyStatus,
        saved: &Preferences,
    ) -> Option<Preferences> {
        let t = ui.theme();
        let mut save = None;
        ui.column()
            .fill()
            .bg(t.background)
            .rounded(20)
            .border(1, t.border)
            .p(1)
            .overflow_hidden()
            .children(|ui| {
                ui.row()
                    .h(70)
                    .px(24)
                    .w_fill()
                    .items_center()
                    .gap(6)
                    .drag_window()
                    .children(|ui| {
                        brand(ui, "flowGo", 30);
                        ui.spacer();
                        if self.step == 2 {
                            ui.text(tr("步骤 3 / 5")).text_size(12).muted();
                        }
                        for i in 0..5 {
                            ui.row()
                                .size(if self.step == i { 24 } else { 8 }, 8)
                                .rounded(4)
                                .bg(if self.step == i { t.accent } else { t.muted })
                                .children(|_| {});
                        }
                    });
                ui.scroll().fill().children(|ui| {
                    ui.column()
                        .w_fill()
                        .px(32)
                        .pt(8)
                        .pb(if self.step == 2 { 0 } else { 10 })
                        .gap(if self.step == 2 && self.error.is_some() {
                            6
                        } else {
                            18
                        })
                        .items_center()
                        .children(|ui| {
                            ui.column().w_fill().items_center().gap(4).children(|ui| {
                                ui.text(tr(STEPS[self.step].0))
                                    .text_size(24)
                                    .font_semibold()
                                    .line_height(32);
                                ui.text(tr(STEPS[self.step].1))
                                    .text_size(14)
                                    .muted()
                                    .line_height(19);
                            });
                            match self.step {
                                0 => {
                                    ui.row()
                                        .w_fill()
                                        .h(97)
                                        .rounded(16)
                                        .gap(14)
                                        .center()
                                        .border(1, t.border)
                                        .bg(crate::contrast::panel(t))
                                        .children(|ui| {
                                            let launcher_label = self.draft.launcher_hotkey_label();
                                            let (left, right) = launcher_label
                                                .rsplit_once(" + ")
                                                .unwrap_or(("", &launcher_label));
                                            for (i, key) in [left, right].iter().enumerate() {
                                                if i == 1 {
                                                    ui.text("+").font_semibold().muted();
                                                }
                                                let color =
                                                    if i == 1 { t.accent } else { t.border };
                                                ui.column()
                                                    .h(47)
                                                    .min_w(88)
                                                    .px(20)
                                                    .center()
                                                    .bg(t.surface)
                                                    .rounded(12)
                                                    .border(1, color)
                                                    .shadow(1, 3, t.border)
                                                    .children(|ui| {
                                                        ui.text(key)
                                                            .text_size(20)
                                                            .font_semibold()
                                                            .mono()
                                                            .text_color(if i == 1 {
                                                                crate::accent_text(t)
                                                            } else {
                                                                t.foreground
                                                            });
                                                    });
                                            }
                                        });
                                    if self.changing {
                                        let mut choice = self
                                            .draft
                                            .hotkeys
                                            .launcher
                                            .is_none()
                                            .then_some(self.draft.shortcut);
                                        let before = choice;
                                        let mut options: Vec<(Option<Shortcut>, String)> =
                                            Vec::new();
                                        if let Some(custom) = self.draft.hotkeys.launcher {
                                            options.push((
                                                None,
                                                language::hotkey_custom_option(&custom.label()),
                                            ));
                                        }
                                        for &(preset, text) in &HOTKEYS {
                                            options.push((Some(preset), text.to_owned()));
                                        }
                                        ui.select(&mut choice, &options)
                                            .w(210)
                                            .aria_label(tr("更改快捷键"));
                                        if choice != before
                                            && let Some(preset) = choice
                                        {
                                            let next_chord = preset.chord();
                                            if let Some(owner) = self.draft.conflicting_hotkey_slot(
                                                flowgo_core::hotkeys::HotkeySlot::Launcher,
                                                next_chord,
                                            ) {
                                                let previous = self.draft.launcher_hotkey();
                                                self.draft.set_hotkey_chord(owner, Some(previous));
                                            }
                                            self.draft.set_hotkey_chord(
                                                flowgo_core::hotkeys::HotkeySlot::Launcher,
                                                Some(next_chord),
                                            );
                                        }
                                    } else if ui.button(tr("更改快捷键")).outline().clicked() {
                                        self.changing = true;
                                    }
                                    if let Some(note) = hotkey.pause_notice() {
                                        let color = if hotkey == HotkeyStatus::ResumeFailed {
                                            t.danger
                                        } else {
                                            t.muted_foreground
                                        };
                                        ui.text(note).text_color(color);
                                    } else if !hotkey.is_active() {
                                        ui.text(tr("唤醒键已被占用。请更改快捷键，或从托盘打开。"))
                                            .text_color(t.danger);
                                    }
                                }
                                1 => {
                                    ui.grid_cols(3).w_fill().gap(12).children(|ui| {
                                        for (mode, title, subtitle) in HOMES {
                                            choice_card(
                                                ui,
                                                &mut self.draft.home,
                                                mode,
                                                tr(title),
                                                tr(subtitle),
                                                83,
                                            );
                                        }
                                    });
                                }
                                2 => {
                                    self.discovery_options(ui);
                                }
                                3 => {
                                    ui.column()
                                        .w_fill()
                                        .bg(t.surface)
                                        .rounded(12)
                                        .border(1, t.border)
                                        .children(|ui| {
                                            settings_row(
                                                ui,
                                                tr("本地数据"),
                                                tr("不会自动上传使用记录或开启外部服务"),
                                                54,
                                                |ui| {
                                                    ui.text(tr("仅本地"))
                                                        .text_color(crate::accent_text(t));
                                                },
                                            );
                                            divider(ui);
                                            let admin = tr("管理员权限（极速 NTFS 索引）");
                                            settings_row(ui, admin, tr("直接读取 NTFS 主文件表和变更日志，加快首次建库和文件变更同步。授权后重启，极速执行、标签页扩展安装和正文沙盒检索将不可用。"), 84, |ui| {
                                                crate::toggle::switch(ui, &mut self.draft.run_as_admin)
                                                    .aria_label(admin);
                                            });
                                            divider(ui);
                                            version::startup(
                                                ui,
                                                self.portable,
                                                &mut self.draft.autostart,
                                                tr("登录后静默驻留后台"),
                                                54,
                                            );
                                            divider(ui);
                                            let label = tr("本地错误日志");
                                            settings_row(
                                                ui,
                                                label,
                                                tr("仅记录脱敏错误码和故障阶段"),
                                                54,
                                                |ui| {
                                                    crate::toggle::switch(
                                                        ui,
                                                        &mut self.draft.errors,
                                                    )
                                                    .aria_label(label);
                                                },
                                            );
                                        });
                                }
                                _ => {
                                    ui.column()
                                        .w_fill()
                                        .bg(t.surface)
                                        .rounded(12)
                                        .border(1, t.border)
                                        .children(|ui| {
                                            let launcher_key = self.draft.launcher_hotkey_label();
                                            for (i, (title, key)) in [
                                                (tr("随时呼出或隐藏启动器"), launcher_key.as_str()),
                                                (tr("打开当前选中项的操作菜单"), "Ctrl + K"),
                                                (tr("关闭菜单或清空搜索"), "Esc"),
                                            ]
                                            .iter()
                                            .enumerate()
                                            {
                                                if i > 0 {
                                                    divider(ui);
                                                }
                                                settings_row(ui, title, "", 44, |ui| {
                                                    ui.kbd(key);
                                                });
                                            }
                                        });
                                }
                            }
                        });
                });
                if let Some(error) = &self.error {
                    ui.row().px(24).pb(8).w_fill().children(|ui| {
                        ui.text(error)
                            .text_color(t.danger)
                            .text_size(12)
                            .w_fill()
                            .line_clamp(2)
                            .tooltip(error);
                    });
                }
                divider(ui);
                ui.row()
                    .w_fill()
                    .h(61)
                    .items_center()
                    .px(24)
                    .gap(8)
                    .bg(t.surface)
                    .rounded_b(19)
                    .children(|ui| {
                        save = self.actions(ui, saved);
                    });
            });
        save
    }

    fn discovery_options(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        let compact = self.error.is_some();
        ui.grid_cols(2).w_fill().gap(10).children(|ui| {
            for (mode, title, subtitle) in [
                (
                    Discovery::Basic,
                    tr("基础模式"),
                    tr("基础来源和指定目录，跳过时使用"),
                ),
                (
                    Discovery::Smart,
                    tr("智能发现（推荐）"),
                    tr("自动收录应用，过滤构建产物"),
                ),
                (
                    Discovery::Review,
                    tr("手动确认"),
                    tr("新发现的应用逐项确认"),
                ),
                (
                    Discovery::Custom,
                    tr("自定义"),
                    tr("按目录规则控制发现范围"),
                ),
            ] {
                choice_card(
                    ui,
                    &mut self.draft.discovery,
                    mode,
                    title,
                    subtitle,
                    if compact { 56 } else { 66 },
                );
            }
        });
        if let Some(path) = ui.file_dialog_result("folder").and_then(|s| s.first())
            && !self.draft.folders.contains(path)
        {
            self.draft
                .folder_rules
                .insert(path.clone(), Default::default());
            self.draft.folders.push(path.clone());
        }
        ui.column().w_fill().gap(8).children(|ui| {
            ui.row()
                .w_fill()
                .items_center()
                .gap(8)
                .px(12)
                .h(if compact { 45 } else { 51 })
                .bg(t.surface)
                .border(1, t.border)
                .rounded(10)
                .children(|ui| {
                    ui.text(tr("当前目录")).text_size(13).font_semibold();
                    let path = self
                        .draft
                        .folders
                        .last()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| tr("未添加目录").into());
                    ui.text(&path)
                        .text_size(13)
                        .w_fill()
                        .truncate()
                        .tooltip(&path);
                    if !self.draft.folders.is_empty()
                        && ui.button(tr("移除")).ghost().clicked()
                        && let Some(path) = self.draft.folders.pop()
                    {
                        self.draft.folder_rules.remove(&path);
                    }
                    if ui.button(tr("选择目录")).outline().clicked() {
                        ui.show_file_dialog("folder", FileDialog::open_folder());
                    }
                });
            let basic = self.draft.discovery == Discovery::Basic;
            let label = tr("从已授权索引发现便携应用");
            let description = if basic {
                tr("基础模式仅使用本机来源和指定目录")
            } else {
                tr("索引未启用时等待授权，不扩大范围或开启 MCP。开启后可能增加本机处理耗时。")
            };
            ui.column()
                .w_fill()
                .rounded(10)
                .border(1, t.border)
                .bg(t.surface)
                .children(|ui| {
                    settings_row(ui, label, description, 58, |ui| {
                        crate::toggle::switch(ui, &mut self.draft.indexed_apps)
                            .disabled(basic)
                            .aria_label(label);
                    });
                });
        });
    }

    fn actions(&mut self, ui: &mut Ui<'_>, saved: &Preferences) -> Option<Preferences> {
        let mut save = None;
        let t = ui.theme();
        let footer = if language::english() {
            t
        } else {
            cpui::Theme {
                font_size: 13.,
                spacing: 8.5,
                ..t
            }
        };
        ui.with_theme(footer, |ui| {
            if ui
                .button(if self.draft.onboarded {
                    tr("取消")
                } else {
                    tr("跳过")
                })
                .ghost()
                .clicked()
            {
                if self.draft.onboarded {
                    ui.close_window();
                } else {
                    let mut skipped = saved.skip_onboarding();
                    skipped.autostart = saved.autostart
                        && flowgo_platform::windows::current_startup_registered().unwrap_or(false);
                    save = Some(skipped);
                }
            }
            ui.spacer();
            if self.step > 0 && ui.button(tr("上一步")).outline().clicked() {
                self.step -= 1;
            }
            if ui
                .button(if self.step < 4 {
                    tr("下一步")
                } else if self.draft.run_as_admin && !flowgo_platform::windows::is_elevated() {
                    tr("开始使用并请求管理员权限")
                } else {
                    tr("开始使用")
                })
                .primary()
                .clicked()
            {
                if self.step < 4 {
                    self.step += 1;
                } else {
                    save = Some(Preferences {
                        onboarded: true,
                        source_options: if !self.draft.onboarded
                            && self.draft.discovery == Discovery::Basic
                        {
                            Default::default()
                        } else {
                            self.draft.source_options.clone()
                        },
                        indexed_apps: self.draft.discovery != Discovery::Basic
                            && self.draft.indexed_apps,
                        ..self.draft.clone()
                    });
                }
            }
        });

        save
    }
}

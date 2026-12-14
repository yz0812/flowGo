use super::*;
const STEPS: [(&str, &str); 5] = [
    (
        "随时唤起 flowGo",
        "按下快捷键即可在任意桌面窗口上方打开启动器",
    ),
    ("选择首页展示模式", "随时可在设置中心切换，默认推荐收藏宫格"),
    ("应用发现与目录范围", "未授权不会扫描全盘，不申请提权"),
    (
        "本地数据与启动偏好",
        "收藏与使用记录只保存在本机，开机启动默认关闭",
    ),
    ("快速帮助与开始使用", "掌握三个快捷键，随时使用 flowGo"),
];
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

    pub fn show(&mut self, ui: &mut Ui<'_>, hotkey_ok: bool) -> Option<Preferences> {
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
                    .h(if self.step == 2 {46} else {70})
                    .px(24)
                    .w_fill()
                    .items_center()
                    .gap(6)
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
                        .pb(10)
                        .gap(if self.step == 2 {10} else {18})
                        .items_center()
                        .children(|ui| {
                            ui.column().w_fill().when(self.step != 2, |c| c.items_center()).gap(4).children(|ui| {
                                ui.text(tr(STEPS[self.step].0))
                                    .text_size(if self.step == 2 {19} else {24})
                                    .font_bold()
                                    .line_height(if self.step == 2 {24} else {32});
                                ui.text(tr(STEPS[self.step].1))
                                    .text_size(14)
                                    .muted()
                                    .line_height(20);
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
                                        .bg(if t.is_dark() || crate::contrast::active(t) {
                                            t.muted
                                        } else {
                                            Color::hex(0xf4f3f1)
                                        })
                                        .children(|ui| {
                                            let (left, right) = self
                                                .draft
                                                .shortcut
                                                .label()
                                                .rsplit_once(" + ")
                                                .unwrap();
                                            for (i, key) in [left, right].iter().enumerate() {
                                                if i == 1 {
                                                    ui.text("+").font_bold().muted();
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
                                                            .text_size(18)
                                                            .font_bold()
                                                            .mono()
                                                            .text_color(if i == 1 {
                                                                t.accent
                                                            } else {
                                                                t.foreground
                                                            });
                                                    });
                                            }
                                        });
                                    if self.changing {
                                        ui.select(&mut self.draft.shortcut, &HOTKEYS)
                                            .w(210)
                                            .aria_label(tr("更改快捷键"));
                                    } else if ui.button(tr("更改快捷键")).outline().clicked() {
                                        self.changing = true;
                                    }
                                    if !hotkey_ok {
                                        ui.text(tr("唤醒键已被占用。请更改快捷键，或从托盘打开。"))
                                            .text_color(t.danger);
                                    }
                                }
                                1 => {
                                    ui.column()
                                        .w_fill()
                                        .bg(t.surface)
                                        .border(1, t.border)
                                        .rounded(12)
                                        .children(|ui| options(ui, &mut self.draft.home, &HOMES));
                                }
                                2 => {
                                    ui.grid_cols(2).w_fill().gap(8).children(|ui| {
                                        for (mode, title, subtitle) in [
                                            (
                                                Discovery::Basic,
                                                tr("基础模式"),
                                                tr("基础来源和指定目录，跳过时使用"),
                                            ),
                                            (
                                                Discovery::Smart,
                                                tr("智能发现（推荐）"),
                                                tr("高分自动加入，中分待审"),
                                            ),
                                            (Discovery::Review, tr("手动确认"), tr("新发现的应用逐项确认")),
                                            (Discovery::Custom, tr("自定义"), tr("按目录规则控制发现范围")),
                                        ] {
                                            let active = self.draft.discovery == mode;
                                            ui.column()
                                                .w_fill()
                                                .h(64)
                                                .p(10)
                                                .gap(4)
                                                .rounded(12)
                                                .border(1, if active { t.accent } else { t.border })
                                                .bg(if active { t.secondary } else { t.surface })
                                                .children(|ui| {
                                                    ui.radio(
                                                        &mut self.draft.discovery,
                                                        mode,
                                                        title,
                                                    );
                                                    ui.text(subtitle).text_size(12).muted();
                                                });
                                        }
                                    });
                                    if let Some(path) =
                                        ui.file_dialog_result("folder").and_then(|s| s.first())
                                        && !self.draft.folders.contains(path)
                                    {
                                        self.draft
                                            .folder_rules
                                            .insert(path.clone(), Default::default());
                                        self.draft.folders.push(path.clone());
                                    }
                                    ui.row().w_fill().items_center().gap(8).px(12).h(44).bg(t.surface).border(1,t.border).rounded(10).children(|ui| {
                                        ui.text(tr("当前目录")).text_size(13).font_semibold();
                                        let path = self
                                            .draft
                                            .folders
                                            .last()
                                            .map(|p| p.display().to_string())
                                            .unwrap_or_else(|| tr("未添加目录").into());
                                        ui.text(path).text_size(13).w_fill().truncate();
                                        if !self.draft.folders.is_empty()
                                            && ui.button(tr("移除")).ghost().clicked()
                                            && let Some(path) = self.draft.folders.pop()
                                        {
                                            self.draft.folder_rules.remove(&path);
                                        }
                                        if ui.button(tr("选择目录")).outline().clicked() {
                                            ui.show_file_dialog(
                                                "folder",
                                                FileDialog::open_folder(),
                                            );
                                        }
                                    });
                                    ui.column().w_fill().rounded(10).border(1,t.border).bg(t.surface).children(|ui| {
                                        settings_row(ui, tr("从已授权索引发现便携应用"),
                                            if self.draft.discovery == Discovery::Basic {
                                                tr("基础模式仅使用本机来源和指定目录")
                                            } else {
                                                tr("索引未启用时等待授权，不扩大范围或开启 MCP。开启后可能增加本机处理耗时。")
                                            }, 58, |ui| {
                                                ui.switch(&mut self.draft.indexed_apps, "")
                                                    .disabled(self.draft.discovery == Discovery::Basic)
                                                    .aria_label(tr("从已授权索引发现便携应用"));
                                            });
                                    });
                                }
                                3 => {
                                    ui.column()
                                        .w_fill()
                                        .bg(t.surface)
                                        .rounded(12)
                                        .border(1, t.border)
                                        .children(|ui| {
                                            row(
                                                ui,
                                                tr("本地数据"),
                                                tr("不会自动上传使用记录或开启外部服务"),
                                                |ui| {
                                                    ui.text(tr("仅本地")).text_color(t.accent);
                                                },
                                            );
                                            divider(ui);
                                            version::startup(ui,self.portable,&mut self.draft.autostart,tr("登录后静默驻留后台"));
                                            divider(ui);
                                            toggle(
                                                ui,
                                                tr("本地错误日志"),
                                                tr("仅记录脱敏错误码和故障阶段"),
                                                &mut self.draft.errors,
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
                                            for (i, (title, key)) in [
                                                (
                                                    tr("随时呼出或隐藏启动器"),
                                                    self.draft.shortcut.label(),
                                                ),
                                                (tr("打开当前选中项的操作菜单"), "Ctrl + K"),
                                                (tr("关闭菜单或清空搜索"), "Esc"),
                                            ]
                                            .iter()
                                            .enumerate()
                                            {
                                                if i > 0 {
                                                    divider(ui);
                                                }
                                                row(ui, title, "", |ui| {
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
                        ui.text(error).text_color(t.danger).text_size(12).w_fill();
                    });
                }
                divider(ui);
                ui.row()
                    .w_fill()
                    .h(61)
                    .items_center()
                    .px(24)
                    .gap(10)
                    .bg(t.surface)
                    .rounded_b(19)
                    .children(|ui| {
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
                                save = Some(Preferences {
                                    onboarded: true,
                                    language: self.draft.language,
                                    source_options: Default::default(),
                                    ..Default::default()
                                });
                            }
                        }
                        ui.spacer();
                        if self.step > 0 && ui.button(tr("上一步")).outline().clicked() {
                            self.step -= 1;
                        }
                        if ui
                            .button(if self.step < 4 {
                                tr("下一步")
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
                                    source_options: if !self.draft.onboarded && self.draft.discovery == Discovery::Basic {
                                        Default::default()
                                    } else { self.draft.source_options.clone() },
                                    indexed_apps: self.draft.discovery != Discovery::Basic && self.draft.indexed_apps,
                                    ..self.draft.clone()
                                });
                            }
                        }
                    });
            });
        save
    }
}

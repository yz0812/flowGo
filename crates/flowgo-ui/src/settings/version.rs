use super::*;
mod update;
use flowgo_core::portable::DisplayProfile;
pub use update::UpdateAction;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DisplayAction {
    Inspect(PathBuf),
    ProgramDirectory,
    Apply,
    Save,
    Cancel,
}

#[derive(Default)]
pub(super) struct Version {
    update: Option<update::Review>,
    review: Option<(PathBuf, Option<DisplayProfile>)>,
    notice: Option<Result<String, String>>,
}

fn labels(profile: DisplayProfile) -> [&'static str; 3] {
    [
        match profile.appearance {
            Appearance::System => tr("跟随系统"),
            Appearance::Light => tr("浅色"),
            Appearance::Dark => tr("深色"),
        },
        match profile.home {
            Home::Grid => tr("收藏宫格"),
            Home::List => tr("命令列表"),
            Home::Minimal => tr("极简空框"),
        },
        if profile.hide_on_blur {
            tr("开启")
        } else {
            tr("已关闭")
        },
    ]
}

pub(super) fn startup(ui: &mut Ui<'_>, portable: bool, on: &mut bool, desc: &str, height: i32) {
    let label = tr("Windows 开机自启动");
    let detail = if portable {
        tr("便携版不会修改本机的开机启动设置。")
    } else {
        desc
    };
    settings_row(ui, label, detail, height, |ui| {
        if portable {
            ui.text(tr("不可用")).muted().text_size(13);
        } else {
            crate::toggle::switch(ui, on).aria_label(label);
        }
    });
}

// Use the compact Chinese action font while retaining English button sizing.
fn action_theme(t: cpui::Theme) -> cpui::Theme {
    if language::english() {
        t
    } else {
        cpui::Theme {
            font_size: 12.,
            ..t
        }
    }
}

fn back(ui: &mut Ui<'_>) -> bool {
    let t = ui.theme();
    let theme = if language::english() {
        t
    } else {
        cpui::Theme {
            font_size: 13.,
            spacing: 10.5,
            ..t
        }
    };
    ui.with_theme(theme, |ui| ui.button(tr("返回")).outline().clicked())
}

impl Settings {
    pub fn version_open(&self) -> bool {
        self.page == 10
    }
    pub fn review_display(&mut self, path: PathBuf, display: Option<DisplayProfile>) {
        self.page = 10;
        self.close_update();
        self.version.notice = None;
        self.version.review = Some((path, display));
    }
    pub fn finish_display(&mut self, notice: Option<Result<String, String>>) {
        self.version.review = None;
        self.version.notice = notice;
    }
    pub fn reviewing_display(&self) -> bool {
        self.page == 10 && self.version.review.is_some()
    }
    pub(super) fn version_page(
        &mut self,
        ui: &mut Ui<'_>,
        status: &Status<'_>,
    ) -> Option<SettingEvent> {
        let mut action = None;
        let mut automatic_update = None;
        let locked = status.read_only;
        if !locked
            && let Some(file) = ui
                .file_dialog_result("offline-installer")
                .and_then(|items| items.first())
        {
            return Some(SettingEvent::Update(UpdateAction::Select(file.clone())));
        }
        if let Some(review) = &self.version.update {
            return review.show(ui, locked, self.portable);
        }
        if !locked
            && self.version.review.is_none()
            && let Some(path) = ui
                .file_dialog_result("display-directory")
                .and_then(|paths| paths.first())
        {
            action = Some(DisplayAction::Inspect(path.clone()));
        }
        let t = ui.theme();
        let active = self.version.review.is_some();
        let compact = ui.window_size().1 < 600.0;
        ui.column().fill().children(|ui| {
            ui.row()
                .w_fill()
                .h(if compact { 58 } else { 68 })
                .px(22)
                .gap(12)
                .items_center()
                .children(|ui| {
                    if active && back(ui) {
                        action = Some(DisplayAction::Cancel);
                    }
                    ui.column().w_fill().gap(3).children(|ui| {
                        ui.text(if active {
                            tr("设置中心  ·  便携目录确认")
                        } else {
                            tr("设置中心  ·  版本与便携")
                        })
                        .muted()
                        .text_size(12);
                        ui.text(if active {
                            tr("便携版 · 目录确认")
                        } else {
                            tr("版本与便携")
                        })
                        .text_size(20)
                        .font_semibold();
                    });
                    ui.text(if locked {
                        tr("只读安全模式")
                    } else if active {
                        tr("已通过可写性检查")
                    } else if status.auto_update_enabled
                        && status.automatic_update_available
                        && !self.portable
                    {
                        tr("自动更新已开启")
                    } else {
                        tr("自动更新已关闭")
                    })
                    .text_color(crate::accent_text(t))
                    .text_size(12);
                });
            divider(ui);
            ui.scroll().fill().children(|ui| {
                ui.column()
                    .w_fill()
                    .px(25)
                    .py(if compact { 8 } else { 16 })
                    .gap(if active && !compact { 16 } else { 8 })
                    .children(|ui| {
                        if let Some((path, profile)) = &self.version.review {
                            group(ui, tr("所选目录"), |ui| {
                                row(
                                    ui,
                                    &path.to_string_lossy(),
                                    if profile.is_some() {
                                        tr("已找到 display-profile.json，确认后才会应用。")
                                    } else {
                                        tr("尚未保存显示设置。确认后创建 display-profile.json。")
                                    },
                                    |_| {},
                                );
                            });
                            let local = labels(DisplayProfile::from(&self.draft));
                            let remote = profile.map(labels).unwrap_or([tr("尚未保存"); 3]);
                            group(ui, tr("本机设置与便携设置对比"), |ui| {
                                for (i, name) in [tr("外观"), tr("首页布局"), tr("失焦隐藏")].iter().enumerate()
                                {
                                    if i != 0 {
                                        divider(ui);
                                    }
                                    ui.row()
                                        .w_fill()
                                        .min_h(if compact { 52 } else { 74 })
                                        .items_center()
                                        .gap(12)
                                        .px(16)
                                        .children(|ui| {
                                            ui.text(name).w(80).text_size(14).font_semibold();
                                            for (title, value, highlight) in [
                                                (tr("本机当前设置"), local[i], false),
                                                (tr("所选目录"), remote[i], profile.is_some()),
                                            ] {
                                                ui.column().w_fill().gap(4).children(|ui| {
                                                    ui.text(title).text_size(12).muted();
                                                    ui.text(value)
                                                        .text_size(14)
                                                        .font_semibold()
                                                        .text_color(
                                                            if highlight {
                                                                crate::accent_text(t)
                                                            } else {
                                                                t.foreground
                                                            },
                                                        );
                                                });
                                            }
                                        });
                                }
                            });
                            ui.text(tr("只传递以上三项。收藏、历史、路径和访问授权保留在本机。"))
                                .w_fill()
                                .text_size(13)
                                .muted();
                        } else {
                            group(ui, tr("当前程序版本与更新"), |ui| {
                                settings_row(
                                    ui,
                                    &format!(
                                        "flowGo  {}  ·  {}",
                                        env!("CARGO_PKG_VERSION"),
                                        if self.portable {
                                            tr("便携版")
                                        } else {
                                            tr("桌面版")
                                        }
                                    ),
                                    if self.publisher_pinned {
                                        tr("手动检查 Windows x64 稳定版。")
                                    } else {
                                        tr("本地预览未配置可信发布者，只能检查文件。")
                                    },
                                    62,
                                    |ui| {
                                        if ui.with_theme(action_theme(t), |ui| {
                                            ui.button(tr("选择更新包"))
                                                .primary()
                                                .disabled(locked)
                                                .clicked()
                                        }) {
                                            update::choose(ui);
                                        }
                                    },
                                );
                                divider(ui);
                                settings_row(
                                    ui,
                                    tr("本地校验"),
                                    tr("版本、发布者签名和安装文件摘要均通过校验后，方可更换版本。"),
                                    46,
                                    |_| {},
                                );
                                divider(ui);
                                settings_row(
                                    ui,
                                    tr("静默自动更新"),
                                    tr("默认关闭。开启后在后台下载并校验更新，应用空闲时静默安装并重启。"),
                                    62,
                                    |ui| {
                                        let mut enabled = status.auto_update_enabled;
                                        if crate::toggle::switch(ui, &mut enabled)
                                            .aria_label(tr("静默自动更新"))
                                            .disabled(locked || self.portable || !status.automatic_update_available)
                                            .changed()
                                        {
                                            automatic_update = Some(SettingEvent::AutomaticUpdate(enabled));
                                        }
                                    },
                                );
                                ui.text(tr("联网声明：开启后会连接更新服务器查询版本信息，并在有新版本时下载安装包。"))
                                    .w_fill()
                                    .mx(16)
                                    .mb(6)
                                    .text_size(12)
                                    .muted();
                                ui.text(if self.portable {
                                    tr("便携版不支持自动更新，请手动选择更新包。")
                                } else if locked {
                                    tr("只读安全模式下自动更新已暂停。")
                                } else if !status.automatic_update_available {
                                    tr("当前构建未配置可信更新源或更新配置已损坏，自动更新不可用。")
                                } else if !status.auto_update_enabled {
                                    tr("自动更新已关闭")
                                } else {
                                    tr(status.auto_update_status.unwrap_or("自动更新已开启"))
                                })
                                .w_fill()
                                .mx(16)
                                .mb(10)
                                .text_size(12)
                                .muted();
                            });
                            group(ui, tr("便携显示设置"), |ui| {
                                settings_row(
                                    ui,
                                    tr("选择可写目录"),
                                    tr("先核对显示差异，确认后再保存或使用。"),
                                    60,
                                    |ui| {
                                        if self.portable
                                            && ui
                                                .button(tr("使用程序目录"))
                                                .outline()
                                                .disabled(locked)
                                                .clicked()
                                        {
                                            action = Some(DisplayAction::ProgramDirectory);
                                        }
                                        if ui.with_theme(action_theme(t), |ui| {
                                            ui.button(tr("选择目录"))
                                                .primary()
                                                .disabled(locked)
                                                .clicked()
                                        }) {
                                            ui.show_file_dialog(
                                                "display-directory",
                                                FileDialog::open_folder(),
                                            );
                                        }
                                    },
                                );
                                divider(ui);
                                ui.row().w_fill().gap(12).p(14).children(|ui| {
                                    for (title, text) in [
                                        (tr("随目录携带"), tr("外观、首页布局、失焦隐藏")),
                                        (tr("只留在本机"), tr("收藏、历史、路径、授权、凭据和缓存")),
                                    ] {
                                        ui.column()
                                            .w_fill()
                                            .min_h(90)
                                            .rounded(10)
                                            .p(12)
                                            .gap(8)
                                            .border(1, t.border)
                                            .children(|ui| {
                                                ui.text(title).text_size(14).font_semibold();
                                                ui.text(text).text_size(13).w_fill().muted();
                                            });
                                    }
                                });
                            });
                            if let Some(message) = &self.version.notice {
                                let (text, color) = match message {
                                    Ok(s) => (s, crate::accent_text(t)),
                                    Err(s) => (s, t.danger),
                                };
                                ui.text(text).text_color(color).w_fill().text_size(13);
                            }
                        }
                    });
            });
            if let Some((_, profile)) = &self.version.review {
                divider(ui);
                ui.with_theme(action_theme(t), |ui| {
                    ui.row()
                        .w_fill()
                        .h(if compact { 56 } else { 91 })
                        .items_center()
                        .px(if compact { 20 } else { 39 })
                        .gap(8)
                        .children(|ui| {
                            // Keep the write operation separate from the import action.
                            if profile.is_some() && ui
                                .button(tr("用本机设置覆盖文件"))
                                .outline()
                                .disabled(locked)
                                .clicked()
                            {
                                action = Some(DisplayAction::Save);
                            }
                            ui.spacer();
                            if ui.button(tr("取消")).outline().clicked() {
                                action = Some(DisplayAction::Cancel);
                            }
                            let (label, confirm) = if profile.is_some() {
                                (tr("使用便携设置"), DisplayAction::Apply)
                            } else {
                                (tr("保存显示设置"), DisplayAction::Save)
                            };
                            if ui.button(label).primary().disabled(locked).clicked() {
                                action = Some(confirm);
                            }
                        });
                });
            }
        });
        automatic_update.or_else(|| action.map(SettingEvent::Display))
    }
}

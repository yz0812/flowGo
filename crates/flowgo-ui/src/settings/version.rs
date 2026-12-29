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
pub enum OnlineUpdate {
    #[default]
    Idle,
    Checking,
    Latest(String),
    Available(String),
    Downloading,
    Failed(&'static str),
    Downloaded(PathBuf),
    Replaced(PathBuf),
}

#[derive(Default)]
pub(super) struct Version {
    online: OnlineUpdate,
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
    pub fn checking_release(&self) -> bool {
        matches!(self.version.online, OnlineUpdate::Checking)
    }

    pub fn has_available_update(&self) -> bool {
        matches!(self.version.online, OnlineUpdate::Available(_))
    }

    pub fn open_version(&mut self) {
        self.leave_subpage();
        self.hotkeys.clear_transient();
        self.close_overview();
        self.close_recovery();
        self.page = 10;
        self.mcp.reset();
        self.filter.clear();
        self.confirm = None;
    }

    pub fn set_online_update(&mut self, state: OnlineUpdate) {
        self.version.online = state;
    }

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
    fn release_card(
        &self,
        ui: &mut Ui<'_>,
        locked: bool,
        busy: bool,
        online: &mut Option<UpdateAction>,
    ) {
        group(ui, tr("GitHub 稳定版"), |ui| {
            let state = &self.version.online;
            let hint = match state {
                OnlineUpdate::Idle if self.portable => {
                    tr("检查更新后可下载便携包，备份并替换原目录中的程序。")
                }
                OnlineUpdate::Idle => {
                    tr("点击检查更新，从 GitHub 获取最新的 Windows x64 安装包信息。")
                }
                OnlineUpdate::Checking => tr("正在查询 GitHub 最新版本…"),
                OnlineUpdate::Latest(_) => tr("暂无可用更新。"),
                OnlineUpdate::Available(_) if self.portable => {
                    tr("仅校验 GitHub 摘要，未验证发布者签名。更新后请手动重启。")
                }
                OnlineUpdate::Available(_) => tr("下载并校验安装包。有可信签名时可在确认后安装。"),
                OnlineUpdate::Downloading => tr("正在下载并核对 SHA-256…"),
                OnlineUpdate::Failed(reason) => tr(reason),
                OnlineUpdate::Downloaded(_) => {
                    tr("安装包已下载，未验证发布者签名。请核对来源后手动安装。")
                }
                OnlineUpdate::Replaced(_) => {
                    tr("便携版已更新。请退出后重新打开原程序。备份目录如下。")
                }
            };
            let mut title = format!(
                "flowGo  {}  ·  {}",
                env!("CARGO_PKG_VERSION"),
                if self.portable {
                    tr("便携版")
                } else {
                    tr("桌面版")
                }
            );
            if let OnlineUpdate::Available(v) | OnlineUpdate::Latest(v) = state {
                title.push_str(&format!("  ·  GitHub  {v}"));
            }
            settings_row(ui, &title, hint, 62, |ui| {
                if matches!(state, OnlineUpdate::Available(_))
                    && ui
                        .button(if self.portable {
                            tr("备份并更新")
                        } else {
                            tr("下载安装包")
                        })
                        .primary()
                        .disabled(locked)
                        .clicked()
                {
                    *online = Some(UpdateAction::Download);
                }
            });
            if let OnlineUpdate::Downloaded(path) | OnlineUpdate::Replaced(path) = state {
                ui.column().w_fill().px(16).py(8).children(|ui| {
                    ui.text(&path.display().to_string())
                        .w_fill()
                        .text_size(12)
                        .muted();
                });
            }
            divider(ui);
            let t = ui.theme();
            let silent_label = tr("空闲时自动静默更新");
            let silent_desc = if self.portable {
                tr("系统空闲且处于后台时自动检查并替换便携版，完成后静默重启。")
            } else if self.publisher_pinned {
                tr("系统空闲且处于后台时自动下载、校验签名并静默升级，完成后后台重启。")
            } else {
                tr("当前为未签名预览构建，开启后仅保存偏好，不会自动执行未签名安装包。")
            };
            ui.row()
                .w_fill()
                .min_h(58)
                .items_center()
                .px(16)
                .py(8)
                .gap(12)
                .children(|ui| {
                    ui.column().w_fill().gap(4).children(|ui| {
                        ui.row().items_center().gap(6).children(|ui| {
                            ui.text(silent_label).font_medium().text_size(14);
                            let (_, help_response) = ui
                                .row()
                                .size(16, 16)
                                .rounded(8)
                                .border(1, t.muted_foreground)
                                .center()
                                .hover(|s| s.border(1, t.foreground))
                                .children_with_response(|ui| {
                                    ui.text("?").text_size(11).muted();
                                });
                            ui.tooltip(
                                &help_response,
                                tr(
                                    "开启后，当系统持续空闲 10 分钟且 flowGo 处于后台时，自动检查、校验并静默安装 GitHub 稳定版更新，完成后自动在后台重启。",
                                ),
                            );
                        });
                        ui.text(silent_desc)
                            .text_size(12)
                            .muted()
                            .w_fill()
                            .line_clamp(2);
                    });
                    let mut silent = self.draft.auto_silent_update;
                    if crate::toggle::switch(ui, &mut silent)
                        .aria_label(silent_label)
                        .disabled(locked)
                        .changed()
                    {
                        *online = Some(UpdateAction::SetAutoSilentUpdate(silent));
                    }
                });
            if !self.portable {
                divider(ui);
                settings_row(
                    ui,
                    tr("本地校验"),
                    if self.publisher_pinned {
                        tr("版本、发布者签名和安装文件摘要均通过校验后，方可更换版本。")
                    } else {
                        tr("本地预览未配置可信发布者，只能检查文件。")
                    },
                    54,
                    |ui| {
                        if ui
                            .button(tr("选择更新包"))
                            .outline()
                            .disabled(locked || busy)
                            .clicked()
                        {
                            update::choose(ui);
                        }
                    },
                );
            }
        });
    }

    pub(super) fn version_page(
        &mut self,
        ui: &mut Ui<'_>,
        status: &Status<'_>,
    ) -> Option<SettingEvent> {
        let mut action = None;
        let mut online = None;
        let busy = matches!(
            self.version.online,
            OnlineUpdate::Checking | OnlineUpdate::Downloading
        );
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
                            tr("设置中心  ·  查看版本")
                        })
                        .muted()
                        .text_size(12);
                        ui.text(if active {
                            tr("便携版 · 目录确认")
                        } else {
                            tr("查看版本")
                        })
                        .text_size(20)
                        .font_semibold();
                    });
                    if locked || active {
                        ui.text(if locked {
                            tr("只读安全模式")
                        } else {
                            tr("已通过可写性检查")
                        })
                        .text_color(crate::accent_text(t))
                        .text_size(12);
                    } else if busy {
                        if ui.button(tr("取消")).outline().clicked() {
                            online = Some(UpdateAction::Cancel);
                        }
                    } else if !matches!(self.version.online, OnlineUpdate::Replaced(_))
                        && ui.button(tr("检查更新")).primary().clicked()
                    {
                        online = Some(UpdateAction::Check);
                    }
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
                                for (i, name) in [tr("外观"), tr("首页布局"), tr("失焦隐藏")]
                                    .iter()
                                    .enumerate()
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
                                                        .text_color(if highlight {
                                                            crate::accent_text(t)
                                                        } else {
                                                            t.foreground
                                                        });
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
                            self.release_card(ui, locked, busy, &mut online);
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
                                        (
                                            tr("只留在本机"),
                                            tr("收藏、历史、路径、授权、凭据和缓存"),
                                        ),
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
                            if profile.is_some()
                                && ui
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
        online
            .map(SettingEvent::Update)
            .or_else(|| action.map(SettingEvent::Display))
    }
}

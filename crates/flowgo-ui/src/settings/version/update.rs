use super::*;
use crate::language;
use flowgo_core::update::Verification;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateAction {
    Check,
    Download,
    SetAutoSilentUpdate(bool),
    Select(PathBuf),
    Install,
    Cancel,
}

pub(super) struct Review {
    path: PathBuf,
    result: Option<Result<Verification, &'static str>>,
}

pub(super) fn choose(ui: &mut Ui<'_>) {
    ui.show_file_dialog(
        "offline-installer",
        FileDialog::open_file().filter(tr("flowGo 安装包"), &["exe"]),
    );
}

impl Settings {
    pub fn check_update(
        &mut self,
        path: PathBuf,
        result: Option<Result<Verification, &'static str>>,
    ) {
        self.page = 10;
        self.version.review = None;
        self.version.notice = None;
        self.version.update = Some(Review { path, result });
    }

    pub fn has_update(&self) -> bool {
        self.version.update.is_some()
    }

    pub fn reviewing_update(&self) -> bool {
        self.version_open() && self.has_update()
    }

    pub fn close_update(&mut self) {
        self.version.update = None;
    }
}

#[test]
fn untrusted_notes_are_hidden_and_display_reviews_are_exclusive() {
    let mut report = Verification {
        version: [99, 99, 99],
        size: 1,
        trusted: false,
        compatible: true,
        intact: true,
        notes: Some(("claim".into(), "permission".into())),
    };
    assert!(notes(&report).is_none());
    report.trusted = true;
    assert_eq!(notes(&report), report.notes.as_ref());
    let mut s = Settings::default();
    let file = PathBuf::from("setup.exe");
    s.review_display(PathBuf::from("display"), None);
    s.check_update(file, Some(Ok(report)));
    assert!(!s.reviewing_display() && s.reviewing_update());
    s.review_display(PathBuf::from("display"), None);
    assert!(s.reviewing_display() && !s.has_update());
}

fn notes(report: &Verification) -> Option<&(String, String)> {
    report.notes.as_ref().filter(|_| report.trusted)
}

fn check(ui: &mut Ui<'_>, title: &str, desc: &str, pass: bool) {
    let t = ui.theme();
    let compact = ui.window_size().1 < 600.0;
    settings_row(
        ui,
        title,
        if compact { "" } else { desc },
        if compact { 36 } else { 56 },
        |ui| {
            ui.text(if pass {
                tr("已通过")
            } else {
                tr("未通过")
            })
            .text_size(12)
            .font_semibold()
            .text_color(if pass {
                crate::accent_text(t)
            } else {
                t.danger
            });
        },
    );
}

impl Review {
    pub(super) fn show(
        &self,
        ui: &mut Ui<'_>,
        locked: bool,
        portable: bool,
    ) -> Option<SettingEvent> {
        let t = ui.theme();
        let mut event = None;
        let result = self.result.as_ref();
        let passed = result.is_some_and(|r| r.as_ref().is_ok_and(Verification::accepted));
        let compact = ui.window_size().1 < 600.0;
        let blocked = locked || !passed || portable;
        let status = match result {
            None => tr("正在核对安装文件、版本和发布者…"),
            Some(Err(e)) => tr(e),
            Some(Ok(s)) if !s.trusted => tr("发布者不受信任，已拒绝此更新包。未执行安装程序。"),
            Some(Ok(s)) if !s.intact => tr("安装文件与签名清单不符，请重新获取。"),
            Some(Ok(s)) if !s.compatible => tr("版本、平台或更新渠道不符，已拒绝此更新包。"),
            _ if portable => tr("便携版不运行安装向导，请使用对应的便携压缩包。"),
            _ => tr("校验通过。选择安装将退出 flowGo，随后打开安装向导。"),
        };
        ui.column().fill().children(|ui| {
            ui.row()
                .w_fill()
                .h(if compact { 54 } else { 68 })
                .px(22)
                .items_center()
                .gap(12)
                .children(|ui| {
                    if back(ui) {
                        event = Some(UpdateAction::Cancel);
                    }
                    ui.column().w_fill().gap(3).children(|ui| {
                        ui.text(tr("查看版本 · 本地校验")).text_size(12).muted();
                        ui.text(tr("检查更新")).text_size(20).font_semibold();
                    });
                    ui.text(tr("稳定渠道 · Windows x64")).text_size(12).muted();
                });
            divider(ui);
            ui.scroll().fill().children(|ui| {
                ui.column()
                    .w_fill()
                    .px(24)
                    .py(if compact { 8 } else { 16 })
                    .gap(if compact { 8 } else { 14 })
                    .children(|ui| {
                        let color = if result.is_none() {
                            t.muted_foreground
                        } else if passed {
                            crate::accent_text(t)
                        } else {
                            t.danger
                        };
                        ui.row()
                            .w_fill()
                            .rounded(12)
                            .border(1, color)
                            .gap(10)
                            .items_center()
                            .p(if compact { 9 } else { 14 })
                            .children(|ui| {
                                ui.text(status)
                                    .w_fill()
                                    .text_size(14)
                                    .font_semibold()
                                    .text_color(color);
                            });
                        group(ui, tr("已选安装包"), |ui| {
                            let version = env!("CARGO_PKG_VERSION");
                            let summary = match result {
                                Some(Ok(v)) if v.trusted => {
                                    language::installer_version(version, &v.label(), v.size)
                                }
                                Some(Ok(v)) => language::installer_unverified(version, v.size),
                                _ => language::installer_current(version),
                            };
                            settings_row(ui, &self.path.to_string_lossy(), &summary, 54, |_| {});
                            if let Some(Ok(v)) = result {
                                let notes = notes(v);
                                for (title, details) in [
                                    (tr("变更摘要"), notes.map(|(a, _)| a.as_str())),
                                    (tr("权限差异"), notes.map(|(_, b)| b.as_str())),
                                ] {
                                    divider(ui);
                                    ui.row()
                                        .w_fill()
                                        .min_h(38)
                                        .items_center()
                                        .gap(12)
                                        .px(16)
                                        .py(6)
                                        .children(|ui| {
                                            ui.text(title).w(96).text_size(13).muted();
                                            ui.text(
                                                details.unwrap_or(tr("未验证来源，已隐藏声明")),
                                            )
                                            .w_fill()
                                            .text_size(13);
                                        });
                                }
                            }
                        });
                        if let Some(Ok(v)) = result {
                            group(ui, tr("本地安全校验结果"), |ui| {
                                check(
                                    ui,
                                    tr("发布者签名"),
                                    tr("使用程序内置的发布者公钥校验离线清单。"),
                                    v.trusted,
                                );
                                divider(ui);
                                check(
                                    ui,
                                    tr("版本、架构与渠道"),
                                    tr("只接受高于当前版本的 Windows x64 稳定版。"),
                                    v.compatible,
                                );
                                divider(ui);
                                check(
                                    ui,
                                    tr("安装文件完整性"),
                                    tr("核对文件大小和清单中的 SHA-256。"),
                                    v.intact,
                                );
                            });
                        }
                    });
            });
            divider(ui);
            ui.with_theme(action_theme(t), |ui| {
                ui.row()
                    .w_fill()
                    .h(if compact { 54 } else { 84 })
                    .px(if compact { 20 } else { 38 })
                    .items_center()
                    .gap(8)
                    .children(|ui| {
                        ui.spacer();
                        if ui.button(tr("取消")).outline().clicked() {
                            event = Some(UpdateAction::Cancel);
                        }
                        if ui
                            .button(tr("重新选择"))
                            .outline()
                            .disabled(locked)
                            .clicked()
                        {
                            choose(ui);
                        }
                        if blocked {
                            ui.button(tr("安装")).outline().disabled(true);
                        } else if ui.button(tr("安装")).primary().clicked() {
                            event = Some(UpdateAction::Install);
                        }
                    });
            });
        });
        event.map(SettingEvent::Update)
    }
}

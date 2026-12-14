use super::*;
use std::collections::BTreeSet;

impl Overview {
    pub(super) fn actions(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &Preferences,
        event: &mut Option<SettingEvent>,
    ) {
        group(ui, tr("缓存与恢复"), |ui| {
            let locked = s.read_only;
            let drive = p.files.roots.iter().find_map(|r| r.drive());
            let running =
                p.files.enabled && drive.is_some() && !s.paused && s.index_error.is_none();
            ui.row()
                .w_fill()
                .items_center()
                .p(12)
                .gap(8)
                .children(|ui| {
                    if ui
                        .button(tr("清理缓存"))
                        .outline()
                        .disabled(locked || s.scanning)
                        .clicked()
                    {
                        self.note = None;
                        self.review = Some(Review::Clear(p.files.clone()));
                    }
                    if ui
                        .button(tr("按卷重建"))
                        .outline()
                        .disabled(locked || !running)
                        .clicked()
                        && let Some(d) = drive
                    {
                        self.note = None;
                        self.review = Some(Review::Rebuild(p.files.clone(), d));
                    }
                    if p.files.enabled
                        && drive.is_some()
                        && ui
                            .button(if s.paused {
                                tr("恢复索引")
                            } else {
                                tr("暂停索引")
                            })
                            .outline()
                            .disabled(locked)
                            .clicked()
                    {
                        *event = Some(SettingEvent::IndexRun(!s.paused));
                    }
                });
            divider(ui);
            let mut mode = locked;
            settings_row(
                ui,
                tr("只读安全模式"),
                tr("暂停配置和使用历史写入，停用剪贴板、书签和 MCP 连接。"),
                56,
                |ui| {
                    if ui
                        .switch(&mut mode, "")
                        .aria_label(tr("只读安全模式"))
                        .disabled(s.damaged)
                        .changed()
                    {
                        *event = Some(SettingEvent::ReadOnly(mode));
                    }
                },
            );
        });
    }

    pub(super) fn review(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &Preferences,
    ) -> Option<SettingEvent> {
        let review = self.review.as_mut()?;
        let mut action = None;
        let mut cancel = false;
        let t = ui.theme();
        let mut disabled = s.read_only;
        let title = match review {
            Review::Clear(scope) => {
                disabled |= s.scanning || *scope != p.files;
                group(ui, tr("确认清理本机缓存"), |ui| {
                    settings_row(
                        ui,
                        tr("应用缓存"),
                        tr("可重建条目会重新扫描。保留绑定、异常和修复记录。"),
                        60,
                        |ui| {
                            ui.text(size(self.data.app_cache)).font_semibold();
                        },
                    );
                    divider(ui);
                    settings_row(
                        ui,
                        tr("文件索引缓存"),
                        tr("清理快照，保留允许的变更历史。暂停期间不会恢复扫描。"),
                        60,
                        |ui| {
                            ui.text(size(self.data.index_cache)).font_semibold();
                        },
                    );
                });
                ui.text(tr("不删除原文件、日志、收藏或剪贴板历史，不改变目录授权。重建后的缓存会重新占用空间。")).w_fill().line_clamp(3).text_size(13);
                tr("确认清理")
            }
            Review::Rebuild(scope, drive) => {
                let drives = scope
                    .roots
                    .iter()
                    .filter_map(|r| r.drive())
                    .collect::<BTreeSet<_>>();
                let choices = drives
                    .into_iter()
                    .map(|v| {
                        let count = scope.roots.iter().filter(|r| r.drive() == Some(v)).count();
                        (v, language::drive_roots(char::from(v), count))
                    })
                    .collect::<Vec<_>>();
                disabled |= s.paused
                    || s.index_error.is_some()
                    || !p.files.enabled
                    || *scope != p.files
                    || !choices.iter().any(|v| v.0 == *drive);
                group(ui, tr("按卷重建索引"), |ui| {
                    ui.column().w_fill().p(14).gap(10).children(|ui| {
                        ui.select(drive, &choices)
                            .w_fill()
                            .aria_label(tr("选择授权卷"));
                        for r in scope.roots.iter().filter(|r| r.drive() == Some(*drive)) {
                            let label = format!("@{} · {}", r.alias, r.path.display());
                            ui.text(&label)
                                .text_size(13)
                                .w_fill()
                                .truncate()
                                .tooltip(&label);
                        }
                    });
                });
                ui.text(tr("只重新扫描所选盘的已授权目录，保留排除规则和其他盘的监听。更新过程中可在诊断页暂停索引。")).text_size(13).w_fill().line_clamp(3);
                tr("确认重建")
            }
        };
        if disabled {
            ui.text(tr("来源或状态已变化，请返回后重新选择。"))
                .text_size(13)
                .text_color(t.danger);
        }
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.spacer();
            if ui.button(tr("取消")).outline().clicked() {
                cancel = true;
            }
            if ui.button(title).primary().disabled(disabled).clicked() {
                action = Some(match review {
                    Review::Clear(_) => SettingEvent::ClearCaches,
                    Review::Rebuild(_, drive) => SettingEvent::RebuildVolume(*drive),
                });
            }
        });
        if cancel {
            self.review = None;
        }
        action
    }
}

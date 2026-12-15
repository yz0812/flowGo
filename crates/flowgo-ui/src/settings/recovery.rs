use super::*;
mod points;
pub use points::Choice;
pub(super) use points::Points;
impl Settings {
    pub(super) fn recovery(
        &mut self,
        ui: &mut Ui<'_>,
        status: &Status<'_>,
        event: &mut Option<SettingEvent>,
    ) {
        let t = ui.theme();
        group(ui, tr("本地备份与导出"), |ui| {
            ui.row().w_fill().p(14).gap(12).children(|ui| {
                for (included, label, content) in [
                    (true, tr("包含在备份中"), tr("基础配置、固定收藏、应用别名")),
                    (
                        false,
                        tr("自动排除"),
                        tr("历史、启动参数、路径、日志、凭据和授权"),
                    ),
                ] {
                    ui.column()
                        .w_fill()
                        .min_h(78)
                        .rounded(10)
                        .border(1, t.border)
                        .gap(6)
                        .p(12)
                        .children(|ui| {
                            ui.row().items_center().gap(6).children(|ui| {
                                ui.icon(if included { Icon::Check } else { Icon::Close })
                                    .size(14)
                                    .text_color(if included {
                                        crate::accent_text(t)
                                    } else {
                                        t.muted_foreground
                                    });
                                ui.text(label).text_size(13).font_semibold();
                            });
                            ui.text(content).text_size(12).muted().w_fill();
                        });
                }
            });
            divider(ui);
            row(
                ui,
                tr("导出轻量配置快照"),
                tr("另存为新的本地 JSON 文件，已存在的文件不会被覆盖。"),
                |ui| {
                    if ui
                        .button(tr("本地另存为"))
                        .icon(Icon::Save)
                        .primary()
                        .disabled(status.damaged)
                        .clicked()
                    {
                        ui.show_file_dialog(
                            "export",
                            FileDialog::save_file()
                                .file_name("flowGo-settings.json")
                                .filter(tr("JSON 配置"), &["json"]),
                        );
                    }
                },
            );
        });
        group(ui, tr("版本恢复与安全模式"), |ui| {
            row(
                ui,
                tr("本机恢复点"),
                tr("保留当前隐私选项、目录权限、启动参数和历史。"),
                |ui| {
                    if ui
                        .button(tr("查看恢复点"))
                        .outline()
                        .disabled(status.read_only && !status.damaged)
                        .clicked()
                    {
                        *event = Some(SettingEvent::OpenRecovery);
                    }
                },
            );
            divider(ui);
            let mut read_only = status.read_only;
            row(
                ui,
                tr("只读安全模式"),
                tr("暂停配置和使用记录写入，重启后自动解除手动锁定。"),
                |ui| {
                    if ui
                        .switch(&mut read_only, "")
                        .aria_label(tr("只读安全模式"))
                        .disabled(status.damaged)
                        .changed()
                    {
                        *event = Some(SettingEvent::ReadOnly(read_only));
                    }
                },
            );
        });
    }
}

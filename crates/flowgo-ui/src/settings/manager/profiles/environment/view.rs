use super::super::view::{input, tag};
use super::{
    Editor, Preferences,
    form::{fields, summary},
};
use crate::language::{self, tr};
use crate::settings::{Icon, SettingEvent, divider, sources::section};
use cpui::{Color, Ui};

fn highlight(ui: &Ui<'_>) -> Color {
    if crate::contrast::active(ui.theme()) {
        return ui.theme().surface;
    }
    Color::hex(if ui.theme().is_dark() {
        0x482628
    } else {
        0xffebeb
    })
}

impl Editor {
    pub(in crate::settings::manager::profiles) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        p: &Preferences,
        locked: bool,
    ) -> Option<SettingEvent> {
        let mut event = None;
        let t = ui.theme();
        let deleting = self.delete.is_some();
        ui.row()
            .w_fill()
            .h(64)
            .px(22)
            .gap(9)
            .items_center()
            .children(|ui| {
                ui.row()
                    .w(36)
                    .h(36)
                    .bg(t.secondary)
                    .rounded(9)
                    .items_center()
                    .px(8)
                    .children(|ui| {
                        ui.icon(Icon::Table).size(20).text_color(t.accent);
                    });
                ui.column().w_fill().gap(3).children(|ui| {
                    ui.text(tr("管理环境组")).font_semibold().text_size(20);
                    ui.text(tr("多个启动配置可共享普通变量与 PATH 目录"))
                        .w_fill()
                        .truncate()
                        .text_size(12)
                        .muted();
                });
                if ui.button(tr("返回启动配置")).outline().clicked() {
                    self.delete = None;
                    event = Some(SettingEvent::CancelLaunch);
                }
                if ui
                    .button(tr("新建环境组"))
                    .primary()
                    .disabled(locked || deleting)
                    .clicked()
                {
                    *self = Self::default();
                }
            });
        divider(ui);
        ui.scroll().fill().children(|ui|{
            ui.column().w_fill().px(22).py(12).gap(11).children(|ui|{
                self.list(ui,p,locked);
let title=self.original.as_ref().map_or_else(||tr("新建环境组").into(),|(_,g)|language::edit_environment(&g.name));
                ui.key(("group-form",self.selected().map(str::to_owned)),|ui|{
                    section(ui,&title,tr("仅包含普通变量与 PATH 目录"),|ui|{
                        ui.column().w_fill().px(14).py(9).children(|ui|{
                            input(ui,tr("组名"),&mut self.draft.name,tr("例如 项目开发"));
                        });
                        fields(ui,&mut self.draft.environment,&mut self.prepend,&mut self.append,false);
                        ui.column().w_fill().px(14).py(8).children(|ui|{
                            ui.column().w_fill().rounded(8).px(10).py(8).gap(2).bg(t.muted).children(|ui|{
                                ui.text(tr("普通变量明文保存在本机。请在具体启动配置中单独添加凭据引用。"))
                                    .text_size(12).w_fill().muted();
                                ui.text(tr("保存后，引用此组的配置将在下次新建进程时使用新值。"))
                                    .text_size(12).w_fill().muted();
                            });
                        });
                    });
                });
            });
        });
        divider(ui);
        let bg = if self.delete.is_some() {
            highlight(ui)
        } else {
            t.muted
        };
        ui.row()
            .w_fill()
            .h(56)
            .px(22)
            .items_center()
            .gap(8)
            .bg(bg)
            .children(|ui| {
                if let Some((id, g)) = &self.delete {
                    let label = language::delete_environment(&g.name);
                    let used = p.group_usage(id) > 0;
                    let msg = self.error.as_ref().unwrap_or(&label);
                    ui.icon(Icon::Alert).size(16).text_color(t.danger);
                    ui.text(msg)
                        .w_fill()
                        .text_size(12)
                        .text_color(t.danger)
                        .line_clamp(2)
                        .tooltip(msg);
                    if ui.button(tr("取消删除")).outline().clicked() {
                        self.delete = None;
                        self.error = None;
                    }
                    if ui
                        .button(tr("确认删除"))
                        .danger()
                        .disabled(locked || used)
                        .clicked()
                    {
                        event = Some(SettingEvent::DeleteEnvironmentGroup);
                    }
                } else {
                    let hint = if locked {
                        tr("只读模式，无法保存或删除。")
                    } else {
                        tr("独立提交环境组，保留启动配置草稿。")
                    };
                    let msg = self.error.as_deref().unwrap_or(hint);
                    ui.text(msg)
                        .text_size(12)
                        .w_fill()
                        .line_clamp(2)
                        .tooltip(msg)
                        .text_color(if self.error.is_some() {
                            t.danger
                        } else {
                            t.foreground
                        });
                    if ui.button(tr("取消")).outline().clicked() {
                        event = Some(SettingEvent::CancelLaunch);
                    }
                    if ui
                        .button(tr("保存环境组"))
                        .primary()
                        .disabled(locked)
                        .clicked()
                    {
                        event = Some(SettingEvent::SaveEnvironmentGroup);
                    }
                }
            });
        event
    }

    fn list(&mut self, ui: &mut Ui<'_>, p: &Preferences, locked: bool) {
        let t = ui.theme();
        let mut entries = p.environment_groups.iter().collect::<Vec<_>>();
        entries.sort_by_key(|(id, g)| (p.group_usage(id) == 0, &g.name));
        let title = language::group_list(entries.len());
        section(
            ui,
            &title,
            tr("被启动配置引用时无法删除"),
            |ui| {
                if entries.is_empty() {
                    ui.row()
                        .w_fill()
                        .px(14)
                        .h(44)
                        .items_center()
                        .children(|ui| {
                            ui.text(tr("填写下方表单以创建首个环境组。"))
                                .text_size(12)
                                .muted();
                        });
                    return;
                }
                ui.column()
                    .w_fill()
                    .h((entries.len().min(3) * 54) as i32)
                    .children(|ui| {
                        ui.list(entries.len()).fill().row_height(54).show(|ui, i| {
                            let (id, g) = entries[i];
                            let editing = self.selected() == Some(id);
                            let pending = self.delete.as_ref().is_some_and(|(key, _)| key == id);
                            let count = p.group_usage(id);
                            let usage = if count == 0 {
                                tr("未使用").into()
                            } else {
                                language::group_references(count)
                            };
                            let desc = format!("{} · {usage}", summary(&g.environment));
                            let bg = if pending {
                                highlight(ui)
                            } else if editing {
                                t.secondary
                            } else {
                                t.surface
                            };
                            ui.column().w_fill().children(|ui| {
                                ui.row()
                                    .w_fill()
                                    .h(53)
                                    .px(14)
                                    .gap(7)
                                    .items_center()
                                    .bg(bg)
                                    .children(|ui| {
                                        ui.column().w_fill().gap(3).children(|ui| {
                                            ui.row().w_fill().items_center().gap(6).children(
                                                |ui| {
                                                    ui.text(&g.name)
                                                        .font_semibold()
                                                        .text_size(13)
                                                        .truncate()
                                                        .tooltip(&g.name);
                                                    if editing {
                                                        tag(ui, tr("正在编辑"));
                                                    }
                                                    if ui.window_size().0 >= 900. {
                                                        tag(ui, &usage);
                                                    }
                                                    if pending {
                                                        ui.text(tr("待确认删除"))
                                                            .text_size(12)
                                                            .text_color(t.danger);
                                                    }
                                                },
                                            );
                                            ui.text(&desc)
                                                .text_size(12)
                                                .muted()
                                                .w_fill()
                                                .truncate()
                                                .tooltip(&desc);
                                        });
                                        if ui
                                            .button(tr("编辑"))
                                            .outline()
                                            .disabled(self.delete.is_some())
                                            .clicked()
                                        {
                                            *self = Self::edit(id, g);
                                        }
                                        if ui
                                            .button(tr("删除"))
                                            .outline()
                                            .disabled(locked || count != 0 || self.delete.is_some())
                                            .clicked()
                                        {
                                            self.delete = Some((id.clone(), g.clone()));
                                            self.error = None;
                                        }
                                    });
                                divider(ui);
                            });
                        });
                    });
            },
        );
    }
}

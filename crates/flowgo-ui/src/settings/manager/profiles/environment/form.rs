use super::super::view::{input, tag};
use super::{Preferences, Profiles};
use crate::language::{self, tr};
use crate::settings::divider;
use cpui::Ui;
use flowgo_core::launch::{CredentialRef, ProcessEnvironment, Variable};

pub(super) fn summary(env: &ProcessEnvironment) -> String {
    language::environment_counts(env.variables.len(), env.prepend.len() + env.append.len())
}

impl Profiles {
    pub(in crate::settings::manager::profiles) fn environment(
        &mut self,
        ui: &mut Ui<'_>,
        p: &Preferences,
    ) {
        let env = &mut self.draft.profile.environment;
        let mut manage = false;
        ui.row()
            .w_fill()
            .px(14)
            .py(7)
            .gap(12)
            .items_center()
            .children(|ui| {
                ui.column().w_fill().gap(2).children(|ui| {
                    ui.text(tr("继承父进程环境")).text_size(13).font_semibold();
                    ui.text(tr("仅影响新建进程，不修改系统或用户环境。"))
                        .text_size(12)
                        .muted()
                        .w_fill();
                });
                crate::toggle::switch(ui, &mut env.inherit)
                    .aria_label(tr("继承父进程环境"));
            });
        divider(ui);
        ui.column().w_fill().px(14).py(6).gap(4).children(|ui| {
            ui.row().w_fill().gap(9).items_center().children(|ui| {
                ui.text(tr("环境组")).text_size(13).font_semibold();
                let mut choices = p
                    .environment_groups
                    .iter()
                    .map(|(id, g)| (Some(id.clone()), g.name.as_str()))
                    .collect::<Vec<_>>();
                choices.sort_by_key(|(_, name)| *name);
                choices.insert(0, (None, tr("不选组")));
                let wide = ui.window_size().0 >= 900.;
                ui.select(&mut env.group, &choices)
                    .w(if wide { 210 } else { 146 })
                    .aria_label(tr("环境组"));
                if let Some(g) = env
                    .group
                    .as_ref()
                    .and_then(|id| p.environment_groups.get(id))
                {
                    tag(ui, &summary(&g.environment));
                }
                ui.spacer();
                manage = ui.button(tr("管理环境组")).outline().clicked();
            });
            ui.text(tr(
                "父进程 → 环境组 → 本配置，同名变量以本配置为准。普通变量明文保存在本机。",
            ))
            .w_fill()
            .text_size(12)
            .muted();
        });
        divider(ui);
        fields(
            ui,
            env,
            &mut self.draft.prepend,
            &mut self.draft.append,
            true,
        );
        if manage {
            self.manage_groups(p);
        }
    }
}

pub(super) fn fields(
    ui: &mut Ui<'_>,
    env: &mut ProcessEnvironment,
    prepend: &mut String,
    append: &mut String,
    local: bool,
) {
    let t = ui.theme();
    ui.column().w_fill().px(14).py(6).gap(5).children(|ui| {
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            ui.text(if local {
                tr("本配置覆盖")
            } else {
                tr("普通变量")
            })
            .text_size(13)
            .font_semibold();
            if ui.window_size().0 >= 900. {
                ui.text(tr("添加、覆盖或从新进程中移除"))
                    .text_size(12)
                    .muted();
            }
            ui.spacer();
            let full = env.variables.len() + env.credentials.len() >= 64;
            if local
                && ui
                    .button(tr("添加凭据引用"))
                    .outline()
                    .disabled(full)
                    .clicked()
            {
                env.credentials.push(CredentialRef::default());
            }
            if ui.button(tr("添加变量")).outline().disabled(full).clicked() {
                env.variables.push(Variable {
                    name: String::new(),
                    value: Some(String::new()),
                });
            }
        });
        let mut remove = None;
        for (i, var) in env.variables.iter_mut().enumerate() {
            ui.key(("launch-var", i), |ui| {
                ui.row().w_fill().gap(7).items_center().children(|ui| {
                    let wide = ui.window_size().0 >= 900.;
                    ui.text_input(&mut var.name)
                        .placeholder(tr("变量名"))
                        .aria_label(language::variable_name(i + 1))
                        .w(if wide { 174 } else { 109 });
                    if let Some(value) = &mut var.value {
                        ui.text_input(value)
                            .placeholder(tr("变量值"))
                            .aria_label(language::variable_value(i + 1))
                            .w_fill();
                    } else {
                        ui.row()
                            .w_fill()
                            .h(30)
                            .px(8)
                            .bg(t.muted)
                            .rounded(6)
                            .items_center()
                            .children(|ui| {
                                ui.text(tr("从新进程环境中移除"))
                                    .muted()
                                    .text_size(12)
                                    .w_fill()
                                    .truncate();
                            });
                    }
                    let mut unset = var.value.is_none();
                    ui.select(
                        &mut unset,
                        &[(false, tr("覆盖或新增")), (true, tr("移除变量"))],
                    )
                    .w(140)
                    .aria_label(language::variable_action(i + 1));
                    if unset {
                        var.value = None;
                    } else {
                        var.value.get_or_insert_with(String::new);
                    }
                    if ui.button(tr("删除")).outline().clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            env.variables.remove(i);
        }

        if local && !env.credentials.is_empty() {
            credentials(ui, &mut env.credentials);
        }
        if let Err(msg) = env.validate() {
            ui.text(tr(msg)).text_color(t.danger).text_size(12).w_fill();
        }
    });
    divider(ui);
    ui.row().w_fill().px(14).py(7).gap(12).children(|ui| {
        input(
            ui,
            tr("PATH 前置目录"),
            prepend,
            tr("多个本机目录用英文分号分隔"),
        );
        input(
            ui,
            tr("PATH 后置目录"),
            append,
            tr("多个本机目录用英文分号分隔"),
        );
    });
}

fn credentials(ui: &mut Ui<'_>, refs: &mut Vec<CredentialRef>) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .rounded(8)
        .px(8)
        .py(5)
        .gap(5)
        .border(1, t.border)
        .bg(t.muted)
        .children(|ui| {
            let mut remove = None;
            for (i, reference) in refs.iter_mut().enumerate() {
                ui.key(("launch-credential", i), |ui| {
                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                        let wide = ui.window_size().0 >= 900.;
                        ui.text_input(&mut reference.name)
                            .placeholder(tr("变量名"))
                            .aria_label(language::credential_variable(i + 1))
                            .w(if wide { 166 } else { 101 });
                        ui.text("flowGo/").mono().text_size(12);
                        ui.text_input(&mut reference.reference)
                            .placeholder(tr("仅填写引用名"))
                            .aria_label(language::credential_name(i + 1))
                            .w_fill();
                        tag(ui, tr("凭据引用"));
                        if ui
                            .button(tr("删除"))
                            .aria_label(language::delete_reference(i + 1))
                            .outline()
                            .clicked()
                        {
                            remove = Some(i);
                        }
                    });
                });
            }
            if let Some(i) = remove {
                refs.remove(i);
            }
            ui.text(tr(
                "只填 Windows 通用凭据的引用名。新建进程时读取，目标程序可见该值。",
            ))
            .text_size(12)
            .muted()
            .w_fill();
        });
}

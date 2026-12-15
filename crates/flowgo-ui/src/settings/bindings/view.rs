use super::{Bindings, Decision, Origin, Preferences, Status};
use crate::language::{self, tr};
use crate::settings::{divider, sources::section};
use cpui::Ui;

fn describe(id: &str, s: &Status<'_>, p: &Preferences) -> (String, String) {
    let name = |key: &str| s.programs.iter().find(|v| v.0 == key).map(|v| v.1.clone());
    if let Some(v) = p.launch_profiles.get(id) {
        let owner = name(&v.application).unwrap_or_else(|| tr("原应用不可用").into());
        return (
            v.name.clone(),
            language::binding_profile(&owner, v.arguments.len()),
        );
    }
    if let Some(app) = s.applications.iter().find(|app| app.target.id == id) {
        return (
            app.display(p).into_owned(),
            if name(id).is_some() {
                language::binding_app(app.program.display())
            } else {
                tr("应用当前不可用").into()
            },
        );
    }
    name(id).map_or_else(
        || {
            (
                tr("目标不可用").into(),
                tr("保留原绑定，等待来源恢复").into(),
            )
        },
        |v| (v, tr("内置目标").into()),
    )
}

fn identity(
    ui: &mut Ui<'_>,
    id: &str,
    s: &Status<'_>,
    p: &Preferences,
    info: &(String, String),
    tag: &str,
) {
    let t = ui.theme();
    if ui.window_size().0 > 865. {
        let owner = p
            .launch_profiles
            .get(id)
            .map_or(id, |profile| &profile.application);
        let dest = s
            .applications
            .iter()
            .find(|a| a.target.id == owner)
            .map(|a| &a.target.destination);
        crate::native_icons::application(ui, dest, 30);
    }
    ui.column().w_fill().gap(3).children(|ui| {
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            ui.text(&info.0)
                .font_semibold()
                .text_size(13)
                .truncate()
                .tooltip(&info.0);
            if !tag.is_empty() {
                ui.row()
                    .bg(t.secondary)
                    .rounded(5)
                    .px(5)
                    .py(1)
                    .children(|ui| {
                        ui.text(tag).text_size(12).text_color(crate::accent_text(t));
                    });
            }
        });
        ui.text(&info.1)
            .text_size(12)
            .muted()
            .w_fill()
            .truncate()
            .tooltip(&info.1);
    });
}
impl Decision {
    fn fields(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &Preferences,
        label: Option<&(String, String)>,
    ) {
        let t = ui.theme();
        let info = |id: &str| {
            label
                .filter(|_| self.added.as_deref() == Some(id))
                .cloned()
                .unwrap_or_else(|| describe(id, s, p))
        };
        if let Some(id) = self.added.as_deref() {
            let (bg, fg, edge) = crate::contrast::caution(ui.theme());
            ui.row()
                .w_fill()
                .rounded(9)
                .px(13)
                .py(10)
                .bg(bg)
                .border(1, edge)
                .children(|ui| {
                    let text = if self.mode == 0 {
                        tr("合并会保留原目标，不会自动启动任何程序。")
                    } else {
                        tr("保存后将解除此别名与所有原目标的绑定。")
                    };
                    ui.text(language::binding_busy(&self.name, text))
                        .text_size(12)
                        .w_fill()
                        .text_color(fg);
                });
            section(
                ui,
                tr("新增目标"),
                tr("选择合并或替换原绑定"),
                |ui| {
                    ui.row()
                        .w_fill()
                        .px(14)
                        .h(58)
                        .gap(9)
                        .items_center()
                        .children(|ui| {
                            identity(ui, id, s, p, &info(id), tr("新增"));
                            ui.segmented(&mut self.mode)
                                .aria_label(tr("别名冲突处理"))
                                .children(|g| {
                                    g.item(0, tr("合并目标"));
                                    g.item(1, tr("替换原绑定"));
                                });
                        });
                },
            );
        }
        let rows = self.selected();
        let n = rows.len();
        let (title, hint) = if self.quick.is_some() {
            (tr("目标顺序").to_owned(), tr("当前别名仅绑定单个目标"))
        } else {
            (language::binding_order(n), tr("按序号从上到下展示候选目标"))
        };
        let mut swap = None;
        let mut remove = None;
        section(ui, &title, hint, |ui| {
            ui.column()
                .w_fill()
                .h((n.min(5) * 56) as i32)
                .children(|ui| {
                    ui.list(n).fill().row_height(56).show(|ui, i| {
                        let id = &rows[i];
                        let added = Some(id) == self.added.as_ref();
                        let tag = if i == 0 && (self.behavior == 1 || n == 1) {
                            tr("默认")
                        } else if added {
                            tr("新增")
                        } else {
                            ""
                        };
                        ui.column().w_fill().children(|ui| {
                            ui.row()
                                .w_fill()
                                .h(55)
                                .px(14)
                                .gap(7)
                                .items_center()
                                .when(added, |c| c.bg(t.secondary))
                                .children(|ui| {
                                    ui.text((i + 1).to_string())
                                        .w(20)
                                        .text_size(12)
                                        .mono()
                                        .muted();
                                    identity(ui, id, s, p, &info(id), tag);
                                    if self.quick.is_some() {
                                        return;
                                    }
                                    if ui.button(tr("上移")).outline().disabled(i == 0).clicked()
                                    {
                                        swap = Some((i, i - 1));
                                    }
                                    if ui
                                        .button(tr("下移"))
                                        .outline()
                                        .disabled(i + 1 >= n)
                                        .clicked()
                                    {
                                        swap = Some((i, i + 1));
                                    }
                                    if ui
                                        .button(tr("移除"))
                                        .outline()
                                        .disabled(added || n <= 1)
                                        .clicked()
                                    {
                                        remove = Some(i);
                                    }
                                });
                            divider(ui);
                        });
                    });
                });
        });
        if let Some(options) = &mut self.quick {
            options.fields(ui, &self.name, p, s.applications);
        }
        if let Some((a, b)) = swap {
            self.targets.swap(a, b);
        }
        if let Some(i) = remove {
            self.targets.remove(i);
        }
        if self.selected().len() > 1 {
            section(
                ui,
                tr("回车行为"),
                tr("多目标精确匹配时的触发策略"),
                |ui| {
                    ui.row().w_fill().px(14).py(12).gap(14).items_center().children(|ui|{
                    ui.text(tr("手动选择时，先按方向键或点选目标，再按回车。首项优先时，若首项失效，仍需手动选择。")).w_fill().text_size(12).muted();
                    ui.segmented(&mut self.behavior).aria_label(tr("多目标选择方式")).children(|g|{g.item(0,tr("手动选择"));g.item(1,tr("首项优先"));});
                });
                },
            );
        }
    }
}
impl Bindings {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &Preferences,
    ) -> Option<bool> {
        let t = ui.theme();
        let mut event = None;
        let total = self.decisions.len();
        let d = &mut self.decisions[self.index];
        let back = match self.origin {
            Origin::Settings => tr("返回别名与参数"),
            Origin::Profile => tr("返回启动配置"),
            Origin::Application => tr("返回应用管理"),
        };
        ui.row()
            .w_fill()
            .h(68)
            .px(22)
            .gap(8)
            .items_center()
            .children(|ui| {
                ui.column().w_fill().gap(3).children(|ui| {
                    let title = language::binding_header(&d.name);
                    ui.text(&title)
                        .w_fill()
                        .truncate()
                        .tooltip(&title)
                        .font_semibold()
                        .text_size(20);
                    ui.text(language::binding_count(d.selected().len()))
                        .text_size(12)
                        .muted();
                });
                if ui.button(back).outline().clicked() {
                    event = Some(false);
                }
            });
        divider(ui);
        ui.key(("alias-bindings", self.index), |ui| {
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().px(22).py(12).gap(11).children(|ui| {
                    d.fields(ui, s, p, self.label.as_ref());
                });
            });
        });
        divider(ui);
        ui.row()
            .w_fill()
            .h(54)
            .px(22)
            .gap(8)
            .items_center()
            .bg(t.muted)
            .children(|ui| {
                if let Some(error) = &self.error {
                    ui.text(error)
                        .text_size(12)
                        .text_color(t.danger)
                        .w_fill()
                        .line_clamp(2);
                } else {
                    let note = if total > 1 {
                        language::binding_step(self.index + 1, total)
                    } else if d.quick.is_some() {
                        tr("保存后仅在本机生效").into()
                    } else if self.origin == Origin::Profile {
                        tr("保存绑定时同时保存启动配置。").into()
                    } else {
                        tr("未保存的调整不影响现有别名。").into()
                    };
                    ui.text(note).text_size(12).muted().w_fill();
                }
                if self.index > 0 && ui.button(tr("上一个")).outline().clicked() {
                    self.index -= 1;
                }
                if ui.button(tr("取消")).outline().clicked() {
                    event = Some(false);
                }
                let caption = if self.index + 1 == total {
                    tr("保存绑定")
                } else {
                    tr("下一个")
                };
                if ui.button(caption).primary().disabled(s.read_only).clicked() {
                    event = Some(true);
                }
            });
        event
    }
}

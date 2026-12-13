use super::{Bindings, Decision, Origin, Preferences, Status};
use crate::settings::{divider, manager::badge, sources::section};
use cpui::{Color, Ui};

fn describe(id: &str, s: &Status<'_>, p: &Preferences) -> (String, String) {
    let name = |key: &str| s.programs.iter().find(|v| v.0 == key).map(|v| v.1.clone());
    if let Some(v) = p.launch_profiles.get(id) {
        let owner = name(&v.application).unwrap_or_else(|| "原应用不可用".into());
        return (
            v.name.clone(),
            format!("启动配置 · {} · {} 个参数", owner, v.arguments.len()),
        );
    }
    if let Some(app) = s.applications.iter().find(|app| app.target.id == id) {
        return (
            app.display(p).into_owned(),
            if name(id).is_some() {
                format!("应用 · {}", app.program.display())
            } else {
                "应用当前不可用".into()
            },
        );
    }
    name(id).map_or_else(
        || ("目标不可用".into(), "保留原绑定，等待来源恢复".into()),
        |v| (v, "内置目标".into()),
    )
}

fn identity(ui: &mut Ui<'_>, info: &(String, String), tag: &str) {
    let t = ui.theme();
    if ui.window_size().0 > 865. {
        badge(ui, &info.0, 30);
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
                        ui.text(tag).text_size(11).text_color(t.accent);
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
            let (bg, fg, edge) = if t.is_dark() {
                (0x422f14, 0xffda94, 0x835e24)
            } else {
                (0xfff4e0, 0x894509, 0xecd0a0)
            };
            ui.row()
                .w_fill()
                .rounded(9)
                .px(13)
                .py(10)
                .bg(Color::hex(bg))
                .border(1, Color::hex(edge))
                .children(|ui| {
                    let text = if self.mode == 0 {
                        "合并会保留原目标，不会自动启动任何程序。"
                    } else {
                        "保存后将解除此别名与所有原目标的绑定。"
                    };
                    ui.text(format!("别名“{}”已被占用。{}", self.name, text))
                        .text_size(12)
                        .w_fill()
                        .text_color(Color::hex(fg));
                });
            section(ui, "新增目标", "选择合并或替换原绑定", |ui| {
                ui.row()
                    .w_fill()
                    .px(14)
                    .h(58)
                    .gap(9)
                    .items_center()
                    .children(|ui| {
                        identity(ui, &info(id), "新增");
                        ui.segmented(&mut self.mode).children(|g| {
                            g.item(0, "合并目标");
                            g.item(1, "替换原绑定");
                        });
                    });
            });
        }
        let rows = self.selected();
        let n = rows.len();
        let (title, hint) = if self.quick.is_some() {
            ("目标顺序".to_owned(), "当前别名仅绑定单个目标")
        } else {
            (
                format!("目标顺序（共 {n} 项）"),
                "按序号从上到下展示候选目标",
            )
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
                            "默认"
                        } else if added {
                            "新增"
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
                                    identity(ui, &info(id), tag);
                                    if self.quick.is_some() {
                                        return;
                                    }
                                    if ui.button("上移").outline().disabled(i == 0).clicked() {
                                        swap = Some((i, i - 1));
                                    }
                                    if ui.button("下移").outline().disabled(i + 1 >= n).clicked()
                                    {
                                        swap = Some((i, i + 1));
                                    }
                                    if ui
                                        .button("移除")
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
                "回车行为",
                "多目标精确匹配时的触发策略",
                |ui| {
                    ui.row().w_fill().px(14).py(12).gap(14).items_center().children(|ui|{
                    ui.text("手动选择时，先按方向键或点选目标，再按回车。首项优先时，若首项失效，仍需手动选择。").w_fill().text_size(12).muted();
                    ui.segmented(&mut self.behavior).children(|g|{g.item(0,"手动选择");g.item(1,"首项优先");});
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
            Origin::Settings => "返回别名与参数",
            Origin::Profile => "返回启动配置",
            Origin::Application => "返回应用管理",
        };
        ui.row()
            .w_fill()
            .h(68)
            .px(22)
            .gap(8)
            .items_center()
            .children(|ui| {
                ui.column().w_fill().gap(3).children(|ui| {
                    let title = format!("管理触发别名 · {}", d.name);
                    ui.text(&title)
                        .w_fill()
                        .truncate()
                        .tooltip(&title)
                        .font_bold()
                        .text_size(18);
                    ui.text(format!(
                        "{} 个目标 · 仅在精确匹配时生效",
                        d.selected().len()
                    ))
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
                        format!("第 {} / {} 个冲突，最后一起保存。", self.index + 1, total)
                    } else if d.quick.is_some() {
                        "保存后仅在本机生效".into()
                    } else if self.origin == Origin::Profile {
                        "保存绑定时同时保存启动配置。".into()
                    } else {
                        "未保存的调整不影响现有别名。".into()
                    };
                    ui.text(note).text_size(12).muted().w_fill();
                }
                if self.index > 0 && ui.button("上一个").outline().clicked() {
                    self.index -= 1;
                }
                if ui.button("取消").outline().clicked() {
                    event = Some(false);
                }
                let caption = if self.index + 1 == total {
                    "保存绑定"
                } else {
                    "下一个"
                };
                if ui.button(caption).primary().disabled(s.read_only).clicked() {
                    event = Some(true);
                }
            });
        event
    }
}

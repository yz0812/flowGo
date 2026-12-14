use super::{
    FileDialog, Key, SettingEvent, Settings, Status, Ui, divider,
    manager::{badge, card, field},
};
use crate::language::{self, tr};
use flowgo_actions::{arguments, display_arguments};
use flowgo_core::{
    Destination, Preferences,
    applications::{AppState, Application, Health},
};

pub(super) struct Repair {
    id: String,
    manual: Option<Application>,
    selected: String,
    args: String,
    problem: Option<String>,
}

impl Settings {
    pub fn start_repair(&mut self, id: &str) {
        self.repair = Some(Repair {
            id: id.into(),
            manual: None,
            selected: String::new(),
            problem: None,
            args: self
                .draft
                .arguments
                .get(id)
                .map_or_else(String::new, |a| display_arguments(a)),
        });
    }
    pub fn located(&mut self, result: Result<Application, String>) {
        if let Some(r) = &mut self.repair {
            r.manual = None;
            r.problem = None;
            r.selected.clear();
            match result {
                Ok(app) => {
                    r.selected = app.target.id.clone();
                    r.manual = Some(app);
                }
                Err(e) => r.problem = Some(e),
            }
        }
    }
    pub fn finish_repair(&mut self, result: Result<(), String>) {
        if let Err(e) = result {
            if let Some(r) = &mut self.repair {
                r.problem = Some(e);
            }
        } else {
            self.repair = None;
            self.saved = true;
            self.error = None;
            self.manager = Default::default();
        }
    }
    pub fn reset_app_editor(&mut self) {
        self.repair = None;
        self.sources = Default::default();
        self.manager = Default::default();
    }
}

fn options<'a>(
    prior: &Application,
    apps: &'a [Application],
    manual: Option<&'a Application>,
    p: &Preferences,
) -> Vec<&'a Application> {
    manual
        .into_iter()
        .chain(apps.iter().filter(|app| {
            app.health == Health::Available
                && !p.hidden_apps.contains(&app.target.id)
                && manual.is_none_or(|m| m.target.id != app.target.id)
                && (prior.same_program(app)
                    || prior.target.title.eq_ignore_ascii_case(&app.target.title)
                    || prior.program.file_name().is_some_and(|n| {
                        app.program
                            .file_name()
                            .is_some_and(|v| v.eq_ignore_ascii_case(n))
                    }))
        }))
        .collect()
}

impl Repair {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        status: &Status<'_>,
        p: &Preferences,
    ) -> Option<SettingEvent> {
        if ui.input().preedit.is_empty() && ui.take_key(Key::Escape) {
            return Some(SettingEvent::CancelRepair);
        }
        if let Some(path) = ui.file_dialog_result("repair-app").and_then(|v| v.first()) {
            return Some(SettingEvent::LocateApp(path.clone()));
        }
        let Some(old) = status
            .applications
            .iter()
            .find(|a| a.target.id == self.id && a.state(p) == AppState::Broken)
        else {
            return Some(SettingEvent::CancelRepair);
        };
        let rows = options(old, status.applications, self.manual.as_ref(), p);
        let selected = rows.iter().copied().find(|a| a.target.id == self.selected);
        let verified =
            selected.is_some_and(|a| old.same_program(a) && !p.hidden_apps.contains(&a.target.id));
        let conflict = selected
            .filter(|_| verified)
            .and_then(|a| p.rebind_conflict(&self.id, &a.target.id))
            .map(tr);
        let t = ui.theme();
        let mut event = None;
        ui.column().fill().bg(t.background).children(|ui| {
            ui.row()
                .w_fill()
                .h(66)
                .px(24)
                .items_center()
                .gap(12)
                .children(|ui| {
                    badge(ui, old.display(p).as_ref(), 38);
                    ui.column().w_fill().gap(4).children(|ui| {
                        ui.text(language::repair_title(&old.display(p)))
                            .font_bold()
                            .text_size(17)
                            .w_fill()
                            .truncate();
                        ui.text(tr("应用管理 · 核对文件身份、名称、版本分组与启动参数"))
                            .text_size(12)
                            .muted();
                    });
                    if ui.button(tr("手动重新定位…")).outline().clicked() {
                        ui.show_file_dialog(
                            "repair-app",
                            FileDialog::open_file().filter(tr("应用程序"), &["exe"]),
                        );
                    }
                });
            divider(ui);
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().px(24).py(12).gap(10).children(|ui| {
                    let warning;
                    let msg = if let Some(reason) = conflict {
                        warning = language::repair_conflict(reason);

                        &warning
                    } else if verified {
                        tr("已核实同一文件的卷标识、文件编号和创建时间，请核对启动参数。")
                    } else if selected.is_some() {
                        tr("无法核实为同一程序，禁止重绑。请选择原程序移动后的位置。")
                    } else {
                        tr("请选择候选项或手动定位原程序。仅确认单个文件，不会扫描相邻目录。")
                    };
                    ui.row()
                        .w_fill()
                        .bg(if verified && conflict.is_none() {
                            t.secondary
                        } else {
                            t.muted
                        })
                        .border(
                            1,
                            if conflict.is_some() {
                                t.danger
                            } else {
                                t.border
                            },
                        )
                        .rounded(10)
                        .p(11)
                        .children(|ui| {
                            ui.text(self.problem.as_deref().unwrap_or(msg))
                                .text_size(13)
                                .w_fill()
                                .text_color(
                                    if self.problem.is_some()
                                        || conflict.is_some()
                                        || selected.is_some() && !verified
                                    {
                                        t.danger
                                    } else {
                                        t.accent
                                    },
                                );
                        });
                    card(ui, &language::repair_candidates(rows.len()), |ui| {
                        if rows.is_empty() {
                            ui.text(tr("当前目录范围内没有匹配项。"))
                                .text_size(12)
                                .muted();
                        } else {
                            ui.column()
                                .w_fill()
                                .h((rows.len().min(2) * 64) as i32)
                                .children(|ui| {
                                    ui.list(rows.len())
                                        .fill()
                                        .row_height(64)
                                        .row_key(|i| &rows[i].target.id)
                                        .show(|ui, i| {
                                            let app = rows[i];
                                            let active = app.target.id == self.selected;
                                            let invalid =
                                                active && (!verified || conflict.is_some());
                                            let (_, response) = ui
                                                .row()
                                                .w_fill()
                                                .h(58)
                                                .px(12)
                                                .gap(12)
                                                .items_center()
                                                .rounded(10)
                                                .border(
                                                    1,
                                                    if invalid {
                                                        t.danger
                                                    } else if active {
                                                        t.accent
                                                    } else {
                                                        t.border
                                                    },
                                                )
                                                .bg(if invalid && crate::contrast::active(t) {
                                                    t.background
                                                } else if invalid {
                                                    cpui::Color::hex(if t.is_dark() {
                                                        0x432626
                                                    } else {
                                                        0xffeded
                                                    })
                                                } else if active {
                                                    t.secondary
                                                } else {
                                                    t.background
                                                })
                                                .children_with_response(|ui| {
                                                    ui.column().w_fill().gap(3).children(|ui| {
                                                        let label = language::repair_candidate(
                                                            i + 1,
                                                            &app.program.display().to_string(),
                                                        );

                                                        ui.text(&label)
                                                            .text_size(13)
                                                            .font_semibold()
                                                            .w_fill()
                                                            .truncate()
                                                            .tooltip(&label);
                                                        let issue = p.rebind_conflict(
                                                            &self.id,
                                                            &app.target.id,
                                                        );
                                                        let same = old.same_program(app);
                                                        let hint = if same {
                                                            issue.map(tr).unwrap_or(tr(
                                                                "同一文件 · 标识一致",
                                                            ))
                                                        } else {
                                                            tr("身份不能核实")
                                                        };
                                                        ui.text(hint).text_size(12).text_color(
                                                            if same && issue.is_none() {
                                                                t.accent
                                                            } else {
                                                                t.danger
                                                            },
                                                        );
                                                    });
                                                    if ui
                                                        .button(if active {
                                                            tr("当前选中")
                                                        } else {
                                                            tr("选择")
                                                        })
                                                        .outline()
                                                        .clicked()
                                                    {
                                                        self.selected = app.target.id.clone();
                                                        self.problem = None;
                                                    }
                                                });
                                            if response.clicked() {
                                                self.selected = app.target.id.clone();
                                                self.problem = None;
                                            }
                                        });
                                });
                        }
                    });

                    card(ui, tr("原目标与候选对比"), |ui| {
                        field(ui, tr("原目标"), &old.program.to_string_lossy());
                        if let Some(app) = selected {
                            field(ui, tr("新候选"), &app.program.to_string_lossy());
                            if let Some(path) = app.target.destination.path() {
                                field(ui, tr("来源入口"), &path.to_string_lossy());
                            }
                            field(
                                ui,
                                tr("同一文件"),
                                if verified {
                                    tr("已核实")
                                } else {
                                    tr("未核实")
                                },
                            );
                            if matches!(app.target.destination, Destination::Link(_)) {
                                field(ui, tr("快捷参数"), &app.arguments);
                                field(ui, tr("工作目录"), &app.working_dir.to_string_lossy());
                            }
                            if app.elevated {
                                field(ui, tr("启动权限"), tr("此快捷方式请求管理员权限"));
                            }
                        }
                        if let Some(name) = p.app_names.get(&self.id) {
                            field(ui, tr("自定义名称"), name);
                        }
                        if let Some((preferred, members)) = p.version_group(&self.id) {
                            let role = if preferred == self.id {
                                tr("首选版本")
                            } else {
                                tr("备选版本")
                            };
                            field(
                                ui,
                                tr("版本分组"),
                                &language::repair_versions(members.len(), role),
                            );
                        }
                        field(
                            ui,
                            tr("历史归属"),
                            tr("启动次数和最近使用时间仍保留在原身份下。"),
                        );
                        if let Some(reason) = conflict {
                            field(ui, tr("绑定冲突"), reason);
                        }
                        let names = p.aliases_for(&self.id).collect::<Vec<_>>().join("、");
                        field(
                            ui,
                            tr("原别名"),
                            if names.is_empty() { tr("无") } else { &names },
                        );
                        let original = p
                            .arguments
                            .get(&self.id)
                            .map_or_else(|| tr("无").to_owned(), |v| display_arguments(v));
                        field(ui, tr("原参数"), &original);
                        divider(ui);
                        ui.row().w_fill().gap(10).items_center().children(|ui| {
                            ui.text(tr("审核启动参数")).text_size(13).font_semibold();
                            ui.text_input(&mut self.args)
                                .w_fill()
                                .aria_label(tr("审核启动参数"))
                                .placeholder(tr("留空则不传入额外参数"));
                            if ui.button(tr("清除旧参数")).outline().clicked() {
                                self.args.clear();
                            }
                        });
                    });
                });
            });
            divider(ui);
            ui.row()
                .w_fill()
                .h(56)
                .px(24)
                .gap(10)
                .items_center()
                .children(|ui| {
                    let valid = arguments(&self.args).is_ok()
                        && !selected.is_some_and(|a| {
                            matches!(a.target.destination, Destination::Link(_))
                                && !self.args.trim().is_empty()
                        });
                    let note = if conflict.is_some() {
                        tr("请先处理候选绑定冲突，原配置未改变")
                    } else if !valid {
                        tr("请核对引号，快捷方式须清除额外参数")
                    } else if verified {
                        tr("保留别名、收藏、名称和版本角色，不会启动程序")
                    } else {
                        tr("未核实身份前无法绑定")
                    };
                    ui.text(note).text_size(12).w_fill().muted();
                    if ui.button(tr("取消")).outline().clicked() {
                        event = Some(SettingEvent::CancelRepair);
                    }
                    if ui
                        .button(tr("确认绑定"))
                        .primary()
                        .disabled(!valid || !verified || conflict.is_some() || status.read_only)
                        .clicked()
                        && let Some(app) = selected
                    {
                        event = Some(SettingEvent::Rebind {
                            old: self.id.clone(),
                            candidate: app.target.id.clone(),
                            manual: self
                                .manual
                                .as_ref()
                                .filter(|a| a.target.id == app.target.id)
                                .map(|a| a.program.clone()),
                            arguments: self.args.clone(),
                        });
                    }
                });
        });
        event
    }
}

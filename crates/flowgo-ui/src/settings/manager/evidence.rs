use super::{
    AppState, Application, Health, Manager, Preferences, SettingEvent, Status, TABS, Ui, badge,
    divider,
};
use crate::settings::{Settings, sources::section};
use flowgo_core::applications::{Source, SourceKind};

impl Settings {
    pub fn open_app_evidence(&mut self, id: &str) {
        self.page = 5;
        self.manager.evidence = Some(id.to_owned());
    }
}

fn field(ui: &mut Ui<'_>, label: &str, value: &str) {
    let value = if value.is_empty() { "未提供" } else { value };
    ui.row().w_fill().gap(10).children(|ui| {
        ui.text(label).w(120).text_size(12).muted();
        ui.text(value)
            .w_fill()
            .text_size(12)
            .line_clamp(3)
            .tooltip(value);
    });
}

pub(super) fn source_label(source: &Source, p: &Preferences) -> String {
    if source.kind == SourceKind::Folder {
        if let Some(rule) = p.folder_rules.get(&source.root)
            && !rule.name.trim().is_empty()
        {
            return rule.name.clone();
        }
        return super::root_name(&source.root);
    }
    if source.kind == SourceKind::Legacy {
        return super::root_name(&source.root);
    }
    source.kind.label().to_string()
}

pub(super) fn explanation(app: &Application) -> &'static str {
    if app.health != Health::Available {
        return "此入口当前不可启动，请返回应用管理检查或修复";
    }
    if app.changed {
        return "目标身份发生变化，需要重新核对";
    }
    if app.elevated {
        return "该快捷方式请求管理员权限，请先核对启动参数";
    }
    if app.metadata.reason.is_empty() {
        return "未提供识别依据";
    }
    app.metadata.reason
}

impl Manager {
    pub(super) fn evidence_page(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &mut Preferences,
    ) -> Option<SettingEvent> {
        let id = self.evidence.clone()?;
        let Some(app) = s.applications.iter().find(|app| app.target.id == id) else {
            ui.column().fill().center().gap(14).children(|ui| {
                ui.text(if s.scanning {
                    "正在刷新应用来源…"
                } else {
                    "此应用已不在当前来源中。"
                });
                if ui.button("返回应用管理").outline().clicked() {
                    self.evidence = None;
                }
            });
            return None;
        };
        let state = app.state(p);
        let hidden = state == AppState::Hidden;
        let approved = p.approved_apps.contains(&id);
        let status = TABS
            .iter()
            .find(|(v, _)| *v == state)
            .map_or("", |(_, name)| *name);
        let package = matches!(app.target.destination, super::Destination::Packaged(_));
        let copy_label = if package {
            "复制标识"
        } else {
            "复制路径"
        };
        let program = if let super::Destination::Packaged(value) = &app.target.destination {
            std::borrow::Cow::Borrowed(value.as_str())
        } else {
            app.program.to_string_lossy()
        };
        let args = p
            .arguments
            .get(&id)
            .map(|a| flowgo_actions::display_arguments(a));
        let args = args.as_deref().unwrap_or(&app.arguments);
        let mut event = None;
        let t = ui.theme();
        ui.row()
            .w_fill()
            .h(66)
            .px(22)
            .gap(11)
            .items_center()
            .children(|ui| {
                badge(ui, &app.target.title, 38);
                ui.column().w_fill().gap(2).children(|ui| {
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        ui.text(&app.target.title)
                            .font_bold()
                            .text_size(17)
                            .w_fill()
                            .truncate()
                            .tooltip(&app.target.title);
                        ui.text(status)
                            .text_size(12)
                            .text_color(if state == AppState::Included {
                                t.accent
                            } else {
                                t.muted_foreground
                            });
                    });
                    ui.text(program.as_ref())
                        .mono()
                        .text_size(12)
                        .w_fill()
                        .truncate()
                        .tooltip(program.as_ref());
                });
                if ui.button("返回应用管理").outline().clicked() {
                    self.tab = TABS.iter().position(|(v, _)| *v == state).unwrap_or(0);
                    self.select(app, p);
                    self.evidence = None;
                }
            });
        divider(ui);
        ui.key(("evidence", &id), |ui| {
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().px(22).py(14).gap(12).children(|ui| {
                    section(
                        ui,
                        "识别与白名单操作",
                        if approved {
                            "已加入白名单"
                        } else {
                            "自动识别"
                        },
                        |ui| {
                            ui.row()
                                .w_fill()
                                .px(14)
                                .py(10)
                                .gap(8)
                                .items_center()
                                .children(|ui| {
                                    ui.column().w_fill().gap(3).children(|ui| {
                                        ui.text(explanation(app))
                                            .text_size(13)
                                            .font_semibold()
                                            .w_fill()
                                            .line_clamp(3);
                                        ui.text(if approved {
                                            "仍须通过启动前的目标核对"
                                        } else {
                                            "识别依据仅用于收录，未验证软件安全性"
                                        })
                                        .text_size(12)
                                        .muted()
                                        .w_fill()
                                        .line_clamp(2);
                                    });
                                    if ui
                                        .button(if approved {
                                            "恢复自动识别"
                                        } else {
                                            "加入白名单"
                                        })
                                        .primary()
                                        .disabled(
                                            s.read_only
                                                || (!approved
                                                    && (hidden || app.health != Health::Available)),
                                        )
                                        .clicked()
                                    {
                                        if approved {
                                            p.approved_apps.remove(&id);
                                        } else {
                                            event = Some(SettingEvent::Approve(id.clone()));
                                        }
                                    }
                                    if ui
                                        .button(if hidden { "取消隐藏" } else { "隐藏" })
                                        .outline()
                                        .disabled(s.read_only)
                                        .clicked()
                                    {
                                        if hidden {
                                            p.hidden_apps.remove(&id);
                                        } else {
                                            p.hidden_apps.insert(id.clone());
                                        }
                                    }
                                    if ui
                                        .button(copy_label)
                                        .outline()
                                        .disabled(program.is_empty())
                                        .clicked()
                                    {
                                        ui.copy_text(program.as_ref());
                                    }
                                });
                        },
                    );
                    section(
                        ui,
                        "版本与元数据",
                        "仅显示本机文件提供的信息",
                        |ui| {
                            ui.column().w_fill().px(14).py(10).gap(8).children(|ui| {
                                field(ui, "应用名称", &app.target.title);
                                field(
                                    ui,
                                    if package {
                                        "系统应用标识"
                                    } else {
                                        "实际目标"
                                    },
                                    &program,
                                );
                                field(ui, "当前状态", status);
                                field(ui, "产品名称", &app.metadata.product);
                                field(ui, "版本号", &app.metadata.version);
                                field(ui, "发布者（公司名）", &app.metadata.company);
                                field(ui, "数字签名", "未验证");
                                field(
                                    ui,
                                    "当前启动参数",
                                    if args.is_empty() && app.health == Health::Available {
                                        "无"
                                    } else {
                                        args
                                    },
                                );
                                field(ui, "工作目录", &app.working_dir.to_string_lossy());
                            });
                        },
                    );
                    section(
                        ui,
                        &format!(
                            "全部发现来源与{}（{} 处）",
                            if package {
                                "应用标识"
                            } else {
                                "真实路径"
                            },
                            app.sources.len()
                        ),
                        if package {
                            "按系统应用标识识别"
                        } else {
                            "按文件身份和启动配置合并"
                        },
                        |ui| {
                            for (i, src) in app.sources.iter().enumerate() {
                                if i > 0 {
                                    divider(ui);
                                }
                                let path = src.path.to_string_lossy();
                                let preferred = (package
                                    || app.target.destination.path() == Some(src.path.as_path()))
                                    && app.health == Health::Available;
                                ui.row()
                                    .w_fill()
                                    .px(14)
                                    .py(9)
                                    .gap(8)
                                    .items_center()
                                    .children(|ui| {
                                        ui.column().w_fill().gap(3).children(|ui| {
                                            let title = format!(
                                                "{}. {}{}",
                                                i + 1,
                                                source_label(src, p),
                                                if preferred { "（当前入口）" } else { "" }
                                            );
                                            ui.text(&title)
                                                .text_size(13)
                                                .font_semibold()
                                                .w_fill()
                                                .truncate()
                                                .tooltip(&title);
                                            ui.text(path.as_ref())
                                                .text_size(12)
                                                .mono()
                                                .w_fill()
                                                .line_clamp(2)
                                                .tooltip(path.as_ref());
                                        });
                                        if ui.button(copy_label).outline().clicked() {
                                            ui.copy_text(path.as_ref());
                                        }
                                    });
                            }
                        },
                    );
                });
            });
        });
        event
    }
}

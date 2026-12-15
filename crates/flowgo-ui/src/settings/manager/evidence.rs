use super::{
    AppState, Application, Health, Manager, Preferences, SettingEvent, Status, TABS, Ui, badge,
    divider,
};
use crate::language::{self, tr};
use crate::settings::{Settings, sources::section};
use flowgo_core::applications::{Source, SourceKind};

impl Settings {
    pub fn open_app_evidence(&mut self, id: &str) {
        self.page = 5;
        self.manager.evidence = Some(id.to_owned());
    }
}

fn field(ui: &mut Ui<'_>, label: &str, value: &str) {
    let value = if value.is_empty() {
        tr("未提供")
    } else {
        value
    };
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
    crate::language::tr(source.kind.label()).to_string()
}

pub(super) fn explanation(app: &Application) -> &'static str {
    if app.health != Health::Available {
        return tr("此入口当前不可启动，请返回应用管理检查或修复");
    }
    if app.changed {
        return tr("目标身份发生变化，需要重新核对");
    }
    if app.elevated {
        return tr("该快捷方式请求管理员权限，请先核对启动参数");
    }
    if app.metadata.reason.is_empty() {
        return tr("未提供识别依据");
    }
    tr(app.metadata.reason)
}

fn source_choices(
    ui: &mut Ui<'_>,
    app: &Application,
    p: &Preferences,
    read_only: bool,
) -> Option<SettingEvent> {
    let id = &app.target.id;
    let mut event = None;
    let t = ui.theme();
    let choice = p.primary_sources.get(id);
    let missing = app.primary_unavailable(p);
    let package = matches!(app.target.destination, super::Destination::Packaged(_));
    let copy = if package {
        tr("复制标识")
    } else {
        tr("复制路径")
    };
    let hint = if missing {
        tr("主要来源不可用，已暂停此项。请恢复自动选择或改选其他等价入口。")
    } else if package {
        tr("打包应用按系统应用标识启动。")
    } else {
        tr("只能选择身份与启动配置相同的已启用入口。切换时会核对来源，不会启动任何程序。")
    };
    ui.row()
        .w_fill()
        .px(14)
        .py(11)
        .items_center()
        .gap(8)
        .rounded(10)
        .bg(if missing { t.muted } else { t.secondary })
        .children(|ui| {
            ui.text(hint)
                .text_size(12)
                .text_color(if missing {
                    t.danger
                } else {
                    crate::accent_text(t)
                })
                .w_fill()
                .line_clamp(3);
            if choice.is_some()
                && ui
                    .button(tr("恢复自动选择"))
                    .outline()
                    .disabled(read_only)
                    .clicked()
            {
                event = Some(SettingEvent::PrimarySource {
                    id: id.clone(),
                    source: None,
                });
            }
        });
    section(
        ui,
        &language::all_sources(app.sources.len()),
        if choice.is_some() {
            tr("已指定主要来源")
        } else {
            tr("自动选择")
        },
        |ui| {
            for (i, src) in app.sources.iter().enumerate() {
                if i > 0 {
                    divider(ui);
                }
                let path = src.path.to_string_lossy();
                let current =
                    choice.is_some() && !missing && src.preference_key().as_ref() == choice;
                let auto = choice.is_none()
                    && (package || app.target.destination.path() == Some(src.path.as_path()))
                    && app.health == Health::Available;
                let eligible = app.accepts_source(src, p);
                let label = if current {
                    tr("当前主要")
                } else if auto {
                    tr("当前入口")
                } else if eligible {
                    tr("可选入口")
                } else if matches!(src.kind, SourceKind::Indexed | SourceKind::Running) {
                    tr("临时来源")
                } else if app.health != Health::Available {
                    tr("不可用")
                } else {
                    tr("不可切换")
                };
                ui.key((src.kind.label(), &src.root, &src.path), |ui| {
                    ui.row()
                        .w_fill()
                        .min_h(66)
                        .px(14)
                        .py(9)
                        .items_center()
                        .gap(8)
                        .when(current, |c| c.bg(t.secondary))
                        .children(|ui| {
                            ui.column().w_fill().gap(4).children(|ui| {
                                let name =
                                    format!("{}. {} · {}", i + 1, source_label(src, p), label);
                                ui.text(&name)
                                    .text_size(13)
                                    .font_semibold()
                                    .w_fill()
                                    .truncate()
                                    .tooltip(&name);
                                ui.text(path.as_ref())
                                    .text_size(12)
                                    .mono()
                                    .w_fill()
                                    .line_clamp(2)
                                    .tooltip(path.as_ref());
                                if !eligible
                                    && matches!(src.entry(), Some(super::Destination::Link(_)))
                                    && p.arguments.contains_key(id)
                                {
                                    ui.text(tr("快捷方式与独立参数不兼容"))
                                        .text_size(12)
                                        .text_color(t.danger);
                                }
                            });
                            if ui.button(copy).outline().clicked() {
                                ui.copy_text(path.as_ref());
                            }
                            if current {
                                ui.text(tr("当前主要"))
                                    .text_size(12)
                                    .text_color(crate::accent_text(t));
                            } else if eligible
                                && (app.sources.len() > 1 || choice.is_some())
                                && ui
                                    .button(tr("设为主要来源"))
                                    .primary()
                                    .disabled(read_only)
                                    .clicked()
                            {
                                event = Some(SettingEvent::PrimarySource {
                                    id: id.clone(),
                                    source: Some(src.clone()),
                                });
                            }
                        });
                });
            }
        },
    );
    event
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
                    tr("正在刷新应用来源…")
                } else {
                    tr("此应用已不在当前来源中。")
                });
                if ui.button(tr("返回应用管理")).outline().clicked() {
                    self.evidence = None;
                }
            });
            return None;
        };
        let (state, matched) = app.decision(p, flowgo_core::now());
        let hidden = p.hidden_apps.contains(&id);
        let rule_label =
            matched.map(|i| language::matched_rule(&p.display_rules.entries()[i].rule().name));
        let approved = p.approved_apps.contains(&id);
        let status = TABS
            .iter()
            .find(|(v, _)| *v == state)
            .map_or("", |(_, name)| tr(name));
        let package = matches!(app.target.destination, super::Destination::Packaged(_));
        let copy_label = if package {
            tr("复制标识")
        } else {
            tr("复制路径")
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
                let display_name = app.display(p);
                badge(ui, app, 38);
                ui.column().w_fill().gap(2).children(|ui| {
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        ui.text(display_name.as_ref())
                            .font_semibold()
                            .text_size(20)
                            .w_fill()
                            .truncate()
                            .tooltip(display_name.as_ref());
                        ui.text(status)
                            .text_size(12)
                            .text_color(if state == AppState::Included {
                                crate::accent_text(t)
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
                if ui.button(tr("返回应用管理")).outline().clicked() {
                    self.tab = TABS.iter().position(|(v, _)| *v == state).unwrap_or(0);
                    self.select(app, p);
                    self.evidence = None;
                }
            });
        divider(ui);
        ui.key(("evidence", &id), |ui| {
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().px(22).py(10).gap(12).children(|ui| {
                    section(
                        ui,
                        tr("识别与白名单操作"),
                        rule_label.as_deref().unwrap_or(if hidden {
                            tr("手动隐藏")
                        } else if approved {
                            tr("已加入白名单")
                        } else {
                            tr("自动识别")
                        }),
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
                                            tr("仍须通过启动前的目标核对")
                                        } else {
                                            tr("识别依据仅用于收录，未验证软件安全性")
                                        })
                                        .text_size(12)
                                        .muted()
                                        .w_fill()
                                        .line_clamp(2);
                                    });
                                    if ui
                                        .button(if approved {
                                            tr("恢复自动识别")
                                        } else {
                                            tr("加入白名单")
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
                                    if state == AppState::Hidden
                                        && let Some(i) = matched
                                    {
                                        if ui.button(tr("查看规则")).outline().clicked() {
                                            self.filters =
                                                Some(super::filters::RulesPage::new(p, Some(i)));
                                            self.evidence = None;
                                        }
                                    } else if ui
                                        .button(if hidden {
                                            tr("取消隐藏")
                                        } else {
                                            tr("隐藏")
                                        })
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
                    if let Some(action) = source_choices(ui, app, p, s.read_only || s.scanning) {
                        event = Some(action);
                    }
                    section(
                        ui,
                        tr("版本与元数据"),
                        tr("仅显示本机文件提供的信息"),
                        |ui| {
                            ui.column().w_fill().px(14).py(10).gap(8).children(|ui| {
                                field(ui, tr("原始名称"), &app.target.title);
                                field(
                                    ui,
                                    if package {
                                        tr("系统应用标识")
                                    } else {
                                        tr("实际目标")
                                    },
                                    &program,
                                );
                                field(ui, tr("当前状态"), status);
                                field(ui, tr("产品名称"), &app.metadata.product);
                                field(ui, tr("版本号"), &app.metadata.version);
                                field(ui, tr("发布者（公司名）"), &app.metadata.company);
                                field(ui, tr("数字签名"), tr("未验证"));
                                field(
                                    ui,
                                    tr("当前启动参数"),
                                    if args.is_empty() && app.health == Health::Available {
                                        tr("无")
                                    } else {
                                        args
                                    },
                                );
                                field(ui, tr("工作目录"), &app.working_dir.to_string_lossy());
                            });
                        },
                    );
                });
            });
        });
        event
    }
}

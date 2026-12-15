use super::bindings::{Bindings, Origin};
use super::{Icon, SettingEvent, Status, divider};
use crate::language::{self, tr};
use cpui::Ui;
use flowgo_core::{
    Destination, Preferences,
    applications::{AppState, Application, Health},
};
use std::{collections::BTreeSet, path::Path};

mod evidence;
mod filters;
mod grouping;
mod profiles;
mod review;
mod usage;
pub(super) use usage::date as display_date;

const TABS: [(AppState, &str); 4] = [
    (AppState::Included, "已收录"),
    (AppState::Review, "待确认"),
    (AppState::Broken, "失效"),
    (AppState::Hidden, "已隐藏"),
];

#[derive(Default)]
pub(super) struct Manager {
    pub(super) bindings: Option<Bindings>,
    pub(super) profiles: Option<profiles::Profiles>,
    pub(super) evidence: Option<String>,
    pub(super) filters: Option<filters::RulesPage>,
    pub(super) usage: Option<usage::UsagePage>,
    pub(super) grouping: Option<grouping::Grouping>,
    pub(super) repair: Option<String>,
    tab: usize,
    reviewing: bool,
    checked: std::collections::BTreeMap<String, Destination>,
    filter: String,
    root: String,
    selected: String,
    alias: String,
    args: String,
    problem: Option<String>,
}

pub(super) use flowgo_core::quick::valid_alias;

fn root_name(path: &Path) -> String {
    if path.ends_with(r"Start Menu\Programs") {
        return tr("开始菜单").into();
    }
    if path.ends_with("Desktop") {
        return tr("桌面").into();
    }
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
fn sources(app: &Application, p: &Preferences) -> String {
    app.sources
        .iter()
        .map(|s| evidence::source_label(s, p))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>()
        .join(tr("、"))
}
fn aliases(app: &Application, prefs: &Preferences) -> String {
    prefs
        .aliases_for(&app.target.id)
        .collect::<Vec<_>>()
        .join(", ")
}
fn conflict(p: &Preferences, id: &str) -> Option<(String, String)> {
    let name = p.aliases_for(id).find(|a| p.aliases[*a].len() > 1)?;
    let base = name.chars().take(26).collect::<String>();
    let alternate = (2..=999999)
        .map(|i| format!("{base}{i}"))
        .find(|a| !p.aliases.contains_key(a))?;
    Some((name.to_owned(), alternate))
}
pub(super) fn badge(ui: &mut Ui<'_>, app: &Application, size: i32) {
    crate::native_icons::application(ui, Some(&app.target.destination), size);
}
pub(super) fn card(ui: &mut Ui<'_>, name: &str, body: impl FnOnce(&mut Ui<'_>)) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .rounded(12)
        .bg(t.surface)
        .border(1, t.border)
        .p(14)
        .gap(9)
        .children(|ui| {
            ui.text(name).text_size(13).font_semibold();
            body(ui);
        });
}
pub(super) fn field(ui: &mut Ui<'_>, name: &str, value: &str) {
    ui.row().gap(8).w_fill().children(|ui| {
        ui.text(name).text_size(12).muted().w(74);
        ui.text(value)
            .text_size(12)
            .w_fill()
            .line_clamp(3)
            .tooltip(value);
    });
}

fn edited(
    p: &mut Preferences,
    app: &Application,
    alias: &str,
    arguments: &str,
) -> Result<(), String> {
    let args = flowgo_actions::arguments(arguments)
        .map_err(|_| tr("请检查启动参数的长度和双引号。").to_owned())?;
    let id = &app.target.id;
    bind_aliases(p, id, alias)?;
    if matches!(app.target.destination, Destination::Program(_)) {
        if args.is_empty() {
            p.arguments.remove(id);
        } else {
            p.arguments.insert(id.clone(), args);
        }
    }
    Ok(())
}

fn bind_aliases(p: &mut Preferences, id: &str, alias: &str) -> Result<(), String> {
    let values = alias
        .split([',', '，'])
        .map(|a| a.trim().to_lowercase())
        .filter(|a| !a.is_empty())
        .collect::<BTreeSet<_>>();
    for value in &values {
        if !valid_alias(value) {
            return Err(tr("别名不能含空格、保留前缀或超过 32 个字符。").into());
        }
        if p.aliases
            .get(value)
            .is_some_and(|ids| !ids.iter().any(|s| s == id))
        {
            return Err(language::alias_taken(value));
        }
    }
    p.aliases.retain(|a, ids| {
        if !values.contains(a) {
            ids.retain(|s| s != id);
        }
        !ids.is_empty()
    });
    p.prune_alias_defaults();
    for value in values {
        let ids = p.aliases.entry(value).or_default();
        if !ids.iter().any(|v| v == id) {
            ids.push(id.to_owned());
        }
    }
    Ok(())
}

impl Manager {
    pub(super) fn apply_binding(
        &self,
        next: &mut Preferences,
        apps: &[Application],
        id: &str,
    ) -> Result<(), String> {
        let app = apps
            .iter()
            .find(|a| {
                a.target.id == id && self.selected == id && a.state(next) == AppState::Included
            })
            .ok_or(tr("应用已变化，请重新选择。"))?;
        edited(next, app, &self.alias, &self.args)
    }
    fn select(&mut self, app: &Application, p: &Preferences) {
        self.selected = app.target.id.clone();
        self.alias = aliases(app, p);
        self.args = p
            .arguments
            .get(&self.selected)
            .map_or_else(String::new, |args| flowgo_actions::display_arguments(args));
        self.problem = None;
    }
    pub(super) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &mut Preferences,
        saved: bool,
    ) -> Option<SettingEvent> {
        let t = ui.theme();
        if self.profiles.is_some() {
            return self.profile_page(ui, s, p);
        }
        if self.filters.is_some() {
            return self.display_page(ui, s, p, saved);
        }
        if self.usage.is_some() {
            return self.usage_page(ui, s, p);
        }
        if self.grouping.is_some() {
            return self.versions(ui, s, p);
        }
        if self.evidence.is_some() {
            return self.evidence_page(ui, s, p);
        }
        let width = ui.window_size().0;
        let stamp = flowgo_core::now();
        let mut event = self.toolbar(ui, s, p, saved, stamp);
        let term = self.filter.trim().to_lowercase();
        let rows: Vec<_> = s
            .applications
            .iter()
            .filter(|a| {
                review::matches(self.tab, a, p, stamp)
                    && (self.root.is_empty()
                        || a.sources.iter().any(|s| s.root == Path::new(&self.root)))
                    && (term.is_empty()
                        || a.display(p).to_lowercase().contains(&term)
                        || a.target.title.to_lowercase().contains(&term)
                        || a.category(p).to_lowercase().contains(&term)
                        || p.aliases_for(&a.target.id).any(|v| v.contains(&term))
                        || [
                            &a.metadata.product,
                            &a.metadata.company,
                            &a.metadata.version,
                        ]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&term))
                        || a.program.to_string_lossy().to_lowercase().contains(&term)
                        || a.sources.iter().any(|s| {
                            evidence::source_label(s, p).to_lowercase().contains(&term)
                                || s.path.to_string_lossy().to_lowercase().contains(&term)
                        }))
            })
            .collect();
        if let Some(decision) = self.review_bar(ui, &rows, p) {
            event = Some(decision);
        }
        if rows.is_empty() {
            ui.column().fill().center().gap(10).children(|ui| {
                ui.icon(Icon::Search)
                    .size(24)
                    .text_color(t.muted_foreground);
                ui.text(if s.scanning {
                    tr("正在检查应用来源…")
                } else if !term.is_empty() || !self.root.is_empty() {
                    tr("没有匹配的应用")
                } else {
                    [
                        tr("当前没有收录的应用"),
                        tr("没有待确认的应用"),
                        tr("没有失效应用"),
                        tr("没有隐藏的应用"),
                        tr("尚未发现应用"),
                        tr("未发现便携应用"),
                        tr("过去七天没有新增应用"),
                    ][self.tab]
                })
                .muted();
                if !term.is_empty() || !self.root.is_empty() {
                    if ui.button(tr("清除筛选")).outline().clicked() {
                        self.filter.clear();
                        self.root.clear();
                    }
                } else if self.tab == 0 {
                    ui.text(tr("可在「搜索与启动」添加本机应用目录。"))
                        .text_size(12)
                        .muted();
                }
            });
            return event;
        }
        if !rows.iter().any(|a| a.target.id == self.selected) {
            self.select(rows[0], p);
        }
        ui.row().fill().children(|ui| {
            let list_width = ((width - 220.) * 0.435).clamp(194., 340.).min(width - 584.) as i32;
            ui.column().w(list_width).h_fill().p(10).children(|ui| {
                ui.list(rows.len())
                    .fill()
                    .row_height(if self.reviewing { 88 } else { 60 })
                    .row_key(|i| &rows[i].target.id)
                    .show(|ui, i| {
                        let app = rows[i];
                        for j in [i.wrapping_sub(1), i + 1] {
                            if let Some(next) = rows.get(j) {
                                crate::native_icons::prefetch(
                                    ui,
                                    &next.target.destination,
                                    if self.reviewing { 30 } else { 34 },
                                );
                            }
                        }
                        let active = self.selected == app.target.id;
                        let (_, r) = ui
                            .row()
                            .w_fill()
                            .h(if self.reviewing { 82 } else { 55 })
                            .rounded(10)
                            .items_center()
                            .gap(10)
                            .px(10)
                            .when(active, |c| c.bg(t.secondary).border(1, t.border))
                            .when(!active, |c| c.hover(|s| s.bg(t.muted)))
                            .children_with_response(|ui| {
                                if self.reviewing {
                                    self.review_row(ui, app, p);
                                    return;
                                }
                                let display_name = app.display(p);
                                badge(ui, app, 34);
                                ui.column().w_fill().gap(2).children(|ui| {
                                    ui.text(display_name.as_ref())
                                        .font_semibold()
                                        .text_size(13)
                                        .w_fill()
                                        .truncate()
                                        .tooltip(display_name.as_ref());
                                    let mut sub = sources(app, p);
                                    if !app.metadata.version.is_empty() {
                                        sub.push_str(&format!(" · {}", app.metadata.version));
                                    }
                                    if conflict(p, &app.target.id).is_some() {
                                        sub.push_str(tr(" · 别名冲突"));
                                    }
                                    let aliases = aliases(app, p);
                                    if !aliases.is_empty() {
                                        sub.push_str(" · ");
                                        sub.push_str(&language::profile_aliases(&aliases));
                                    }
                                    ui.text(&sub)
                                        .text_size(12)
                                        .muted()
                                        .w_fill()
                                        .truncate()
                                        .tooltip(&sub);
                                });
                            });
                        if r.clicked() {
                            self.select(app, p);
                        }
                    });
            });
            ui.column().w(1).h_fill().bg(t.border).children(|_| {});
            if let Some(app) = rows.iter().find(|a| a.target.id == self.selected) {
                ui.key(&app.target.id, |ui| {
                    ui.scroll().fill().children(|ui| {
                        ui.column()
                            .w_fill()
                            .p(if width < 930. { 12 } else { 20 })
                            .gap(14)
                            .children(|ui| {
                                if let Some(e) = self.details(ui, s, p, app) {
                                    event = Some(e);
                                }
                            });
                    });
                });
            }
        });
        event
    }

    fn details(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &mut Preferences,
        app: &Application,
    ) -> Option<SettingEvent> {
        let t = ui.theme();
        let id = &app.target.id;
        let mut event = None;
        let (state, matched) = app.decision(p, flowgo_core::now());
        let link = matches!(app.target.destination, Destination::Link(_));
        let package = matches!(app.target.destination, Destination::Packaged(_));
        ui.row().w_fill().gap(10).items_center().children(|ui| {
            let display_name = app.display(p);
            badge(ui, app, 42);
            ui.column().w_fill().gap(3).children(|ui| {
                ui.text(display_name.as_ref())
                    .text_size(20)
                    .font_semibold()
                    .truncate()
                    .w_fill()
                    .tooltip(display_name.as_ref());
                ui.text(if package {
                    tr("Windows 打包应用")
                } else if link {
                    tr("Windows 快捷方式")
                } else {
                    tr("本机应用程序")
                })
                .text_size(12)
                .muted();
            });
            if app.can_configure(p) && ui.button(tr("启动配置")).outline().clicked() {
                self.profiles = Some(profiles::Profiles::new(app, p, None));
            }
            if self.reviewing
                && state == AppState::Review
                && ui
                    .button(tr("单项收录"))
                    .primary()
                    .disabled(s.read_only)
                    .clicked()
            {
                event = Some(SettingEvent::Approve(id.clone()));
            }
            if state == AppState::Hidden
                && let Some(i) = matched
            {
                if ui.button(tr("查看规则")).outline().clicked() {
                    self.filters = Some(filters::RulesPage::new(p, Some(i)));
                }
                return;
            }
            let hidden = state == AppState::Hidden;
            if ui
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
                    p.hidden_apps.remove(id);
                } else {
                    p.hidden_apps.insert(id.clone());
                }
            }
        });
        divider(ui);
        if let Some(i) = matched {
            let rule = &p.display_rules.entries()[i].rule().name;
            let text = language::display_match(rule);
            ui.text(&text)
                .text_size(12)
                .text_color(crate::accent_text(t))
                .w_fill()
                .truncate()
                .tooltip(&text);
        }
        if state == AppState::Included
            && let Some((name, alternate)) = conflict(p, id)
        {
            ui.row()
                .w_fill()
                .p(10)
                .gap(8)
                .rounded(10)
                .bg(t.muted)
                .items_center()
                .children(|ui| {
                    ui.text(language::alias_conflict(&name))
                        .text_color(t.danger)
                        .text_size(12)
                        .w_fill();
                    if ui
                        .button(language::use_alias(&alternate))
                        .outline()
                        .disabled(s.read_only)
                        .clicked()
                    {
                        if let Some(ids) = p.aliases.get_mut(&name) {
                            ids.retain(|v| v != id);
                        }
                        p.aliases.insert(alternate, vec![id.clone()]);
                        p.prune_alias_defaults();
                        self.alias = aliases(app, p);
                        self.problem = None;
                    }
                });
        }
        if state == AppState::Broken
            && app.health == Health::Available
            && app.primary_unavailable(p)
        {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.text(tr("指定的主要来源不可用，已暂停此项。"))
                    .w_fill()
                    .text_size(12)
                    .text_color(t.danger);
                if ui
                    .button(tr("恢复自动选择"))
                    .outline()
                    .disabled(s.read_only || s.scanning)
                    .clicked()
                {
                    event = Some(SettingEvent::PrimarySource {
                        id: id.clone(),
                        source: None,
                    });
                }
            });
        } else if state == AppState::Broken {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.text(if app.program_id.is_some() {
                    tr("请确认新位置和启动参数")
                } else {
                    tr("没有可核对的原始文件标识")
                })
                .text_size(12)
                .text_color(t.danger)
                .w_fill();
                if ui
                    .button(tr("修复绑定"))
                    .outline()
                    .disabled(s.read_only || app.program_id.is_none())
                    .clicked()
                {
                    self.repair = Some(id.clone());
                }
            });
        }
        if !self.reviewing && state == AppState::Review {
            card(ui, tr("确认应用来源"), |ui| {
                ui.text(if app.elevated {
                    tr("快捷方式请求管理员权限，请核对目标与参数。")
                } else if app.changed {
                    tr("原入口的程序或启动配置已改变，原绑定不会自动转移。")
                } else {
                    tr("请核对应用的实际目标。确认收录不会启动程序。")
                })
                .text_size(13)
                .w_fill();
                if ui
                    .button(tr("确认收录"))
                    .primary()
                    .disabled(s.read_only)
                    .clicked()
                {
                    event = Some(SettingEvent::Approve(id.clone()));
                }
            });
        }
        card(ui, tr("程序来源与身份信息"), |ui| {
            let label = sources(app, p);
            let narrow = ui.window_size().0 < 970.;
            let mut usage_button = |ui: &mut Ui<'_>| {
                if ui.button(tr("使用与占用")).outline().clicked() {
                    self.usage = Some(usage::UsagePage::new(app));
                }
            };
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.text(&label)
                    .text_size(12)
                    .muted()
                    .w_fill()
                    .truncate()
                    .tooltip(&label);
                if narrow {
                    usage_button(ui);
                }
            });
            ui.row().w_fill().gap(8).children(|ui| {
                if !narrow {
                    usage_button(ui);
                }
                if ui.button(tr("版本分组")).outline().clicked() {
                    self.grouping = Some(grouping::Grouping::new(app, s.applications, p));
                }
                if ui.button(tr("来源与版本详情")).outline().clicked() {
                    self.evidence = Some(id.clone());
                }
            });
            if self.reviewing {
                field(ui, tr("识别理由"), evidence::explanation(app));
            }
            for src in &app.sources {
                field(
                    ui,
                    if package {
                        tr("应用标识")
                    } else if src
                        .path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
                    {
                        tr("快捷方式")
                    } else {
                        tr("来源入口")
                    },
                    &src.path.to_string_lossy(),
                );
            }
            if !app.program.as_os_str().is_empty() {
                field(ui, tr("目标路径"), &app.program.to_string_lossy());
            }
            if !app.working_dir.as_os_str().is_empty() {
                field(ui, tr("工作目录"), &app.working_dir.to_string_lossy());
            }
            field(
                ui,
                tr("身份核实"),
                match app.health {
                    Health::Available if app.primary_unavailable(p) => {
                        tr("主要来源不可用，请重新选择入口")
                    }
                    Health::Available if package => tr("启动时重新核对系统应用标识"),
                    Health::Available => tr("已记录本机文件标识，启动前再次核对"),
                    Health::Missing => tr("目标已移除或路径改变，已暂停启动"),
                    Health::Unavailable => tr("来源或工作目录暂不可访问"),
                    Health::Unsupported => tr("无法读取快捷方式，请核对原文件"),
                },
            );
            if app.elevated {
                field(ui, tr("启动权限"), tr("请求管理员权限"));
            }
        });
        if let Some(msg) = &self.problem {
            ui.text(msg).text_size(12).w_fill().text_color(t.danger);
        }
        card(ui, tr("启动参数与别名设置"), |ui| {
            if package {
                ui.text(tr("使用 Windows 应用标识启动，不附加参数。"))
                    .text_size(12)
                    .muted()
                    .w_fill();
            } else if link {
                field(
                    ui,
                    tr("原始参数"),
                    if app.arguments.is_empty() {
                        tr("无")
                    } else {
                        &app.arguments
                    },
                );
                ui.text(tr("启动时使用快捷方式中保存的参数。"))
                    .text_size(12)
                    .muted()
                    .w_fill();
            } else {
                ui.row().items_center().w_fill().gap(8).children(|ui| {
                    ui.text(tr("启动参数")).text_size(12).w(64);
                    ui.text_input(&mut self.args)
                        .placeholder(tr("可选"))
                        .w_fill()
                        .aria_label(tr("启动参数"));
                });
            }
            ui.row().items_center().w_fill().gap(8).children(|ui| {
                ui.text(tr("触发别名")).text_size(12).w(64);
                ui.text_input(&mut self.alias)
                    .placeholder(tr("多个别名用逗号分隔"))
                    .w_fill()
                    .aria_label(tr("触发别名"));
                if ui
                    .button(tr("保存"))
                    .primary()
                    .disabled(s.read_only || state != AppState::Included)
                    .clicked()
                {
                    self.bindings =
                        Bindings::conflicts(p, &self.alias, id, Origin::Application, None);
                    self.problem = if self.bindings.is_none() {
                        edited(p, app, &self.alias, &self.args).err()
                    } else {
                        None
                    };
                }
            });
            if state != AppState::Included {
                ui.text(tr("仅已收录的应用可保存修改。"))
                    .muted()
                    .text_size(12)
                    .w_fill();
            }
            if app.sources.len() > 1 {
                field(
                    ui,
                    tr("已合并来源"),
                    &language::entry_count(app.sources.len()),
                );
            }
        });
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alias_suggestion_checks_existing_keys() {
        let mut p = Preferences::default();
        p.aliases
            .insert("term".into(), vec!["one".into(), "two".into()]);
        p.aliases.insert("term2".into(), vec!["three".into()]);
        assert_eq!(conflict(&p, "one"), Some(("term".into(), "term3".into())));
        assert!(conflict(&p, "three").is_none());
    }
    #[test]
    fn aliases_reject_reserved_prefixes_whitespace_and_delimiters() {
        for a in ["gh", "@work", "f", "?", "a,b", "wx x", ""] {
            assert!(!valid_alias(a));
        }
        for a in ["v", "打开", "wx", "np"] {
            assert!(valid_alias(a));
        }
    }
}

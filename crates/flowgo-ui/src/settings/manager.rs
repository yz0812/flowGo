use super::{Icon, SettingEvent, Status, divider};
use cpui::Ui;
use flowgo_core::{
    Destination, Preferences,
    applications::{AppState, Application, Health},
};
use std::{collections::BTreeSet, path::Path};

mod evidence;

const TABS: [(AppState, &str); 4] = [
    (AppState::Included, "已收录"),
    (AppState::Review, "待确认"),
    (AppState::Broken, "失效"),
    (AppState::Hidden, "已隐藏"),
];

#[derive(Default)]
pub(super) struct Manager {
    pub(super) evidence: Option<String>,
    pub(super) repair: Option<String>,
    tab: usize,
    filter: String,
    root: String,
    selected: String,
    alias: String,
    args: String,
    problem: Option<String>,
}

pub(super) fn valid_alias(alias: &str) -> bool {
    !alias.is_empty()
        && alias.chars().count() <= 32
        && !alias
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
        && !alias.contains([',', '，'])
        && !alias.starts_with(['@', '>', '?', ':', '='])
        && ![
            "app", "d", "f", "set", "s", "es", "clip", "p", "bm", "tab", "w", "wf", "gh",
        ]
        .contains(&alias)
}

fn root_name(path: &Path) -> String {
    if path.ends_with(r"Start Menu\Programs") {
        return "开始菜单".into();
    }
    if path.ends_with("Desktop") {
        return "桌面".into();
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
        .join("、")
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
pub(super) fn badge(ui: &mut Ui<'_>, name: &str, size: i32) {
    let t = ui.theme();
    let initials = name
        .chars()
        .filter(char::is_ascii_uppercase)
        .take(2)
        .collect::<String>();
    let text = if initials.is_empty() {
        name.chars().take(1).collect()
    } else {
        initials
    };
    ui.column()
        .size(size, size)
        .rounded(9)
        .bg(t.accent)
        .center()
        .children(|ui| {
            ui.text(text)
                .text_size(14)
                .font_bold()
                .text_color(t.accent_foreground);
        });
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
    let values = alias
        .split([',', '，'])
        .map(|a| a.trim().to_lowercase())
        .filter(|a| !a.is_empty())
        .collect::<BTreeSet<_>>();
    let id = &app.target.id;
    for value in &values {
        if !valid_alias(value) {
            return Err("别名不能含空格、保留前缀或超过 32 个字符。".into());
        }
        if p.aliases.get(value).is_some_and(|ids| !ids.contains(id)) {
            return Err(format!("别名 {value} 已占用，请换一个别名。"));
        }
    }
    let args = flowgo_actions::arguments(arguments)
        .map_err(|_| "请检查启动参数的长度和双引号。".to_owned())?;
    p.aliases.retain(|a, ids| {
        if !values.contains(a) {
            ids.retain(|s| s != id);
        }
        !ids.is_empty()
    });
    for value in values {
        let ids = p.aliases.entry(value).or_default();
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    if matches!(app.target.destination, Destination::Program(_)) {
        if args.is_empty() {
            p.arguments.remove(id);
        } else {
            p.arguments.insert(id.clone(), args);
        }
    }
    Ok(())
}

impl Manager {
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
        let mut event = None;
        if self.evidence.is_some() {
            return self.evidence_page(ui, s, p);
        }
        let width = ui.window_size().0;
        let mut counts = [0; 4];
        let mut dirs = BTreeSet::new();
        for app in s.applications {
            if let Some(i) = TABS.iter().position(|(state, _)| *state == app.state(p)) {
                counts[i] += 1;
            }
            for src in &app.sources {
                dirs.insert(src.root.clone());
            }
        }
        let mut choices = vec![(String::new(), String::from("全部目录"))];
        for path in dirs {
            choices.push((path.display().to_string(), root_name(&path)));
        }
        if !choices.iter().any(|(key, _)| *key == self.root) {
            self.root.clear();
        }
        ui.row()
            .w_fill()
            .px(20)
            .pt(16)
            .items_center()
            .gap(8)
            .children(|ui| {
                ui.text("应用管理").text_size(19).font_bold();
                ui.spacer();
                if s.read_only {
                    ui.text("只读安全模式").text_color(t.danger).text_size(12);
                } else if saved {
                    ui.text("已保存").text_color(t.accent).text_size(12);
                }
                if ui
                    .button(if s.scanning {
                        "正在刷新…"
                    } else {
                        "手动刷新"
                    })
                    .disabled(s.scanning)
                    .outline()
                    .clicked()
                {
                    event = Some(SettingEvent::Rescan);
                }
            });
        ui.row()
            .w_fill()
            .px(20)
            .py(12)
            .gap(6)
            .items_center()
            .children(|ui| {
                if width < 960. {
                    let opts = TABS
                        .iter()
                        .enumerate()
                        .map(|(i, (_, name))| (i, format!("{name}  {}", counts[i])))
                        .collect::<Vec<_>>();
                    ui.select(&mut self.tab, &opts)
                        .w(112)
                        .aria_label("应用状态");
                } else {
                    for (i, (_, name)) in TABS.iter().enumerate() {
                        let active = self.tab == i;
                        let (_, r) = ui
                            .row()
                            .h(30)
                            .rounded(15)
                            .border(1, t.border)
                            .px(10)
                            .items_center()
                            .bg(if active { t.secondary } else { t.surface })
                            .children_with_response(|ui| {
                                ui.text(format!("{name}  {}", counts[i]))
                                    .font_semibold()
                                    .text_size(12)
                                    .text_color(if active { t.accent } else { t.foreground });
                            });
                        if r.clicked() {
                            self.tab = i;
                        }
                    }
                }
                ui.spacer();
                ui.select(&mut self.root, &choices)
                    .w(112)
                    .aria_label("筛选来源目录");
                ui.text_input(&mut self.filter)
                    .w(176)
                    .placeholder("名称、路径、版本…")
                    .icon(Icon::Search)
                    .clearable();
            });
        divider(ui);
        let term = self.filter.trim().to_lowercase();
        let rows: Vec<_> = s
            .applications
            .iter()
            .filter(|a| {
                a.state(p) == TABS[self.tab].0
                    && (self.root.is_empty()
                        || a.sources.iter().any(|s| s.root == Path::new(&self.root)))
                    && (term.is_empty()
                        || a.target.title.to_lowercase().contains(&term)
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
        if rows.is_empty() {
            ui.column().fill().center().gap(10).children(|ui| {
                ui.icon(Icon::Search)
                    .size(24)
                    .text_color(t.muted_foreground);
                ui.text(if s.scanning {
                    "正在检查应用来源…"
                } else if !term.is_empty() || !self.root.is_empty() {
                    "没有匹配的应用"
                } else {
                    [
                        "当前没有收录的应用",
                        "没有待确认的应用",
                        "没有失效应用",
                        "没有隐藏的应用",
                    ][self.tab]
                })
                .muted();
                if !term.is_empty() || !self.root.is_empty() {
                    if ui.button("清除筛选").outline().clicked() {
                        self.filter.clear();
                        self.root.clear();
                    }
                } else if self.tab == 0 {
                    ui.text("可在「搜索与启动」添加本机应用目录。")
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
            let list_width = ((width - 220.) * 0.435).clamp(194., 340.) as i32;
            ui.column().w(list_width).h_fill().p(10).children(|ui| {
                ui.list(rows.len())
                    .fill()
                    .row_height(60)
                    .row_key(|i| &rows[i].target.id)
                    .show(|ui, i| {
                        let app = rows[i];
                        let active = self.selected == app.target.id;
                        let (_, r) = ui
                            .row()
                            .w_fill()
                            .h(55)
                            .rounded(10)
                            .items_center()
                            .gap(10)
                            .px(10)
                            .when(active, |c| c.bg(t.secondary).border(1, t.border))
                            .when(!active, |c| c.hover(|s| s.bg(t.muted)))
                            .children_with_response(|ui| {
                                badge(ui, &app.target.title, 34);
                                ui.column().w_fill().gap(2).children(|ui| {
                                    ui.text(&app.target.title)
                                        .font_semibold()
                                        .text_size(13)
                                        .w_fill()
                                        .truncate()
                                        .tooltip(&app.target.title);
                                    let mut sub = sources(app, p);
                                    if !app.metadata.version.is_empty() {
                                        sub.push_str(&format!(" · {}", app.metadata.version));
                                    }
                                    if conflict(p, &app.target.id).is_some() {
                                        sub.push_str(" · 别名冲突");
                                    }
                                    let aliases = aliases(app, p);
                                    if !aliases.is_empty() {
                                        sub.push_str(&format!(" · 别名 {aliases}"));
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
        let state = app.state(p);
        let link = matches!(app.target.destination, Destination::Link(_));
        let package = matches!(app.target.destination, Destination::Packaged(_));
        ui.row().w_fill().gap(10).items_center().children(|ui| {
            badge(ui, &app.target.title, 42);
            ui.column().w_fill().gap(3).children(|ui| {
                ui.text(&app.target.title)
                    .text_size(17)
                    .font_bold()
                    .truncate()
                    .w_fill()
                    .tooltip(&app.target.title);
                ui.text(if package {
                    "Windows 打包应用"
                } else if link {
                    "Windows 快捷方式"
                } else {
                    "本机应用程序"
                })
                .text_size(12)
                .muted();
            });
            let hidden = state == AppState::Hidden;
            if ui
                .button(if hidden { "取消隐藏" } else { "隐藏" })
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
                    ui.text(format!("别名 {name} 同时匹配多个应用"))
                        .text_color(t.danger)
                        .text_size(12)
                        .w_fill();
                    if ui
                        .button(format!("改用 {alternate}"))
                        .outline()
                        .disabled(s.read_only)
                        .clicked()
                    {
                        if let Some(ids) = p.aliases.get_mut(&name) {
                            ids.retain(|v| v != id);
                        }
                        p.aliases.insert(alternate, vec![id.clone()]);
                        self.alias = aliases(app, p);
                        self.problem = None;
                    }
                });
        }
        if state == AppState::Broken {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.text(if app.program_id.is_some() {
                    "请确认新位置和启动参数"
                } else {
                    "没有可核对的原始文件标识"
                })
                .text_size(12)
                .text_color(t.danger)
                .w_fill();
                if ui
                    .button("修复绑定")
                    .outline()
                    .disabled(s.read_only || app.program_id.is_none())
                    .clicked()
                {
                    self.repair = Some(id.clone());
                }
            });
        }
        if state == AppState::Review {
            card(ui, "确认应用来源", |ui| {
                ui.text(if app.elevated {
                    "快捷方式请求管理员权限，请核对目标与参数。"
                } else if app.changed {
                    "原入口的程序或启动配置已改变，原绑定不会自动转移。"
                } else {
                    "请核对应用的实际目标。确认收录不会启动程序。"
                })
                .text_size(13)
                .w_fill();
                if ui
                    .button("确认收录")
                    .primary()
                    .disabled(s.read_only)
                    .clicked()
                {
                    event = Some(SettingEvent::Approve(id.clone()));
                }
            });
        }
        card(ui, "程序来源与身份信息", |ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                let label = sources(app, p);
                ui.text(&label)
                    .text_size(12)
                    .muted()
                    .w_fill()
                    .truncate()
                    .tooltip(&label);
                if ui.button("来源与版本详情").outline().clicked() {
                    self.evidence = Some(id.clone());
                }
            });
            for src in &app.sources {
                field(
                    ui,
                    if package {
                        "应用标识"
                    } else if src
                        .path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
                    {
                        "快捷方式"
                    } else {
                        "来源入口"
                    },
                    &src.path.to_string_lossy(),
                );
            }
            if !app.program.as_os_str().is_empty() {
                field(ui, "目标路径", &app.program.to_string_lossy());
            }
            if !app.working_dir.as_os_str().is_empty() {
                field(ui, "工作目录", &app.working_dir.to_string_lossy());
            }
            field(
                ui,
                "身份核实",
                match app.health {
                    Health::Available if package => "启动时重新核对系统应用标识",
                    Health::Available => "已记录本机文件标识，启动前再次核对",
                    Health::Missing => "目标已移除或路径改变，已暂停启动",
                    Health::Unavailable => "来源或工作目录暂不可访问",
                    Health::Unsupported => "无法读取快捷方式，请核对原文件",
                },
            );
            if app.elevated {
                field(ui, "启动权限", "请求管理员权限");
            }
        });
        if let Some(msg) = &self.problem {
            ui.text(msg).text_size(12).w_fill().text_color(t.danger);
        }
        card(ui, "启动参数与别名设置", |ui| {
            if package {
                ui.text("使用 Windows 应用标识启动，不附加参数。")
                    .text_size(12)
                    .muted()
                    .w_fill();
            } else if link {
                field(
                    ui,
                    "原始参数",
                    if app.arguments.is_empty() {
                        "无"
                    } else {
                        &app.arguments
                    },
                );
                ui.text("启动时使用快捷方式中保存的参数。")
                    .text_size(12)
                    .muted()
                    .w_fill();
            } else {
                ui.row().items_center().w_fill().gap(8).children(|ui| {
                    ui.text("启动参数").text_size(12).w(64);
                    ui.text_input(&mut self.args)
                        .placeholder("可选")
                        .w_fill()
                        .aria_label("启动参数");
                });
            }
            ui.row().items_center().w_fill().gap(8).children(|ui| {
                ui.text("触发别名").text_size(12).w(64);
                ui.text_input(&mut self.alias)
                    .placeholder("多个别名用逗号分隔")
                    .w_fill()
                    .aria_label("触发别名");
                if ui
                    .button("保存")
                    .primary()
                    .disabled(s.read_only || state != AppState::Included)
                    .clicked()
                {
                    self.problem = edited(p, app, &self.alias, &self.args).err();
                }
            });
            if state != AppState::Included {
                ui.text("仅已收录的应用可保存修改。")
                    .muted()
                    .text_size(12)
                    .w_fill();
            }
            if app.sources.len() > 1 {
                field(ui, "已合并来源", &format!("{} 个入口", app.sources.len()));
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

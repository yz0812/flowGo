//! Plugins page: built-in and external plugins, keyword overrides, web shortcuts,
//! snippets and workspaces. Every edit keeps `PluginSettings::valid` true, because the
//! settings page auto-saves and an invalid draft would be rolled back mid-typing.
use super::{SettingEvent, Status, Ui, divider, group, row, settings_row};
use crate::language::tr;
use cpui::FileDialog;
use flowgo_core::Preferences;
use flowgo_core::plugins::{Snippet, WebShortcut};
use flowgo_core::workspace::Step;
use std::collections::BTreeMap;

/// One plugin as shown in settings. Built by the desktop from the plugin registry.
#[derive(Clone, Debug, Default)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub runtime: String,
    pub builtin: bool,
    pub features: Vec<FeatureInfo>,
    pub permissions: Vec<String>,
    /// Last error or runtime state, if any.
    pub status: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct FeatureInfo {
    pub code: String,
    pub explain: String,
    /// Keywords declared by the plugin, before user overrides.
    pub keywords: Vec<String>,
    /// Labels of regex / any-text triggers.
    pub triggers: Vec<String>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Plugins,
    Web,
    Snippets,
    Workspaces,
}

#[derive(Default)]
pub(super) struct Editor {
    tab: Tab,
    expanded: Option<String>,
    keywords: BTreeMap<String, String>,
    snippet_name: String,
    snippet_text: String,
    workspace_name: String,
}

const MAX_WEB: usize = 32;
const MAX_STEPS: usize = 32;

fn valid_keyword(k: &str) -> bool {
    !k.is_empty() && k.chars().count() <= 16 && !k.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn parse_keywords(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for k in text.split(|c: char| c.is_whitespace() || c == ',' || c == '，') {
        if valid_keyword(k) && !out.iter().any(|o| o.eq_ignore_ascii_case(k)) && out.len() < 8 {
            out.push(k.to_owned());
        }
    }
    out
}

impl Editor {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        draft: &mut Preferences,
        status: &Status<'_>,
    ) -> Option<SettingEvent> {
        let mut event = None;
        let locked = status.read_only;
        ui.row().gap(6).children(|ui| {
            for (tab, name) in [
                (Tab::Plugins, tr("插件列表")),
                (Tab::Web, tr("网页搜索")),
                (Tab::Snippets, tr("文本片段")),
                (Tab::Workspaces, tr("工作空间")),
            ] {
                let b = ui.button(name).small();
                let b = if self.tab == tab { b.primary() } else { b.ghost() };
                if b.clicked() {
                    self.tab = tab;
                }
            }
        });
        match self.tab {
            Tab::Plugins => event = self.plugins(ui, draft, status, locked),
            Tab::Web => web(ui, draft, locked),
            Tab::Snippets => self.snippets(ui, draft, locked),
            Tab::Workspaces => self.workspaces(ui, draft, status, locked),
        }
        event
    }

    fn plugins(
        &mut self,
        ui: &mut Ui<'_>,
        draft: &mut Preferences,
        status: &Status<'_>,
        locked: bool,
    ) -> Option<SettingEvent> {
        let mut event = None;
        group(ui, tr("外部插件"), |ui| {
            row(
                ui,
                tr("安装插件"),
                tr("选择包含 plugin.json 的文件夹。WASM 插件在安装时预编译，Node/Python/exe 插件首次使用时启动。"),
                |ui| {
                    if ui.button(tr("从文件夹安装")).primary().small().disabled(locked).clicked() {
                        ui.show_file_dialog("plugin-folder", FileDialog::open_folder().title(tr("选择插件文件夹")));
                    }
                    if ui.button(tr("重新加载")).outline().small().clicked() {
                        event = Some(SettingEvent::PluginReload);
                    }
                },
            );
            if let Some(path) = ui.file_dialog_result("plugin-folder").and_then(|p| p.first().cloned()) {
                event = Some(SettingEvent::PluginInstall(path));
            }
            for (dir, problem) in status.plugin_problems {
                divider(ui);
                let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("?").to_owned();
                settings_row(ui, &name, problem, 56, |ui| {
                    let t = ui.theme();
                    ui.text(tr("无法加载")).text_size(12).text_color(t.danger);
                });
            }
            divider(ui);
            row(
                ui,
                tr("运行时路径"),
                tr("留空时从 PATH 查找 node 与 python。"),
                |ui| {
                    for (key, label, slot) in [
                        ("plugin-node", "node", &mut draft.plugins.node),
                        ("plugin-python", "python", &mut draft.plugins.python),
                    ] {
                        let text = slot
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .and_then(|n| n.to_str())
                            .map(str::to_owned)
                            .unwrap_or_else(|| label.to_owned());
                        if ui.button(&text).outline().small().disabled(locked).clicked() {
                            ui.show_file_dialog(key, FileDialog::open_file().filter(tr("应用程序"), &["exe"]));
                        }
                        if let Some(p) = ui.file_dialog_result(key).and_then(|p| p.first().cloned()) {
                            *slot = Some(p);
                        }
                        if slot.is_some() && ui.button(tr("清除")).ghost().small().disabled(locked).clicked() {
                            *slot = None;
                        }
                    }
                },
            );
            divider(ui);
            row(
                ui,
                tr("浏览器标签页"),
                tr("与浏览器扩展配对后，可用 tab 关键字搜索已打开的标签页。"),
                |ui| {
                    if ui.button(tr("配对浏览器")).outline().small().disabled(locked).clicked() {
                        event = Some(SettingEvent::TabPairing);
                    }
                },
            );
        });
        for (title, builtin) in [(tr("内置插件"), true), (tr("已安装插件"), false)] {
            let list: Vec<&PluginInfo> = status.plugins.iter().filter(|p| p.builtin == builtin).collect();
            if list.is_empty() {
                continue;
            }
            group(ui, title, |ui| {
                for (i, p) in list.into_iter().enumerate() {
                    if i != 0 {
                        divider(ui);
                    }
                    ui.key(&p.id, |ui| {
                        if let Some(e) = self.plugin(ui, draft, p, locked) {
                            event = Some(e);
                        }
                    });
                }
            });
        }
        event
    }

    fn plugin(&mut self, ui: &mut Ui<'_>, draft: &mut Preferences, p: &PluginInfo, locked: bool) -> Option<SettingEvent> {
        let mut event = None;
        let open = self.expanded.as_deref() == Some(p.id.as_str());
        let summary = {
            let keywords: Vec<String> = p
                .features
                .iter()
                .flat_map(|f| current(draft, &p.id, f))
                .take(6)
                .collect();
            let mut s = format!("{} · {}", p.runtime, p.description);
            if !keywords.is_empty() {
                s = format!("{} · {}", keywords.join(" / "), s);
            }
            s
        };
        row(ui, &p.name, &summary, |ui| {
            if let Some(s) = &p.status {
                let t = ui.theme();
                ui.text(s).text_size(12).text_color(t.warning).w(180).truncate();
            }
            if ui.button(if open { tr("收起") } else { tr("详情") }).ghost().small().clicked() {
                self.expanded = if open { None } else { Some(p.id.clone()) };
            }
            let mut on = draft.plugins.enabled(&p.id);
            if crate::toggle::switch(ui, &mut on).aria_label(&p.name).disabled(locked).changed() {
                if on {
                    draft.plugins.disabled.remove(&p.id);
                } else {
                    draft.plugins.disabled.insert(p.id.clone());
                }
            }
        });
        if !open {
            return None;
        }
        ui.column().w_fill().px(16).pb(12).gap(8).children(|ui| {
            let meta = if p.version.is_empty() {
                p.id.clone()
            } else {
                format!("{} · v{}", p.id, p.version)
            };
            ui.text(&meta).text_size(12).muted();
            if !p.permissions.is_empty() {
                ui.text(&format!("{} {}", tr("声明的权限："), p.permissions.join("、")))
                    .text_size(12)
                    .muted();
            }
            for f in &p.features {
                ui.key(&f.code, |ui| {
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        let name = if f.explain.is_empty() { f.code.as_str() } else { f.explain.as_str() };
                        ui.text(name).text_size(13).w(140).truncate();
                        if p.id == "builtin.web" {
                            ui.text(tr("关键字在“网页搜索”中编辑")).text_size(12).muted();
                            return;
                        }
                        let key = format!("{}/{}", p.id, f.code);
                        let buffer = self
                            .keywords
                            .entry(key.clone())
                            .or_insert_with(|| current(draft, &p.id, f).join(" "));
                        if ui
                            .text_input(buffer)
                            .w_fill()
                            .max_length(160)
                            .placeholder(tr("关键字，用空格分隔"))
                            .aria_label(tr("关键字"))
                            .disabled(locked)
                            .changed()
                        {
                            let list = parse_keywords(buffer);
                            if list == f.keywords {
                                draft.plugins.keywords.remove(&key);
                            } else {
                                draft.plugins.keywords.insert(key.clone(), list);
                            }
                        }
                        if draft.plugins.keywords.contains_key(&key)
                            && ui.button(tr("恢复默认")).ghost().small().disabled(locked).clicked()
                        {
                            draft.plugins.keywords.remove(&key);
                            self.keywords.remove(&key);
                        }
                    });
                    if !f.triggers.is_empty() {
                        ui.text(&format!("{} {}", tr("自动触发："), f.triggers.join("、")))
                            .text_size(12)
                            .muted();
                    }
                });
            }
            if !p.builtin && ui.button(tr("卸载插件")).danger().small().disabled(locked).clicked() {
                event = Some(SettingEvent::PluginUninstall(p.id.clone()));
            }
        });
        event
    }

    fn snippets(&mut self, ui: &mut Ui<'_>, draft: &mut Preferences, locked: bool) {
        group(ui, tr("新建片段"), |ui| {
            ui.column().w_fill().p(16).gap(8).children(|ui| {
                ui.text_input(&mut self.snippet_name)
                    .w_fill()
                    .max_length(64)
                    .placeholder(tr("名称，例如 邮箱签名"))
                    .aria_label(tr("片段名称"));
                ui.textarea(&mut self.snippet_text)
                    .w_fill()
                    .h(96)
                    .max_length(64 * 1024)
                    .placeholder(tr("片段内容"))
                    .aria_label(tr("片段内容"));
                let name = self.snippet_name.trim().to_owned();
                let ok = !name.is_empty()
                    && name.len() <= 64
                    && draft.plugins.snippets.len() < 512
                    && !draft.plugins.snippets.iter().any(|s| s.name == name);
                ui.row().gap(8).items_center().children(|ui| {
                    if ui.button(tr("添加片段")).primary().small().disabled(locked || !ok).clicked() {
                        draft.plugins.snippets.push(Snippet {
                            name: name.clone(),
                            text: std::mem::take(&mut self.snippet_text),
                        });
                        self.snippet_name.clear();
                    }
                    ui.text(tr("在主搜索输入 sn 或片段名称，回车粘贴到之前的窗口。"))
                        .text_size(12)
                        .muted();
                });
            });
        });
        if draft.plugins.snippets.is_empty() {
            return;
        }
        let mut remove = None;
        group(ui, tr("已保存的片段"), |ui| {
            for (i, s) in draft.plugins.snippets.iter_mut().enumerate() {
                if i != 0 {
                    divider(ui);
                }
                ui.key(i, |ui| {
                    ui.column().w_fill().px(16).py(10).gap(6).children(|ui| {
                        ui.row().w_fill().items_center().gap(8).children(|ui| {
                            ui.text(&s.name).font_medium().text_size(14).w_fill().truncate();
                            if ui.button(tr("删除")).ghost().small().disabled(locked).clicked() {
                                remove = Some(i);
                            }
                        });
                        ui.textarea(&mut s.text)
                            .w_fill()
                            .h(72)
                            .max_length(64 * 1024)
                            .aria_label(tr("片段内容"))
                            .disabled(locked);
                    });
                });
            }
        });
        if let Some(i) = remove {
            draft.plugins.snippets.remove(i);
        }
    }

    fn workspaces(&mut self, ui: &mut Ui<'_>, draft: &mut Preferences, status: &Status<'_>, locked: bool) {
        group(ui, tr("新建工作空间"), |ui| {
            row(
                ui,
                tr("工作空间"),
                tr("按顺序启动一组已收录的应用。在主搜索输入 ws 或工作空间名称后回车。"),
                |ui| {
                    ui.text_input(&mut self.workspace_name)
                        .w(180)
                        .max_length(64)
                        .placeholder(tr("名称"))
                        .aria_label(tr("工作空间名称"));
                    let name = self.workspace_name.trim();
                    let ok = !name.is_empty()
                        && name.len() <= 64
                        && draft.plugins.workspaces.len() < 64
                        && !draft.plugins.workspaces.contains_key(name);
                    if ui.button(tr("新建")).primary().small().disabled(locked || !ok).clicked() {
                        draft.plugins.workspaces.insert(name.to_owned(), vec![]);
                        self.workspace_name.clear();
                    }
                },
            );
        });
        let mut options: Vec<(String, String)> = Vec::with_capacity(status.programs.len() + 1);
        options.push((String::new(), tr("添加应用…").to_owned()));
        options.extend(status.programs.iter().cloned());
        let mut remove = None;
        for (name, steps) in draft.plugins.workspaces.iter_mut() {
            ui.key(name.as_str(), |ui| {
                group(ui, name, |ui| {
                    let mut drop = None;
                    for (i, step) in steps.iter_mut().enumerate() {
                        ui.key(i, |ui| {
                            settings_row(ui, &format!("{} {}", tr("步骤"), i + 1), "", 52, |ui| {
                                let known = options.iter().any(|(id, _)| *id == step.id);
                                if known {
                                    ui.select(&mut step.id, &options[1..]).w(260).disabled(locked);
                                } else {
                                    let t = ui.theme();
                                    ui.text(tr("应用已不存在")).text_size(12).text_color(t.danger);
                                }
                                let mut skip = step.skip_errors;
                                if ui.checkbox(&mut skip, tr("失败后继续")).disabled(locked).changed() {
                                    step.skip_errors = skip;
                                }
                                if ui.button(tr("删除")).ghost().small().disabled(locked).clicked() {
                                    drop = Some(i);
                                }
                            });
                        });
                        divider(ui);
                    }
                    if let Some(i) = drop {
                        steps.remove(i);
                    }
                    settings_row(ui, "", "", 52, |ui| {
                        let mut pick = String::new();
                        let used: Vec<String> = steps.iter().map(|s| s.id.clone()).collect();
                        if ui
                            .select(&mut pick, &options)
                            .disabled_options(&used)
                            .w(260)
                            .disabled(locked || steps.len() >= MAX_STEPS)
                            .changed()
                            && !pick.is_empty()
                            && !used.contains(&pick)
                        {
                            steps.push(Step {
                                id: pick,
                                ..Default::default()
                            });
                        }
                        if ui.button(tr("删除工作空间")).danger().small().disabled(locked).clicked() {
                            remove = Some(name.clone());
                        }
                    });
                });
            });
        }
        if let Some(name) = remove {
            draft.plugins.workspaces.remove(&name);
        }
    }
}

fn current(draft: &Preferences, plugin: &str, f: &FeatureInfo) -> Vec<String> {
    match draft.plugins.keywords.get(&format!("{plugin}/{}", f.code)) {
        Some(list) => list.clone(),
        None => f.keywords.clone(),
    }
}

fn web(ui: &mut Ui<'_>, draft: &mut Preferences, locked: bool) {
    group(ui, tr("网页搜索快捷词"), |ui| {
        row(
            ui,
            tr("关键字 + 空格 + 内容"),
            tr("网址必须以 https:// 开头并包含 {q}，{q} 会替换为编码后的搜索内容。"),
            |ui| {
                if draft.plugins.web.is_some()
                    && ui.button(tr("恢复默认")).outline().small().disabled(locked).clicked()
                {
                    draft.plugins.web = None;
                }
            },
        );
        let list = draft.plugins.web.get_or_insert_with(WebShortcut::defaults);
        let mut remove = None;
        for (i, s) in list.iter_mut().enumerate() {
            divider(ui);
            ui.key(i, |ui| {
                ui.row().w_fill().items_center().px(16).py(8).gap(8).children(|ui| {
                    ui.text_input(&mut s.keyword)
                        .w(72)
                        .max_length(16)
                        .placeholder(tr("关键字"))
                        .aria_label(tr("关键字"))
                        .disabled(locked);
                    ui.text_input(&mut s.name)
                        .w(120)
                        .max_length(64)
                        .placeholder(tr("名称"))
                        .aria_label(tr("名称"))
                        .disabled(locked);
                    ui.text_input(&mut s.url)
                        .w_fill()
                        .max_length(1024)
                        .placeholder("https://example.com/search?q={q}")
                        .aria_label(tr("网址"))
                        .disabled(locked);
                    if !s.valid() {
                        let t = ui.theme();
                        ui.text(tr("无效")).text_size(12).text_color(t.danger);
                    }
                    if ui.button(tr("删除")).ghost().small().disabled(locked).clicked() {
                        remove = Some(i);
                    }
                });
            });
        }
        if let Some(i) = remove {
            list.remove(i);
        }
        divider(ui);
        settings_row(ui, "", "", 52, |ui| {
            if ui
                .button(tr("添加快捷词"))
                .outline()
                .small()
                .disabled(locked || list.len() >= MAX_WEB)
                .clicked()
            {
                list.push(WebShortcut {
                    keyword: String::new(),
                    name: String::new(),
                    url: "https://".into(),
                });
            }
        });
        // Opening the page must not turn the defaults into an explicit copy.
        if *list == WebShortcut::defaults() {
            draft.plugins.web = None;
        }
    });
}


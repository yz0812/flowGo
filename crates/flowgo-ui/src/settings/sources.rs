//! Application sources and the explicit-save folder editor are independent of file search.
use super::{FileDialog, Preferences, SettingEvent, Settings, Status, Ui, divider, settings_row};
use crate::language::{self, tr};
use flowgo_core::{
    Discovery,
    applications::{FolderRule, SourceKind, SourceReport},
    now,
};
use std::path::{Path, PathBuf};

mod single;
mod status;

impl Sources {
    pub(super) fn alias_tab(&mut self) {
        self.tab = 2;
    }
    pub(super) fn summary(
        &self,
        ui: &mut Ui<'_>,
        prefs: &mut Preferences,
        reports: &[SourceReport],
    ) {
        let kinds = SourceKind::SWITCHES;
        let (title, hint) = if self.single.is_some() {
            (tr("应用发现"), tr("添加单个程序").to_owned())
        } else if self.edit.is_some() {
            (tr("规则作用域"), tr("仅应用发现").to_owned())
        } else if self.tab == 3 {
            let issues = reports
                .iter()
                .filter(|r| r.limited || r.errors != 0)
                .count();
            (
                tr("来源状态"),
                language::source_count(reports.len(), issues),
            )
        } else {
            let active = kinds
                .iter()
                .filter(|&&k| prefs.source_switch(k).is_some_and(|v| *v))
                .count();
            (tr("已启用来源"), format!("{active} / {}", kinds.len()))
        };
        ui.row().items_center().w_fill().children(|ui| {
            ui.text(title).text_size(12).font_semibold();
            ui.spacer();
            ui.text(&hint).text_size(12).muted();
        });
    }
}
#[derive(Default)]
pub(super) struct Sources {
    tab: usize,
    edit: Option<FolderEdit>,
    single: Option<single::Single>,
}

#[derive(Default)]
struct FolderEdit {
    original: Option<PathBuf>,
    path: String,
    rule: FolderRule,
}

fn rule_error(rule: &FolderRule) -> Option<&'static str> {
    if !rule.exe && !rule.lnk {
        Some(tr("请至少选择一种文件类型。"))
    } else if let Err(reason) = rule.validate_display() {
        Some(tr(reason))
    } else if !rule.valid() {
        Some(tr(
            "请选择文件类型，每项过滤规则最多 32 个模式、512 个字符。",
        ))
    } else {
        None
    }
}

impl FolderEdit {
    fn apply(&self, prefs: &Preferences) -> Result<Preferences, String> {
        let path = PathBuf::from(self.path.trim());
        if !path.is_absolute()
            || path.parent().is_none()
            || self.path.trim().starts_with(r"\\")
            || path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(tr("请选择本机磁盘上的具体目录。").into());
        }
        if let Some(issue) = rule_error(&self.rule) {
            return Err(issue.into());
        }
        if prefs.folders.iter().any(|root| {
            Some(root) != self.original.as_ref()
                && root.to_string_lossy().to_lowercase() == path.to_string_lossy().to_lowercase()
        }) {
            return Err(tr("已添加该目录，请编辑已有规则。").into());
        }
        let mut next = prefs.clone();
        if let Some(old) = &self.original {
            let Some(i) = next.folders.iter().position(|p| p == old) else {
                return Err(tr("原目录已移除，请重新添加。").into());
            };
            next.folders[i] = path.clone();
            next.folder_rules.remove(old);
        } else {
            next.folders.push(path.clone());
        }
        next.folder_rules.insert(path, self.rule.clone());
        Ok(next)
    }
}

pub(super) fn section(ui: &mut Ui<'_>, title: &str, hint: &str, body: impl FnOnce(&mut Ui<'_>)) {
    let t = ui.theme();
    ui.column().w_fill().gap(8).children(|ui| {
        ui.row()
            .w_fill()
            .min_h(22)
            .px(2)
            .gap(8)
            .items_center()
            .children(|ui| {
                ui.text(title)
                    .text_size(13)
                    .font_semibold()
                    .muted()
                    .w_fill()
                    .truncate()
                    .tooltip(title);
                ui.text(hint).text_size(12).muted().truncate().tooltip(hint);
            });
        ui.column()
            .w_fill()
            .rounded(12)
            .bg(t.surface)
            .border(1, t.border)
            .p(1)
            .children(body);
    });
}

pub(super) fn notice(ui: &mut Ui<'_>, msg: &str) {
    let t = ui.theme();
    ui.row()
        .w_fill()
        .bg(t.secondary)
        .rounded(10)
        .border(1, t.border)
        .px(13)
        .py(10)
        .children(|ui| {
            ui.text(msg)
                .text_size(12)
                .text_color(crate::accent_text(t))
                .w_fill()
                .line_clamp(2);
        });
}

fn row(ui: &mut Ui<'_>, title: &str, desc: &str, content: impl FnOnce(&mut Ui<'_>)) {
    settings_row(ui, title, desc, 54, content);
}

fn age(refreshed: u64) -> String {
    if refreshed == 0 {
        return tr("未刷新").into();
    }
    match now().saturating_sub(refreshed) {
        0..60 => tr("刚刚").to_owned(),
        s @ 60..3600 => crate::language::minutes(s / 60),
        s @ 3600..86400 => crate::language::hours(s / 3600),
        s => crate::language::days(s / 86400),
    }
}

fn report<'a>(
    reports: impl Iterator<Item = &'a SourceReport>,
    on: bool,
    scanning: bool,
) -> (&'static str, String) {
    if !on {
        return ("已关闭", tr("保留设置，暂停采集").into());
    }
    if scanning {
        return ("扫描中", tr("正在刷新来源…").into());
    }
    let (mut entries, mut errors, mut refreshed, mut limited) = (0, 0, 0, false);
    for item in reports {
        entries += item.entries;
        errors += item.errors;
        refreshed = refreshed.max(item.refreshed);
        limited |= item.limited;
    }
    if refreshed == 0 {
        return ("不可用", tr("未找到可用的本机目录").into());
    }
    let age = age(refreshed);
    let mut info = crate::language::refreshed(entries, &age);
    if limited {
        info.push_str(tr(" · 达到单目录扫描上限"));
    }
    if errors > 0 {
        info.push_str(&crate::language::source_errors(errors));
    }
    let label = if limited || errors > 0 {
        "受限"
    } else {
        "已就绪"
    };
    (label, info)
}

fn folder_display(
    ui: &mut Ui<'_>,
    path: &str,
    draft: &mut FolderRule,
    p: &Preferences,
    status: &Status<'_>,
    width: i32,
) {
    use flowgo_core::applications::FolderWeight;
    let t = ui.theme();
    section(
        ui,
        tr("排序与展示"),
        tr("仅影响本目录发现的应用"),
        |ui| {
            row(
                ui,
                tr("搜索权重"),
                tr("只调整同等匹配的结果顺序"),
                |ui| {
                    ui.select(
                        &mut draft.weight,
                        &[
                            (FolderWeight::Lower, tr("降低")),
                            (FolderWeight::Normal, tr("默认")),
                            (FolderWeight::Higher, tr("提高")),
                        ],
                    )
                    .aria_label(tr("搜索权重"))
                    .w(width);
                },
            );
            divider(ui);
            row(
                ui,
                tr("应用分类"),
                tr("可以在启动器中搜索分类词"),
                |ui| {
                    ui.text_input(&mut draft.category)
                        .w(width)
                        .aria_label(tr("应用分类"))
                        .placeholder(tr("例如 开发工具"))
                        .max_length(32);
                },
            );
            divider(ui);
            row(
                ui,
                tr("显示名模板"),
                tr("支持 {name}、{folder}、{category}，留空沿用原名"),
                |ui| {
                    ui.text_input(&mut draft.template)
                        .w(width)
                        .aria_label(tr("显示名模板"))
                        .placeholder("{name} · {folder}")
                        .max_length(96);
                },
            );
            divider(ui);
            let root = Path::new(path.trim());
            let sample = status.applications.iter().find(|a| {
                a.sources.iter().any(|s| {
                    s.kind == SourceKind::Folder
                        && s.root == root
                        && s.path
                            .strip_prefix(root)
                            .is_ok_and(|rel| draft.allows_file(rel))
                })
            });
            let example = if root.as_os_str().is_empty() {
                &Path::new(r"D:\Tools").join(tr("项目甲"))
            } else {
                root
            };
            let (name, path) = sample.map_or_else(
                || ("SynthTerm", example.join(r"SynthTerm\sterm.exe")),
                |app| (app.target.title.as_str(), app.program.clone()),
            );
            let manual = sample.and_then(|a| p.app_names.get(&a.target.id));
            let display =
                manual.map_or_else(|| draft.title(name, example), |name| name.as_str().into());
            let label = if manual.is_some() {
                tr("手动显示名")
            } else if sample.is_some() {
                tr("预览显示名")
            } else {
                tr("示例显示名")
            };
            ui.column().w_fill().p(12).children(|ui| {
                ui.column()
                    .w_fill()
                    .p(10)
                    .gap(5)
                    .bg(t.muted)
                    .rounded(8)
                    .children(|ui| {
                        for (title, text) in [
                            (
                                if sample.is_some() {
                                    tr("原始名称")
                                } else {
                                    tr("示例名称")
                                },
                                name,
                            ),
                            (tr("文件路径"), path.to_string_lossy().as_ref()),
                            (label, display.as_ref()),
                        ] {
                            ui.row().w_fill().gap(8).children(|ui| {
                                ui.text(title)
                                    .w(104)
                                    .text_size(12)
                                    .muted()
                                    .truncate()
                                    .tooltip(title);
                                ui.text(text)
                                    .w_fill()
                                    .text_size(12)
                                    .truncate()
                                    .tooltip(text)
                                    .text_color(if title == label {
                                        crate::accent_text(t)
                                    } else {
                                        t.foreground
                                    });
                            });
                        }
                    });
            });
        },
    );
    notice(
        ui,
        tr("手动显示名优先于模板。排序与展示设置不会改变启动参数、程序或文件权限。"),
    );
}

impl Settings {
    pub fn edit_folder(&mut self, path: Option<&Path>) {
        self.page = 3;
        self.sources.tab = 1;
        self.error = None;
        self.sources.single = None;
        self.sources.edit = Some(match path {
            Some(root) => FolderEdit {
                original: Some(root.into()),
                path: root.display().to_string(),
                rule: self.draft.folder_rule(root),
            },
            None => FolderEdit::default(),
        });
    }

    pub fn folder_candidate(&self) -> Result<Preferences, String> {
        self.sources
            .edit
            .as_ref()
            .ok_or(tr("请先选择目录。"))?
            .apply(&self.draft)
    }

    pub fn finish_folder(&mut self, result: Result<(), String>) {
        self.error = result.err();
        self.saved = self.error.is_none();
        if self.saved {
            self.sources.edit = None;
        }
    }

    pub(super) fn leave_subpage(&mut self) -> bool {
        if self.log_view.take().is_some()
            || self.favorites.take().is_some()
            || self.bookmarks.take().is_some()
            || self.clipboard.take().is_some()
        {
            self.error = None;
            return true;
        }
        if self.manager.bindings.take().is_some() {
            return true;
        }
        if self.page == 3
            && (self.sources.edit.take().is_some() || self.sources.single.take().is_some())
        {
            self.error = None;
            true
        } else if self.page == 5 {
            if let Some(page) = &mut self.manager.profiles
                && page.leave_group()
            {
                return true;
            }
            if self.manager.profiles.take().is_some()
                || self.manager.filters.take().is_some()
                || self.manager.usage.take().is_some()
                || self.manager.grouping.take().is_some()
            {
                self.error = None;
                return true;
            }
            self.manager.evidence.take().is_some()
        } else {
            false
        }
    }

    pub(super) fn sources_page(&mut self, ui: &mut Ui<'_>, s: &Status<'_>) -> Option<SettingEvent> {
        if self.sources.single.is_some() {
            let mut event = None;
            ui.column().fill().children(|ui| {
                event = self.single_app_page(ui, s);
            });
            return event;
        }
        if self.sources.edit.is_some() {
            return self.rule_page(ui, s);
        }
        let mut event = None;
        let t = ui.theme();
        ui.column().fill().children(|ui| {
            ui.column().w_fill().px(22).pt(16).pb(12).gap(10).children(|ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(tr("应用来源与识别")).text_size(20).font_semibold();
                    ui.spacer();
                    if self.saved { ui.text(tr("已保存")).text_size(12).text_color(crate::accent_text(t)); }
                    if ui.button(if s.scanning {tr("刷新中…")} else {tr("刷新来源")}).disabled(s.scanning).outline().clicked() {
                        event = Some(SettingEvent::Rescan);
                    }
                    if ui.button(tr("应用管理")).primary().clicked() { self.page = 5; }
                });
                ui.segmented(&mut self.sources.tab).aria_label(tr("搜索与启动")).children(|g| {
                    g.item(0, tr("应用来源"));
                    g.item(1, tr("目录规则"));
                    g.item(2, tr("别名与参数"));
                    g.item(3, tr("来源状态"));
                });
            });
            divider(ui);
            ui.key(("sources", self.sources.tab), |ui| {
                ui.scroll().fill().children(|ui| {
                    ui.column().w_fill().px(22).py(14).gap(12).children(|ui| {
                        if s.read_only { ui.text(tr("只读模式，无法保存更改。")).text_color(t.danger); }
                        if let Some(problem) = &self.error { ui.text(problem).w_fill().text_color(t.danger); }
                        if self.sources.tab == 3 {
                            if let Some(action) = self.source_status(ui, s) {
                                event = Some(action);
                            }
                            return;
                        }
                        notice(ui, tr("应用发现只读取本机信息，不运行候选程序。关闭来源只移除该入口，不改变文件索引和 MCP 授权。"));
                        match self.sources.tab {
                            1 => self.folders(ui, s),
                            2 => self.aliases(ui, s),
                            _ => self.overview(ui, s),
                        }
                    });
                });
            });
        });
        event
    }

    fn overview(&mut self, ui: &mut Ui<'_>, s: &Status<'_>) {
        section(
            ui,
            tr("智能识别模式与自定义目录"),
            tr("控制新发现候选的收录方式"),
            |ui| {
                let desc = match self.draft.discovery {
                    Discovery::Basic => tr("使用已启用的来源和手动目录"),
                    Discovery::Smart => tr("高分收录，中分待审，低分仅作为普通文件"),
                    Discovery::Review => tr("所有新候选都需手动确认"),
                    Discovery::Custom => tr("按目录控制智能识别和文件过滤"),
                };
                row(ui, tr("智能识别模式"), desc, |ui| {
                    ui.select(
                        &mut self.draft.discovery,
                        &[
                            (Discovery::Basic, tr("基础模式")),
                            (Discovery::Smart, tr("智能发现（推荐）")),
                            (Discovery::Review, tr("手动确认")),
                            (Discovery::Custom, tr("自定义模式")),
                        ],
                    )
                    .w(178)
                    .aria_label(tr("智能识别模式"));
                });
                divider(ui);
                row(
                    ui,
                    tr("自定义目录列表"),
                    &crate::language::folder_rules(self.draft.folders.len()),
                    |ui| {
                        if ui.button(tr("管理目录规则")).outline().clicked() {
                            self.sources.tab = 1;
                        }
                    },
                );
            },
        );
        let kinds = SourceKind::SWITCHES;
        let enabled = kinds
            .iter()
            .filter(|&&k| self.draft.source_switch(k).is_some_and(|v| *v))
            .count();
        section(
            ui,
            &crate::language::enabled_sources(enabled, kinds.len()),
            &crate::language::launch_entries(s.count),
            |ui| {
                for (i, kind) in kinds.into_iter().enumerate() {
                    if i != 0 {
                        divider(ui);
                    }
                    let indexed = kind == SourceKind::Indexed;
                    let basic = self.draft.discovery == Discovery::Basic;
                    let waiting = !self.draft.files.enabled || self.draft.files.roots.is_empty();
                    let preparing = s.files.coverage.is_empty()
                        || s.files.coverage.iter().any(|c| {
                            !c.visible()
                                && matches!(
                                    c.phase,
                                    flowgo_files::Phase::Building
                                        | flowgo_files::Phase::CatchingUp
                                        | flowgo_files::Phase::Waiting
                                )
                        });
                    let Some(on) = self.draft.source_switch(kind) else {
                        continue;
                    };
                    let (state, desc) = if indexed && basic {
                        ("已暂停", tr("基础模式不读取索引，请先切换识别模式").into())
                    } else if indexed && !*on {
                        (
                            "已关闭",
                            tr("只从已授权的文件索引发现便携应用，不扩大索引范围").into(),
                        )
                    } else if indexed && waiting {
                        ("等待授权", tr("请启用文件索引并检查磁盘是否可读").into())
                    } else if indexed && (s.paused || s.read_only) {
                        (
                            "已暂停",
                            tr("索引暂停或设置为只读，暂停发现便携应用").into(),
                        )
                    } else if indexed && preparing {
                        ("等待索引", tr("已授权，等待本机索引完成核验").into())
                    } else {
                        report(
                            s.reports.iter().filter(|r| r.kind == kind),
                            *on,
                            if indexed {
                                s.indexed_busy
                            } else {
                                s.scanning && s.rescanning.is_none_or(|key| key.0 == kind)
                            },
                        )
                    };
                    let t = ui.theme();
                    let color = match state {
                        "已就绪" => crate::accent_text(t),
                        "不可用" | "受限" => t.danger,
                        _ => t.muted_foreground,
                    };
                    ui.row()
                        .w_fill()
                        .min_h(54)
                        .px(14)
                        .py(6)
                        .items_center()
                        .gap(10)
                        .children(|ui| {
                            ui.column().w_fill().gap(3).children(|ui| {
                                ui.row().items_center().gap(10).children(|ui| {
                                    ui.text(tr(kind.label())).text_size(13).font_semibold();
                                    ui.text(tr(state)).text_size(12).text_color(color);
                                });
                                ui.text(&desc)
                                    .text_size(12)
                                    .muted()
                                    .w_fill()
                                    .truncate()
                                    .tooltip(&desc);
                            });
                            crate::toggle::switch(ui, on)
                                .disabled(s.read_only || (indexed && basic))
                                .aria_label(tr(kind.label()));
                        });
                }
            },
        );
    }

    fn folders(&mut self, ui: &mut Ui<'_>, s: &Status<'_>) {
        let mut edit = None;
        let mut remove = None;
        section(
            ui,
            tr("自定义目录列表"),
            tr("规则只影响应用发现"),
            |ui| {
                row(
                    ui,
                    tr("选择本机目录"),
                    tr("递归深度、类型和匹配规则可单独设置"),
                    |ui| {
                        if ui
                            .button(tr("添加单个程序"))
                            .outline()
                            .disabled(s.read_only)
                            .clicked()
                        {
                            self.open_single_app();
                        }
                        if ui
                            .button(tr("添加目录"))
                            .primary()
                            .disabled(s.read_only)
                            .clicked()
                        {
                            self.edit_folder(None);
                        }
                    },
                );
                for path in &self.draft.folders {
                    divider(ui);
                    let rule = self.draft.folder_rule(path);
                    let (_, info) = report(
                        s.reports
                            .iter()
                            .filter(|r| r.kind == SourceKind::Folder && &r.root == path),
                        rule.enabled,
                        s.scanning
                            && s.rescanning
                                .is_none_or(|key| key.0 == SourceKind::Folder && &key.1 == path),
                    );
                    let title = if rule.name.is_empty() {
                        path.display().to_string()
                    } else {
                        rule.name.clone()
                    };
                    row(
                        ui,
                        &title,
                        &language::folder_line(path.display(), rule.depth, &info),
                        |ui| {
                            if ui.button(tr("编辑规则")).outline().clicked() {
                                edit = Some(path.clone());
                            }
                            if ui
                                .button(tr("移除"))
                                .ghost()
                                .disabled(s.read_only)
                                .clicked()
                            {
                                remove = Some(path.clone());
                            }
                        },
                    );
                }
            },
        );
        if let Some(path) = edit {
            self.edit_folder(Some(&path));
        }
        if let Some(path) = remove {
            self.draft.folders.retain(|x| x != &path);
            self.draft.folder_rules.remove(&path);
        }
        if !self.draft.manual_apps.is_empty() {
            section(
                ui,
                tr("手动指定的程序"),
                tr("仅访问该程序"),
                |ui| {
                    self.draft.manual_apps.retain(|_, path| {
                        let mut keep = true;
                        row(
                            ui,
                            &path.to_string_lossy(),
                            tr("移除来源只取消绑定，保留原文件"),
                            |ui| {
                                keep = !ui
                                    .button(tr("移除单项"))
                                    .outline()
                                    .disabled(s.read_only)
                                    .clicked();
                            },
                        );
                        keep
                    });
                },
            );
        }
    }

    fn rule_page(&mut self, ui: &mut Ui<'_>, status: &Status<'_>) -> Option<SettingEvent> {
        let edit = self.sources.edit.as_mut()?;
        if let Some(path) = ui
            .file_dialog_result("app-folder")
            .and_then(|items| items.first())
        {
            edit.path = path.display().to_string();
            if edit.rule.name.is_empty() {
                edit.rule.name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .chars()
                    .take(64)
                    .collect();
            }
        }
        let draft = &mut edit.rule;
        let mut cancel = false;
        let mut event = None;
        let t = ui.theme();
        let width = ((ui.window_size().0 - 220.) * 0.42).clamp(192., 320.) as i32;
        ui.column().fill().children(|ui| {
            ui.row().w_fill().h(70).px(22).items_center().gap(8).children(|ui| {
                ui.column().w_fill().gap(3).children(|ui| {
                    ui.text(tr("自定义目录规则")).font_semibold().text_size(20);
                    let info = if draft.name.trim().is_empty() { tr("设置扫描范围、识别、排序与展示").to_owned() }
                        else { format!("{} · {}", draft.name, edit.path) };
                    ui.text(&info).text_size(12).muted().w_fill().truncate().tooltip(&info);
                });
                if ui.button(tr("返回应用来源")).outline().clicked() {
                    self.sources.tab = 0;
                    cancel = true;
                }
            });
            divider(ui);
            ui.key("folder-rule", |ui| {
                ui.scroll().fill().children(|ui| {
                    ui.column().w_fill().px(22).py(14).gap(12).children(|ui| {
                        notice(ui, tr("本规则只影响应用发现，不授权文件搜索，也不会将此目录提供给外部 MCP 客户端。"));
                        section(ui, tr("目录与基本设置"), tr("保存后生效"), |ui| {
                            row(ui, tr("目标目录"), tr("选择包含程序或快捷方式的本机目录"), |ui| {
                                ui.text_input(&mut edit.path).w(width-80).placeholder(tr("本机目录")).aria_label(tr("目标目录"));
                                if ui.button(tr("选择目录")).outline().clicked() {
                                    ui.show_file_dialog("app-folder", FileDialog::open_folder());
                                }
                            });
                            divider(ui);
                            row(ui, tr("显示名称"), tr("来源列表中的名称"), |ui| {
                                ui.text_input(&mut draft.name).w(width).max_length(64).placeholder(tr("默认使用目录路径")).aria_label(tr("显示名称"));
                            });
                            divider(ui);
                            row(ui, tr("启用此规则"), tr("关闭后保留配置，停止从此目录发现应用"), |ui| {
                                crate::toggle::switch(ui, &mut draft.enabled).aria_label(tr("启用此规则"));
                            });
                        });
                        section(ui, tr("深度与类型过滤"), tr("0 表示仅扫描目录本层"), |ui| {
                            row(ui, tr("最大扫描深度"), tr("建议不超过 2 层"), |ui| {
                                let depths: Vec<_> = (0..=FolderRule::MAX_DEPTH).map(|n| (n, if n == 0 {
                                    tr("0（仅本层）").to_string()
                                } else { language::folder_depth(n) })).collect();
                                ui.select(&mut draft.depth, &depths).w(192).aria_label(tr("最大扫描深度"));
                            });
                            divider(ui);
                            row(ui, tr("文件类型多选"), tr("只识别勾选的文件类型"), |ui| {
                                ui.checkbox(&mut draft.exe, ".exe");
                                ui.checkbox(&mut draft.lnk, ".lnk");
                            });
                            for (label, hint, value, placeholder) in [
                                (tr("包含规则"), tr("分号分隔，留空表示所有已选类型"), &mut draft.include, "*.exe; *.lnk"),
                                (tr("排除规则"), tr("支持 * 和 ?，可匹配相对路径"), &mut draft.exclude, r"*unins*; temp\*; build\*"),
                            ] {
                                divider(ui);
                                row(ui, label, hint, |ui| {
                                    ui.text_input(value).w(width).aria_label(label).max_length(512).placeholder(placeholder);
                                });
                            }
                        });
                        section(ui, tr("识别与监听选项"), tr("仅在本机执行"), |ui| {
                            row(ui, tr("智能识别"), tr("高分收录，中分待审，低分仅作为文件"), |ui| {
                                crate::toggle::switch(ui, &mut draft.smart).aria_label(tr("智能识别"));
                            });
                            divider(ui);
                            row(ui, tr("跟踪目录变化"), tr("关闭后可通过刷新来源更新"), |ui| {
                                crate::toggle::switch(ui, &mut draft.track).aria_label(tr("跟踪目录变化"));
                            });
                        });
                        folder_display(ui, &edit.path, draft, &self.draft, status, width);
                    });
                });
            });
            divider(ui);
            ui.row().w_fill().min_h(55).px(22).gap(8).items_center().children(|ui| {
                let invalid = rule_error(draft);
                let issue = if status.read_only {
                    Some(tr("只读模式，无法保存。"))
                } else {
                    invalid.or(self.error.as_deref())
                };
                let message = issue.unwrap_or(tr("点击保存后写入本机配置"));
                ui.text(message).tooltip(message).text_size(12)
                    .text_color(if issue.is_some() { t.danger } else { t.muted_foreground }).w_fill().line_clamp(2);
                if ui.button(tr("取消")).outline().clicked() { cancel = true; }
                if ui.button(tr("保存")).primary().disabled(status.read_only || edit.path.trim().is_empty() || invalid.is_some()).clicked() {
                    event = Some(SettingEvent::SaveFolder);
                }
            });
        });
        if cancel {
            self.sources.edit = None;
            self.error = None;
        }
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn leaving_single_app_does_not_grant_or_reopen_a_file() {
        let mut settings = Settings::default();
        let prior = settings.draft.clone();
        settings.open_single_app();
        settings.inspected_single(Err("不可读".into()));
        assert!(settings.leave_subpage());
        assert!(settings.sources.single.is_none());
        assert_eq!(settings.draft, prior);
        settings.inspected_single(Err("迟到的通知".into()));
        assert!(settings.sources.single.is_none());
        settings.open_single_app();
        settings.finish_single_app(Err("同名替换".into()));
        assert!(settings.sources.single.is_some() && !settings.saved);
        assert_eq!(settings.draft, prior);
    }

    #[test]
    fn presentation_only_edits_keep_legacy_scan_and_validate_before_commit() {
        let mut ui = Settings::default();
        let root = Path::new(r"D:\Tools");
        ui.draft.folders.push(root.into());
        ui.edit_folder(Some(root));
        let draft = &mut ui.sources.edit.as_mut().unwrap().rule;
        draft.template = "{unknown}".into();
        assert!(ui.folder_candidate().is_err());
        let draft = &mut ui.sources.edit.as_mut().unwrap().rule;
        draft.category = "开发工具".into();
        draft.weight = flowgo_core::applications::FolderWeight::Higher;
        draft.template = "{name} · {category}".into();
        let next = ui.folder_candidate().unwrap();
        assert!(next.same_folder_scan(&ui.draft));
        assert!(ui.draft.folder_rules.is_empty());
        assert_eq!(
            next.folder_rule(root).title("终端", root),
            "终端 · 开发工具"
        );
        ui.sources.edit.as_mut().unwrap().rule.track = false;
        assert!(!ui.folder_candidate().unwrap().same_folder_scan(&ui.draft));
    }

    #[test]
    fn folder_changes_are_staged_and_never_add_index_roots() {
        let mut ui = Settings::default();
        let before = ui.draft.clone();
        ui.edit_folder(None);
        let edit = ui.sources.edit.as_mut().unwrap();
        edit.path = r"D:\Tools".into();
        edit.rule.depth = 0;
        let next = ui.folder_candidate().unwrap();
        assert_eq!(ui.draft, before);
        ui.finish_folder(Err("不可读".into()));
        assert!(ui.sources.edit.is_some());
        assert!(ui.leave_subpage());
        assert_eq!(ui.draft, before);
        assert_eq!(next.folder_rule(Path::new(r"D:\Tools")).depth, 0);
        assert_eq!(next.files, before.files);
        ui.draft = next;
        ui.edit_folder(None);
        ui.sources.edit.as_mut().unwrap().path = r"d:\tools".into();
        assert!(ui.folder_candidate().is_err());
        ui.edit_folder(Some(Path::new(r"D:\Tools")));
        ui.sources.edit.as_mut().unwrap().path = r"D:\Other".into();
        let next = ui.folder_candidate().unwrap();
        assert_eq!(next.folder_rules.len(), 1);
        assert!(!next.folder_rules.contains_key(Path::new(r"D:\Tools")));
    }
}

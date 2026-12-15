use super::{
    Application, Manager, Preferences, SettingEvent, Status, Ui, aliases, divider, sources,
};
use crate::language::{self, tr};
use crate::settings::Settings;
use std::collections::{BTreeSet, HashMap};

pub(in crate::settings) struct Grouping {
    anchor: String,
    rows: Vec<Member>,
    preferred: String,
    auto_versions: bool,
    automatic: Option<&'static str>,
    manual: bool,
    initial_members: BTreeSet<String>,
    reset: BTreeSet<String>,
}

struct Member {
    id: String,
    initial: String,
    display: String,
    selected: bool,
}

impl Member {
    fn show(
        &mut self,
        ui: &mut Ui<'_>,
        preferred: &mut String,
        app: Option<&Application>,
        p: &Preferences,
        read_only: bool,
        automatic: Option<&'static str>,
    ) -> bool {
        let mut changed = false;
        let t = ui.theme();
        let current = *preferred == self.id && self.selected;
        let label = app.map_or(tr("当前来源不可用"), |a| a.target.title.as_str());
        ui.row()
            .w_fill()
            .min_h(82)
            .px(14)
            .py(6)
            .gap(10)
            .items_center()
            .when(current, |c| c.bg(t.secondary))
            .children(|ui| {
                if ui
                    .checkbox(&mut self.selected, "")
                    .aria_label(label)
                    .disabled(read_only)
                    .changed()
                {
                    changed = true;
                    if !self.selected && *preferred == self.id {
                        preferred.clear();
                    }
                }
                crate::native_icons::application(ui, app.map(|a| &a.target.destination), 38);
                ui.column().w_fill().gap(3).children(|ui| {
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        ui.text_input(&mut self.display)
                            .placeholder(label)
                            .max_length(64)
                            .aria_label(tr("版本显示名称"))
                            .disabled(app.is_none() || read_only)
                            .w_fill();
                        let state = if current {
                            automatic.map(tr).unwrap_or(tr("首选版本"))
                        } else if self.selected {
                            if automatic.is_some() {
                                tr("自动折叠")
                            } else {
                                tr("备选版本")
                            }
                        } else {
                            tr("独立显示")
                        };
                        ui.text(state).text_size(12).text_color(if current {
                            crate::accent_text(t)
                        } else {
                            t.muted_foreground
                        });
                        if let Some(a) = app.filter(|_| ui.window_size().0 >= 925.) {
                            let source = sources(a, p);
                            ui.column()
                                .bg(t.muted)
                                .rounded(4)
                                .px(5)
                                .py(2)
                                .children(|ui| {
                                    ui.text(&source)
                                        .text_size(12)
                                        .w((source.chars().count() as i32 * 13).clamp(40, 150))
                                        .truncate()
                                        .tooltip(&source);
                                });
                        }
                        if ui
                            .button(if current && automatic.is_some() {
                                tr("固定为首选")
                            } else if current {
                                tr("当前首选")
                            } else {
                                tr("设为首选")
                            })
                            .outline()
                            .disabled(
                                read_only
                                    || (current && automatic.is_none())
                                    || app.is_none_or(|a| a.health != super::Health::Available),
                            )
                            .clicked()
                        {
                            changed = true;
                            preferred.clone_from(&self.id);
                            self.selected = true;
                        }
                    });
                    if let Some(a) = app {
                        let version = if a.metadata.version.is_empty() {
                            tr("未提供")
                        } else {
                            &a.metadata.version
                        };
                        let names = aliases(a, p);
                        let args = p.arguments.get(&self.id).map_or_else(
                            || a.arguments.clone(),
                            |args| flowgo_actions::display_arguments(args),
                        );
                        let text = language::version_details(
                            version,
                            if names.is_empty() { tr("无") } else { &names },
                            if args.is_empty() { tr("无") } else { &args },
                        );

                        ui.text(&text)
                            .text_size(12)
                            .muted()
                            .w_fill()
                            .truncate()
                            .tooltip(&text);
                        let path = match &a.target.destination {
                            super::Destination::Packaged(id) => id.as_str(),
                            _ => a.program.to_str().unwrap_or(tr("未提供")),
                        };
                        ui.text(path)
                            .text_size(12)
                            .mono()
                            .w_fill()
                            .truncate()
                            .tooltip(path);
                    } else {
                        ui.text(tr("来源不可用，仍可拆分")).text_size(12).muted();
                    }
                });
            });
        changed
    }
}

impl Grouping {
    pub(super) fn new(app: &Application, apps: &[Application], p: &Preferences) -> Self {
        let anchor = &app.target.id;
        let previous = p.version_group(anchor);
        let preferred = previous.map_or(anchor.as_str(), |(id, _)| id);
        let mut rows = Vec::new();
        for candidate in apps {
            let id = &candidate.target.id;
            let member = previous.is_some_and(|(_, members)| members.contains(id));
            if id != anchor
                && !member
                && (!app.same_product(candidate)
                    || p.version_group(id).is_some()
                    || candidate.state(p) == super::AppState::FileOnly)
            {
                continue;
            }
            rows.push(Member {
                id: id.clone(),
                initial: candidate.display(p).into_owned(),
                display: candidate.display(p).into_owned(),
                selected: member || id == anchor,
            });
        }
        if let Some((_, members)) = previous {
            for id in members {
                if !rows.iter().any(|row| row.id == *id) {
                    rows.push(Member {
                        id: id.clone(),
                        initial: p.app_names.get(id).cloned().unwrap_or_default(),
                        display: p.app_names.get(id).cloned().unwrap_or_default(),
                        selected: true,
                    });
                }
            }
        }
        rows.sort_by_key(|row| (row.id != *anchor, !row.selected));
        let mut group = Self {
            anchor: anchor.clone(),
            initial_members: rows
                .iter()
                .filter(|r| r.selected)
                .map(|r| r.id.clone())
                .collect(),
            rows,
            preferred: preferred.into(),
            auto_versions: p.auto_versions,
            manual: previous.is_some(),
            automatic: None,
            reset: BTreeSet::new(),
        };
        if previous.is_none() && p.auto_versions {
            group.preview(apps, p, false);
        }
        group
    }

    fn preview(&mut self, apps: &[Application], p: &Preferences, restore: bool) {
        let mut next = p.clone();
        next.auto_versions = self.auto_versions;
        if let Some((key, _)) = p.version_group(&self.anchor) {
            next.version_groups.remove(key);
        }
        if restore {
            // Infer the current family before clearing opt-outs. Other products and
            // independent manual groups keep their existing decisions.
            next.separate_versions.clear();
            self.reset.insert(self.anchor.clone());
        } else {
            next.separate_versions.retain(|id| !self.reset.contains(id));
        }
        self.manual = false;
        let family = flowgo_core::applications::inferred_versions(apps, &next)
            .into_iter()
            .find(|f| f.members.contains(&self.anchor));
        self.automatic = None;
        self.preferred.clone_from(&self.anchor);
        if let Some(group) = &family {
            let (preferred, recent) = group.preferred(&next, flowgo_core::now());
            self.preferred = preferred.into();
            self.automatic = Some(if recent {
                "自动首选 · 最近使用"
            } else {
                "自动首选 · 最新版"
            });
            if restore {
                self.reset.extend(group.members.iter().cloned());
            }
        }
        for row in &mut self.rows {
            row.selected = row.id == self.anchor
                || family.as_ref().is_some_and(|g| g.members.contains(&row.id));
        }
        self.initial_members = self
            .rows
            .iter()
            .filter(|row| row.selected)
            .map(|r| r.id.clone())
            .collect();
    }

    fn change_selection(&mut self) {
        self.manual = true;
        self.automatic = None;
    }

    fn apply(&self, apps: &[Application], p: &Preferences) -> Result<Preferences, String> {
        let mut next = p.clone();
        next.auto_versions = self.auto_versions;
        next.separate_versions.retain(|id| !self.reset.contains(id));
        let previous = p.version_group(&self.anchor);
        let lookup: HashMap<_, _> = apps.iter().map(|a| (&a.target.id, a)).collect();
        let anchor = lookup
            .get(&self.anchor)
            .ok_or(tr("应用已移除，请返回重新选择。"))?;
        if let Some((old, _)) = previous {
            next.version_groups.remove(old);
        }
        let mut members = BTreeSet::new();
        for row in &self.rows {
            let existing = previous.is_some_and(|(_, members)| members.contains(&row.id));
            if row.selected {
                members.insert(row.id.clone());
            }
            if !row.selected && row.initial == row.display {
                continue;
            }
            if let Some(candidate) = lookup.get(&row.id) {
                if !existing
                    && candidate.target.id != self.anchor
                    && !anchor.same_product(candidate)
                {
                    return Err(tr("候选产品信息已变化，请重新打开版本分组。").into());
                }
                if row.initial == row.display {
                    continue;
                }
                let name = row.display.trim();
                if name.is_empty() || name == candidate.target.title {
                    next.app_names.remove(&row.id);
                } else {
                    next.app_names.insert(row.id.clone(), name.into());
                }
            } else if !existing || row.initial != row.display {
                return Err(tr("所选版本已不可用，请重新选择。").into());
            }
        }
        if self.manual {
            for id in &self.initial_members {
                if members.len() < 2 || !members.contains(id) {
                    next.separate_versions.insert(id.clone());
                }
            }
        }
        if members.len() > 1 && self.automatic.is_none() {
            next.separate_versions.retain(|id| !members.contains(id));
            if !members.contains(&self.preferred)
                || (previous.is_none_or(|(old, _)| old != self.preferred)
                    && lookup
                        .get(&self.preferred)
                        .is_none_or(|app| app.health != super::Health::Available))
            {
                return Err(tr("请在勾选的版本中设置首选项。").into());
            }
            next.version_groups.insert(self.preferred.clone(), members);
        }
        if !next.valid_app_display() {
            return Err(tr("请检查显示名称或其他分组中的重复成员。").into());
        }
        Ok(next)
    }

    fn split(&mut self) {
        self.change_selection();
        for row in &mut self.rows {
            if row.selected {
                self.initial_members.insert(row.id.clone());
            }
            row.selected = false;
        }
        self.preferred.clear();
    }
}

impl Settings {
    pub fn open_versions(&mut self, app: &Application, apps: &[Application]) {
        self.page = 5;
        self.manager.grouping = Some(Grouping::new(app, apps, &self.draft));
    }

    pub fn version_candidate(&self, apps: &[Application]) -> Result<Preferences, String> {
        self.manager
            .grouping
            .as_ref()
            .ok_or(tr("请重新选择应用。"))?
            .apply(apps, &self.draft)
    }

    pub fn finish_versions(&mut self, result: Result<(), String>) {
        self.error = result.err();
        self.saved = self.error.is_none();
        if self.saved {
            self.manager.grouping = None;
        }
    }
}

impl Manager {
    pub(super) fn versions(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &Preferences,
    ) -> Option<SettingEvent> {
        let group = self.grouping.as_mut()?;
        let apps: HashMap<_, _> = s.applications.iter().map(|a| (&a.target.id, a)).collect();
        let anchor = apps.get(&group.anchor);
        let t = ui.theme();
        let mut back = false;
        let mut event = None;
        ui.row()
            .h(68)
            .w_fill()
            .px(22)
            .items_center()
            .gap(8)
            .children(|ui| {
                ui.column().w_fill().gap(3).children(|ui| {
                    let title = language::version_title(
                        &anchor.map_or_else(|| tr("应用已移除").into(), |a| a.display(p)),
                    );

                    ui.text(&title)
                        .text_size(20)
                        .font_semibold()
                        .w_fill()
                        .truncate()
                        .tooltip(&title);
                    ui.text(tr("每个版本独立保留收藏、启动参数、别名和历史。"))
                        .text_size(12)
                        .muted();
                });
                if ui.button(tr("返回应用管理")).outline().clicked() {
                    back = true;
                }
            });
        divider(ui);
        ui.key("versions", |ui| {
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().px(22).py(14).gap(12).children(|ui| {
                    super::super::sources::section(ui,tr("全局版本聚合开关"),tr("只影响启动列表展示"),|ui| {
                        ui.row().w_fill().px(14).py(15).gap(12).items_center().children(|ui| {
                            ui.column().w_fill().gap(4).children(|ui| {
                                ui.text(tr("自动聚合同渠道稳定版")).text_size(13).font_semibold();
                                ui.text(tr("同产品、公司和文件名，安装路径仅版本目录不同。手动首选优先，其次是最近使用和最新稳定版。手动拆分会保留。")).w_fill().text_size(12).muted().line_clamp(3);
                            });
                            if crate::toggle::switch(ui, &mut group.auto_versions).aria_label(tr("自动聚合同渠道稳定版")).disabled(s.read_only).changed() && !group.manual {
                                group.preview(s.applications,p,false);
                            }
                        });
                    });
                    ui.column().w_fill().rounded(10).border(1,t.border).bg(t.surface).children(|ui| {
                        ui.row().w_fill().h(60).px(14).items_center().gap(8).bg(t.muted).rounded(10).children(|ui| {
                            ui.column().w_fill().gap(3).children(|ui| {
ui.text(language::version_list(group.rows.len())).font_semibold().text_size(13);
                                let desc=anchor.map_or_else(||tr("原应用已移除").to_owned(),|a| {
                                    if a.metadata.product.trim().is_empty()||a.metadata.company.trim().is_empty() {tr("缺少产品名或公司信息，无法推荐新版本").into()}
else {language::version_hint(&a.metadata.product,&a.metadata.company)}
                                });
                                ui.text(&desc).text_size(12).muted().w_fill().truncate().tooltip(&desc);
                            });
                            if ui.button(tr("恢复自动")).outline().disabled(s.read_only||!group.auto_versions).clicked() {group.preview(s.applications,p,true);}
                            if ui.button(tr("全部拆分")).outline().disabled(s.read_only).clicked() { group.split(); }
                        });
                        let mut changed=false;
                        for row in &mut group.rows {
                            let id=row.id.clone();
                            divider(ui);
                            changed|=ui.key(&id,|ui|row.show(ui,&mut group.preferred,apps.get(&id).copied(),p,s.read_only,group.automatic));
                        }
                        if changed {group.change_selection();}
                    });
                    let hint = if group.rows.len() == 1 {
                        tr("未发现可组合的其他版本。仍可单独修改显示名称，留空可恢复原名。")
                    } else {
                        tr("便携版需手动勾选。输入版本号或独立别名仍可找到对应程序。所有变更仅在保存后生效。")
                    };
                    ui.column().w_fill().p(12).bg(t.secondary).rounded(10).children(|ui| {
                        ui.text(hint).text_size(12).w_fill().text_color(crate::accent_text(t)).line_clamp(2);
                    });
                });
            });
        });
        divider(ui);
        let count = group.rows.iter().filter(|row| row.selected).count();
        let valid = count < 2 || !group.preferred.is_empty();
        ui.row()
            .min_h(55)
            .px(22)
            .w_fill()
            .items_center()
            .gap(8)
            .children(|ui| {
                let msg = if !valid {
                    tr("请设置首选版本").into()
                } else if group.automatic.is_some() {
                    language::auto_versions(count)
                } else if count < 2 {
                    tr("各项独立展示").into()
                } else {
                    language::selected_versions(
                        count,
                        &apps
                            .get(&group.preferred)
                            .map_or_else(|| tr("来源不可用").into(), |a| a.display(p)),
                    )
                };
                ui.text(msg)
                    .text_size(12)
                    .w_fill()
                    .truncate()
                    .text_color(if valid { t.muted_foreground } else { t.danger });
                if ui.button(tr("取消")).outline().clicked() {
                    back = true;
                }
                if ui
                    .button(tr("保存"))
                    .primary()
                    .disabled(s.read_only || !valid || anchor.is_none())
                    .clicked()
                {
                    event = Some(SettingEvent::SaveVersions);
                }
            });
        if back {
            event = Some(SettingEvent::CancelVersions);
        }
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::{
        Destination, Glyph, Target,
        applications::{AppMetadata, Health},
    };

    fn version(id: &str) -> Application {
        let program = std::path::PathBuf::from(format!(r"D:\{id}\demo.exe"));
        Application {
            target: Target::new(
                id,
                "Demo",
                Glyph::Application,
                Destination::Program(program.clone()),
                "",
            ),
            metadata: AppMetadata {
                product: "Demo".into(),
                company: "Synth".into(),
                ..Default::default()
            },
            program_id: Some(id.into()),
            program,
            arguments: String::new(),
            working_dir: Default::default(),
            elevated: false,
            sources: vec![],
            health: Health::Available,
            recommended: true,
            changed: false,
        }
    }

    #[test]
    fn editing_and_cancelling_are_isolated_from_bindings() {
        let apps = [version("a"), version("b")];
        let mut p = Preferences::default();
        p.toggle_favorite("a");
        p.arguments.insert("b".into(), vec!["--test".into()]);
        p.aliases.insert("demo".into(), vec!["a".into()]);
        p.record_success("b", 50);
        let mut ui = Settings::for_prefs(&p);
        ui.open_versions(&apps[0], &apps);
        let group = ui.manager.grouping.as_mut().unwrap();
        assert!(!group.rows[1].selected);
        group.rows[1].selected = true;
        group.rows[1].display = "  旧版  ".into();
        group.preferred = "b".into();
        let next = ui.version_candidate(&apps).unwrap();
        ui.finish_versions(Err("未写入".into()));
        assert!(ui.error.is_some());
        assert_eq!(ui.version_candidate(&apps).unwrap(), next);
        assert!(ui.leave_subpage());
        assert!(ui.error.is_none());
        assert!(ui.version_candidate(&apps).is_err());
        assert_eq!(ui.draft, p);
        assert_eq!(next.app_names["b"], "旧版");
        assert_eq!(next.version_group("a").unwrap().0, "b");

        ui.draft = next;
        ui.open_versions(&apps[0], &apps);
        let group = ui.manager.grouping.as_mut().unwrap();
        assert_eq!(group.preferred, "b");
        assert!(group.rows.iter().all(|row| row.selected));
        group.split();
        group.rows[1].display.clear();
        p.separate_versions = ["a".into(), "b".into()].into();
        assert_eq!(ui.version_candidate(&apps).unwrap(), p);
        ui.finish_versions(Ok(()));
        assert!(ui.manager.grouping.is_none());
    }

    #[test]
    fn automatic_preview_never_pins_on_rename_and_split_survives_reopen() {
        use flowgo_core::applications::{Source, SourceKind, inferred_versions};
        let mut apps = [version("a"), version("b"), version("c")];
        for (n, app) in apps.iter_mut().enumerate() {
            app.metadata.version = format!("{}.0", n + 1);
            app.program = std::path::PathBuf::from(r"C:\Demo")
                .join(&app.metadata.version)
                .join("demo.exe");
            app.target.destination = Destination::Program(app.program.clone());
            app.sources.push(Source {
                kind: if n == 2 {
                    SourceKind::Folder
                } else {
                    SourceKind::ProgramFiles
                },
                root: r"C:\Demo".into(),
                path: app.program.clone(),
            });
        }
        let mut p = Preferences::default();
        p.separate_versions.insert("other-product".into());
        let mut group = Grouping::new(&apps[0], &apps, &p);
        assert_eq!(group.preferred, "b");
        assert!(!group.rows[2].selected);
        group.rows[1].display = "新版".into();
        let renamed = group.apply(&apps, &p).unwrap();
        assert!(renamed.version_groups.is_empty());
        assert_eq!(renamed.app_names["b"], "新版");
        group.split();
        let split = group.apply(&apps, &p).unwrap();
        assert!(inferred_versions(&apps, &split).is_empty());
        let mut reopened = Grouping::new(&apps[1], &apps, &split);
        assert!(reopened.automatic.is_none());
        reopened.preview(&apps, &split, true);
        let restored = reopened.apply(&apps, &split).unwrap();
        assert_eq!(restored, renamed);
        reopened.change_selection();
        let fixed = reopened.apply(&apps, &restored).unwrap();
        assert_eq!(fixed.version_group("a").unwrap().0, "b");
        let mut explicit = Grouping::new(&apps[0], &apps, &fixed);
        explicit.preview(&apps, &fixed, true);
        assert_eq!(explicit.apply(&apps, &fixed).unwrap(), renamed);
        explicit.auto_versions = false;
        explicit.preview(&apps, &fixed, false);
        let disabled = explicit.apply(&apps, &fixed).unwrap();
        assert!(!disabled.auto_versions && disabled.version_groups.is_empty());
    }

    #[test]
    fn matching_requires_identity_and_current_metadata() {
        let mut apps = [
            version("a"),
            version("b"),
            version("c"),
            version("d"),
            version("e"),
            version("f"),
        ];
        apps[2].metadata.company = "Other".into();
        apps[3].program_id = apps[0].program_id.clone();
        let mut p = Preferences::default();
        p.version_groups
            .insert("e".into(), BTreeSet::from(["e".into(), "f".into()]));
        let mut group = Grouping::new(&apps[0], &apps, &p);
        assert_eq!(group.rows.len(), 2);
        group.rows[1].selected = true;
        group.preferred.clear();
        assert!(group.apply(&apps, &p).is_err());
        group.preferred = "a".into();
        assert!(group.apply(&apps[..1], &p).is_err());
        apps[1].metadata.product = "Another".into();
        assert!(group.apply(&apps, &p).is_err());
        group.rows[1].selected = false;
        assert_eq!(group.apply(&apps, &p).unwrap(), p);
        group.rows[0].display = "a".repeat(65);
        assert!(group.apply(&apps, &p).is_err());
    }

    #[test]
    fn offline_members_are_retained_until_explicitly_split() {
        let apps = [version("a")];
        let mut p = Preferences::default();
        p.version_groups
            .insert("b".into(), BTreeSet::from(["a".into(), "b".into()]));
        p.app_names.insert("b".into(), "离线版本".into());
        let mut group = Grouping::new(&apps[0], &apps, &p);
        assert_eq!(group.apply(&apps, &p).unwrap(), p);
        group.split();
        p.version_groups.clear();
        p.separate_versions = ["a".into(), "b".into()].into();
        assert_eq!(group.apply(&apps, &p).unwrap(), p);
    }
}

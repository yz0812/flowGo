use super::{
    Application, Manager, Preferences, SettingEvent, Status, Ui, aliases, divider, sources,
};
use crate::settings::Settings;
use std::collections::{BTreeSet, HashMap};

pub(in crate::settings) struct Grouping {
    anchor: String,
    rows: Vec<Member>,
    preferred: String,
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
    ) {
        let t = ui.theme();
        let current = *preferred == self.id && self.selected;
        let label = app.map_or("当前来源不可用", |a| a.target.title.as_str());
        ui.row()
            .w_fill()
            .min_h(87)
            .px(14)
            .py(9)
            .gap(10)
            .items_center()
            .when(current, |c| c.bg(t.secondary))
            .children(|ui| {
                if ui
                    .checkbox(&mut self.selected, "")
                    .aria_label(label)
                    .disabled(read_only)
                    .changed()
                    && !self.selected
                    && *preferred == self.id
                {
                    preferred.clear();
                }
                ui.column().w_fill().gap(3).children(|ui| {
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        ui.text_input(&mut self.display)
                            .placeholder(label)
                            .max_length(64)
                            .aria_label("版本显示名称")
                            .disabled(app.is_none() || read_only)
                            .w_fill();
                        let state = if current {
                            "首选版本"
                        } else if self.selected {
                            "备选版本"
                        } else {
                            "独立显示"
                        };
                        ui.text(state).text_size(12).text_color(if current {
                            t.accent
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
                    });
                    if let Some(a) = app {
                        let version = if a.metadata.version.is_empty() {
                            "未提供"
                        } else {
                            &a.metadata.version
                        };
                        let names = aliases(a, p);
                        let args = p.arguments.get(&self.id).map_or_else(
                            || a.arguments.clone(),
                            |args| flowgo_actions::display_arguments(args),
                        );
                        let text = format!(
                            "版本 {} · 别名 {} · 参数 {}",
                            version,
                            if names.is_empty() { "无" } else { &names },
                            if args.is_empty() { "无" } else { &args }
                        );
                        ui.text(&text)
                            .text_size(12)
                            .muted()
                            .w_fill()
                            .truncate()
                            .tooltip(&text);
                        let path = match &a.target.destination {
                            super::Destination::Packaged(id) => id.as_str(),
                            _ => a.program.to_str().unwrap_or("未提供"),
                        };
                        ui.text(path)
                            .text_size(12)
                            .mono()
                            .w_fill()
                            .truncate()
                            .tooltip(path);
                    } else {
                        ui.text("来源不可用，仍可拆分").text_size(12).muted();
                    }
                });
                if ui
                    .button(if current {
                        "当前首选"
                    } else {
                        "设为首选"
                    })
                    .outline()
                    .disabled(
                        read_only
                            || current
                            || app.is_none_or(|a| a.health != super::Health::Available),
                    )
                    .clicked()
                {
                    preferred.clone_from(&self.id);
                    self.selected = true;
                }
            });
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
                && (!app.same_product(candidate) || p.version_group(id).is_some())
            {
                continue;
            }
            rows.push(Member {
                id: id.clone(),
                initial: candidate.display(p).into(),
                display: candidate.display(p).into(),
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
        Self {
            anchor: anchor.clone(),
            rows,
            preferred: preferred.into(),
        }
    }

    fn apply(&self, apps: &[Application], p: &Preferences) -> Result<Preferences, String> {
        let mut next = p.clone();
        let previous = p.version_group(&self.anchor);
        let lookup: HashMap<_, _> = apps.iter().map(|a| (&a.target.id, a)).collect();
        let anchor = lookup
            .get(&self.anchor)
            .ok_or("应用已移除，请返回重新选择。")?;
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
                    return Err("候选产品信息已变化，请重新打开版本分组。".into());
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
                return Err("所选版本已不可用，请重新选择。".into());
            }
        }
        if members.len() > 1 {
            if !members.contains(&self.preferred)
                || (previous.is_none_or(|(old, _)| old != self.preferred)
                    && lookup
                        .get(&self.preferred)
                        .is_none_or(|app| app.health != super::Health::Available))
            {
                return Err("请在勾选的版本中设置首选项。".into());
            }
            next.version_groups.insert(self.preferred.clone(), members);
        }
        if !next.valid_app_display() {
            return Err("请检查显示名称或其他分组中的重复成员。".into());
        }
        Ok(next)
    }

    fn split(&mut self) {
        for row in &mut self.rows {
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
            .ok_or("请重新选择应用。")?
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
                    let title = format!(
                        "版本分组与首选项 · {}",
                        anchor.map_or("应用已移除", |a| a.display(p))
                    );
                    ui.text(&title)
                        .text_size(18)
                        .font_bold()
                        .w_fill()
                        .truncate()
                        .tooltip(&title);
                    ui.text("每个版本独立保留收藏、启动参数、别名和历史。")
                        .text_size(12)
                        .muted();
                });
                if ui.button("返回应用管理").outline().clicked() {
                    back = true;
                }
            });
        divider(ui);
        ui.key("versions", |ui| {
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().px(22).py(14).gap(12).children(|ui| {
                    let (bg,fg,border) = if t.is_dark() {(0x392d1c,0xffdfac,0x6e5536)} else {(0xfff4df,0x814400,0xefcea1)};
                    ui.column().w_fill().bg(cpui::Color::hex(bg)).p(13).rounded(10).border(1,cpui::Color::hex(border)).children(|ui| {
                        let notice = anchor.filter(|a|!a.metadata.product.trim().is_empty() && !a.metadata.company.trim().is_empty())
                            .map_or_else(||"缺少产品名或公司信息，无法推荐新版本。已有组合仍可拆分。".to_string(),
                            |a|format!("同名不一定是同一产品。仅推荐产品名「{}」和公司「{}」均匹配的版本，请核对路径。",a.metadata.product,a.metadata.company));
                        ui.text(&notice).text_color(cpui::Color::hex(fg))
                            .w_fill().text_size(12).line_clamp(3).tooltip(&notice);
                    });
                    ui.column().w_fill().rounded(10).border(1,t.border).bg(t.surface).children(|ui| {
                        ui.row().w_fill().h(48).px(14).items_center().gap(8).bg(t.muted).rounded(10).children(|ui| {
                            ui.text("推荐组合项目").font_semibold().text_size(13);
                            ui.spacer();
                            if ui.button("全部拆分").outline().disabled(s.read_only).clicked() { group.split(); }
                        });
                        for row in &mut group.rows {
                            let id=row.id.clone();
                            divider(ui);
                            ui.key(&id,|ui|row.show(ui,&mut group.preferred,apps.get(&id).copied(),p,s.read_only));
                        }
                    });
                    let hint = if group.rows.len() == 1 {
                        "未发现可组合的其他版本。仍可单独修改显示名称，留空可恢复原名。"
                    } else {
                        "组合只折叠启动列表中的重复项。输入版本号或独立别名仍可找到对应程序。"
                    };
                    ui.column().w_fill().p(12).bg(t.secondary).rounded(10).children(|ui| {
                        ui.text(hint).text_size(12).w_fill().text_color(t.accent).line_clamp(2);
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
                    "请设置首选版本".into()
                } else if count < 2 {
                    "各项独立展示".into()
                } else {
                    format!(
                        "已勾选 {count} 项组合展示 · 当前首选 {}",
                        apps.get(&group.preferred)
                            .map_or("来源不可用", |a| a.display(p))
                    )
                };
                ui.text(msg)
                    .text_size(12)
                    .w_fill()
                    .truncate()
                    .text_color(if valid { t.muted_foreground } else { t.danger });
                if ui.button("取消").outline().clicked() {
                    back = true;
                }
                if ui
                    .button("保存")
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
        assert_eq!(ui.version_candidate(&apps).unwrap(), p);
        ui.finish_versions(Ok(()));
        assert!(ui.manager.grouping.is_none());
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
        assert_eq!(group.apply(&apps, &p).unwrap(), p);
    }
}

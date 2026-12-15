use super::{
    AppState, Application, Destination, Manager, Preferences, SettingEvent, Status, TABS, Ui,
    divider, evidence,
};
use crate::language::{self, tr};
use crate::settings::Settings;
use std::collections::BTreeMap;

const FILTERS: [(usize, &str); 7] = [
    (4, "全部"),
    (0, "已收录"),
    (1, "待确认"),
    (3, "已隐藏"),
    (2, "失效"),
    (5, "便携"),
    (6, "最近新增"),
];

pub(super) fn matches(tab: usize, app: &Application, p: &Preferences, stamp: u64) -> bool {
    let state = app.state_at(p, stamp);
    state != AppState::FileOnly && matches_state(tab, app, state, stamp)
}

fn matches_state(tab: usize, app: &Application, state: AppState, stamp: u64) -> bool {
    match tab {
        4 => true,
        5 => app.portable(),
        6 => {
            app.metadata.first_seen > 0 && stamp.saturating_sub(app.metadata.first_seen) < 7 * 86400
        }
        _ => TABS.get(tab).is_some_and(|(s, _)| *s == state),
    }
}

impl Settings {
    pub fn start_batch_review(&mut self) {
        self.page = 5;
        self.manager.tab = 1;
        self.manager.reviewing = true;
        self.manager.checked.clear();
    }

    pub fn finish_batch_review(&mut self, result: Result<(), String>) {
        self.error = result.err();
        self.saved = self.error.is_none();
        if self.saved {
            self.manager.checked.clear();
            self.manager.reviewing = false;
        }
    }
}

impl Manager {
    pub(super) fn toolbar(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &Preferences,
        saved: bool,
        stamp: u64,
    ) -> Option<SettingEvent> {
        let mut event = None;
        let mut counts = [0usize; 7];
        let mut dirs = BTreeMap::new();
        for app in s.applications {
            let state = app.state_at(p, stamp);
            if state == AppState::FileOnly {
                continue;
            }
            if let Some(i) = TABS.iter().position(|v| v.0 == state) {
                counts[i] += 1;
            }
            for (i, count) in counts.iter_mut().enumerate().skip(4) {
                *count += usize::from(matches_state(i, app, state, stamp));
            }
            for src in &app.sources {
                dirs.insert(
                    src.root.display().to_string(),
                    evidence::source_label(src, p),
                );
            }
        }
        let mut choices = vec![(String::new(), String::from(tr("全部来源")))];
        choices.extend(dirs);
        if !choices.iter().any(|(key, _)| *key == self.root) {
            self.root.clear();
        }
        let t = ui.theme();
        ui.column()
            .w_fill()
            .px(18)
            .pt(16)
            .pb(8)
            .gap(9)
            .children(|ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(if self.reviewing {
                        tr("应用管理筛选与批量审核")
                    } else {
                        tr("应用管理")
                    })
                    .text_size(20)
                    .font_semibold();
                    ui.spacer();
                    if s.read_only {
                        ui.text(tr("只读安全模式"))
                            .text_color(t.danger)
                            .text_size(12);
                    } else if saved {
                        ui.text(tr("已保存"))
                            .text_color(crate::accent_text(t))
                            .text_size(12);
                    }
                    if !self.reviewing && ui.button(tr("展示规则")).outline().clicked() {
                        self.filters = Some(super::filters::RulesPage::new(p, Some(0)));
                    }
                    let button = ui
                        .button(if self.reviewing {
                            tr("退出批量审核")
                        } else {
                            tr("批量审核")
                        })
                        .disabled(s.read_only || (counts[1] == 0 && !self.reviewing));
                    let clicked = if self.reviewing {
                        button.primary().clicked()
                    } else {
                        button.outline().clicked()
                    };
                    if clicked {
                        self.reviewing = !self.reviewing;
                        self.checked.clear();
                        self.tab = 1;
                    }
                    if ui
                        .button(if s.scanning {
                            tr("正在刷新…")
                        } else {
                            tr("手动刷新")
                        })
                        .disabled(s.scanning)
                        .outline()
                        .clicked()
                    {
                        event = Some(SettingEvent::Rescan);
                    }
                });
                let previous = self.tab;
                ui.row().w_fill().gap(5).items_center().children(|ui| {
                    if ui.window_size().0 < 950. || counts[4] >= 1000 || crate::language::english()
                    {
                        let filters =
                            FILTERS.map(|(i, label)| (i, format!("{}  {}", tr(label), counts[i])));
                        ui.select(&mut self.tab, &filters)
                            .w(160)
                            .aria_label(tr("应用筛选"));
                    } else {
                        for (i, label) in FILTERS {
                            let active = self.tab == i;
                            let (_, r) = ui
                                .row()
                                .h(28)
                                .rounded(14)
                                .px(8)
                                .border(1, t.border)
                                .bg(if active { t.secondary } else { t.surface })
                                .items_center()
                                .children_with_response(|ui| {
                                    ui.text(format!("{} {}", tr(label), counts[i]))
                                        .font_semibold()
                                        .text_size(12)
                                        .text_color(if active {
                                            crate::accent_text(t)
                                        } else {
                                            t.foreground
                                        });
                                });
                            if r.clicked() {
                                self.tab = i;
                            }
                        }
                    }
                });
                if previous != self.tab || s.read_only {
                    self.reviewing = false;
                    self.checked.clear();
                }
                ui.row().w_fill().items_center().gap(9).children(|ui| {
                    ui.text_input(&mut self.filter)
                        .aria_label(tr("应用筛选"))
                        .w_fill()
                        .placeholder(tr("筛选名称、分类、别名、路径或版本号…"))
                        .icon(super::Icon::Search)
                        .clearable();
                    ui.select(&mut self.root, &choices)
                        .w(156)
                        .aria_label(tr("筛选来源目录"));
                });
            });
        divider(ui);
        event
    }

    pub(super) fn review_bar(
        &mut self,
        ui: &mut Ui<'_>,
        rows: &[&Application],
        p: &Preferences,
    ) -> Option<SettingEvent> {
        if !self.reviewing {
            return None;
        }
        let selectable: BTreeMap<_, _> = rows
            .iter()
            .filter(|a| a.batch_eligible(p))
            .map(|a| (&a.target.id, &a.target.destination))
            .collect();
        self.checked
            .retain(|id, target| selectable.get(id).is_some_and(|d| *d == target));
        let mut event = None;
        let t = ui.theme();
        ui.row()
            .w_fill()
            .min_h(46)
            .px(16)
            .py(6)
            .items_center()
            .gap(8)
            .bg(t.secondary)
            .children(|ui| {
                ui.text(language::batch_review_hint(self.checked.len()))
                    .text_size(12)
                    .text_color(crate::accent_text(t))
                    .w_fill()
                    .line_clamp(2);
                let empty = self.checked.is_empty();
                let approve = ui
                    .button(tr("批量收录"))
                    .primary()
                    .disabled(empty)
                    .clicked();
                let hide = ui
                    .button(tr("批量隐藏"))
                    .outline()
                    .disabled(empty)
                    .clicked();
                if approve || hide {
                    event = Some(SettingEvent::ReviewBatch {
                        entries: self.checked.clone(),
                        approve,
                    });
                }
                if ui.button(tr("取消")).outline().clicked() {
                    self.checked.clear();
                    self.reviewing = false;
                }
            });
        divider(ui);
        event
    }

    pub(super) fn review_row(&mut self, ui: &mut Ui<'_>, app: &Application, p: &Preferences) {
        let t = ui.theme();
        let id = &app.target.id;
        let display_name = app.display(p);
        let allowed = app.batch_eligible(p);
        let mut selected = self.checked.contains_key(id);
        if ui
            .checkbox(&mut selected, "")
            .aria_label(display_name.as_ref())
            .disabled(!allowed)
            .changed()
        {
            if selected {
                self.checked
                    .insert(id.clone(), app.target.destination.clone());
            } else {
                self.checked.remove(id);
            }
        }
        super::badge(ui, app, 30);
        ui.column().w_fill().gap(3).children(|ui| {
            ui.row().w_fill().items_center().gap(4).children(|ui| {
                ui.text(display_name.as_ref())
                    .w_fill()
                    .truncate()
                    .font_semibold()
                    .text_size(13)
                    .tooltip(display_name.as_ref());
                ui.text(if allowed {
                    tr("可批量")
                } else {
                    tr("需单独核对")
                })
                .text_size(12)
                .text_color(if allowed {
                    crate::accent_text(t)
                } else {
                    t.danger
                });
            });
            let reason = evidence::explanation(app);
            ui.text(reason)
                .w_fill()
                .text_size(12)
                .muted()
                .line_clamp(2)
                .tooltip(reason);
            let path = match &app.target.destination {
                Destination::Packaged(value) => value.as_str(),
                _ => app.program.to_str().unwrap_or(tr("未提供")),
            };
            ui.text(path)
                .w_fill()
                .text_size(11)
                .mono()
                .truncate()
                .tooltip(path);
        });
    }
}

use super::{
    AppState, Application, Manager, Preferences, SettingEvent, Status, TABS, Ui, divider, evidence,
};
use crate::language::tr;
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
    pub fn show_pending_apps(&mut self) {
        self.page = 5;
        self.manager.tab = 1;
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
                    ui.text(tr("应用管理")).text_size(20).font_semibold();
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
                    if ui.button(tr("展示规则")).outline().clicked() {
                        self.filters = Some(super::filters::RulesPage::new(p, Some(0)));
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
}

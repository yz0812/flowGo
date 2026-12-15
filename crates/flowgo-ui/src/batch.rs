//! Selection and review shared by the two desktop windows.
use crate::language::{self, tr};
use cpui::{Key, Shortcut, Ui};
use flowgo_actions::batch::{Operation, Phase, Plan, Status};
use flowgo_core::Target;
use flowgo_files::query::Hit;
use std::collections::BTreeSet;

pub type Review = Plan<Option<Hit>>;

#[derive(Default)]
pub struct Selection {
    pub rows: BTreeSet<usize>,
    pub plan: Option<Review>,
    pub(crate) anchor: Option<usize>,
    pub(crate) menu: bool,
}
const ACTIONS: [Operation; 3] = [Operation::Open, Operation::CopyPaths, Operation::Favorite];

impl Selection {
    pub fn clear(&mut self) {
        self.rows.clear();
        self.anchor = None;
        self.menu = false;
    }
    pub fn active(&self) -> bool {
        !self.rows.is_empty()
    }
    pub fn toggle(&mut self, i: usize) {
        if !self.rows.remove(&i) {
            self.rows.insert(i);
        }
        self.anchor = Some(i);
        self.menu = false;
    }
    pub fn extend(&mut self, previous: usize, current: usize) {
        let start = *self.anchor.get_or_insert(previous);
        self.rows = (start.min(current)..=start.max(current)).collect();
        self.menu = false;
    }
    pub(crate) fn retain(&mut self, old: &[Target], new: &[Target]) {
        let map = |i: usize| {
            old.get(i).and_then(|t| {
                new.iter()
                    .position(|x| x.id == t.id && x.destination == t.destination)
            })
        };
        let updated: BTreeSet<_> = self.rows.iter().filter_map(|&i| map(i)).collect();
        self.anchor = self.anchor.and_then(map);
        self.rows = updated;
        if self.rows.is_empty() {
            self.menu = false;
        }
    }
    pub(crate) fn escape(&mut self) {
        if self.menu {
            self.menu = false;
        } else {
            self.clear();
        }
    }
    pub(crate) fn bar(
        &mut self,
        ui: &mut Ui<'_>,
        supports: impl Fn(Operation) -> bool,
        gated: bool,
        activate: bool,
    ) -> Option<Operation> {
        let t = ui.theme();
        let mut event = None;
        ui.row()
            .h(44)
            .w_fill()
            .px(14)
            .gap(9)
            .items_center()
            .bg(t.surface)
            .children(|ui| {
                ui.text(language::batch_selected(self.rows.len()))
                    .text_size(13)
                    .font_semibold()
                    .text_color(crate::accent_text(t));
                if self.menu {
                    ui.text(tr("共同操作")).text_size(12).muted();
                }
                for op in ACTIONS {
                    if !supports(op) {
                        continue;
                    }
                    let shortcut = match op {
                        Operation::Open => activate,
                        Operation::CopyPaths => ui.shortcut_pressed(Shortcut::command('c').shift()),
                        Operation::Favorite => ui.shortcut_pressed(Shortcut::command('d')),
                    };
                    let button = ui.button(tr(op.label())).small();
                    let click = if op == Operation::Open {
                        button.primary().clicked()
                    } else {
                        button.outline().clicked()
                    };
                    if !gated && (click || shortcut) {
                        event = Some(op);
                    }
                }
                if ui.button(tr("取消选择")).small().outline().clicked() {
                    self.clear();
                    ui.request_repaint();
                }
                ui.spacer();
                ui.text(if self.menu {
                    tr("Esc  返回")
                } else {
                    tr("Esc  退出多选")
                })
                .muted()
                .text_size(12);
            });
        event
    }

    pub(crate) fn review(&mut self, ui: &mut Ui<'_>, gated: bool, escape: bool) {
        let t = ui.theme();
        let Some(plan) = &mut self.plan else {
            return;
        };
        let total = plan.items.len();
        let counts = plan.counts();
        let label = tr(plan.op.label());
        let title = match plan.phase {
            Phase::Checking => language::batch_check(plan.cursor, total),
            Phase::Review => language::batch_review(label, counts.ready),
            Phase::Running => language::batch_progress(label, plan.cursor, total),
            Phase::Done => language::batch_done(
                counts.succeeded,
                counts.skipped,
                counts.failed,
                counts.cancelled,
            ),
        };
        let mut cancel = !gated && (escape || ui.take_key(Key::Escape));
        let mut confirm = false;
        ui.column()
            .fill()
            .bg(t.background)
            .center()
            .p(14)
            .children(|ui| {
                let w = (ui.window_size().0 - 32.).min(690.);
                let h = (ui.window_size().1 - 32.).min(420.);
                ui.column()
                    .w(w)
                    .h(h)
                    .p(16)
                    .rounded(16)
                    .gap(10)
                    .border(1, t.border)
                    .bg(t.surface)
                    .children(|ui| {
                        ui.row().w_fill().gap(10).items_center().children(|ui| {
                            ui.text(&title)
                                .font_semibold()
                                .text_size(16)
                                .w_fill()
                                .truncate();
                            ui.text(language::batch_total(total)).text_size(12).muted();
                        });
                        if plan.phase == Phase::Review {
                            ui.text(language::batch_skipped(counts.skipped))
                                .muted()
                                .text_size(12);
                        }
                        ui.list(total).fill().row_height(44).show(|ui, i| {
                            let row = &plan.items[i];
                            let detail = row.target.destination.path().map_or_else(
                                || tr(row.target.destination.label()).to_owned(),
                                |p| p.display().to_string(),
                            );
                            let (status, color) = match row.status {
                                Status::Waiting => (tr("待核对"), t.foreground),
                                Status::Prepared => (tr("待提交"), t.foreground),
                                Status::Ready => (tr("可执行"), crate::accent_text(t)),
                                Status::Success if plan.op == Operation::CopyPaths => {
                                    (tr("已提交复制"), crate::accent_text(t))
                                }
                                Status::Success => (tr("成功"), crate::accent_text(t)),
                                Status::Failed(message) | Status::Skipped(message) => {
                                    (tr(message), t.danger)
                                }
                                Status::Cancelled => (tr("未执行"), t.foreground),
                            };
                            ui.row()
                                .w_fill()
                                .h(40)
                                .rounded(7)
                                .bg(t.muted)
                                .px(10)
                                .gap(10)
                                .items_center()
                                .children(|ui| {
                                    ui.column().w_fill().gap(2).children(|ui| {
                                        ui.text(&row.target.title)
                                            .text_size(13)
                                            .font_semibold()
                                            .w_fill()
                                            .truncate();
                                        ui.text(&detail)
                                            .text_size(11)
                                            .mono()
                                            .w_fill()
                                            .truncate()
                                            .tooltip(&detail);
                                    });
                                    ui.text(status).text_size(12).text_color(color);
                                });
                        });
                        ui.row().w_fill().items_center().gap(8).children(|ui| {
                            ui.spacer();
                            let back = match plan.phase {
                                Phase::Done => tr("返回结果"),
                                Phase::Running => tr("停止后续操作"),
                                _ => tr("取消"),
                            };
                            cancel |= ui.button(back).outline().clicked();
                            if plan.phase == Phase::Review {
                                confirm = ui
                                    .button(language::confirm_action(label))
                                    .primary()
                                    .clicked();
                            }
                        });
                    });
            });
        if cancel {
            if plan.phase == Phase::Running {
                plan.cancel();
            } else {
                if plan.phase == Phase::Done {
                    self.clear();
                }
                self.plan = None;
            }
            ui.request_repaint();
        } else if confirm && !gated {
            plan.confirm();
            ui.request_repaint();
        }
    }
}

pub(crate) fn row(ui: &mut Ui<'_>, item: &Target, active: bool, marked: bool) -> cpui::Response {
    let t = ui.theme();
    ui.row()
        .h(48)
        .w_fill()
        .px(13)
        .gap(10)
        .rounded(10)
        .items_center()
        .when(marked, |row| row.bg(t.secondary))
        .when(active, |row| row.border(1, t.accent))
        .children_with_response(|ui| {
            ui.column()
                .size(18, 18)
                .center()
                .rounded(5)
                .border(1, t.border)
                .bg(if marked { t.accent } else { t.surface })
                .children(|ui| {
                    if marked {
                        ui.text("✓")
                            .font_semibold()
                            .text_color(t.accent_foreground)
                            .text_size(12);
                    }
                });
            ui.row().gap(8).items_center().w_fill().children(|ui| {
                ui.text(&item.title)
                    .font_semibold()
                    .text_size(13)
                    .truncate()
                    .tooltip(&item.title);
                if let Some(path) = item.destination.path() {
                    ui.text(path.display())
                        .mono()
                        .text_size(12)
                        .muted()
                        .w_fill()
                        .truncate()
                        .tooltip(path.display());
                }
            });
            if active {
                ui.text(tr("当前焦点"))
                    .text_size(12)
                    .text_color(crate::accent_text(t));
            }
            ui.text(tr(item.destination.label())).text_size(12).muted();
        })
        .1
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::{Destination, Glyph};
    #[test]
    fn range_reverses_and_replacement_uses_identity_not_index() {
        let mut selected = Selection::default();
        selected.extend(3, 6);
        selected.extend(6, 2);
        assert_eq!(selected.rows, BTreeSet::from([2, 3]));
        selected.toggle(3);
        let t = |i| {
            Target::new(
                format!("{i}"),
                "sample",
                Glyph::File,
                Destination::Document(format!(r"D:\Demo\{i}").into()),
                "",
            )
        };
        selected.retain(&[t(0), t(1), t(2)], &[t(2), t(3)]);
        assert_eq!(selected.rows, BTreeSet::from([0]));
        let mut replaced = t(2);
        replaced.destination = t(1).destination;
        selected.retain(&[t(2)], &[replaced]);
        assert!(!selected.active());
    }
}

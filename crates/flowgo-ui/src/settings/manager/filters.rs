//! Ordered display rules are edited independently of the live preferences.
use crate::language::{self, tr};
mod editor;

use super::{Application, Manager, Preferences, SettingEvent, Status, Ui, divider, usage::date};
use crate::settings::{
    Settings,
    sources::{notice, section},
};
use editor::{Editor, Preview};
use flowgo_core::applications::{DisplayRule, DisplayRules, Visibility};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Toggle(usize),
    Swap(usize, usize),
    Delete(usize),
    Reset,
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::applications::Condition;

    fn settings() -> Settings {
        let mut s = Settings::default();
        let list: Vec<_> = ["first", "second", "last"]
            .iter()
            .map(|name| DisplayRule {
                name: name.to_string(),
                condition: Condition::Wildcard("*.exe".into()),
                enabled: true,
                action: Visibility::Hide,
                expires: None,
            })
            .collect();
        s.draft.display_rules = list.try_into().unwrap();
        s.open_display_rules(Some(1));
        s
    }

    #[test]
    fn reordering_and_deletion_retain_the_right_unsaved_draft() {
        let mut s = settings();
        let page = s.manager.filters.as_mut().unwrap();
        page.editor.as_mut().unwrap().name = "未保存".into();
        let rules = &s.draft.display_rules;
        for (op, expected) in [
            (Operation::Swap(1, 2), Some(2)),
            (Operation::Swap(0, 1), Some(0)),
            (Operation::Delete(0), Some(0)),
            (Operation::Toggle(1), Some(1)),
        ] {
            let draft = page.change(rules, op).unwrap().editor.unwrap();
            assert_eq!(draft.index, expected);
            assert_eq!(draft.name, "未保存");
            assert_eq!(draft.enabled, op != Operation::Toggle(1));
        }
        assert!(
            page.change(rules, Operation::Delete(1))
                .unwrap()
                .editor
                .is_none()
        );
        assert!(page.change(rules, Operation::Swap(0, 3)).is_err());
        assert!(
            page.change(rules, Operation::Reset)
                .unwrap()
                .rules
                .entries()
                .is_empty()
        );
        assert_eq!(rules.entries().len(), 3);
    }

    #[test]
    fn failed_save_keeps_the_editor_and_live_rules() {
        let mut s = settings();
        let page = s.manager.filters.as_mut().unwrap();
        page.pending = Some(
            page.change(&s.draft.display_rules, Operation::Reset)
                .unwrap(),
        );
        assert!(
            s.display_rules_candidate()
                .unwrap()
                .display_rules
                .entries()
                .is_empty()
        );
        s.finish_display_rules(Err("失败".into()));
        assert!(s.display_rules_candidate().is_err());
        assert_eq!(s.draft.display_rules.entries().len(), 3);
        assert_eq!(
            s.manager
                .filters
                .as_ref()
                .unwrap()
                .editor
                .as_ref()
                .unwrap()
                .index,
            Some(1)
        );
        assert!(s.leave_subpage() && s.manager.filters.is_none());
    }
}

struct Change {
    rules: DisplayRules,
    editor: Option<Editor>,
}

#[derive(Default)]
pub(in crate::settings) struct RulesPage {
    editor: Option<Editor>,
    preview: Option<Result<Preview, &'static str>>,
    counts: Vec<usize>,
    confirm: Option<Operation>,
    pending: Option<Change>,
    error: Option<&'static str>,
}

impl Settings {
    pub fn open_display_rules(&mut self, index: Option<usize>) {
        self.page = 5;
        self.manager.filters = Some(RulesPage::new(&self.draft, index));
    }
    pub fn invalidate_rule_preview(&mut self) {
        if let Some(page) = &mut self.manager.filters {
            page.counts.clear();
            page.preview = None;
        }
    }
    pub fn display_rules_candidate(&self) -> Result<Preferences, String> {
        let change = self
            .manager
            .filters
            .as_ref()
            .and_then(|page| page.pending.as_ref())
            .ok_or(tr("请重新检查规则"))?;
        let mut next = self.draft.clone();
        next.display_rules = change.rules.clone();
        Ok(next)
    }
    pub fn finish_display_rules(&mut self, result: Result<(), String>) {
        self.error = result.err();
        self.saved = self.error.is_none();
        if let Some(page) = &mut self.manager.filters
            && let Some(change) = page.pending.take()
            && self.saved
        {
            page.edit(change.editor);
            page.counts.clear();
        }
    }
}

impl RulesPage {
    pub(super) fn new(p: &Preferences, index: Option<usize>) -> Self {
        let editor = index
            .and_then(|i| {
                p.display_rules
                    .entries()
                    .get(i)
                    .map(|r| Editor::load(i, r.rule()))
            })
            .unwrap_or_default();
        Self {
            editor: Some(editor),
            ..Self::default()
        }
    }

    fn edit(&mut self, editor: Option<Editor>) {
        self.editor = editor;
        self.confirm = None;
        self.preview = None;
        self.error = None;
    }

    fn change(&self, rules: &DisplayRules, op: Operation) -> Result<Change, &'static str> {
        let mut list = rules.to_vec();
        let mut editor = self.editor.clone();
        let index = editor.as_ref().and_then(|draft| draft.index);
        match op {
            Operation::Toggle(i) if i < list.len() => {
                list[i].enabled = !list[i].enabled;
                if let Some(e) = &mut editor
                    && index == Some(i)
                {
                    e.enabled = list[i].enabled;
                }
            }
            Operation::Swap(a, b) if a < list.len() && b < list.len() => {
                list.swap(a, b);
                if let Some(e) = &mut editor {
                    if index == Some(a) {
                        e.index = Some(b);
                    } else if index == Some(b) {
                        e.index = Some(a);
                    }
                }
            }
            Operation::Delete(i) if i < list.len() => {
                list.remove(i);
                if index == Some(i) {
                    editor = None;
                } else if let Some(e) = &mut editor
                    && let Some(j) = index
                    && i < j
                {
                    e.index = Some(j - 1);
                }
            }
            Operation::Reset => {
                list.clear();
                editor = None;
            }
            _ => return Err(tr("规则已变化，请重新选择")),
        }
        Ok(Change {
            rules: list.try_into().map_err(tr)?,
            editor,
        })
    }

    fn list(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &Preferences,
        stamp: u64,
    ) -> Option<Operation> {
        let entries = p.display_rules.entries();
        const ROW_HEIGHT: i32 = 54;
        // Reserve three rows on a full-size page. Keep small windows compact.
        let list_height = if ui.window_size().1 >= 680. {
            3 * ROW_HEIGHT
        } else {
            entries.len().min(3) as i32 * ROW_HEIGHT
        };
        let mut operation = None;
        if self.counts.len() != entries.len() {
            self.counts = entries
                .iter()
                .map(|r| s.applications.iter().filter(|a| r.matches(a)).count())
                .collect();
        }
        let title = language::rule_list(entries.len());
        section(
            ui,
            &title,
            tr("从上到下，首条生效匹配优先"),
            |ui| {
                if entries.is_empty() {
                    // Keep the editor steady as the first three rules are added.
                    ui.row()
                        .w_fill()
                        .min_h(list_height)
                        .items_center()
                        .p(14)
                        .children(|ui| {
                            ui.text(tr("还没有自定义规则，当前按手动设置和自动识别展示。"))
                                .text_size(12)
                                .muted()
                                .w_fill();
                        });
                    return;
                }
                ui.column().w_fill().h(list_height).children(|ui| {
                    ui.list(entries.len())
                        .fill()
                        .row_height(ROW_HEIGHT)
                        .show(|ui, i| {
                            let r = entries[i].rule();
                            let editing = self.editor.as_ref().and_then(|e| e.index) == Some(i);
                            let t = ui.theme();
                            let (kind, value) = editor::labels(&r.condition, s.applications, p);
                            let expiry = r.expires.map(date).unwrap_or_else(|| tr("永久").into());
                            let detail = language::rule_detail(&value, self.counts[i], &expiry);
                            let state = if r.expires.is_some_and(|e| e <= stamp) {
                                tr("已到期")
                            } else if !r.enabled {
                                tr("已停用")
                            } else if editing {
                                tr("正在编辑")
                            } else {
                                ""
                            };
                            ui.column().w_fill().children(|ui| {
                                ui.row()
                                    .w_fill()
                                    .h(ROW_HEIGHT - 1)
                                    .px(12)
                                    .gap(7)
                                    .items_center()
                                    .when(editing, |c| c.bg(t.secondary))
                                    .children(|ui| {
                                        let mut enabled = r.enabled;
                                        if ui
                                            .switch(&mut enabled, "")
                                            .aria_label(language::enable_rule(&r.name))
                                            .disabled(s.read_only)
                                            .changed()
                                        {
                                            operation = Some(Operation::Toggle(i));
                                        }
                                        ui.column().w_fill().gap(4).children(|ui| {
                                            ui.row().w_fill().gap(6).items_center().children(
                                                |ui| {
                                                    ui.text(&r.name)
                                                        .font_semibold()
                                                        .text_size(13)
                                                        .w_fill()
                                                        .truncate()
                                                        .tooltip(&r.name);
                                                    let hide = r.action == Visibility::Hide;
                                                    ui.text(if hide {
                                                        tr("隐藏")
                                                    } else {
                                                        tr("显示")
                                                    })
                                                    .text_size(12)
                                                    .text_color(if hide {
                                                        t.muted_foreground
                                                    } else {
                                                        crate::accent_text(t)
                                                    });
                                                    if ui.window_size().0 >= 900. {
                                                        ui.text(kind).text_size(12).muted();
                                                    }
                                                    if !state.is_empty() {
                                                        ui.text(state)
                                                            .text_size(12)
                                                            .text_color(crate::accent_text(t));
                                                    }
                                                },
                                            );
                                            ui.text(&detail)
                                                .text_size(12)
                                                .muted()
                                                .w_fill()
                                                .truncate()
                                                .tooltip(&detail);
                                        });
                                        if ui
                                            .button(tr("上移"))
                                            .outline()
                                            .disabled(s.read_only || i == 0)
                                            .clicked()
                                        {
                                            operation =
                                                Some(Operation::Swap(i, i.saturating_sub(1)));
                                        }
                                        if ui
                                            .button(tr("下移"))
                                            .outline()
                                            .disabled(s.read_only || i + 1 == entries.len())
                                            .clicked()
                                        {
                                            operation = Some(Operation::Swap(i, i + 1));
                                        }
                                        if ui
                                            .button(tr("编辑"))
                                            .outline()
                                            .disabled(s.read_only)
                                            .clicked()
                                        {
                                            self.edit(Some(Editor::load(i, r)));
                                        }
                                        let delete = Operation::Delete(i);
                                        if ui
                                            .button(tr("删除"))
                                            .outline()
                                            .disabled(s.read_only)
                                            .clicked()
                                        {
                                            self.confirm = Some(delete);
                                        }
                                    });
                                divider(ui);
                            });
                        });
                });
            },
        );
        operation
    }

    fn confirmation(&mut self, ui: &mut Ui<'_>, rules: &DisplayRules) -> Option<Operation> {
        let op = self.confirm?;
        let (text, action) = match op {
            Operation::Reset => (
                tr("清空全部展示规则？手动隐藏和白名单会保留。").to_owned(),
                tr("确认重置"),
            ),
            Operation::Delete(i) => (
                language::delete_rule(&rules.entries().get(i)?.rule().name),
                tr("确认删除"),
            ),
            _ => return None,
        };
        let mut result = None;
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            ui.text(&text).w_fill().truncate().tooltip(&text);
            if ui.button(tr("取消操作")).outline().clicked() {
                self.confirm = None;
            }
            if ui.button(action).danger().clicked() {
                result = self.confirm.take();
            }
        });
        result
    }

    fn form(&mut self, ui: &mut Ui<'_>, s: &Status<'_>, p: &Preferences, stamp: u64) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let mut cancel = false;
        let mut save = false;
        let t = ui.theme();
        let title = if editor.index.is_some() {
            language::edit_rule(&editor.name)
        } else {
            tr("新建展示规则").into()
        };
        section(ui, &title, tr("仅预览本机已发现的应用"), |ui| {
            ui.column().w_fill().px(14).py(8).gap(6).children(|ui| {
                let before = editor.clone();
                ui.key(("filter", editor.index), |ui| {
                    editor.fields(ui, s.applications, p)
                });
                if before != *editor || matches!(&self.preview, Some(Ok(v)) if v.expires_at.is_some_and(|end| end <= stamp)) {
                    self.preview = None;
                    self.error = None;
                }
                let result = self
                    .preview
                    .get_or_insert_with(|| editor.preview(s.applications, p, stamp));
                if let Ok(v) = result && let Some(end) = v.expires_at {
                    ui.request_repaint_after(std::time::Duration::from_secs((end-stamp).min(3600)));
                }
                ui.column()
                    .w_fill()
                    .px(10)
                    .min_h(51)
                    .py(8)
                    .gap(3)
                    .bg(t.muted)
                    .rounded(8)
                    .children(|ui| match result {
                        Ok(preview) => {
                            ui.text(&preview.hits)
                                .font_semibold()
                                .text_size(12)
                                .w_fill()
                                .truncate()
                                .tooltip(&preview.hits);
                            ui.text(&preview.reason)
                                .text_size(12)
                                .muted()
                                .w_fill()
                                .line_clamp(2);
                        }
                        Err(message) => {
                            let blank = editor.index.is_none() && editor.name.is_empty();
                            let hint = if blank {
                                tr("填写名称与条件后可预览匹配结果。")
                            } else {
                                *message
                            };
                            ui.text(hint)
                                .text_size(12)
                                .w_fill()
                                .line_clamp(2)
                                .text_color(if blank { t.muted_foreground } else { t.danger });
                        }
                    });
            });
            divider(ui);
            ui.row()
                .w_fill()
                .px(14)
                .py(8)
                .gap(8)
                .items_center()
                .children(|ui| {
                    ui.text(tr("保存后更新启动列表，不修改文件或访问权限。"))
                        .text_size(12)
                        .muted()
                        .w_fill()
                        .line_clamp(2);
                    if ui.button(tr("取消")).outline().clicked() {
                        cancel = true;
                    }
                    if ui
                        .button(tr("保存"))
                        .primary()
                        .disabled(s.read_only || !matches!(self.preview, Some(Ok(_))))
                        .clicked()
                    {
                        save = true;
                    }
                });
        });
        if cancel {
            self.edit(None);
        } else if save && let Some(Ok(preview)) = &self.preview {
            self.pending = Some(Change {
                rules: preview.rules.clone(),
                editor: None,
            });
        }
    }

    fn show(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &Preferences,
        saved: bool,
    ) -> Option<SettingEvent> {
        let t = ui.theme();
        let mut back = false;
        let entries = p.display_rules.entries();
        ui.row()
            .w_fill()
            .h(66)
            .px(22)
            .gap(7)
            .items_center()
            .children(|ui| {
                ui.column().w_fill().gap(3).children(|ui| {
                    ui.text(tr("应用展示规则")).text_size(18).font_bold();
                    ui.text(if s.read_only {
                        tr("只读安全模式")
                    } else if saved {
                        tr("应用管理 · 已保存")
                    } else {
                        tr("应用管理 · 按顺序匹配")
                    })
                    .text_size(12)
                    .muted()
                    .w_fill()
                    .truncate();
                });
                if ui.button(tr("返回应用管理")).outline().clicked() {
                    back = true;
                }
                if !entries.is_empty()
                    && ui
                        .button(tr("重置规则"))
                        .outline()
                        .disabled(s.read_only)
                        .clicked()
                {
                    self.confirm = Some(Operation::Reset);
                }
                if ui
                    .button(tr("新建规则"))
                    .primary()
                    .disabled(s.read_only || entries.len() >= DisplayRules::LIMIT)
                    .clicked()
                {
                    self.edit(Some(Editor::default()));
                }
            });
        divider(ui);
        let stamp = flowgo_core::now();
        ui.key("app-rules", |ui| {
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().px(22).py(12).gap(10).children(|ui| {
                    notice(ui, tr("手动隐藏 > 白名单 > 自定义规则 > 自动识别。展示规则不改变访问权限，也不会跳过启动检查。"));
                    let op = self.list(ui,s,p,stamp);
                    let confirmed = if !s.read_only { self.confirmation(ui,&p.display_rules) } else { None };
                    if let Some(action) = op.or(confirmed) {
                        self.confirm = None;
                        match self.change(&p.display_rules,action) {
                            Ok(change) => self.pending = Some(change),
                            Err(e) => self.error = Some(e),
                        }
                    }
                    if let Some(message) = self.error { ui.text(message).text_color(t.danger).text_size(12); }
                    if !s.read_only { self.form(ui,s,p,stamp); }
                });
            });
        });
        if back {
            Some(SettingEvent::CancelDisplayRules)
        } else if self.pending.is_some() && !s.read_only {
            Some(SettingEvent::SaveDisplayRules)
        } else {
            None
        }
    }
}

impl Manager {
    pub(super) fn display_page(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &Preferences,
        saved: bool,
    ) -> Option<SettingEvent> {
        self.filters.as_mut()?.show(ui, s, p, saved)
    }
}

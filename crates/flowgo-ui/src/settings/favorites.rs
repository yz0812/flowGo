use super::{Icon, Preferences, SettingEvent, Settings, Status, Ui, divider, group, settings_row};
use crate::language::{self, tr};
use flowgo_core::favorites::{Filter, Label};
mod edit;
use edit::Edit;

fn category_name(filter: &Filter) -> &str {
    match filter {
        Filter::All => tr("全部收藏"),
        Filter::Unsorted => tr("默认"),
        Filter::Group(name) => language::favorite_category(name),
    }
}

fn caption<'a>(s: &'a Status<'_>, id: &str) -> Option<&'a str> {
    s.programs.iter().find(|v| v.0 == id).map(|v| v.1.as_str())
}
fn location(s: &Status<'_>, id: &str) -> Option<String> {
    s.applications
        .iter()
        .find(|a| a.target.id == id)
        .map(|a| a.program.display().to_string())
}

struct Drag(String);
enum Form {
    Name(Option<String>, String),
    Delete(String),
}

#[derive(Default)]
pub(super) struct Manager {
    scope: Filter,
    query: String,
    form: Option<Form>,
    edit: Option<Edit>,
    problem: Option<&'static str>,
}

impl Settings {
    pub fn open_favorites(&mut self, id: Option<String>) {
        self.page = 2;
        self.filter.clear();
        self.confirm = None;
        self.repair = None;
        self.close_bookmarks();
        self.close_clipboard();
        self.favorites = Some(Manager {
            edit: id.map(|id| Edit::new(id, &self.draft, false)),
            ..Default::default()
        });
    }
    pub fn close_favorites(&mut self) {
        self.favorites = None;
    }
    pub fn replaced_favorite(&mut self) {
        if let Some(m) = &mut self.favorites {
            m.edit = None;
            m.problem = None;
        }
    }
    pub(super) fn cancel_favorite_edit(&mut self) -> bool {
        if self.page != 2 {
            return false;
        }
        self.favorites.as_mut().is_some_and(|m| {
            m.problem = None;
            m.edit.take().is_some() || m.form.take().is_some()
        })
    }
    pub(super) fn favorites_page(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
    ) -> Option<SettingEvent> {
        let m = self.favorites.as_mut()?;
        let t = ui.theme();
        let mut event = None;
        let mut back = false;
        if !m.scope.available(&self.draft.collection) {
            m.scope = Filter::All;
        }
        ui.column().fill().children(|ui| {
            ui.row()
                .w_fill()
                .px(18)
                .h(66)
                .gap(10)
                .items_center()
                .children(|ui| {
                    if ui.button(tr("返回")).outline().clicked() {
                        back = true;
                    }
                    ui.column().w_fill().gap(2).children(|ui| {
                        ui.text(tr("首页布局 · 收藏管理")).muted().text_size(12);
                        ui.text(tr("收藏管理")).font_semibold().text_size(20);
                    });
                    ui.text(tr("仅管理引用与分类，不改动原目标"))
                        .text_size(12)
                        .text_color(crate::accent_text(t));
                });
            divider(ui);
            if let Some(problem) = self.error.as_deref().or(m.problem.map(tr)) {
                ui.text(problem).w_fill().text_color(t.danger);
            }
            if let Some(edit) = m.edit.as_mut() {
                let mut close = false;
                event = edit.show(ui, &mut self.draft, s, &mut close);
                if close {
                    m.edit = None;
                }
                return;
            }
            ui.row().fill().children(|ui| {
                m.sidebar(ui, &mut self.draft, s.read_only);
                ui.column().w(1).h_fill().bg(t.border).children(|_| {});
                m.list(ui, &mut self.draft, s);
            });
        });
        if back && !self.cancel_favorite_edit() {
            self.leave_subpage();
        }
        event
    }
}
impl Manager {
    fn sidebar(&mut self, ui: &mut Ui<'_>, p: &mut Preferences, locked: bool) {
        let t = ui.theme();
        let width = if ui.window_size().0 < 920. { 144 } else { 190 };
        ui.column().w(width).h_fill().p(10).gap(8).children(|ui| {
            ui.row().w_fill().gap(4).items_center().children(|ui| {
                ui.text(tr("分类")).font_semibold().text_size(13);
                ui.spacer();
                if ui
                    .button(if language::english() {
                        tr("添加")
                    } else {
                        "新增"
                    })
                    .primary()
                    .small()
                    .disabled(locked)
                    .clicked()
                {
                    self.form = Some(Form::Name(None, String::new()));
                    self.problem = None;
                }
            });
            let mut dropped = None;
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().gap(6).children(|ui| {
                    for f in p.collection.filters() {
                        let count = p
                            .favorites
                            .iter()
                            .filter(|id| f.includes(&p.collection, id))
                            .count();
                        let active = self.scope == f;
                        let (_, target) = ui
                            .row()
                            .w_fill()
                            .items_center()
                            .gap(4)
                            .px(4)
                            .rounded(8)
                            .when(active, |r| r.bg(t.secondary))
                            .when(!active, |r| r.hover(|s| s.bg(t.muted)))
                            .children_with_response(|ui| {
                                let clicked = ui.with_theme(
                                    cpui::Theme {
                                        muted: t.muted.alpha(0.),
                                        ..t
                                    },
                                    |ui| ui.button(category_name(&f)).ghost().small().clicked(),
                                );
                                if clicked {
                                    self.scope = f.clone();
                                    self.form = None;
                                    self.problem = None;
                                }
                                ui.spacer();
                                ui.text(count.to_string()).text_size(12).muted();
                            });
                        if !locked
                            && f != Filter::All
                            && let Some(Drag(from)) = ui.drop_target::<Drag>(&target).drop()
                        {
                            let category = match &f {
                                Filter::Group(g) => g.clone(),
                                _ => String::new(),
                            };
                            dropped = Some((from, category));
                        }
                    }
                });
            });
            if let Some((id, category)) = dropped {
                let label = p.collection.labels.get(&id).cloned().unwrap_or_default();
                self.problem = p.label_favorite(&id, &label.name, &category).err();
            }
            if let Filter::Group(name) = &self.scope {
                ui.row().w_fill().gap(4).children(|ui| {
                    for (button, by) in [(tr("上移"), -1), (tr("下移"), 1)] {
                        if ui
                            .button(button)
                            .outline()
                            .small()
                            .w_fill()
                            .disabled(locked)
                            .clicked()
                        {
                            p.collection.move_group(name, by);
                        }
                    }
                });
                if ui
                    .button(tr("重命名"))
                    .outline()
                    .small()
                    .w_fill()
                    .disabled(locked)
                    .clicked()
                {
                    self.form = Some(Form::Name(Some(name.clone()), name.clone()));
                    self.problem = None;
                }
                if ui
                    .button(tr("删除分类"))
                    .outline()
                    .small()
                    .w_fill()
                    .disabled(locked)
                    .clicked()
                {
                    self.form = Some(Form::Delete(name.clone()));
                    self.problem = None;
                }
            }
        });
    }

    fn list(&mut self, ui: &mut Ui<'_>, p: &mut Preferences, s: &Status<'_>) {
        let t = ui.theme();
        let narrow = ui.window_size().0 < 962.;
        ui.column().fill().p(12).gap(10).children(|ui| {
            if self.form.is_some() {
                self.form_row(ui, p, s.read_only);
            }
            ui.text_input(&mut self.query)
                .w_fill()
                .icon(Icon::Search)
                .clearable()
                .placeholder(tr("筛选收藏名称或目标路径…"))
                .aria_label(tr("筛选收藏"))
                .max_length(128);
            let term = self.query.trim().to_lowercase();
            let visible = p
                .favorites
                .iter()
                .filter(|id| self.scope.includes(&p.collection, id))
                .filter(|id| {
                    if term.is_empty() {
                        return true;
                    }
                    let title = caption(s, id).unwrap_or(id);
                    title.to_lowercase().contains(&term)
                        || p.collection
                            .display(id, title)
                            .to_lowercase()
                            .contains(&term)
                        || location(s, id).is_some_and(|path| path.to_lowercase().contains(&term))
                })
                .cloned()
                .collect::<Vec<_>>();
            ui.text(language::favorites_total(
                category_name(&self.scope),
                visible.len(),
            ))
            .text_size(12)
            .muted();
            let mut movement = None;
            let mut remove = None;
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().gap(8).children(|ui| {
                    if visible.is_empty() {
                        ui.text(tr("当前没有匹配的收藏。在搜索结果中按 Ctrl+D 添加。"))
                            .w_fill()
                            .line_clamp(3)
                            .muted();
                    }
                    for (i, id) in visible.iter().enumerate() {
                        ui.key(id, |ui| {
                            let original = caption(s, id);
                            let available = original.is_some();
                            let name = p.collection.display(id, original.unwrap_or(id));
                            let category = p.collection.category(id);
                            let sub = if available {
                                format!(
                                    "{} · {}",
                                    language::favorite_category(category),
                                    location(s, id)
                                        .as_deref()
                                        .unwrap_or_else(|| original.unwrap_or(id))
                                )
                            } else if s.scanning {
                                tr("正在核对来源…").into()
                            } else {
                                tr("目标不可用或来源未启用").into()
                            };
                            let mut actions = |ui: &mut Ui<'_>| {
                                for (title, to) in
                                    [(tr("上移"), i.checked_sub(1)), (tr("下移"), Some(i + 1))]
                                {
                                    let other = to.and_then(|v| visible.get(v));
                                    if ui
                                        .button(title)
                                        .outline()
                                        .small()
                                        .disabled(s.read_only || other.is_none())
                                        .clicked()
                                        && let Some(dest) = other
                                    {
                                        movement = Some((id.clone(), dest.clone()));
                                    }
                                }
                                if !available
                                    && ui
                                        .button(tr("修复"))
                                        .outline()
                                        .small()
                                        .disabled(s.read_only || s.scanning)
                                        .clicked()
                                {
                                    self.edit = Some(Edit::new(id.clone(), p, true));
                                }
                                if ui
                                    .button(tr("编辑"))
                                    .outline()
                                    .small()
                                    .disabled(s.read_only)
                                    .clicked()
                                {
                                    self.edit = Some(Edit::new(id.clone(), p, false));
                                }
                                if ui
                                    .button(tr("取消收藏"))
                                    .outline()
                                    .small()
                                    .disabled(s.read_only)
                                    .clicked()
                                {
                                    remove = Some(id.clone());
                                }
                            };
                            let (_, response) = ui
                                .column()
                                .w_fill()
                                .bg(t.surface)
                                .rounded(10)
                                .border(1, if available { t.border } else { t.danger })
                                .p(8)
                                .gap(6)
                                .children_with_response(|ui| {
                                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                                        let grip = ui
                                            .button("⠿")
                                            .ghost()
                                            .small()
                                            .aria_label(tr("拖动排序"))
                                            .disabled(s.read_only)
                                            .response();
                                        if !s.read_only
                                            && ui.drag_source(&grip, || Drag(id.clone()))
                                        {
                                            ui.drag_preview(|ui| {
                                                ui.text(name).font_semibold();
                                            });
                                        }
                                        crate::launcher::favorite_icon(
                                            ui,
                                            (s.favorite_target)(id),
                                            28,
                                        );
                                        ui.column().w_fill().gap(3).children(|ui| {
                                            ui.text(name)
                                                .w_fill()
                                                .truncate()
                                                .font_semibold()
                                                .text_size(14);
                                            ui.text(&sub)
                                                .w_fill()
                                                .truncate()
                                                .text_size(12)
                                                .text_color(if available {
                                                    t.muted_foreground
                                                } else {
                                                    t.danger
                                                });
                                        });
                                        if !narrow {
                                            actions(ui);
                                        }
                                    });
                                    if narrow {
                                        ui.row().w_fill().gap(6).children(&mut actions);
                                    }
                                });
                            if !s.read_only
                                && let Some(Drag(from)) = ui.drop_target::<Drag>(&response).drop()
                            {
                                movement = Some((from, id.clone()));
                            }
                        });
                    }
                });
            });
            if let Some(id) = remove {
                p.toggle_favorite(&id);
            }
            if let Some((from, to)) = movement {
                p.move_favorite(&from, &to, &self.scope);
            }
            ui.text(tr("拖动手柄排序或放到左侧分类。取消收藏只移除入口。"))
                .w_fill()
                .muted()
                .text_size(12);
        });
    }

    fn form_row(&mut self, ui: &mut Ui<'_>, p: &mut Preferences, locked: bool) {
        let mut close = false;
        if let Some(form) = &mut self.form {
            ui.column().w_fill().gap(8).children(|ui| match form {
                Form::Name(old, value) => {
                    ui.text_input(value)
                        .w_fill()
                        .aria_label(tr("分类名称"))
                        .placeholder(tr("输入分类名称"))
                        .max_length(24)
                        .autofocus()
                        .disabled(locked);
                    ui.row().gap(8).children(|ui| {
                        if ui
                            .button(if old.is_some() {
                                tr("保存分类")
                            } else {
                                tr("创建分类")
                            })
                            .primary()
                            .disabled(locked)
                            .clicked()
                        {
                            match p.collection.set_group(old.as_deref(), value) {
                                Ok(name) => {
                                    self.scope = Filter::Group(name);
                                    close = true;
                                }
                                Err(e) => self.problem = Some(e),
                            }
                        }
                        if ui.button(tr("取消")).outline().clicked() {
                            close = true;
                        }
                    });
                }
                Form::Delete(name) => {
                    ui.text(language::remove_category(language::favorite_category(name)))
                        .w_fill()
                        .line_clamp(2);
                    ui.row().gap(8).children(|ui| {
                        if ui
                            .button(tr("确认删除分类"))
                            .outline()
                            .disabled(locked)
                            .clicked()
                        {
                            p.collection.delete_group(name);
                            self.scope = Filter::Unsorted;
                            close = true;
                        }
                        if ui.button(tr("取消")).outline().clicked() {
                            close = true;
                        }
                    });
                }
            });
        }
        if close {
            self.form = None;
            self.problem = None;
        }
    }
}

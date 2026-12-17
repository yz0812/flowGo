use super::*;
use flowgo_core::favorites::Filter;

struct Drag(String);

fn group_name(filter: &Filter) -> &str {
    match filter {
        Filter::All => tr("全部"),
        Filter::Unsorted => tr("默认"),
        Filter::Group(name) => language::favorite_category(name),
    }
}

pub(super) fn dragging(ui: &Ui<'_>) -> bool {
    ui.drag_payload::<Drag>().is_some()
}

pub(super) fn tile_drag(
    ui: &mut Ui<'_>,
    r: &Response,
    item: &Target,
    blocked: bool,
) -> Option<Intent> {
    if blocked {
        return None;
    }
    if ui.drag_source(r, || Drag(item.id.clone())) {
        ui.drag_preview(|ui| {
            ui.text(&item.title).font_semibold();
        });
    }
    let Drag(from) = ui.drop_target::<Drag>(r).drop()?;
    (from != item.id).then(|| Intent::MoveFavorite(from, item.id.clone()))
}

impl Launcher {
    pub fn set_category(&mut self, filter: Filter) {
        self.category = filter;
        self.selected = 0;
        self.page = 0;
        self.first_row = 0;
        self.user_selected = false;
        self.focus = true;
        self.close_menu();
    }
}

pub(super) fn header(
    ui: &mut Ui<'_>,
    view: &mut Launcher,
    p: &Preferences,
    blocked: bool,
) -> Option<Intent> {
    let t = ui.theme();
    let tiles = view.results.tiles;
    let pages = tiles.div_ceil(p.layout.columns.clamp(4, 7));
    let mut intent = None;
    ui.row()
        .w_fill()
        .h(28)
        .gap(4)
        .items_center()
        .children(|ui| {
            heading(ui, tr("固定收藏"));
            let compact = ui.window_size().0 < crate::WIDTH as f32
                || pages > 1
                || p.collection.groups.len() > 3
                || p.collection
                    .groups
                    .iter()
                    .map(|s| s.chars().count())
                    .sum::<usize>()
                    > 8;
            let has_groups = !p.collection.groups.is_empty();
            if has_groups && compact {
                let mut current = view.category.clone();
                let options = p
                    .collection
                    .filters()
                    .map(|v| {
                        let title = group_name(&v).to_owned();
                        (v, title)
                    })
                    .collect::<Vec<_>>();
                if ui
                    .select(&mut current, &options)
                    .small()
                    .w(110)
                    .aria_label(tr("首页收藏分类"))
                    .disabled(blocked)
                    .changed()
                {
                    intent = Some(Intent::Category(current));
                }
            } else if has_groups {
                let scopes = std::iter::once(Filter::All)
                    .chain(p.collection.groups.iter().cloned().map(Filter::Group))
                    .chain([Filter::Unsorted]);
                for f in scopes {
                    let title = group_name(&f);
                    let (_, r) = ui
                        .row()
                        .h(26)
                        .px(3)
                        .rounded(7)
                        .items_center()
                        .when(view.category == f, |c| c.bg(t.secondary))
                        .when(view.category != f, |c| c.hover(|s| s.bg(t.muted)))
                        .children_with_response(|ui| {
                            let clicked = ui.with_theme(
                                cpui::Theme {
                                    muted: t.muted.alpha(0.),
                                    ..t
                                },
                                |ui| ui.button(title).ghost().small().disabled(blocked).clicked(),
                            );
                            if clicked {
                                intent = Some(Intent::Category(f.clone()));
                            }
                        });
                    if !blocked
                        && f != Filter::All
                        && let Some(Drag(id)) = ui.drop_target::<Drag>(&r).drop()
                    {
                        let group = if let Filter::Group(g) = f {
                            g
                        } else {
                            String::new()
                        };
                        intent = Some(Intent::AssignFavorite(id, group));
                    }
                }
            }
            ui.spacer();
            if pages > 1 {
                let prev = ui
                    .button(tr("上一页"))
                    .icon(Icon::ChevronLeft)
                    .icon_only()
                    .small()
                    .ghost()
                    .aria_label(tr("上一页"))
                    .tooltip(tr("上一页"))
                    .disabled(blocked || view.page == 0)
                    .clicked();
                ui.text(format!("{}/{}", view.page + 1, pages))
                    .muted()
                    .text_size(12);
                let next = ui
                    .button(tr("下一页"))
                    .icon(Icon::ChevronRight)
                    .icon_only()
                    .small()
                    .ghost()
                    .aria_label(tr("下一页"))
                    .tooltip(tr("下一页"))
                    .disabled(blocked || view.page + 1 >= pages)
                    .clicked();
                if prev || next {
                    view.page = if prev {
                        view.page.saturating_sub(1)
                    } else {
                        (view.page + 1).min(pages - 1)
                    };
                    view.selected = view.page * p.layout.columns.clamp(4, 7);
                    view.focus = true;
                }
            } else if tiles > 1 && ui.window_size().0 >= crate::WIDTH as f32 {
                for (name, to) in [
                    (tr("前移"), view.selected.checked_sub(1)),
                    (tr("后移"), Some(view.selected + 1)),
                ] {
                    let dest = to.filter(|i| *i < tiles && view.selected < tiles);
                    if ui
                        .button(name)
                        .small()
                        .ghost()
                        .disabled(blocked || dest.is_none())
                        .clicked()
                        && let Some(i) = dest
                    {
                        intent = Some(Intent::MoveFavorite(
                            view.results.items[view.selected].id.clone(),
                            view.results.items[i].id.clone(),
                        ));
                    }
                }
            }
            if ui
                .button(tr("管理"))
                .icon(Icon::Edit)
                .icon_only()
                .small()
                .ghost()
                .aria_label(tr("管理"))
                .tooltip(tr("管理收藏和分类，支持拖动排序"))
                .disabled(blocked)
                .clicked()
            {
                intent = Some(Intent::ManageFavorites);
            }
        });
    intent
}

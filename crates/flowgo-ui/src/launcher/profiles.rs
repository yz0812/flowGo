//! Second level of the action menu. Display only aliases and argument counts.
use super::{Icon, Intent, Keys, Menu, Place, Preferences, Target, Ui, parts::keycap};
use crate::language::{self, tr};

pub(super) fn choose(
    ui: &mut Ui<'_>,
    menu: &mut Menu,
    item: &Target,
    index: usize,
    p: &Preferences,
    keys: &Keys,
) -> Option<Intent> {
    if !item.configurable {
        menu.profiles = None;
        menu.focus = true;
        return None;
    }
    let owner = p
        .launch_profiles
        .get(&item.id)
        .map_or(item.id.as_str(), |v| v.application.as_str());
    let mut entries = p.profiles_for(owner).collect::<Vec<_>>();
    entries.sort_by_key(|(id, v)| (!p.favorite(id), &v.name));
    let mut cursor = menu.profiles?.min(entries.len());
    if keys.down {
        cursor = (cursor + 1).min(entries.len());
    }
    if keys.up {
        cursor = cursor.saturating_sub(1);
    }
    menu.profiles = Some(cursor);
    if keys.manage || (keys.enter && cursor == entries.len()) {
        return Some(Intent::ManageProfiles(index, None));
    }
    if keys.enter
        && let Some((id, _)) = entries.get(cursor)
    {
        return Some(Intent::LaunchProfile((*id).into()));
    }
    let mut output = None;
    let t = ui.theme();
    let (w, h) = ui.window_size();
    let rows = entries.len().clamp(1, 4);
    let height = 94. + rows as f32 * 50.;
    let y = (h - height - 50.).max(0.);
    ui.overlay(Place::At((w - 296.).max(0.), y))
        .w(280)
        .rounded(12)
        .bg(t.surface)
        .border(1, t.border)
        .shadow_lg()
        .p(5)
        .children(|ui| {
            ui.row().w_fill().h(34).items_center().px(4).children(|ui| {
                if ui.button(tr("‹  返回操作菜单")).ghost().small().clicked() {
                    menu.profiles = None;
                    menu.focus = true;
                }
                ui.spacer();
                ui.row()
                    .rounded(5)
                    .bg(t.secondary)
                    .px(6)
                    .py(3)
                    .children(|ui| {
                        ui.text(tr("启动配置"))
                            .text_size(12)
                            .font_semibold()
                            .text_color(crate::accent_text(t));
                    });
            });
            ui.row().w_fill().h(1).bg(t.border).children(|_| {});
            ui.column().w_fill().h(rows as i32 * 50).children(|ui| {
                if entries.is_empty() {
                    ui.row()
                        .px(10)
                        .w_fill()
                        .h(50)
                        .items_center()
                        .children(|ui| {
                            ui.text(tr("还没有启动配置，可在下方新建。"))
                                .muted()
                                .text_size(12);
                        });
                    return;
                }
                let list = ui
                    .list(entries.len())
                    .fill()
                    .row_height(50)
                    .row_key(|i| entries[i].0)
                    .show(|ui, i| {
                        let (id, v) = entries[i];
                        let active = cursor == i;
                        let aliases = p.aliases_for(id).collect::<Vec<_>>().join("、");
                        let hint = if aliases.is_empty() {
                            language::args(v.arguments.len())
                        } else {
                            language::profile_args(&aliases, v.arguments.len())
                        };
                        let (_, r) = ui
                            .row()
                            .w_fill()
                            .h(49)
                            .px(10)
                            .gap(6)
                            .items_center()
                            .rounded(8)
                            .when(active, |c| c.bg(t.secondary).border(1, t.border))
                            .when(!active, |c| c.hover(|s| s.bg(t.muted)))
                            .children_with_response(|ui| {
                                ui.column().w_fill().gap(3).children(|ui| {
                                    ui.text(&v.name)
                                        .font_semibold()
                                        .text_size(13)
                                        .w_fill()
                                        .truncate()
                                        .tooltip(&v.name);
                                    ui.text(&hint)
                                        .text_size(12)
                                        .muted()
                                        .w_fill()
                                        .truncate()
                                        .tooltip(&hint);
                                });
                                if active {
                                    keycap(ui, "Enter");
                                }
                            });
                        if r.clicked() {
                            output = Some(Intent::LaunchProfile(id.into()));
                        }
                    });
                if cursor < entries.len() && (keys.up || keys.down) {
                    ui.scroll_to_row(&list, cursor);
                }
            });
            ui.row().w_fill().h(1).bg(t.border).children(|_| {});
            let (_, r) = ui
                .row()
                .w_fill()
                .h(40)
                .px(10)
                .items_center()
                .gap(6)
                .rounded(7)
                .when(cursor == entries.len(), |c| c.bg(t.secondary))
                .hover(|s| s.bg(t.muted))
                .children_with_response(|ui| {
                    ui.icon(Icon::Edit).size(15);
                    ui.text(tr("管理启动配置")).text_size(13).font_medium();
                    ui.spacer();
                    keycap(ui, "Ctrl+M");
                });
            if r.clicked() {
                output = Some(Intent::ManageProfiles(index, None));
            }
        });
    output
}

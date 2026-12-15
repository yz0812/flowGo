use super::*;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(in crate::desktop::studio) enum Binding {
    Favorite(String),
    Custom(String),
    Workspace(String),
    Snippet(String),
}
impl Binding {
    pub(super) fn title(&self, d: &Desktop) -> String {
        let (group, name) = match self {
            Self::Favorite(id) => (
                l("收藏", "Favorite"),
                d.catalog
                    .get(id)
                    .map_or(l("目标不可用", "Unavailable"), |v| v.title.as_str()),
            ),
            Self::Custom(name) => (l("动作", "Action"), name.as_str()),
            Self::Workspace(name) => (l("工作空间", "Workspace"), name.as_str()),
            Self::Snippet(name) => (l("片段", "Snippet"), name.as_str()),
        };
        format!("{group} · {name}")
    }
    pub(super) fn open(&self, d: &mut Desktop, app: &mut AppControl<'_>) {
        match self {
            Self::Favorite(id) if d.prefs.favorite(id) => {
                d.open_studio(app, Page::Custom, vec![]);
                d.studio.bound_favorite = Some(id.clone());
            }
            Self::Custom(name) if d.studio.data.actions.contains_key(name) => {
                let allowed = |p: &Path| d.prefs.clipboard.accepts_owner(p);
                if d.studio.data.actions[name].needs_chord() {
                    let target = windows::tasks::ChordTarget::remember(allowed);
                    d.open_studio(app, Page::Custom, vec![]);
                    d.studio.select_action(name);
                    if target.is_none() {
                        d.studio.notice = l(
                            "无法核实原应用和焦点控件，已禁用发送。",
                            "Cannot verify the app or focused control. Sending is disabled.",
                        )
                        .into();
                    }
                    d.studio.chord_target = target;
                    return;
                }
                let target = windows::tasks::PasteTarget::remember(allowed);
                let value = d
                    .studio
                    .data
                    .read_selection
                    .then(|| windows::tasks::selected_text(allowed))
                    .flatten()
                    .filter(|v| flowgo_core::clipboard::safe_text(v));
                d.open_studio(app, Page::Custom, vec![]);
                d.studio.select_action(name);
                d.studio.paste = target;
                d.studio.input = value.unwrap_or_default();
            }
            Self::Workspace(name) if d.studio.data.flows.contains_key(name) => {
                d.open_studio(app, Page::Flow, vec![]);
                d.studio.name = name.clone();
                d.studio.steps = d.studio.data.flows[name].clone();
            }
            Self::Snippet(name) if d.studio.data.snippets.contains_key(name) => {
                let target =
                    windows::tasks::PasteTarget::remember(|p| d.prefs.clipboard.accepts_owner(p));
                d.open_studio(app, Page::Model, vec![]);
                d.studio.input = d.studio.data.snippets[name].clone();
                d.studio.paste = target;
            }
            _ => {
                d.open_studio(app, Page::Panel, vec![]);
                d.studio.notice = l(
                    "绑定目标已失效，请重新绑定。",
                    "Binding no longer available. Choose a new target.",
                )
                .into();
            }
        }
    }
}

impl Data {
    pub(in crate::desktop::studio) fn prune_bindings(&mut self) {
        self.bindings.retain(|id, binding| {
            let valid = *id >= 9
                && match binding {
                    Binding::Custom(k) => self.actions.contains_key(k),
                    Binding::Workspace(k) => self.flows.contains_key(k),
                    Binding::Snippet(k) => self.snippets.contains_key(k),
                    Binding::Favorite(_) => true,
                };
            if !valid && *id >= 9 {
                for slot in self
                    .gestures
                    .iter_mut()
                    .chain(self.region_targets.values_mut().flatten())
                {
                    if *slot == *id {
                        *slot = 0;
                    }
                }
            }
            valid
        });
    }
}
#[test]
fn deleting_a_bound_item_clears_every_reference() {
    let mut data = Data::default();
    data.bindings.insert(10, Binding::Snippet("draft".into()));
    data.gestures[1] = 10;
    data.region_targets.insert("monitor".into(), [10; 8]);
    data.prune_bindings();
    assert!(data.bindings.is_empty());
    assert_eq!(data.gestures[1], 0);
    assert_eq!(data.region_targets["monitor"], [0; 8]);
}
pub(super) fn choose(
    ui: &mut Ui<'_>,
    d: &Desktop,
    data: &Data,
    filter: &mut String,
    bindings: &mut BTreeMap<u8, Binding>,
) -> R<()> {
    hint(
        ui,
        l(
            "先搜索并添加目标，再在手势或边角中切换绑定。执行前仍需核对。",
            "Find and add a target, then cycle the gesture or zone to it. Review before running.",
        ),
    );
    field(ui, l("查找绑定目标", "Find a target"), filter);
    if !filter.trim().is_empty() {
        let needle = filter.trim().to_lowercase();
        let choices = d
            .prefs
            .favorites
            .iter()
            .cloned()
            .map(Binding::Favorite)
            .chain(data.actions.keys().cloned().map(Binding::Custom))
            .chain(data.flows.keys().cloned().map(Binding::Workspace))
            .chain(data.snippets.keys().cloned().map(Binding::Snippet));
        let mut shown = 0;
        for choice in choices {
            let label = choice.title(d);
            if !label.to_lowercase().contains(&needle) || bindings.values().any(|b| b == &choice) {
                continue;
            }
            if ui.button(format!("＋ {label}")).outline().clicked() {
                let code = (9..=u8::MAX)
                    .find(|k| !bindings.contains_key(k))
                    .ok_or_else(bad)?;
                bindings.insert(code, choice);
                filter.clear();
                break;
            }
            shown += 1;
            if shown >= 12 {
                break;
            }
        }
    }
    Ok(())
}

pub(super) fn cycle(current: u8, bindings: &BTreeMap<u8, Binding>) -> u8 {
    if current < 8 {
        current + 1
    } else {
        bindings
            .keys()
            .copied()
            .find(|k| *k > current && *k >= 9)
            .unwrap_or(0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Categories,
    Favorites,
    Recent,
}
struct Drag(Section, String);

fn sort_rows(
    ui: &mut Ui<'_>,
    section: Section,
    rows: Vec<(String, String)>,
) -> Option<(usize, usize)> {
    let mut movement = None;
    for (index, (id, title)) in rows.iter().enumerate() {
        ui.row().w_fill().gap(6).items_center().children(|ui| {
            let button = ui
                .button(format!("≡  {title}"))
                .outline()
                .w_fill()
                .response();
            if ui.drag_source(&button, || Drag(section, id.clone())) {
                ui.drag_preview(|ui| {
                    ui.text(title).font_semibold();
                });
            }
            if let Some(Drag(group, source)) = ui.drop_target::<Drag>(&button).drop()
                && section == group
                && let Some(i) = rows.iter().position(|r| r.0 == source)
                && i != index
            {
                movement = Some((i, index))
            }
            if ui
                .button("↑")
                .aria_label(format!("{} {title}", l("上移", "Move up")))
                .disabled(index == 0)
                .clicked()
                && index > 0
            {
                movement = Some((index, index - 1))
            }
            if ui
                .button("↓")
                .aria_label(format!("{} {title}", l("下移", "Move down")))
                .disabled(index + 1 >= rows.len())
                .clicked()
                && index + 1 < rows.len()
            {
                movement = Some((index, index + 1))
            }
        });
    }
    movement
}
fn reorder<T>(items: &mut Vec<T>, from: usize, to: usize) {
    let value = items.remove(from);
    items.insert(to, value);
}
pub(super) fn home(ui: &mut Ui<'_>, d: &Desktop, p: &mut Preferences) {
    let name = |id: &String| {
        (
            id.clone(),
            d.catalog
                .get(id)
                .map(|t| t.title.clone())
                .unwrap_or_else(|| l("目标不可用", "Unavailable").into()),
        )
    };
    ui.text(l(
        "拖动分类、收藏和最近项目排序",
        "Drag categories, favorites and recent items to reorder",
    ))
    .font_semibold();
    if let Some((i, j)) = sort_rows(
        ui,
        Section::Categories,
        p.collection
            .groups
            .iter()
            .map(|g| (g.clone(), g.clone()))
            .collect(),
    ) {
        reorder(&mut p.collection.groups, i, j);
    }
    if let Some((i, j)) = sort_rows(
        ui,
        Section::Favorites,
        p.favorites.iter().map(name).collect(),
    ) {
        reorder(&mut p.favorites, i, j);
    }
    if !p.history.is_empty() {
        hint(
            ui,
            l(
                "手动移动最近项目会关闭按频率排序。新使用的项目仍会排在最前。",
                "Moving a recent item turns off frequency sorting. New uses still go first.",
            ),
        );
        if let Some((i, j)) = sort_rows(
            ui,
            Section::Recent,
            p.history.iter().take(10).map(|h| name(&h.id)).collect(),
        ) {
            reorder(&mut p.history, i, j);
            p.layout.frequent = false;
        }
    }
}

#[test]
fn unused_slots_do_not_shift_live_bindings() {
    let mut entries = BTreeMap::from([
        (9, Binding::Custom("A".into())),
        (12, Binding::Snippet("B".into())),
    ]);
    assert_eq!(cycle(8, &entries), 9);
    entries.remove(&9);
    assert_eq!(cycle(8, &entries), 12);
    assert_eq!(cycle(12, &entries), 0);
    let mut rows = vec![1, 2, 3];
    reorder(&mut rows, 2, 0);
    assert_eq!(rows, [3, 1, 2]);
}

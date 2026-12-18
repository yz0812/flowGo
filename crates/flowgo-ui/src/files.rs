//! Independent file window. All actions return to the coordinator for a fresh scope check.
use crate::browse::{self, Navigation};
use crate::language::{self, tr};
use chrono::{DateTime, Local};
use cpui::{IconName as Icon, Key, SortDirection, TableColumn, Ui};
use flowgo_actions::batch::Operation;
use flowgo_core::Preferences;
use flowgo_files::{
    FileView, Phase,
    query::{Category, Error, Hit, Page, Request, Sort},
};
use std::{path::PathBuf, time::SystemTime};
mod content;
mod panel;
mod view;
pub use view::ViewPreferences;

#[derive(Debug, PartialEq, Eq)]
pub enum Intent {
    Shell,
    Tab(usize),
    CloseTab,
    ReadText(bool),
    Query,
    Navigate(Navigation),
    Batch(Operation),
    Settings,
    Open(usize),
    Locate(usize),
    Copy(usize),
    Save(Request),
}

#[derive(Default)]
pub struct TabState {
    key: u64,
    request: Request,
    origin: Option<(Request, Option<PathBuf>)>,
    parents: Vec<Request>,
    widths: [Vec<f32>; 2],
    selected: Option<PathBuf>,
    picked: Vec<Hit>,
}
pub struct Browser {
    pub tabs: Vec<TabState>,
    tab_key: u64,
    next_key: u64,
    restore: Vec<Hit>,
    pub tab: usize,
    content: content::Session,
    pub request: Request,
    pub origin: Option<(Request, Option<PathBuf>)>,
    pub parents: Vec<Request>,
    pub result: Option<Result<Page, Error>>,
    pub selected: Option<usize>,
    pub notice: Option<String>,
    pub preview: crate::preview::Pane,
    pub batch: crate::batch::Selection,
    widths: [Vec<f32>; 2],
    pub view: ViewPreferences,
    wanted: Option<PathBuf>,
    focus: bool,
    composing: bool,
}
impl Default for Browser {
    fn default() -> Self {
        Self {
            tabs: vec![],
            tab_key: 0,
            next_key: 1,
            restore: vec![],
            tab: 0,
            content: Default::default(),
            request: Default::default(),
            origin: None,
            parents: vec![],
            result: None,
            selected: None,
            notice: None,
            preview: Default::default(),
            batch: Default::default(),
            widths: Default::default(),
            view: Default::default(),
            wanted: None,
            focus: true,
            composing: false,
        }
    }
}

pub(crate) fn stamp(time: Option<SystemTime>) -> String {
    time.map(|t| {
        DateTime::<Local>::from(t)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    })
    .unwrap_or_else(|| "—".into())
}

fn size(hit: &Hit) -> String {
    if hit.entry.directory {
        return "—".into();
    }
    bytes(hit.entry.size)
}
pub(crate) fn bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1048576.)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.)
    } else {
        format!("{bytes} B")
    }
}

fn high_contrast_cell(ui: &mut Ui<'_>, selected: bool, draw: impl FnOnce(&mut Ui<'_>)) {
    let t = crate::contrast::selected(ui.theme(), selected);
    ui.row()
        .fill()
        .items_center()
        .when(selected, |r| r.bg(t.secondary))
        .when(!selected, |r| {
            r.hover(|style| style.border(1, t.foreground))
        })
        .children(|ui| ui.with_theme(t, draw));
}

fn side(ui: &mut Ui<'_>, label: &str, active: bool) -> bool {
    let t = crate::contrast::selected(ui.theme(), active);
    let (_, r) = ui
        .row()
        .w_fill()
        .h(30)
        .rounded(8)
        .items_center()
        .px(9)
        .when(active, |c| c.bg(t.secondary))
        .when(!active, |c| c.hover(|s| s.bg(t.muted)))
        .when(!active && crate::contrast::active(t), |c| {
            c.hover(|s| s.border(1, t.border))
        })
        .children_with_response(|ui| {
            ui.text(label)
                .w_fill()
                .truncate()
                .text_size(13)
                .tooltip(label)
                .text_color(if active {
                    crate::accent_text(t)
                } else {
                    t.foreground
                });
        });
    r.clicked()
}
fn heading(ui: &mut Ui<'_>, label: &str) {
    ui.row().pt(10).pb(4).px(8).children(|ui| {
        ui.text(label).font_semibold().muted().text_size(12);
    });
}
fn split(ui: &mut Ui<'_>) {
    let t = ui.theme();
    ui.column().w(1).h_fill().bg(t.border).children(|_| {});
}
const SORTS: [Sort; 5] = [
    Sort::Name,
    Sort::Path,
    Sort::Size,
    Sort::Modified,
    Sort::Created,
];

impl Browser {
    pub fn begin(&mut self, mut request: Request, wanted: Option<PathBuf>) {
        self.origin = None;
        self.parents.clear();
        request.limit = 250;
        request.offset -= request.offset % request.limit;
        self.request = request;
        self.wanted = wanted;
        self.focus = true;
        self.batch = Default::default();
        self.preview.open = self.view.preview;
        self.invalidate();
    }
    pub fn change_tab(&mut self, index: Option<usize>) {
        if self.tabs.is_empty() {
            self.tabs.push(TabState::default())
        }
        let selected = self
            .selected
            .and_then(|i| self.hit(i))
            .map(|h| h.path.clone())
            .or_else(|| self.wanted.clone());
        let picked = if self.result.is_some() {
            self.batch
                .rows
                .iter()
                .filter_map(|i| self.hit(*i).cloned())
                .collect()
        } else {
            std::mem::take(&mut self.restore)
        };
        self.tabs[self.tab] = TabState {
            key: self.tab_key,
            request: self.request.clone(),
            origin: self.origin.take(),
            parents: std::mem::take(&mut self.parents),
            widths: std::mem::take(&mut self.widths),
            selected,
            picked,
        };
        if let Some(i) = index {
            if i == self.tabs.len() && i < 8 {
                self.tabs.push(TabState {
                    key: self.next_key,
                    request: self.view.request(),
                    ..Default::default()
                });
                self.next_key = self.next_key.wrapping_add(1);
            }
            self.tab = i.min(self.tabs.len() - 1)
        } else if self.tabs.len() > 1 {
            self.tabs.remove(self.tab);
            self.tab = self.tab.min(self.tabs.len() - 1)
        }
        let state = std::mem::take(&mut self.tabs[self.tab]);
        self.begin(state.request, state.selected);
        self.tab_key = state.key;
        self.origin = state.origin;
        self.parents = state.parents;
        self.widths = state.widths;
        self.restore = state.picked;
    }
    pub fn invalidate(&mut self) {
        self.batch.clear();
        self.restore.clear();
        self.content.clear();
        self.preview.clear();
        self.result = None;
        self.selected = None;
        self.notice = None;
    }
    pub fn accept(&mut self, result: Result<Page, Error>) {
        self.batch.clear();
        self.preview.clear();
        let prior = self.wanted.take().or_else(|| {
            self.selected
                .and_then(|i| self.hit(i))
                .map(|h| h.path.clone())
        });
        self.selected = result
            .as_ref()
            .ok()
            .filter(|p| !p.items.is_empty())
            .map(|p| {
                prior
                    .and_then(|path| p.items.iter().position(|h| h.path == path))
                    .unwrap_or(0)
            });
        if let Ok(page) = &result
            && !self.restore.is_empty()
        {
            self.batch.rows.extend(
                page.items
                    .iter()
                    .enumerate()
                    .filter_map(|(i, h)| self.restore.contains(h).then_some(i)),
            );
            self.batch.anchor = self.batch.rows.first().copied();
        }
        self.restore.clear();
        self.result = Some(result);
    }
    pub fn hit(&self, index: usize) -> Option<&Hit> {
        self.result.as_ref()?.as_ref().ok()?.items.get(index)
    }
    pub fn show(
        &mut self,
        ui: &mut Ui<'_>,
        p: &Preferences,
        files: &FileView,
        paused: bool,
    ) -> Option<Intent> {
        let t = ui.theme();
        let width = ui.window_size().0;
        let mut event = None;
        let before = self.request.clone();
        let ime = !ui.input().preedit.is_empty();
        let gated = ime || self.composing || !ui.input().text.is_empty();
        self.composing = ime;
        if self.batch.plan.is_some() {
            self.batch.review(ui, gated, false);
            return None;
        }
        if !gated && ui.input().command && ui.take_key(Key::Tab) {
            return Some(Intent::Tab((self.tab + 1) % self.tabs.len().max(1)));
        }
        if p.files.enabled
            && !p.files.roots.is_empty()
            && flowgo_files::text::explicit(&self.request.input)
        {
            return self.show_content(ui, files, gated);
        }
        if !gated && ui.take_key(Key::Escape) {
            if self.preview.open {
                self.preview.toggle();
                self.view.preview = self.preview.open;
            } else if self.batch.active() {
                self.batch.escape();
            } else if self.request.folder.is_some() {
                return Some(Intent::Navigate(Navigation::Up));
            } else {
                ui.close_window();
                return None;
            }
        }
        if paused || !p.files.enabled {
            self.preview = Default::default();
        }
        if !gated
            && !paused
            && !self.batch.active()
            && self.selected.is_some()
            && crate::preview::pressed(ui, p)
        {
            self.preview.toggle();
            self.view.preview = self.preview.open;
        }
        let enabled = p.files.enabled && !p.files.roots.is_empty();
        let page = self.result.as_ref().and_then(|r| r.as_ref().ok());
        let total = page.map_or(0, |p| p.total);
        let mut activate_batch = false;
        if !gated
            && let Some(i) = self.selected
            && let Some(current_page) = page
        {
            if browse::enter_key(ui)
                && !self.batch.active()
                && self.hit(i).is_some_and(|hit| hit.entry.directory)
            {
                return Some(Intent::Navigate(Navigation::Enter(i)));
            }
            if ui.input().shift && !current_page.items.is_empty() {
                let extend_to = if ui.take_key(Key::Down) {
                    Some((i + 1).min(current_page.items.len() - 1))
                } else if ui.take_key(Key::Up) {
                    Some(i.saturating_sub(1))
                } else {
                    None
                };
                if let Some(next) = extend_to {
                    self.batch.extend(i, next);
                    self.selected = Some(next);
                }
            }
            if ui.shortcut_pressed(cpui::Shortcut::command('m')) {
                self.batch.toggle(i);
            }
            if self.batch.active() {
                if ui.shortcut_pressed(cpui::Shortcut::command('k')) {
                    self.batch.menu = !self.batch.menu;
                }
                if ui.take_key(Key::SelectAll) {
                    self.batch.rows = (0..current_page.items.len()).collect();
                }
                activate_batch = ui.take_key(Key::Enter);
                self.preview = Default::default();
            }
        }
        let pre = self.preview.open && width >= 970.;
        let inline = self.preview.open && !pre;
        let side_width = if width < 1120. { 244. } else { 300. };
        let left_width = if width < 1000. { 153. } else { 205. };
        let stage = if !p.files.enabled {
            tr("索引未启用")
        } else if !enabled {
            tr("未选择目录")
        } else if paused {
            tr("已暂停")
        } else if files
            .coverage
            .iter()
            .any(|c| matches!(c.phase, Phase::Offline | Phase::Failed))
        {
            tr("部分目录不可用")
        } else if files.coverage.len() != p.files.roots.len()
            || files.coverage.iter().any(|c| c.phase != Phase::Ready)
        {
            tr("正在索引")
        } else {
            tr("索引已就绪")
        };
        ui.column().fill().bg(t.background).children(|ui| {
            ui.row()
                .w_fill()
                .gap(5)
                .px(12)
                .h(40)
                .items_center()
                .children(|ui| {
                    for i in 0..self.tabs.len().max(1) {
                        let tab = ui.button((i + 1).to_string());
                        if (if i == self.tab {
                            tab.primary()
                        } else {
                            tab.outline()
                        })
                        .clicked()
                        {
                            event = Some(Intent::Tab(i))
                        }
                    }
                    if self.tabs.len() < 8 && ui.button("+").tooltip(tr("新建标签")).clicked() {
                        event = Some(Intent::Tab(self.tabs.len().max(1)))
                    }
                    if self.tabs.len() > 1 && ui.button("×").clicked() {
                        event = Some(Intent::CloseTab)
                    }
                    if self.selected.is_some() || self.batch.active() {
                        if ui.button(tr("系统菜单")).outline().clicked() {
                            event = Some(Intent::Shell)
                        }
                        let handle = ui
                            .button(tr("拖出复制"))
                            .outline()
                            .disabled(paused || !enabled)
                            .response();
                        ui.drag_out(&handle, || {
                            let ids: Vec<_> = if self.batch.active() {
                                self.batch.rows.iter().copied().collect()
                            } else {
                                self.selected.into_iter().collect()
                            };
                            let paths = ids
                                .into_iter()
                                .map(|i| {
                                    let h = page?.items.get(i)?;
                                    (!p.files.excludes(&h.path) && files.verify_hit(h).is_ok())
                                        .then(|| h.path.clone())
                                })
                                .collect::<Option<Vec<_>>>()
                                .unwrap_or_default();
                            cpui::DragOut::files(paths)
                        });
                    }
                });
            ui.column()
                .w_fill()
                .p(14)
                .gap(10)
                .bg(t.surface)
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(10).children(|ui| {
                        crate::logo(ui, 18, false);
                        ui.text(tr("flowGo 文件搜索")).font_semibold().text_size(14);
                        let input = ui
                            .text_input(&mut self.request.input)
                            .aria_label(if self.request.folder.is_some() {
                                tr("仅在当前目录筛选名称")
                            } else {
                                tr("搜索文件")
                            })
                            .icon(Icon::Search)
                            .placeholder(if self.request.folder.is_some() {
                                tr("仅在当前目录筛选名称")
                            } else {
                                tr("文件名、@目录别名 或 ext:rs;toml")
                            })
                            .w_fill()
                            .clearable()
                            .max_length(1024)
                            .autofocus()
                            .response();
                        if self.focus {
                            ui.focus(&input);
                            self.focus = false;
                        }
                        if ui
                            .button(tr("重新检索"))
                            .primary()
                            .disabled(!enabled)
                            .clicked()
                        {
                            event = Some(Intent::Query);
                        }
                        if ui
                            .button(if self.preview.open {
                                tr("隐藏预览")
                            } else {
                                tr("只读预览")
                            })
                            .outline()
                            .disabled(
                                paused
                                    || self.batch.active()
                                    || (!self.preview.open && self.selected.is_none()),
                            )
                            .tooltip(crate::preview::hotkey(p))
                            .clicked()
                        {
                            self.preview.toggle();
                            self.view.preview = self.preview.open;
                            ui.request_repaint();
                        }
                    });
                    ui.row().w_fill().items_center().gap(7).children(|ui| {
                        if width >= 950. {
                            for (title, value) in [
                                ("ext:rs;toml", "ext:rs;toml"),
                                ("ext:md;txt", "ext:md;txt"),
                                (tr("全部文件"), ""),
                            ] {
                                if ui.button(title).outline().small().clicked() {
                                    self.request.input = value.into();
                                    self.request.category = Category::All;
                                    self.view.category = Category::All;
                                }
                            }
                        }
                        let filters = (self.request.min_bytes, self.request.modified_days);
                        ui.select(
                            &mut self.request.min_bytes,
                            &[
                                (0, tr("大小 · 不限")),
                                (1024, "≥ 1 KB"),
                                (1048576, "≥ 1 MB"),
                                (104857600, "≥ 100 MB"),
                            ],
                        )
                        .w(144)
                        .aria_label(tr("文件大小"));
                        ui.select(
                            &mut self.request.modified_days,
                            &[
                                (0, tr("修改时间 · 全部")),
                                (1, tr("今天")),
                                (7, tr("近 7 天")),
                                (30, tr("近 30 天")),
                            ],
                        )
                        .w(168)
                        .aria_label(tr("修改时间"));
                        if filters.0 != self.request.min_bytes {
                            self.view.min_bytes = self.request.min_bytes;
                        }
                        if filters.1 != self.request.modified_days {
                            self.view.modified_days = self.request.modified_days;
                        }
                        ui.spacer();
                        let bookmark =
                            browse::toggle_key(&self.request, &p.files, &p.saved_searches);
                        let saved = p.saved_searches.contains(&bookmark);
                        if ui
                            .button(if saved {
                                tr("取消保存")
                            } else {
                                tr("保存搜索")
                            })
                            .outline()
                            .small()
                            .disabled(
                                p.private
                                    || (!saved
                                        && (!enabled
                                            || !self.request.has_conditions()
                                            || !matches!(self.result, Some(Ok(_))))),
                            )
                            .clicked()
                        {
                            event = Some(Intent::Save(bookmark));
                        }
                        if ui.button(tr("索引设置")).outline().small().clicked() {
                            event = Some(Intent::Settings);
                        }
                    });
                });
            if let Some(folder) = &self.request.folder {
                let root = p
                    .files
                    .roots
                    .iter()
                    .find(|r| self.request.root.as_ref() == Some(&r.identity));
                if let Some(nav) = browse::path(ui, root, folder, None) {
                    event = Some(Intent::Navigate(nav));
                }
            }
            ui.row().w_fill().h(1).bg(t.border).children(|_| {});
            ui.row().fill().children(|ui| {
                ui.column()
                    .w(left_width)
                    .h_fill()
                    .bg(t.muted)
                    .children(|ui| {
                        ui.scroll().fill().children(|ui| {
                            ui.column().w_fill().p(10).gap(3).children(|ui| {
                                heading(ui, tr("类别"));
                                for (kind, name) in [
                                    (Category::All, tr("全部类别")),
                                    (Category::Files, tr("文件")),
                                    (Category::Folders, tr("文件夹")),
                                    (Category::Code, tr("源码与配置")),
                                    (Category::Document, tr("文档")),
                                    (Category::Image, tr("图片")),
                                    (Category::Archive, tr("压缩包")),
                                    (Category::Program, tr("程序")),
                                    (Category::Video, tr("视频")),
                                    (Category::Audio, tr("音频")),
                                ] {
                                    if side(ui, name, self.request.category == kind) {
                                        self.request.category = kind;
                                        self.view.category = kind;
                                    }
                                }
                                heading(ui, tr("目录"));
                                if side(ui, tr("全部目录"), self.request.root.is_none()) {
                                    self.request.root = None;
                                    self.request.folder = None;
                                    self.origin = None;
                                    self.parents.clear();
                                }
                                for root in &p.files.roots {
                                    if side(
                                        ui,
                                        &format!("@{}", root.alias),
                                        self.request.root.as_ref() == Some(&root.identity),
                                    ) {
                                        self.request.root = Some(root.identity.clone());
                                        self.request.folder = None;
                                        self.origin = None;
                                        self.parents.clear();
                                    }
                                }
                                if !p.private {
                                    heading(ui, tr("已保存的搜索"));
                                    if p.saved_searches.is_empty() {
                                        ui.text(tr("还没有保存的条件")).text_size(12).muted();
                                    }
                                    let current = browse::toggle_key(
                                        &self.request,
                                        &p.files,
                                        &p.saved_searches,
                                    );
                                    for saved in &p.saved_searches {
                                        if side(
                                            ui,
                                            &browse::label(saved, &p.files),
                                            &current == saved,
                                        ) {
                                            self.origin = None;
                                            self.parents.clear();
                                            self.request = browse::bookmark(saved, &p.files);
                                        }
                                    }
                                }
                            });
                        });
                    });
                split(ui);

                ui.column().fill().children(|ui| {
                    ui.column().fill().children(|ui| {
                        if let Some(page) = page.filter(|p| !p.items.is_empty() && enabled) {
                            let mut sort = Some(cpui::Sort {
                                column: 1 + SORTS
                                    .iter()
                                    .position(|s| *s == self.request.sort)
                                    .unwrap_or(0),
                                direction: if self.request.reverse {
                                    SortDirection::Descending
                                } else {
                                    SortDirection::Ascending
                                },
                            });
                            let compact = width < 1160. && pre || width < 890.;
                            let mut columns = vec![
                                TableColumn::new("").w(36),
                                TableColumn::new(tr("名称"))
                                    .w(if compact { 112 } else { 146 })
                                    .sortable()
                                    .resizable(),
                                TableColumn::new(tr("路径")).w_fill().sortable().resizable(),
                                TableColumn::new(tr("大小")).w(78).sortable().resizable(),
                                TableColumn::new(tr("修改时间"))
                                    .w(124)
                                    .sortable()
                                    .resizable(),
                            ];
                            if !compact {
                                columns.push(
                                    TableColumn::new(tr("创建时间"))
                                        .w(118)
                                        .sortable()
                                        .resizable(),
                                );
                            }
                            let widths = &mut self.widths[usize::from(compact)];
                            let defaults: &mut [f32] = if compact {
                                &mut self.view.compact
                            } else {
                                &mut self.view.full
                            };
                            if widths.is_empty() {
                                widths.extend_from_slice(defaults);
                            }
                            // Switching tabs must not replace the last manually resized layout.
                            let mut previous_widths = [-1.; 6];
                            previous_widths[..widths.len()].copy_from_slice(widths);
                            let mut picked = self.batch.rows.clone();
                            if picked.is_empty() && !ui.input().command && !ui.input().shift {
                                picked.extend(self.selected);
                            }
                            let mut checkbox = None;
                            let previous = self.selected;
                            let single = self.batch.rows.is_empty() && picked.len() == 1;
                            let high = crate::contrast::active(t);
                            let table = ui.key(("file-tab", self.tab_key), |ui| {
                                ui.table(&columns, page.items.len())
                                    .row_height(34)
                                    .h_fill()
                                    .column_widths(widths)
                                    .selected(&mut self.selected)
                                    .selection(&mut picked)
                                    .sort(&mut sort)
                                    .show(|row, i| {
                                        let hit = &page.items[i];
                                        let selected = if single {
                                            previous == Some(i)
                                        } else {
                                            self.batch.rows.contains(&i)
                                        };
                                        row.cell(|ui| {
                                            let mut marked = self.batch.rows.contains(&i);
                                            if ui
                                                .checkbox(&mut marked, "")
                                                .aria_label(language::select_file(hit.name()))
                                                .changed()
                                            {
                                                checkbox = Some(i);
                                            }
                                        });
                                        row.cell(|ui| {
                                            let mut name = |ui: &mut Ui<'_>| {
                                                ui.row().w_fill().items_center().gap(6).children(
                                                    |ui| {
                                                        crate::native_icons::file(
                                                            ui,
                                                            &hit.path,
                                                            hit.entry.directory,
                                                            32,
                                                        );
                                                        ui.text(hit.name())
                                                            .w_fill()
                                                            .text_size(13)
                                                            .font_semibold()
                                                            .truncate()
                                                            .tooltip(hit.name());
                                                        if hit.entry.directory
                                                            && !self.batch.active()
                                                            && browse::enter_button(
                                                                ui,
                                                                hit.name(),
                                                                false,
                                                            )
                                                        {
                                                            event = Some(Intent::Navigate(
                                                                Navigation::Enter(i),
                                                            ));
                                                        }
                                                    },
                                                );
                                            };
                                            if high {
                                                high_contrast_cell(ui, selected, name);
                                            } else {
                                                name(ui);
                                            }
                                        });
                                        let label = p
                                            .files
                                            .roots
                                            .iter()
                                            .find(|r| r.identity == hit.root)
                                            .and_then(|r| {
                                                hit.path.strip_prefix(&r.path).ok().map(|x| {
                                                    format!(r"@{}\{}", r.alias, x.display())
                                                })
                                            })
                                            .unwrap_or_else(|| hit.path.display().to_string());
                                        if high {
                                            for value in [
                                                label,
                                                size(hit),
                                                stamp(hit.entry.modified),
                                                stamp(hit.entry.created),
                                            ]
                                            .into_iter()
                                            .take(if compact { 3 } else { 4 })
                                            {
                                                row.cell(|ui| {
                                                    high_contrast_cell(ui, selected, |ui| {
                                                        ui.text(&value)
                                                            .text_size(12)
                                                            .w_fill()
                                                            .truncate()
                                                            .tooltip(&value);
                                                    })
                                                });
                                            }
                                        } else {
                                            row.text(label).text_size(12).muted().truncate();
                                            row.text(size(hit)).text_size(12).truncate();
                                            row.text(stamp(hit.entry.modified))
                                                .text_size(12)
                                                .truncate();
                                            if !compact {
                                                row.text(stamp(hit.entry.created))
                                                    .text_size(12)
                                                    .truncate();
                                            }
                                        }
                                        row.tooltip(hit.path.display());
                                    })
                            });
                            if widths[..] != previous_widths[..widths.len()] {
                                defaults.copy_from_slice(widths);
                            }
                            if let Some(i) = checkbox {
                                self.selected = Some(i);
                                self.batch.toggle(i);
                            } else if table.changed() || table.response().clicked() {
                                if ui.input().shift
                                    && let (Some(a), Some(b)) = (previous, self.selected)
                                {
                                    self.batch.extend(a, b);
                                } else if ui.input().command || picked.len() > 1 {
                                    self.batch.rows = picked;
                                    self.batch.anchor = self.selected;
                                } else {
                                    self.batch.clear();
                                }
                            }
                            if table.response().secondary_clicked() && self.batch.active() {
                                self.batch.menu = true;
                            }
                            if self.batch.active() && self.preview.open {
                                self.preview = Default::default();
                                ui.request_repaint();
                            }
                            if table.changed() || checkbox.is_some() {
                                self.preview.clear();
                                self.notice = None;
                            }
                            if table.sort_changed() {
                                let order = sort.unwrap_or(cpui::Sort::ascending(0));
                                self.request.sort = SORTS[order.column.saturating_sub(1)];
                                self.request.reverse = order.direction == SortDirection::Descending;
                                self.view.sort = self.request.sort;
                                self.view.reverse = self.request.reverse;
                            }
                            if !gated
                                && !ui.input().command
                                && !ui.input().shift
                                && event.is_none()
                                && checkbox.is_none()
                                && let Some(i) = table.activated()
                            {
                                if self.batch.active() {
                                    activate_batch = true;
                                } else {
                                    event = Some(Intent::Open(i));
                                }
                            }
                        } else {
                            let (title, help) = if !p.files.enabled {
                                (
                                    tr("文件索引未启用"),
                                    tr("启用文件索引后，即可使用条件筛选和表格检索。").into(),
                                )
                            } else if !enabled {
                                (
                                    tr("没有可用的索引磁盘"),
                                    tr("请检查本机固定磁盘是否可读。").into(),
                                )
                            } else {
                                match &self.result {
                                    None => (tr("正在检索…"), String::new()),
                                    Some(Err(e)) => (tr("无法完成检索"), language::query_error(*e)),
                                    Some(Ok(_)) => (
                                        tr("没有匹配的结果"),
                                        tr("请修改关键词、筛选条件或目录范围。").into(),
                                    ),
                                }
                            };
                            ui.column().fill().center().children(|ui| {
                                ui.column()
                                    .w(if width < 1120. && pre { 312 } else { 412 })
                                    .bg(t.surface)
                                    .border(1, t.border)
                                    .rounded(14)
                                    .p(22)
                                    .gap(13)
                                    .children(|ui| {
                                        ui.icon(Icon::Search).size(22).text_color(t.accent);
                                        ui.text(title).font_semibold().text_size(16);
                                        ui.text(help).w_fill().text_size(13).muted();
                                        if !enabled
                                            && ui.button(tr("前往文件索引设置")).primary().clicked()
                                        {
                                            event = Some(Intent::Settings);
                                        }
                                        if enabled
                                            && self.result.is_some()
                                            && ui.button(tr("清除检索条件")).outline().clicked()
                                        {
                                            self.request = Default::default();
                                        }
                                    });
                            });
                        }
                    });
                    let selected = self
                        .selected
                        .and_then(|i| page.and_then(|page| page.items.get(i)).map(|hit| (i, hit)));
                    if inline {
                        ui.row().w_fill().h(1).bg(t.border).children(|_| {});
                        let height = if ui.window_size().1 < 540. { 168 } else { 192 };
                        ui.column().w_fill().h(height).bg(t.surface).children(|ui| {
                            event = panel::panel(
                                ui,
                                &mut self.preview,
                                selected,
                                p,
                                true,
                                width - left_width - 1.,
                            )
                            .or(event.take());
                        });
                    }
                });
                if pre {
                    split(ui);
                    let selected = self
                        .selected
                        .and_then(|i| page.and_then(|page| page.items.get(i)).map(|hit| (i, hit)));
                    ui.column()
                        .w(side_width)
                        .h_fill()
                        .bg(t.surface)
                        .children(|ui| {
                            event =
                                panel::panel(ui, &mut self.preview, selected, p, false, side_width)
                                    .or(event.take());
                        });
                }
            });
            ui.row().w_fill().h(1).bg(t.border).children(|_| {});
            if self.batch.active()
                && let Some(op) = self.batch.bar(
                    ui,
                    |op| matches!(op, Operation::Open | Operation::CopyPaths),
                    gated,
                    activate_batch,
                )
            {
                event = Some(Intent::Batch(op));
            }
            ui.row()
                .w_fill()
                .h(38)
                .px(14)
                .gap(12)
                .items_center()
                .bg(t.surface)
                .children(|ui| {
                    if let Some(msg) = &self.notice {
                        ui.text(msg)
                            .w_fill()
                            .truncate()
                            .tooltip(msg)
                            .text_size(12)
                            .text_color(t.danger);
                    } else {
                        ui.text(language::file_stage(stage, files.count()))
                            .text_size(12)
                            .w_fill()
                            .truncate()
                            .text_color(crate::accent_text(t));
                    }
                    if enabled && (total > self.request.limit || self.request.offset > 0) {
                        if ui
                            .button(tr("上一页"))
                            .small()
                            .outline()
                            .disabled(self.request.offset == 0)
                            .clicked()
                        {
                            self.request.offset =
                                self.request.offset.saturating_sub(self.request.limit);
                        }
                        ui.text(language::page(self.request.offset / self.request.limit + 1))
                            .text_size(12);
                        if ui
                            .button(tr("下一页"))
                            .small()
                            .outline()
                            .disabled(self.request.offset + self.request.limit >= total)
                            .clicked()
                        {
                            self.request.offset += self.request.limit;
                        }
                    }
                    ui.text(language::file_results(
                        total,
                        page.map_or(0, |p| p.elapsed_ms),
                    ))
                    .text_size(12);
                });
        });
        if before != self.request || event == Some(Intent::Query) {
            if before.offset == self.request.offset {
                self.request.offset = 0;
            }
            self.invalidate();
            return Some(Intent::Query);
        }
        event
    }
}

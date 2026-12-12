//! Independent file window. All actions return to the coordinator for a fresh scope check.
use chrono::{DateTime, Local};
use cpui::{IconName as Icon, Key, SortDirection, TableColumn, Ui};
use flowgo_core::Preferences;
use flowgo_files::{
    FileView, Phase,
    query::{Category, Error, Hit, Page, Request, Sort},
};
use std::{path::PathBuf, time::SystemTime};
mod content;

#[derive(Debug, PartialEq, Eq)]
pub enum Intent {
    ReadText(bool),
    Query,
    Settings,
    Preview(usize),
    Open(usize),
    Locate(usize),
    Copy(usize),
    Save(Request),
}

pub struct Browser {
    content: content::Session,
    pub request: Request,
    pub result: Option<Result<Page, Error>>,
    pub selected: Option<usize>,
    pub notice: Option<String>,
    pub text: Option<String>,
    pub preview: bool,
    widths: Vec<f32>,
    wanted: Option<PathBuf>,
    focus: bool,
    composing: bool,
}
impl Default for Browser {
    fn default() -> Self {
        Self {
            content: Default::default(),
            request: Default::default(),
            result: None,
            selected: None,
            notice: None,
            text: None,
            preview: true,
            widths: vec![],
            wanted: None,
            focus: true,
            composing: false,
        }
    }
}

fn stamp(time: Option<SystemTime>) -> String {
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
    let bytes = hit.entry.size;
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1048576.)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.)
    } else {
        format!("{bytes} B")
    }
}

fn side(ui: &mut Ui<'_>, label: &str, active: bool) -> bool {
    let t = ui.theme();
    let (_, r) = ui
        .row()
        .w_fill()
        .h(30)
        .rounded(8)
        .items_center()
        .px(9)
        .when(active, |c| c.bg(t.secondary))
        .when(!active, |c| c.hover(|s| s.bg(t.muted)))
        .children_with_response(|ui| {
            ui.text(label)
                .w_fill()
                .truncate()
                .text_size(13)
                .tooltip(label)
                .text_color(if active { t.accent } else { t.foreground });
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
        request.limit = 250;
        self.request = request;
        self.wanted = wanted;
        self.focus = true;
        self.invalidate();
    }
    pub fn invalidate(&mut self) {
        self.content.clear();
        self.text = None;
        self.result = None;
        self.selected = None;
        self.notice = None;
    }
    pub fn accept(&mut self, result: Result<Page, Error>) {
        self.text = None;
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
        if p.files.enabled
            && !p.files.roots.is_empty()
            && flowgo_files::text::explicit(&self.request.input)
        {
            return self.show_content(ui, files, gated);
        }
        if !gated && ui.take_key(Key::Escape) {
            ui.close_window();
            return None;
        }
        let enabled = p.files.enabled && !p.files.roots.is_empty();
        let page = self.result.as_ref().and_then(|r| r.as_ref().ok());
        let total = page.map_or(0, |p| p.total);
        let pre = self.preview && width >= 970.;
        let stage = if !p.files.enabled {
            "索引未启用"
        } else if !enabled {
            "未选择目录"
        } else if paused {
            "已暂停"
        } else if files
            .coverage
            .iter()
            .any(|c| matches!(c.phase, Phase::Offline | Phase::Failed))
        {
            "部分目录不可用"
        } else if files.coverage.len() != p.files.roots.len()
            || files.coverage.iter().any(|c| c.phase != Phase::Ready)
        {
            "正在索引"
        } else {
            "索引已就绪"
        };
        ui.column().fill().bg(t.background).children(|ui| {
            ui.column()
                .w_fill()
                .p(14)
                .gap(10)
                .bg(t.surface)
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(10).children(|ui| {
                        ui.icon(Icon::Zap).text_color(t.accent).size(17);
                        ui.text("flowGo 文件搜索").font_bold().text_size(14);
                        let input = ui
                            .text_input(&mut self.request.input)
                            .icon(Icon::Search)
                            .placeholder("文件名、@目录别名 或 ext:rs;toml")
                            .w_fill()
                            .clearable()
                            .max_length(1024)
                            .autofocus()
                            .response();
                        if self.focus {
                            ui.focus(&input);
                            self.focus = false;
                        }
                        if ui.button("重新检索").primary().disabled(!enabled).clicked() {
                            event = Some(Intent::Query);
                        }
                        if width >= 970.
                            && ui
                                .button(if self.preview {
                                    "隐藏预览"
                                } else {
                                    "只读预览"
                                })
                                .outline()
                                .clicked()
                        {
                            self.preview = !self.preview;
                            self.text = None;
                        }
                    });
                    ui.row().w_fill().items_center().gap(7).children(|ui| {
                        for (title, value) in [
                            ("ext:rs;toml", "ext:rs;toml"),
                            ("ext:md;txt", "ext:md;txt"),
                            ("全部文件", ""),
                        ] {
                            if ui.button(title).outline().small().clicked() {
                                self.request.input = value.into();
                                self.request.category = Category::All;
                            }
                        }
                        ui.select(
                            &mut self.request.min_bytes,
                            &[
                                (0, "大小 · 不限"),
                                (1024, "≥ 1 KB"),
                                (1048576, "≥ 1 MB"),
                                (104857600, "≥ 100 MB"),
                            ],
                        )
                        .w(144)
                        .aria_label("文件大小");
                        ui.select(
                            &mut self.request.modified_days,
                            &[
                                (0, "修改时间 · 全部"),
                                (1, "今天"),
                                (7, "近 7 天"),
                                (30, "近 30 天"),
                            ],
                        )
                        .w(168)
                        .aria_label("修改时间");
                        ui.spacer();
                        let mut bookmark = self.request.clone();
                        bookmark.offset = 0;
                        let saved = p.saved_searches.contains(&bookmark);
                        if width >= 1020.
                            && ui
                                .button(if saved {
                                    "取消保存"
                                } else {
                                    "保存搜索"
                                })
                                .outline()
                                .small()
                                .disabled(
                                    self.request.input.trim().is_empty() || p.private || !enabled,
                                )
                                .clicked()
                        {
                            event = Some(Intent::Save(bookmark));
                        }
                        if ui.button("索引设置").outline().small().clicked() {
                            event = Some(Intent::Settings);
                        }
                    });
                });
            ui.row().w_fill().h(1).bg(t.border).children(|_| {});
            ui.row().fill().children(|ui| {
                ui.column()
                    .w(if width < 1000. { 153 } else { 205 })
                    .h_fill()
                    .bg(t.muted)
                    .children(|ui| {
                        ui.scroll().fill().children(|ui| {
                            ui.column().w_fill().p(10).gap(3).children(|ui| {
                                heading(ui, "类别");
                                for (kind, name) in [
                                    (Category::All, "全部类别"),
                                    (Category::Files, "文件"),
                                    (Category::Folders, "文件夹"),
                                    (Category::Code, "源码与配置"),
                                    (Category::Document, "文档"),
                                    (Category::Image, "图片"),
                                    (Category::Archive, "压缩包"),
                                    (Category::Program, "程序"),
                                    (Category::Video, "视频"),
                                    (Category::Audio, "音频"),
                                ] {
                                    if side(ui, name, self.request.category == kind) {
                                        self.request.category = kind;
                                    }
                                }
                                heading(ui, "目录");
                                if side(ui, "全部目录", self.request.root.is_none()) {
                                    self.request.root = None;
                                }
                                for root in &p.files.roots {
                                    if side(
                                        ui,
                                        &format!("@{}", root.alias),
                                        self.request.root.as_ref() == Some(&root.identity),
                                    ) {
                                        self.request.root = Some(root.identity.clone());
                                    }
                                }
                                if !p.private {
                                    heading(ui, "已保存的搜索");
                                    if p.saved_searches.is_empty() {
                                        ui.text("还没有保存的条件").text_size(12).muted();
                                    }
                                    for saved in &p.saved_searches {
                                        if side(ui, &saved.input, &self.request == saved) {
                                            self.request = saved.clone();
                                        }
                                    }
                                }
                            });
                        });
                    });
                split(ui);

                ui.column().fill().children(|ui| {
                    if let Some(page) = page.filter(|p| !p.items.is_empty() && enabled) {
                        let mut sort = Some(cpui::Sort {
                            column: SORTS
                                .iter()
                                .position(|s| *s == self.request.sort)
                                .unwrap_or(0),
                            direction: if self.request.reverse {
                                SortDirection::Descending
                            } else {
                                SortDirection::Ascending
                            },
                        });
                        let compact = width < 1120. && pre || width < 890.;
                        let mut columns = vec![
                            TableColumn::new("名称")
                                .w(if compact { 112 } else { 146 })
                                .sortable()
                                .resizable(),
                            TableColumn::new("路径").w_fill().sortable().resizable(),
                            TableColumn::new("大小").w(78).sortable().resizable(),
                            TableColumn::new("修改时间").w(124).sortable().resizable(),
                        ];
                        if !compact {
                            columns
                                .push(TableColumn::new("创建时间").w(118).sortable().resizable());
                        }
                        if self.widths.len() != columns.len() {
                            self.widths.clear();
                        }
                        let table =
                            ui.table(&columns, page.items.len())
                                .row_height(34)
                                .h_fill()
                                .column_widths(&mut self.widths)
                                .selected(&mut self.selected)
                                .sort(&mut sort)
                                .show(|row, i| {
                                    let hit = &page.items[i];
                                    row.text(hit.name())
                                        .text_size(13)
                                        .font_semibold()
                                        .truncate();
                                    let label =
                                        p.files
                                            .roots
                                            .iter()
                                            .find(|r| r.identity == hit.root)
                                            .and_then(|r| {
                                                hit.path.strip_prefix(&r.path).ok().map(|x| {
                                                    format!(r"@{}\{}", r.alias, x.display())
                                                })
                                            })
                                            .unwrap_or_else(|| hit.path.display().to_string());
                                    row.text(label).text_size(12).muted().truncate();
                                    row.text(size(hit)).text_size(12).truncate();
                                    row.text(stamp(hit.entry.modified)).text_size(12).truncate();
                                    if !compact {
                                        row.text(stamp(hit.entry.created)).text_size(12).truncate();
                                    }
                                    row.tooltip(hit.path.display());
                                });
                        if table.changed() {
                            self.text = None;
                            self.notice = None;
                        }
                        if table.sort_changed() {
                            let order = sort.unwrap_or(cpui::Sort::ascending(0));
                            self.request.sort = SORTS[order.column];
                            self.request.reverse = order.direction == SortDirection::Descending;
                        }
                        if !gated && let Some(i) = table.activated() {
                            event = Some(Intent::Open(i));
                        }
                    } else {
                        let (title, help) = if !p.files.enabled {
                            (
                                "文件索引未启用",
                                "启用并添加目录后，即可使用条件筛选和表格检索。".into(),
                            )
                        } else if !enabled {
                            ("还没有添加目录", "请选择需要建立索引的本机目录。".into())
                        } else {
                            match &self.result {
                                None => ("正在检索…", String::new()),
                                Some(Err(e)) => ("无法完成检索", e.to_string()),
                                Some(Ok(_)) => (
                                    "没有匹配的结果",
                                    "请修改关键词、筛选条件或目录范围。".into(),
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
                                    ui.text(title).font_bold().text_size(17);
                                    ui.text(help).w_fill().text_size(13).muted();
                                    if !enabled && ui.button("前往文件索引设置").primary().clicked()
                                    {
                                        event = Some(Intent::Settings);
                                    }
                                    if enabled
                                        && self.result.is_some()
                                        && ui.button("清除检索条件").outline().clicked()
                                    {
                                        self.request = Default::default();
                                    }
                                });
                        });
                    }
                });
                if pre {
                    split(ui);
                    ui.column()
                        .w(if width < 1120. { 218 } else { 270 })
                        .h_fill()
                        .bg(t.surface)
                        .children(|ui| {
                            ui.scroll().fill().children(|ui| {
                                ui.column().w_fill().p(14).gap(12).children(|ui| {
                                    ui.text("只读预览")
                                        .text_color(t.accent)
                                        .font_semibold()
                                        .text_size(13);
                                    if let Some(i) = self.selected
                                        && let Some(hit) = page.and_then(|page| page.items.get(i))
                                    {
                                        ui.text(hit.name())
                                            .w_fill()
                                            .line_clamp(2)
                                            .font_bold()
                                            .text_size(15);
                                        ui.text(hit.path.display())
                                            .w_fill()
                                            .line_clamp(5)
                                            .tooltip(hit.path.display())
                                            .text_size(12);
                                        ui.text(format!(
                                            "大小  {}\n修改  {}\n创建  {}",
                                            size(hit),
                                            stamp(hit.entry.modified),
                                            stamp(hit.entry.created)
                                        ))
                                        .text_size(12)
                                        .muted()
                                        .w_fill();
                                        ui.row().gap(6).children(|ui| {
                                            if ui.button("打开").small().primary().clicked() {
                                                event = Some(Intent::Open(i));
                                            }
                                            if ui.button("定位").small().outline().clicked() {
                                                event = Some(Intent::Locate(i));
                                            }
                                            if ui.button("复制路径").small().outline().clicked()
                                            {
                                                event = Some(Intent::Copy(i));
                                            }
                                        });
                                        if !hit.entry.directory {
                                            if ui.button("读取文本预览").outline().clicked() {
                                                event = Some(Intent::Preview(i));
                                            }
                                            if let Some(text) = &self.text {
                                                ui.column()
                                                    .w_fill()
                                                    .p(10)
                                                    .rounded(8)
                                                    .bg(t.muted)
                                                    .children(|ui| {
                                                        ui.text(text).mono().text_size(12).w_fill();
                                                    });
                                            }
                                        }
                                    } else {
                                        ui.text("暂无选中文件").muted().text_size(12);
                                    }
                                });
                            });
                        });
                }
            });
            ui.row().w_fill().h(1).bg(t.border).children(|_| {});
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
                        ui.text(format!("{stage} · {} 项", files.count()))
                            .text_size(12)
                            .w_fill()
                            .truncate()
                            .text_color(t.accent);
                    }
                    if enabled && (total > self.request.limit || self.request.offset > 0) {
                        if ui
                            .button("上一页")
                            .small()
                            .outline()
                            .disabled(self.request.offset == 0)
                            .clicked()
                        {
                            self.request.offset =
                                self.request.offset.saturating_sub(self.request.limit);
                        }
                        ui.text(format!(
                            "第 {} 页",
                            self.request.offset / self.request.limit + 1
                        ))
                        .text_size(12);
                        if ui
                            .button("下一页")
                            .small()
                            .outline()
                            .disabled(self.request.offset + self.request.limit >= total)
                            .clicked()
                        {
                            self.request.offset += self.request.limit;
                        }
                    }
                    ui.text(format!(
                        "{total} 个结果 · {} ms",
                        page.map_or(0, |p| p.elapsed_ms)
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

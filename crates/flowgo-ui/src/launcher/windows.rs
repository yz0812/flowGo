//! Only row indices cross the UI boundary. The coordinator owns the live window keys.
use super::{Color, Icon, Intent, Keys, Launcher, Shortcut, Ui, parts::keycap};
use crate::language::{self, tr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowAction {
    Back,
    Refresh,
    New,
    Activate(usize),
    Close(usize),
}
pub struct WindowRow {
    pub title: String,
    pub screen: Option<u32>,
    pub minimized: bool,
    pub recent: bool,
    pub profile: Option<String>,
    pub directory: Option<String>,
}

pub(super) struct Picker {
    name: String,
    badge: String,
    rows: Vec<WindowRow>,
    allow_new: bool,
    selection: Option<usize>,
    filter: String,
    confirming: Option<usize>,
    focus: bool,
    scroll: bool,
}

impl Launcher {
    pub fn open_picker(
        &mut self,
        name: String,
        rows: Vec<WindowRow>,
        allow_new: bool,
        selection: Option<usize>,
    ) {
        self.close_menu();
        self.notice = None;
        self.preview = Default::default();
        let filter = self.picker.take().map_or_else(String::new, |v| v.filter);
        let badge = name
            .split_whitespace()
            .find(|s| s.is_ascii())
            .map(|word| {
                word.chars()
                    .filter(|c| c.is_ascii_uppercase())
                    .take(2)
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| name.chars().take(1).collect());
        self.picker = Some(Picker {
            name,
            badge,
            rows,
            allow_new,
            selection,
            filter,
            confirming: None,
            focus: true,
            scroll: true,
        });
    }
    pub fn close_picker(&mut self) {
        if self.picker.take().is_some() {
            self.notice = None;
            self.focus = true;
        }
    }
    pub fn picker_selection(&self) -> Option<usize> {
        self.picker.as_ref()?.selection
    }
}

fn line(ui: &mut Ui<'_>) {
    let border = ui.theme().border;
    ui.row().w_fill().h(1).bg(border).children(|_| {});
}
fn tag(ui: &mut Ui<'_>, text: &str, fg: Color, bg: Color) {
    ui.row().px(6).py(2).rounded(5).bg(bg).children(|ui| {
        ui.text(text).text_size(11).font_medium().text_color(fg);
    });
}

impl WindowRow {
    fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || self.title.to_lowercase().contains(query)
            || self
                .directory
                .as_ref()
                .is_some_and(|s| s.to_lowercase().contains(query))
    }
    fn detail(&self) -> String {
        let screen = self
            .screen
            .map_or_else(|| tr("显示器未知").into(), language::screen);
        let state = if self.minimized {
            tr("已最小化")
        } else if self.recent {
            tr("最近使用")
        } else {
            tr("窗口状态正常")
        };
        let profile = self.profile.as_deref().unwrap_or(tr("无法确认启动配置"));
        let mut detail = format!("{screen} · {state} · {profile}");
        if let Some(dir) = &self.directory {
            detail.push_str(" · ");
            detail.push_str(dir);
        }
        detail
    }
}

impl Picker {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui<'_>,
        keys: Keys,
        gated: bool,
        private: bool,
        notice: Option<&str>,
    ) -> Option<Intent> {
        let t = ui.theme();
        let locked = self.confirming.is_some();
        if keys.escape {
            if self.confirming.take().is_some() {
                self.focus = true;
                ui.request_repaint();
            } else {
                return Some(Intent::Window(WindowAction::Back));
            }
            return None;
        }
        let mut event = None;
        if !locked && !gated && self.allow_new && ui.shortcut_pressed(Shortcut::command('n')) {
            event = Some(WindowAction::New);
        }
        let (amber, wash) = if crate::contrast::active(t) {
            (t.foreground, t.background)
        } else if t.is_dark() {
            (Color::hex(0xffda94), Color::hex(0x422f14))
        } else {
            (Color::hex(0x894509), Color::hex(0xfff4e0))
        };
        ui.column()
            .fill()
            .bg(t.background)
            .border(1, t.border)
            .p(1)
            .rounded(14)
            .overflow_hidden()
            .children(|ui| {
                ui.row()
                    .h(50)
                    .w_fill()
                    .bg(t.surface)
                    .rounded_t(13)
                    .px(17)
                    .gap(9)
                    .items_center()
                    .children(|ui| {
                        if ui
                            .button(tr("‹  返回"))
                            .outline()
                            .small()
                            .disabled(locked)
                            .clicked()
                        {
                            event = Some(WindowAction::Back);
                        }
                        ui.text(&self.name)
                            .font_semibold()
                            .text_size(14)
                            .truncate()
                            .tooltip(&self.name);
                        tag(
                            ui,
                            &language::window_count(self.rows.len()),
                            t.accent,
                            t.secondary,
                        );
                        ui.spacer();
                        if ui
                            .button(tr("刷新"))
                            .small()
                            .outline()
                            .disabled(locked)
                            .clicked()
                        {
                            event = Some(WindowAction::Refresh);
                        }
                        if ui
                            .button(tr("＋ 新建窗口"))
                            .small()
                            .primary()
                            .disabled(locked || !self.allow_new)
                            .aria_label(tr("新建窗口"))
                            .clicked()
                        {
                            event = Some(WindowAction::New);
                        }
                    });
                line(ui);
                ui.row()
                    .h(47)
                    .w_fill()
                    .px(17)
                    .items_center()
                    .bg(t.surface)
                    .children(|ui| {
                        let r = ui
                            .text_input(&mut self.filter)
                            .w_fill()
                            .placeholder(tr("按窗口标题或已知项目路径筛选"))
                            .aria_label(tr("筛选窗口"))
                            .max_length(512)
                            .when(locked, |i| i.read_only())
                            .response();
                        if self.focus {
                            ui.focus(&r);
                            self.focus = false;
                        }
                        if r.changed() {
                            self.selection = self.filtered().first().copied();
                            self.scroll = true;
                        }
                    });
                let unknown = self.rows.iter().any(|r| r.profile.is_none());
                let tip = notice.unwrap_or(if !self.allow_new {
                    tr("仅激活模式不会新建进程。切换窗口不会应用新的参数或环境。")
                } else if unknown {
                    tr("部分窗口的配置归属无法确认，请核对标题。切换窗口不会应用新的参数或环境。")
                } else {
                    tr("切换窗口不会应用新的参数或环境。需要应用时请选择新建窗口。")
                });
                ui.row()
                    .w_fill()
                    .min_h(36)
                    .bg(wash)
                    .items_center()
                    .px(17)
                    .gap(7)
                    .children(|ui| {
                        ui.icon(Icon::Alert).size(15).text_color(amber);
                        ui.text(tip)
                            .text_size(12)
                            .text_color(amber)
                            .w_fill()
                            .line_clamp(2)
                            .tooltip(tip);
                    });
                let matches = self.filtered();
                let cursor = self
                    .selection
                    .and_then(|i| matches.iter().position(|&v| v == i));
                if !locked && !matches.is_empty() {
                    if keys.up || keys.down {
                        let last = matches.len() - 1;
                        let next = if keys.up {
                            cursor.map_or(last, |n| n.saturating_sub(1))
                        } else {
                            cursor.map_or(0, |n| (n + 1).min(last))
                        };
                        self.selection = Some(matches[next]);
                        self.scroll = true;
                    }
                    if keys.enter
                        && !keys.down
                        && !keys.up
                        && !ui.input().command
                        && let Some(n) = cursor
                    {
                        event = Some(WindowAction::Activate(matches[n]));
                    }
                }
                ui.column().fill().px(15).py(12).children(|ui| {
                    if matches.is_empty() {
                        ui.text(if self.rows.is_empty() {
                            tr("未找到可切换的窗口，请刷新后重试。")
                        } else {
                            tr("没有匹配的窗口，请调整筛选条件。")
                        })
                        .text_size(13)
                        .muted();
                        return;
                    }
                    let list = ui
                        .list(matches.len())
                        .fill()
                        .row_height(80)
                        .row_key(|i| matches[i])
                        .show(|ui, i| {
                            let index = matches[i];
                            if let Some(action) = self.row(ui, index, (amber, wash), gated) {
                                event = Some(action);
                            }
                        });
                    if std::mem::take(&mut self.scroll)
                        && let Some(n) = matches.iter().position(|v| Some(*v) == self.selection)
                    {
                        ui.scroll_to_row(&list, n);
                    }
                });
                line(ui);
                ui.row()
                    .w_fill()
                    .h(38)
                    .items_center()
                    .px(17)
                    .gap(7)
                    .bg(t.surface)
                    .rounded_b(13)
                    .children(|ui| {
                        ui.icon(if private { Icon::Shield } else { Icon::Zap })
                            .size(16)
                            .text_color(t.accent);
                        ui.text("flowGo").font_semibold().text_size(13);
                        ui.spacer();
                        if locked {
                            ui.text(tr("Enter 不用于确认关闭")).text_size(12).muted();
                            ui.text(tr("取消确认")).text_size(12).text_color(t.accent);
                        } else {
                            ui.text(tr("切换")).text_size(12).muted();
                            keycap(ui, "Enter");
                            if self.allow_new {
                                ui.text(tr("新建")).text_size(12).muted();
                                keycap(ui, "Ctrl N");
                            }
                            ui.text(tr("返回")).text_size(12).muted();
                        }
                        keycap(ui, "Esc");
                    });
            });
        event.map(Intent::Window)
    }

    fn filtered(&self) -> Vec<usize> {
        let query = self.filter.trim().to_lowercase();
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.matches(&query).then_some(i))
            .collect()
    }
    fn row(
        &mut self,
        ui: &mut Ui<'_>,
        index: usize,
        (amber, wash): (Color, Color),
        gated: bool,
    ) -> Option<WindowAction> {
        let t = ui.theme();
        let row = &self.rows[index];
        let locked = self.confirming.is_some();
        let confirm = self.confirming == Some(index);
        let active = !locked && self.selection == Some(index);
        let mut event = None;
        let bg = if confirm && crate::contrast::active(t) {
            t.surface
        } else if confirm {
            if t.is_dark() {
                Color::hex(0x392224)
            } else {
                Color::hex(0xfff6f5)
            }
        } else if locked {
            t.muted
        } else if active {
            t.secondary
        } else {
            t.surface
        };
        let edge = if confirm {
            t.danger
        } else if active {
            t.accent
        } else {
            t.border
        };
        let title = if row.title.is_empty() {
            tr("无标题窗口")
        } else {
            &row.title
        };
        let (_, r) = ui
            .row()
            .w_fill()
            .h(72)
            .rounded(10)
            .border(1, edge)
            .bg(bg)
            .px(14)
            .items_center()
            .gap(8)
            .children_with_response(|ui| {
                ui.row()
                    .w(34)
                    .h(34)
                    .rounded(8)
                    .center()
                    .bg(if locked && !confirm {
                        t.muted_foreground
                    } else {
                        t.accent
                    })
                    .children(|ui| {
                        ui.text(&self.badge)
                            .text_color(t.accent_foreground)
                            .text_size(13)
                            .font_bold();
                    });
                ui.column().w_fill().gap(4).children(|ui| {
                    ui.row().w_fill().items_center().gap(7).children(|ui| {
                        ui.text(title)
                            .text_size(14)
                            .font_semibold()
                            .truncate()
                            .tooltip(title);
                        if row.minimized {
                            tag(ui, tr("最小化"), t.muted_foreground, t.muted);
                        }
                        if !confirm {
                            if row.profile.is_some() {
                                tag(ui, tr("已核实配置"), t.accent, t.secondary);
                            } else {
                                tag(ui, tr("配置归属待确认"), amber, wash);
                            }
                        }
                    });
                    if confirm {
                        ui.text(tr("请求关闭此窗口？应用可能提示保存。"))
                            .w_fill()
                            .text_size(12)
                            .text_color(t.danger);
                    } else {
                        let detail = row.detail();
                        ui.text(&detail)
                            .w_fill()
                            .text_size(12)
                            .muted()
                            .truncate()
                            .tooltip(&detail);
                    }
                });
                if confirm {
                    if ui.button(tr("取消")).small().outline().clicked() {
                        self.confirming = None;
                        self.focus = true;
                        ui.request_repaint();
                    }
                    if ui.button(tr("确认关闭")).small().danger().clicked() && !gated {
                        self.confirming = None;
                        self.focus = true;
                        event = Some(WindowAction::Close(index));
                    }
                } else {
                    if ui
                        .button(tr("切换"))
                        .small()
                        .when(active, |b| b.primary())
                        .when(!active, |b| b.outline())
                        .disabled(locked)
                        .clicked()
                        && !gated
                    {
                        event = Some(WindowAction::Activate(index));
                    }
                    let mut close_theme = t;
                    close_theme.foreground = t.danger;
                    close_theme.border = if crate::contrast::active(t) {
                        t.border
                    } else if t.is_dark() {
                        Color::hex(0x784948)
                    } else {
                        Color::hex(0xf1bdb7)
                    };
                    if ui.with_theme(close_theme, |ui| {
                        ui.button(tr("关闭"))
                            .small()
                            .outline()
                            .disabled(locked)
                            .clicked()
                    }) && !gated
                    {
                        self.confirming = Some(index);
                        self.selection = Some(index);
                        self.scroll = true;
                        ui.request_repaint();
                    }
                }
            });
        if r.clicked() && !locked {
            self.selection = Some(index);
            ui.request_repaint();
        }
        event
    }
}

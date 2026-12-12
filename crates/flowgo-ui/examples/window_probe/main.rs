//! T02: real CPUI input and virtual rows; synthetic names only, no launch executor.
#![forbid(unsafe_code)]
mod measure;

use cpui::{App, AppControl, IconName, Key, Options, Ui, Window};
use flowgo_platform::windows::{Hotkey, WorkArea, place_window};
use flowgo_ui::{FOOTER, HEADER, HEIGHT, ROW, WIDTH, palette, placement};
use std::{
    error::Error,
    sync::mpsc::{self, Receiver},
};

const COUNT: usize = 10_000;

struct Probe {
    query: String,
    matches: Vec<usize>,
    selected: usize,
    sampled: Option<usize>,
    composing: bool,
    on_show: bool,
    first_drawn: usize,
    last_drawn: usize,
    rows_built: usize,
    hotkey: Option<Hotkey>,
    events: Option<Receiver<()>>,
    warning: Option<String>,
}

impl Probe {
    fn new() -> Self {
        Self {
            query: String::new(),
            matches: (0..COUNT).collect(),
            selected: 0,
            sampled: None,
            composing: false,
            on_show: true,
            first_drawn: 0,
            last_drawn: 0,
            rows_built: 0,
            hotkey: None,
            events: None,
            warning: None,
        }
    }

    fn attach_hotkey(&mut self, app: &AppControl<'_>) {
        let (tx, rx) = mpsc::sync_channel(1);
        let waker = app.waker();
        match Hotkey::alt_space(move || {
            if tx.try_send(()).is_ok() {
                waker.wake();
            }
        }) {
            Ok(key) => self.hotkey = Some(key),
            Err(e) => {
                self.warning = Some(format!(
                    "Alt+Space 不可用（{}），Esc 退出",
                    e.raw_os_error().unwrap_or_default()
                ))
            }
        }
        self.events = Some(rx);
    }

    fn position(&mut self, ui: &Ui<'_>) {
        use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Ok(handle) = ui.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(win) = handle.as_raw() else {
            return;
        };
        let Ok(area) = WorkArea::at_cursor() else {
            return;
        };
        if let Some(p) = placement(area.left, area.top, area.width, area.height, area.dpi)
            && let Err(e) = place_window(win.hwnd, p.x, p.y, p.width, p.height)
        {
            eprintln!("放置样机失败：{e}");
        }
    }

    fn refresh(&mut self) {
        self.selected = 0;
        self.sampled = None;
        self.matches.clear();
        self.matches.extend((0..COUNT).filter(|&i| {
            self.query.is_empty() || format!("{} {:05}", sample(i).1, i + 1).contains(&self.query)
        }));
    }
}

fn sample(i: usize) -> (IconName, &'static str) {
    match i % 4 {
        0 => (IconName::FileText, "项目说明"),
        1 => (IconName::Folder, "资料目录"),
        2 => (IconName::Terminal, "终端配置"),
        _ => (IconName::Settings, "设置项目"),
    }
}

impl App for Probe {
    fn update(&mut self, app: &mut AppControl<'_>) {
        if app.windows().is_empty() {
            app.quit();
            return;
        }
        if self.events.is_none() {
            self.attach_hotkey(app);
        }
        if self.events.as_ref().is_some_and(|rx| rx.try_recv().is_ok()) {
            if app.is_window_visible(Window::MAIN) {
                app.hide_window(Window::MAIN);
            } else {
                self.on_show = true;
                app.focus_window(Window::MAIN);
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        if self.on_show {
            self.position(ui);
        }
        // An IME may finish composition and emit Enter in the same frame. Do
        // not treat either the active or the commit frame as a launcher action.
        let preedit = !ui.input().preedit.is_empty();
        let gated = self.composing || preedit || !ui.input().text.is_empty();
        self.composing = preedit;
        let down = ui.take_key(Key::Down) && !gated;
        let up = ui.take_key(Key::Up) && !gated;
        let enter = ui.take_key(Key::Enter) && !gated;
        let escape = ui.take_key(Key::Escape) && !gated;
        let mut refresh = false;
        if escape {
            if self.query.is_empty() {
                if self.warning.is_none() {
                    ui.hide_window();
                } else {
                    ui.close_window();
                }
            } else {
                self.query.clear();
                refresh = true;
            }
        }
        ui.row()
            .w_fill()
            .h(HEADER)
            .px(16)
            .gap(12)
            .items_center()
            .children(|ui| {
                ui.icon(IconName::Search).size(22).text_color(t.accent);
                let input = ui
                    .text_input(&mut self.query)
                    .placeholder("搜索 10,000 条模拟结果")
                    .autofocus()
                    .large()
                    .w_fill()
                    .unframed()
                    .clearable()
                    .response();
                if self.on_show {
                    ui.focus(&input);
                    self.on_show = false;
                }
                refresh |= input.changed();
                if ui.button("退出验证").small().ghost().clicked() {
                    ui.close_window();
                }
            });
        if refresh {
            self.refresh();
        }
        if down {
            self.selected = (self.selected + 1).min(self.matches.len().saturating_sub(1));
        }
        if up {
            self.selected = self.selected.saturating_sub(1);
        }
        if enter {
            self.sampled = self.matches.get(self.selected).copied();
        }
        self.rows_built = 0;
        self.first_drawn = usize::MAX;
        self.last_drawn = 0;
        if self.matches.is_empty() {
            ui.column().fill().center().children(|ui| {
                ui.text("没有匹配的模拟结果").muted();
            });
        } else {
            let list = ui
                .list(self.matches.len())
                .fill()
                .row_height(ROW)
                .row_key(|i| self.matches[i])
                .show(|ui, i| {
                    self.rows_built += 1;
                    self.first_drawn = self.first_drawn.min(i);
                    self.last_drawn = self.last_drawn.max(i);
                    let index = self.matches[i];
                    let (icon, label) = sample(index);
                    let active = i == self.selected;
                    let (_, response) = ui
                        .row()
                        .fill()
                        .px(16)
                        .items_center()
                        .gap(12)
                        .rounded(12)
                        .bg(if active { t.secondary } else { t.background })
                        .children_with_response(|ui| {
                            ui.icon(icon).size(20).text_color(t.accent);
                            ui.text(format_args!("{label} {:05}", index + 1));
                            ui.spacer();
                            if active {
                                ui.text("Enter  验证").muted();
                            }
                        });
                    if response.clicked() {
                        self.selected = i;
                    }
                });
            if up || down || refresh {
                ui.scroll_to_row(&list, self.selected);
            }
        }
        ui.row()
            .w_fill()
            .h(FOOTER)
            .px(16)
            .gap(12)
            .items_center()
            .bg(t.muted)
            .children(|ui| {
                ui.text(format_args!(
                    "{} / {}",
                    usize::from(!self.matches.is_empty()) + self.selected,
                    self.matches.len()
                ))
                .muted();
                ui.spacer();
                if let Some(warning) = &self.warning {
                    ui.text(warning);
                } else if let Some(i) = self.sampled {
                    ui.text(format_args!("已验证第 {} 项，未执行", i + 1));
                } else {
                    ui.text("↑↓ 选择   ·   Esc 清空或隐藏   ·   Alt+Space 唤醒")
                        .muted();
                }
            });
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    match std::env::args().nth(1).as_deref() {
        Some("--interactive") => {
            let options = Options::new("flowGo · CPUI 技术验证")
                .size(WIDTH, HEIGHT)
                .resizable(false)
                .decorations(false)
                .skip_taskbar(true)
                .themes(palette(false), palette(true));
            cpui::run(options, Probe::new())?;
        }
        Some("--measure") => measure::run()?,
        _ => println!("--measure 离屏验证；--interactive 人工核对热键、输入法和双屏。"),
    }
    Ok(())
}

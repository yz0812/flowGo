use super::*;
use crate::settings::{group, settings_row};
use flowgo_core::{Preferences, index::IndexSettings};
use std::time::Duration;
mod maintenance;

#[derive(Default)]
pub struct RuntimeSnapshot {
    pub memory: Option<(usize, usize)>,
    pub cpu: Option<f64>,
    pub wake: Option<Duration>,
    pub query: Option<(Duration, usize)>,
    pub app_cache: Option<u64>,
    pub index_cache: Option<u64>,
}

enum Review {
    Clear(IndexSettings),
    Rebuild(IndexSettings, u8),
}

#[derive(Default)]
pub(in crate::settings) struct Overview {
    data: RuntimeSnapshot,
    review: Option<Review>,
    note: Option<String>,
    expanded: bool,
}

impl Settings {
    pub fn open_overview(&mut self) {
        self.page = 4;
        self.filter.clear();
        self.confirm = None;
        self.error = None;
        self.close_logs();
        self.overview = Some(Overview::default());
    }
    pub fn close_overview(&mut self) {
        self.overview = None;
    }
    pub fn overview_visible(&self) -> bool {
        self.page == 4 && self.overview.is_some() && self.log_view.is_none()
    }
    pub fn update_runtime(&mut self, data: RuntimeSnapshot) {
        if let Some(v) = &mut self.overview {
            v.data = data;
        }
    }
    pub fn maintenance_result(&mut self, result: Result<String, String>) {
        if let Some(v) = &mut self.overview {
            v.note = Some(result.unwrap_or_else(|e| e));
            v.review = None;
        }
    }
    pub(in crate::settings) fn back_from_overview(&mut self) -> bool {
        let Some(v) = &mut self.overview else {
            return false;
        };
        if v.review.take().is_none() {
            self.close_overview();
        }
        true
    }
    pub(in crate::settings) fn overview_page(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
    ) -> Option<SettingEvent> {
        let view = self.overview.as_mut()?;
        let (mut back, mut logs) = (false, false);
        let mut event = None;
        ui.column().fill().children(|ui| {
            ui.row()
                .w_fill()
                .h(64)
                .px(18)
                .gap(10)
                .items_center()
                .children(|ui| {
                    if ui.button(tr("返回")).outline().clicked() {
                        back = true;
                    }
                    ui.column().w_fill().gap(2).children(|ui| {
                        ui.text(tr("隐私与诊断 · 本机运行状态"))
                            .text_size(12)
                            .muted();
                        ui.text(tr("本机开发者诊断")).font_semibold().text_size(20);
                    });
                    if ui.button(tr("打开本机日志")).primary().clicked() {
                        logs = true;
                    }
                });
            divider(ui);
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().p(16).gap(13).children(|ui| {
                    view.cards(ui, self.draft.private);
                    if let Some(note) = &view.note {
                        ui.text(note).text_size(13).w_fill().line_clamp(3);
                    }
                    if view.review.is_some() {
                        event = view.review(ui, s, &self.draft);
                        return;
                    }
                    view.sources(ui, s);
                    view.modules(ui, s, &self.draft, &mut event);
                    view.actions(ui, s, &self.draft, &mut event);
                });
            });
        });
        if back {
            self.back_from_overview();
        }
        if logs {
            return Some(self.open_logs());
        }
        event
    }
}

fn size(value: Option<u64>) -> String {
    match value {
        Some(v) if v < 1024 => format!("{v} B"),
        Some(v) if v < 1024 * 1024 => format!("{:.1} KiB", v as f64 / 1024.),
        Some(v) => format!("{:.1} MiB", v as f64 / (1024. * 1024.)),
        None => tr("未取得").into(),
    }
}
fn elapsed(time: Option<Duration>) -> String {
    match time {
        None => tr("暂无数据").into(),
        Some(v) if v.as_millis() < 10 => format!("{:.2} ms", v.as_secs_f64() * 1000.),
        Some(v) => format!("{} ms", v.as_millis()),
    }
}
fn card(ui: &mut Ui<'_>, title: &str, value: &str, note: &str) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .gap(5)
        .p(10)
        .rounded(10)
        .border(1, t.border)
        .bg(t.surface)
        .children(|ui| {
            ui.text(title).muted().text_size(12).w_fill().truncate();
            ui.text(value)
                .font_semibold()
                .text_size(14)
                .w_fill()
                .truncate();
            ui.text(note)
                .text_size(12)
                .w_fill()
                .truncate()
                .text_color(crate::accent_text(t));
        });
}
impl Overview {
    fn cards(&self, ui: &mut Ui<'_>, private: bool) {
        let data = &self.data;
        let memory = size(data.memory.map(|v| v.0 as u64));
        let cpu = data
            .cpu
            .map_or_else(|| tr("采样中").into(), |v| format!("{v:.1}%"));
        let pid = std::process::id();
        let cores = if ui.window_size().0 < 950. { 2 } else { 4 };
        ui.grid_cols(cores).w_fill().gap(8).children(|ui| {
            card(
                ui,
                tr("工作集 / CPU"),
                &format!("{memory} · {cpu}"),
                &language::process_memory(pid, &size(data.memory.map(|v| v.1 as u64))),
            );
            card(
                ui,
                tr("最近唤醒"),
                &elapsed(data.wake),
                if private {
                    tr("隐私模式暂停计时")
                } else {
                    tr("请求至主窗绘制开始")
                },
            );
            let query = data
                .query
                .map_or_else(|| tr("首批本地匹配").into(), |v| language::first_batch(v.1));
            card(
                ui,
                tr("最近本地搜索"),
                &elapsed(data.query.map(|v| v.0)),
                if private {
                    tr("隐私模式暂停计时")
                } else {
                    &query
                },
            );
            card(
                ui,
                tr("本机缓存"),
                &size(
                    data.app_cache
                        .zip(data.index_cache)
                        .map(|(a, b)| a.saturating_add(b)),
                ),
                tr("应用及索引"),
            );
        });
    }
    fn sources(&mut self, ui: &mut Ui<'_>, s: &Status<'_>) {
        group(ui, tr("索引进度与来源耗时"), |ui| {
            let msg = language::diagnostic_targets(s.count, s.reports.len());
            settings_row(ui, tr("应用与启动配置"), &msg, 54, |ui| {
                ui.text(if s.scanning || s.indexed_busy {
                    tr("刷新中")
                } else {
                    tr("就绪")
                })
                .text_size(12)
                .muted();
                if ui
                    .button(if self.expanded {
                        tr("收起来源")
                    } else {
                        tr("来源详情")
                    })
                    .outline()
                    .small()
                    .clicked()
                {
                    self.expanded = !self.expanded;
                }
            });
            if self.expanded {
                for r in s.reports {
                    divider(ui);
                    let source = if r.root.as_os_str().is_empty() {
                        tr(r.kind.label()).to_string()
                    } else {
                        format!("{} · {}", tr(r.kind.label()), r.root.display())
                    };
                    settings_row(
                        ui,
                        &source,
                        &language::source_health(
                            r.entries,
                            r.errors,
                            if r.limited {
                                tr(" · 已达上限")
                            } else {
                                ""
                            },
                        ),
                        48,
                        |ui| {
                            ui.text(elapsed(r.elapsed)).mono().text_size(12);
                        },
                    );
                }
                ui.text(tr("多个来源共用的目录耗时会分别计入，不能相加。"))
                    .muted()
                    .text_size(12);
            }
            divider(ui);
            let msg =
                language::index_revision(s.files.count(), s.files.coverage.len(), s.files.revision);

            settings_row(
                ui,
                tr("文件名索引"),
                s.index_error.unwrap_or(&msg),
                54,
                |ui| {
                    let ready = s
                        .files
                        .coverage
                        .iter()
                        .filter(|c| c.phase == flowgo_files::Phase::Ready)
                        .count();
                    ui.text(if s.files.cache_failed {
                        tr("缓存写入异常").into()
                    } else if s.paused {
                        tr("已暂停").into()
                    } else if s.files.coverage.is_empty() {
                        tr("未索引").into()
                    } else {
                        language::index_ready(ready, s.files.coverage.len())
                    })
                    .text_size(12)
                    .muted();
                },
            );
            for c in &s.files.coverage {
                divider(ui);
                let progress = if c.phase == flowgo_files::Phase::CatchingUp {
                    language::journal_batches(c.visited, c.entries.len())
                } else {
                    language::index_visited(c.visited, c.entries.len())
                };
                settings_row(
                    ui,
                    &format!("@{} · {}", c.root.alias, c.root.path.display()),
                    &progress,
                    50,
                    |ui| {
                        ui.text(tr(c.phase.label())).text_size(12);
                    },
                );
            }
        });
    }
    fn modules(
        &self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        p: &Preferences,
        event: &mut Option<SettingEvent>,
    ) {
        group(ui, tr("模块与快捷键"), |ui| {
            let status = |on| if on { tr("开") } else { tr("关") };
            let summary = language::module_status(
                status(p.modules.tools),
                status(p.modules.suggestions),
                status(p.clipboard.history),
                status(p.bookmarks.enabled),
                status(p.search.windows),
            );

            settings_row(ui, tr("功能开关"), &summary, 56, |ui| {
                ui.text(if s.server.is_some() {
                    tr("MCP 运行中")
                } else {
                    tr("MCP 未启动")
                })
                .text_size(12)
                .muted();
            });
            divider(ui);
            let title = language::hotkey_title(&p.launcher_hotkey_label());
            let state = if let Some(note) = s.hotkey.pause_notice() {
                note
            } else if s.hotkey == crate::settings::HotkeyStatus::ActiveOverride {
                tr("已注册（覆盖模式）")
            } else if s.hotkey == crate::settings::HotkeyStatus::Active {
                tr("已注册")
            } else {
                tr("未注册，请检查冲突")
            };
            settings_row(ui, &title, state, 52, |ui| {
                ui.text(if s.clipboard.listening {
                    tr("剪贴板监听中")
                } else {
                    tr("剪贴板未监听")
                })
                .text_size(12)
                .muted();
            });
            divider(ui);
            let sampling = if s.detail.is_zero() {
                tr("默认关闭，开启后最多记录 15 分钟").into()
            } else {
                language::logging_left(s.detail.as_secs())
            };
            let mut detail = s.level.is_some();
            settings_row(ui, tr("临时详细日志"), &sampling, 52, |ui| {
                if crate::toggle::switch(ui, &mut detail)
                    .aria_label(tr("临时详细日志"))
                    .disabled(p.private || s.read_only)
                    .changed()
                {
                    *event = Some(SettingEvent::Detail(detail.then_some(Level::Debug)));
                }
            });
        });
    }
}

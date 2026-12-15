use super::{FileDialog, SettingEvent, Settings, Status, Ui, divider};
use crate::language::{self, tr};
use flowgo_core::diagnostics::{
    Level, Module,
    report::{Entry, Filter, Period, Report},
};
use std::sync::Arc;
mod logs;
mod overview;
pub(super) use overview::Overview;
pub use overview::RuntimeSnapshot;

#[derive(Default)]
pub(super) struct Logs {
    filter: Filter,
    report: Option<Arc<Report>>,
    loading: bool,
    page: usize,
    preview: bool,
    confirm: bool,
    dialog: bool,
    saving: bool,
    note: Option<String>,
}

impl Settings {
    pub fn open_logs(&mut self) -> SettingEvent {
        self.page = 4;
        self.filter.clear();
        self.confirm = None;
        self.error = None;
        self.log_view = Some(Logs {
            loading: true,
            ..Default::default()
        });
        SettingEvent::ReadLogs(Filter::default())
    }
    pub fn close_logs(&mut self) {
        self.log_view = None;
    }
    pub fn reading_logs(&self) -> bool {
        self.page == 4 && self.log_view.as_ref().is_some_and(|view| view.loading)
    }
    pub fn receive_logs(&mut self, result: Result<Report, String>) {
        if let Some(view) = self.log_view.as_mut().filter(|v| v.loading) {
            view.loading = false;
            match result {
                Ok(report) if report.filter == view.filter => view.report = Some(Arc::new(report)),
                Ok(_) => view.note = Some(tr("筛选条件已更改，请刷新。").into()),
                Err(e) => view.note = Some(e),
            }
        }
    }
    pub fn preview_report(&mut self) -> bool {
        let Some(view) = self.log_view.as_mut() else {
            return false;
        };
        view.preview = view.ready() && !view.confirm;
        view.preview
    }
    pub fn report_to_save(&self) -> Option<Arc<Report>> {
        let view = self.log_view.as_ref()?;
        if self.page != 4 || !view.preview || !view.saving || !view.ready() {
            return None;
        }
        view.report.clone()
    }
    pub fn finish_saving_report(&mut self, result: Result<(), String>) {
        if let Some(view) = self.log_view.as_mut().filter(|v| v.saving) {
            view.saving = false;
            view.note = Some(
                result
                    .err()
                    .unwrap_or_else(|| tr("已保存本地脱敏报告。").into()),
            );
        }
    }
    pub fn logs_cleared(&mut self, queued: bool) {
        if let Some(view) = self.log_view.as_mut() {
            view.reset();
            view.note = Some(
                if queued {
                    tr("已请求清空，请刷新核对。")
                } else {
                    tr("清空请求未送达，请重试。")
                }
                .into(),
            );
        }
    }
    pub(super) fn back_from_logs(&mut self) -> bool {
        let Some(view) = self.log_view.as_mut() else {
            return false;
        };
        if view.dialog || view.saving {
            return true;
        }
        if view.confirm {
            view.confirm = false;
        } else if view.preview {
            view.preview = false;
            view.note = None;
        } else {
            self.close_logs();
        }
        true
    }
    pub(super) fn logs_page(&mut self, ui: &mut Ui<'_>, s: &Status<'_>) -> Option<SettingEvent> {
        let writing = if self.draft.private {
            tr("隐私模式 · 暂停写入")
        } else if s.log_failed {
            tr("写入异常")
        } else if s.level.is_some() {
            tr("临时详细记录")
        } else if self.draft.errors {
            tr("写入正常 · 仅错误")
        } else {
            tr("日志写入已关闭")
        };
        let view = self.log_view.as_mut()?;
        let mut event = None;
        let mut back = false;
        let t = ui.theme();
        ui.column().fill().children(|ui| {
            ui.row()
                .w_fill()
                .h(64)
                .px(18)
                .items_center()
                .gap(10)
                .children(|ui| {
                    if ui
                        .button(tr("返回"))
                        .outline()
                        .disabled(view.dialog || view.saving)
                        .clicked()
                    {
                        back = true;
                    }
                    ui.column().w_fill().gap(2).children(|ui| {
                        ui.text(tr("隐私与诊断 · 本机日志")).muted().text_size(12);
                        ui.text(if view.preview {
                            tr("脱敏报告预览")
                        } else {
                            tr("本机日志筛选")
                        })
                        .font_semibold()
                        .text_size(20);
                    });
                    ui.text(tr("仅限本机 · 不自动上传"))
                        .text_color(crate::accent_text(t))
                        .text_size(12);
                });
            divider(ui);
            ui.column().fill().p(16).gap(10).children(|ui| {
                if let Some(note) = view.note.as_deref() {
                    ui.text(note)
                        .w_fill()
                        .text_size(12)
                        .truncate()
                        .tooltip(note);
                }
                if view.preview {
                    event = view.preview_ui(ui, &mut back);
                } else {
                    event = view.logs(ui, s, writing);
                }
            });
        });
        if back {
            self.back_from_logs();
        }
        event
    }
}

fn utc(stamp: u64, fmt: &str) -> String {
    i64::try_from(stamp)
        .ok()
        .and_then(|n| chrono::DateTime::from_timestamp(n, 0))
        .map(|dt| dt.format(fmt).to_string())
        .unwrap_or_else(|| "—".into())
}
impl Logs {
    fn reset(&mut self) {
        self.report = None;
        self.page = 0;
        self.preview = false;
        self.loading = false;
        self.confirm = false;
        self.note = None;
    }
    fn ready(&self) -> bool {
        !self.loading
            && self.filter.valid()
            && self
                .report
                .as_ref()
                .is_some_and(|v| v.filter == self.filter && !v.entries.is_empty())
    }
    fn preview_ui(&mut self, ui: &mut Ui<'_>, back: &mut bool) -> Option<SettingEvent> {
        let mut event = None;
        let report = self.report.as_ref()?;
        if self.dialog && ui.file_dialog_outcome("diagnostic-report").is_some() {
            self.dialog = false;
            if let Some(path) = ui
                .file_dialog_result("diagnostic-report")
                .and_then(|v| v.first())
            {
                self.saving = true;
                event = Some(SettingEvent::SaveReport(path.clone()));
            }
        }
        let theme = ui.theme();
        let narrow = ui.window_size().0 < 925.;
        ui.text(language::log_period(
            &utc(report.start, "%Y-%m-%d %H:%M:%S"),
            &utc(report.end, "%Y-%m-%d %H:%M:%S"),
        ))
        .mono()
        .text_size(13);
        ui.text(language::log_report(report.entries.len(), report.bytes))
            .font_semibold()
            .text_size(14);
        ui.text(tr(
            "仅含时间、版本、模块、级别、阶段、操作 ID、耗时、结果和错误码。",
        ))
        .text_size(12)
        .w_fill()
        .line_clamp(2)
        .muted();
        ui.column()
            .fill()
            .p(10)
            .rounded(10)
            .border(1, theme.border)
            .bg(theme.surface)
            .children(|ui| {
                let width = if narrow { 55 } else { 80 };
                ui.list(report.entries.len())
                    .row_height(if narrow { 104 } else { 88 })
                    .fill()
                    .show(|ui, i| {
                        let row = serde_json::to_string(&report.entries[i]).expect("typed report");
                        ui.column().w_fill().gap(0).children(|ui| {
                            for line in row.as_bytes().chunks(width) {
                                ui.text(std::str::from_utf8(line).unwrap_or_default())
                                    .mono()
                                    .text_size(12)
                                    .line_height(16);
                            }
                        });
                    });
            });
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            ui.text(if self.saving {
                tr("正在写入本机…")
            } else {
                tr("不含搜索词、路径、剪贴板或凭据")
            })
            .muted()
            .text_size(12)
            .w_fill()
            .truncate();
            if ui
                .button(tr("取消"))
                .outline()
                .disabled(self.dialog || self.saving)
                .clicked()
            {
                *back = true;
            }
            if ui
                .button(tr("保存到本机"))
                .primary()
                .disabled(self.dialog || self.saving || !self.ready())
                .clicked()
            {
                self.dialog = true;
                self.note = None;
                ui.show_file_dialog(
                    "diagnostic-report",
                    FileDialog::save_file()
                        .file_name("flowGo-report.jsonl")
                        .filter(tr("脱敏报告 JSONL"), &["jsonl"]),
                );
            }
        });
        event
    }
}

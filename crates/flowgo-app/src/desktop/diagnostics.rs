use super::*;
use flowgo_ui::language::tr;
mod runtime;
use flowgo_app::logging::report;
use flowgo_core::diagnostics::report::Filter;
pub(super) use runtime::Runtime;
use std::sync::mpsc::TryRecvError;

#[derive(Default)]
pub(super) struct Reports {
    generation: Generation,
    reading: Option<report::Answer>,
    saving: Option<Receiver<io::Result<()>>>,
}
impl Reports {
    pub(super) fn cancel(&mut self) {
        self.generation.cancel();
        self.reading = None;
    }
}
impl Desktop {
    pub(super) fn read_logs(&mut self, filter: Filter) {
        self.reports_io.cancel();
        if !self.settings.reading_logs() {
            return;
        }
        match self.log.report(filter, self.reports_io.generation.begin()) {
            Ok(rx) => self.reports_io.reading = Some(rx),
            Err(_) => self
                .settings
                .receive_logs(Err(tr("日志队列繁忙，请稍后刷新。").into())),
        }
    }
    pub(super) fn save_report(&mut self, path: PathBuf) {
        let Some(report) = self.settings.report_to_save() else {
            return;
        };
        if self.reports_io.saving.is_some() {
            self.settings
                .finish_saving_report(Err(tr("上一份报告仍在保存，请稍后重试。").into()));
            return;
        }
        let dir = self.root.join("logs");
        let (tx, rx) = mpsc::sync_channel(1);
        let start = thread::Builder::new()
            .name("flowgo-report-save".into())
            .spawn(move || {
                let _ = tx.try_send(report::save(&path, &dir, &report));
            });
        if start.is_ok() {
            self.reports_io.saving = Some(rx);
        } else {
            self.settings
                .finish_saving_report(Err(tr("无法启动报告写入任务。").into()));
        }
    }
    pub(super) fn poll_reports(&mut self, ui: &mut Ui<'_>) {
        if self.reports_io.reading.is_some() && !self.settings.reading_logs() {
            self.reports_io.cancel();
        }
        if let Some(rx) = &self.reports_io.reading {
            let result = match rx.try_recv() {
                Ok(result) => {
                    Some(result.map_err(|_| tr("无法读取本机日志，请检查目录和日志大小。").into()))
                }
                Err(TryRecvError::Disconnected) => Some(Err(tr("日志查询已中止，请刷新。").into())),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(answer) = result {
                self.reports_io.reading = None;
                self.settings.receive_logs(answer);
                ui.request_repaint();
            }
        }
        if let Some(rx) = &self.reports_io.saving {
            let result = match rx.try_recv() {
                Ok(result) => Some(result.map_err(|e| {
                    self.failure(
                        Module::Settings,
                        Stage::Commit,
                        Code::SaveFailed,
                        &e,
                        tr("请选择本机日志目录以外的新 JSONL 文件"),
                    )
                })),
                Err(TryRecvError::Disconnected) => Some(Err(tr("报告写入中断。").into())),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(answer) = result {
                self.reports_io.saving = None;
                self.settings.finish_saving_report(answer);
                ui.request_repaint();
            }
        }
        if self.reports_io.reading.is_some() || self.reports_io.saving.is_some() {
            ui.request_repaint_after(std::time::Duration::from_millis(60));
        }
    }
}

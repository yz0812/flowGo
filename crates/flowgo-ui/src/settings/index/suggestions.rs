use super::{SettingEvent, Ui, tr};
use flowgo_core::index::IndexSettings;
use flowgo_files::{FileView, tree::ExclusionSuggestion};
use std::{thread, time::Duration};

enum State {
    Loading(thread::JoinHandle<Vec<ExclusionSuggestion>>),
    Ready(Vec<(ExclusionSuggestion, bool)>),
    Failed,
}

pub(super) struct Panel {
    pub scope: IndexSettings,
    state: State,
}

impl Panel {
    pub fn start(files: &FileView, scope: &IndexSettings) -> Self {
        let view = files.clone();
        let config = scope.clone();
        let state = thread::Builder::new()
            .name("index-suggestions".into())
            .spawn(move || view.suggested_exclusions(&config))
            .map_or(State::Failed, State::Loading);
        Self {
            scope: scope.clone(),
            state,
        }
    }

    pub fn show(&mut self, ui: &mut Ui<'_>, event: &mut Option<SettingEvent>) -> bool {
        if matches!(&self.state, State::Loading(job) if job.is_finished())
            && let State::Loading(job) = std::mem::replace(&mut self.state, State::Failed)
            && let Ok(items) = job.join()
        {
            self.state = State::Ready(items.into_iter().map(|item| (item, false)).collect());
        }
        let mut close = false;
        ui.column().w_fill().p(14).gap(10).children(|ui| {
            let hint = match &self.state {
                State::Loading(_) => {
                    ui.request_repaint_after(Duration::from_millis(80));
                    tr("正在分析索引…")
                }
                State::Failed => tr("无法读取建议，请重试。"),
                State::Ready(rows) if rows.is_empty() => tr("当前索引中暂无建议排除项。"),
                State::Ready(_) => tr("按索引条目数列出常见缓存、依赖和构建目录。排除后将不再索引所选目录及其子目录，文件会保留。"),
            };
            ui.text(hint).text_size(12).muted().w_fill();
            if let State::Ready(rows) = &mut self.state {
                for (item, checked) in rows {
                    let path = item.path.to_string_lossy();
                    ui.row().w_fill().items_center().gap(10).children(|ui| {
                        ui.checkbox(checked, "").aria_label(path.as_ref());
                        ui.text(path.as_ref()).text_size(13).w_fill();
                        ui.text(crate::language::exclusion_entries(item.entries)).text_size(12).muted();
                    });
                }
            }
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                if ui.button(tr("取消")).outline().small().clicked() {
                    close = true;
                }
                if let State::Ready(rows) = &self.state
                    && !rows.is_empty()
                    && ui.button(tr("添加所选")).primary().small()
                        .disabled(!rows.iter().any(|(_, checked)| *checked)).clicked()
                {
                    let paths = rows.iter().filter(|(_, checked)| *checked)
                        .map(|(item, _)| item.path.clone()).collect();
                    *event = Some(SettingEvent::IndexExclude(paths));
                    close = true;
                }
            });
        });
        close
    }
}

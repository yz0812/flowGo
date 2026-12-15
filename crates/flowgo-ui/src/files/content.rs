use super::*;
use flowgo_files::text::{Content, Report};
use std::path::Path;

fn scope_label(spec: &Content) -> String {
    if let Some(folder) = &spec.filter.folder {
        language::folder_level(&spec.directory.join(&folder.relative).display().to_string())
    } else {
        spec.directory.display().to_string()
    }
}

#[derive(Default)]
pub(super) struct Session {
    regex: bool,
    running: bool,
    report: Option<Report>,
    selected: Option<usize>,
}
impl Session {
    pub(super) fn clear(&mut self) {
        self.running = false;
        self.report = None;
        self.selected = None;
    }
}

impl Browser {
    pub fn accept_text(&mut self, result: Result<Report, Error>) {
        self.content.clear();
        match result {
            Ok(report) => {
                self.content.selected = (!report.lines.is_empty()).then_some(0);
                self.content.report = Some(report);
            }
            Err(e) => self.notice = Some(language::query_error(e)),
        }
    }

    pub(super) fn show_content(
        &mut self,
        ui: &mut Ui<'_>,
        view: &FileView,
        gated: bool,
    ) -> Option<Intent> {
        let t = ui.theme();
        let before = self.request.input.clone();
        let spec = Content::parse(&self.request, view);
        let state = &mut self.content;
        let narrow = ui.window_size().0 < 1050.;
        let mut start = false;
        let mut cancel = false;
        let mut clear = false;
        let mut changed = false;
        let mut settings = false;
        let mut tab = None;
        if !gated && ui.take_key(Key::Escape) {
            if state.running {
                clear = true;
            } else {
                cancel = true;
            }
        }
        ui.column().fill().bg(t.background).children(|ui| {
            ui.row()
                .w_fill()
                .gap(5)
                .px(12)
                .h(40)
                .items_center()
                .children(|ui| {
                    for i in 0..self.tabs.len().max(1) {
                        let b = ui.button((i + 1).to_string());
                        if (if i == self.tab {
                            b.primary()
                        } else {
                            b.outline()
                        })
                        .clicked()
                        {
                            tab = Some(Intent::Tab(i))
                        }
                    }
                    if self.tabs.len() < 8 && ui.button("+").tooltip(tr("新建标签")).clicked() {
                        tab = Some(Intent::Tab(self.tabs.len().max(1)))
                    }
                    if self.tabs.len() > 1 && ui.button("×").clicked() {
                        tab = Some(Intent::CloseTab)
                    }
                });
            ui.column()
                .w_fill()
                .p(14)
                .gap(10)
                .bg(t.surface)
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(10).children(|ui| {
                        ui.icon(Icon::Zap).text_color(t.accent).size(16);
                        ui.text(tr("专业文件搜索 · 按需正文"))
                            .font_bold()
                            .text_size(13);
                        ui.text_input(&mut self.request.input)
                            .max_length(1024)
                            .w_fill()
                            .autofocus()
                            .clearable()
                            .aria_label(tr("正文查找"));
                        if state.running {
                            clear |= ui.button(tr("取消查找")).outline().clicked();
                        } else {
                            start |= ui
                                .button(tr("手动开始读取"))
                                .primary()
                                .disabled(spec.is_err() || gated)
                                .clicked();
                        }
                        clear |= ui
                            .button(tr("清除结果"))
                            .outline()
                            .disabled(state.report.is_none() && !state.running)
                            .clicked();
                    });
                    ui.row().w_fill().items_center().gap(12).children(|ui| {
                        if ui
                            .button(if state.regex {
                                tr("正则逐行 · 开启")
                            } else {
                                tr("正则逐行 · 关闭")
                            })
                            .outline()
                            .small()
                            .clicked()
                        {
                            state.regex = !state.regex;
                            changed = true;
                        }
                        ui.text(tr("单文件 ≤ 512 KiB    总量 ≤ 4 MiB    不保存正文"))
                            .text_size(12)
                            .muted();
                        ui.spacer();
                        ui.text(if state.running {
                            tr("正在读取…")
                        } else if state.report.is_some() {
                            tr("本次查找已完成")
                        } else {
                            tr("等待手动确认")
                        })
                        .text_size(12)
                        .text_color(t.accent);
                    });
                });
            ui.row().h(1).w_fill().bg(t.border).children(|_| {});
            ui.row().fill().children(|ui| {
                ui.column()
                    .w(if narrow { 156 } else { 208 })
                    .h_fill()
                    .bg(t.muted)
                    .p(12)
                    .gap(8)
                    .children(|ui| {
                        heading(ui, tr("限定索引目录"));
                        if let Ok(spec) = &spec {
                            ui.text(scope_label(spec))
                                .text_size(12)
                                .w_fill()
                                .line_clamp(4)
                                .tooltip(scope_label(spec));
                            heading(ui, tr("匹配规则"));
                            ui.text(&spec.filter.input)
                                .text_size(12)
                                .w_fill()
                                .line_clamp(4);
                        } else {
                            ui.text(tr("请用 @别名 限定目录")).text_size(12).w_fill();
                        }
                        ui.text(tr("跳过二进制、敏感配置、构建产物和无权读取的文件。"))
                            .muted()
                            .text_size(12)
                            .w_fill();
                        heading(ui, tr("隐私"));
                        ui.text(tr("匹配行只留在本次窗口内。关闭窗口或清除结果即释放。"))
                            .muted()
                            .text_size(12)
                            .w_fill();
                        ui.spacer();
                        settings = ui.button(tr("索引设置")).outline().clicked();
                        cancel |= ui.button(tr("返回名称搜索")).outline().clicked();
                    });
                split(ui);
                ui.column().fill().children(|ui| {
                    if let Some(report) = &state.report {
                        let columns = [
                            TableColumn::new(tr("文件")).w(130).resizable(),
                            TableColumn::new(tr("行号")).w(62),
                            TableColumn::new(tr("逐行匹配内容")).w_fill(),
                            TableColumn::new(tr("所在目录")).w(128).resizable(),
                        ];
                        ui.table(&columns, report.lines.len())
                            .selected(&mut state.selected)
                            .row_height(34)
                            .h_fill()
                            .show(|row, i| {
                                let line = &report.lines[i];
                                row.text(
                                    line.path.file_name().unwrap_or_default().to_string_lossy(),
                                )
                                .truncate()
                                .text_size(13)
                                .font_semibold();
                                row.text(line.number).text_size(12);
                                row.text(&line.snippet).mono().text_size(12).truncate();
                                row.text(
                                    line.path
                                        .parent()
                                        .unwrap_or_else(|| Path::new(""))
                                        .display(),
                                )
                                .text_size(12)
                                .truncate();
                                row.tooltip(line.path.display());
                            });
                        ui.column().w_fill().p(12).gap(5).children(|ui| {
                            ui.text(language::content_stats(
                                report.lines.len(),
                                report.files,
                                report.skipped,
                                report.bytes,
                            ))
                            .w_fill()
                            .text_size(12);
                            if report.cached > 0 {
                                ui.text(format!(
                                    "{} · {}",
                                    if language::english() {
                                        "From local text index"
                                    } else {
                                        "复用本机正文索引"
                                    },
                                    report.cached
                                ))
                                .text_size(12)
                                .muted();
                            }
                            if report.truncated {
                                ui.text(tr("已达预算或候选上限，结果不完整。"))
                                    .text_color(t.danger)
                                    .text_size(12);
                            }
                            if report.skipped > 0 {
                                ui.text(tr("部分文件不可读、类型不支持或超过上限。"))
                                    .text_size(12)
                                    .muted();
                            }
                        });
                    } else {
                        let size = if narrow { 370 } else { 512 };
                        ui.column().fill().center().children(|ui| {
                            ui.column()
                                .w(size)
                                .bg(t.surface)
                                .border(1, t.border)
                                .rounded(16)
                                .p(20)
                                .gap(16)
                                .children(|ui| {
                                    ui.text(if state.running {
                                        tr("正在逐行查找…")
                                    } else {
                                        tr("按需正文查找确认（仅限本次会话）")
                                    })
                                    .font_bold()
                                    .text_size(16);
                                    if let Some(msg) = &self.notice {
                                        ui.text(msg).text_color(t.danger).w_fill();
                                    }
                                    match &spec {
                                        Err(e) => {
                                            ui.text(language::query_error(*e))
                                                .text_color(t.danger)
                                                .w_fill();
                                        }
                                        Ok(spec) => {
                                            ui.column()
                                                .w_fill()
                                                .bg(t.muted)
                                                .rounded(10)
                                                .p(14)
                                                .gap(8)
                                                .children(|ui| {
                                                    ui.text(language::content_scope(&scope_label(
                                                        spec,
                                                    )))
                                                    .w_fill()
                                                    .line_clamp(3)
                                                    .text_size(13);
                                                    ui.text(language::content_filter(
                                                        &spec.filter.input,
                                                    ))
                                                    .w_fill()
                                                    .line_clamp(2)
                                                    .text_size(13);
                                                    ui.text(tr(
                                                        "最多检查 1000 个候选，返回 200 条匹配。",
                                                    ))
                                                    .w_fill()
                                                    .text_size(13);
                                                    ui.text(tr(
                                                        "可复用已授权的本机正文索引。本次查询不写入匹配内容。",
                                                    ))
                                                    .w_fill()
                                                    .text_size(13);
                                                });
                                        }
                                    }
                                    ui.row().w_fill().items_center().children(|ui| {
                                        cancel |= ui.button(tr("取消")).outline().clicked();
                                        ui.spacer();
                                        start |= ui
                                            .button(tr("手动开始读取"))
                                            .primary()
                                            .disabled(state.running || gated || spec.is_err())
                                            .clicked();
                                    });
                                });
                        });
                    }
                });
                if !narrow {
                    split(ui);
                    ui.column()
                        .w(262)
                        .h_fill()
                        .bg(t.surface)
                        .p(14)
                        .gap(13)
                        .children(|ui| {
                            ui.text(tr("行上下文（只读）"))
                                .font_semibold()
                                .text_size(13);
                            let line = state
                                .report
                                .as_ref()
                                .and_then(|r| state.selected.and_then(|i| r.lines.get(i)));
                            if let Some(line) = line {
                                ui.text(language::content_line(
                                    &line.path.display().to_string(),
                                    line.number,
                                ))
                                .w_fill()
                                .text_size(12)
                                .muted();
                                ui.scroll().fill().children(|ui| {
                                    ui.text(&line.snippet).mono().text_size(12).w_fill();
                                });
                            } else {
                                ui.text(tr("手动开始后，选择匹配行可在这里查看文本。"))
                                    .text_size(12)
                                    .muted()
                                    .w_fill();
                            }
                        });
                }
            });
        });
        if tab.is_some() {
            return tab;
        }
        if cancel {
            self.request.input = spec.map(|s| s.filter.input).unwrap_or_default();
        }
        if cancel || clear || changed || before != self.request.input {
            self.invalidate();
            return Some(Intent::Query);
        }
        if settings {
            return Some(Intent::Settings);
        }
        if start && !gated && !state.running {
            state.clear();
            state.running = true;
            self.notice = None;
            return Some(Intent::ReadText(state.regex));
        }
        None
    }
}

use super::*;

const MODULES: [(Option<Module>, &str); 8] = [
    (None, "全部模块"),
    (Some(Module::Desktop), "桌面"),
    (Some(Module::Settings), "设置"),
    (Some(Module::Provider), "应用来源"),
    (Some(Module::Action), "操作"),
    (Some(Module::Index), "文件索引"),
    (Some(Module::Mcp), "只读 MCP"),
    (Some(Module::Search), "搜索"),
];
const LEVELS: [(Option<Level>, &str); 5] = [
    (None, "全部级别"),
    (Some(Level::Error), "ERROR"),
    (Some(Level::Warn), "WARN"),
    (Some(Level::Info), "INFO"),
    (Some(Level::Debug), "DEBUG"),
];
const TIMES: [(Period, &str); 4] = [
    (Period::QuarterHour, "15 分钟"),
    (Period::Hour, "1 小时"),
    (Period::Day, "24 小时"),
    (Period::Week, "7 天"),
];
fn level(value: Level) -> &'static str {
    LEVELS
        .iter()
        .find(|(v, _)| *v == Some(value))
        .map_or("—", |v| v.1)
}
fn module(value: Module) -> &'static str {
    MODULES
        .iter()
        .find(|(v, _)| *v == Some(value))
        .map_or("—", |v| v.1)
}

fn row(ui: &mut Ui<'_>, item: &Entry, narrow: bool) {
    let t = ui.theme();
    let time = utc(item.utc_s, "%m-%d %H:%M:%S");
    let code = item
        .event
        .map_or_else(|| tr("成功").into(), |v| format!("{v:?}"));
    let duration = format!("{:?} · {} ms", item.stage, item.elapsed_ms);
    let details = if let Some(os) = item.os_error {
        language::log_os_error(&code, os)
    } else {
        code.clone()
    };
    ui.row()
        .px(8)
        .h(36)
        .w_fill()
        .gap(6)
        .items_center()
        .children(|ui| {
            ui.text(&time)
                .mono()
                .w(108)
                .text_size(12)
                .tooltip(utc(item.utc_s, "%Y-%m-%d %H:%M:%S UTC"));
            ui.text(tr(module(item.module))).w(57).text_size(12);
            ui.text(level(item.level))
                .w(48)
                .text_size(12)
                .font_semibold()
                .text_color(if item.level == Level::Error {
                    t.danger
                } else {
                    crate::accent_text(t)
                });
            if !narrow {
                ui.text(format!("{:?}", item.stage))
                    .w(80)
                    .text_size(12)
                    .tooltip(&duration);
            }
            ui.text(&code)
                .w_fill()
                .truncate()
                .text_size(12)
                .tooltip(format!("{duration} · {details}"));
            ui.text(&item.operation[..10])
                .mono()
                .w(84)
                .text_size(12)
                .tooltip(&item.operation);
        });
}
impl Logs {
    fn filters(&mut self, ui: &mut Ui<'_>, narrow: bool) -> Option<SettingEvent> {
        let before = self.filter.clone();
        let mut request = false;
        let fields = |ui: &mut Ui<'_>, filter: &mut Filter| {
            ui.select(
                &mut filter.period,
                &TIMES.map(|(key, name)| (key, tr(name))),
            )
            .w(if language::english() { 112 } else { 98 })
            .aria_label(tr("日志时间范围"));
            ui.select(
                &mut filter.module,
                &MODULES.map(|(key, name)| (key, tr(name))),
            )
            .w(if language::english() { 148 } else { 112 })
            .aria_label(tr("日志模块"));
            ui.select(
                &mut filter.level,
                &LEVELS.map(|(key, name)| (key, tr(name))),
            )
            .w(120)
            .aria_label(tr("日志级别"));
        };
        if narrow {
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                fields(ui, &mut self.filter);
            });
        }
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            if !narrow {
                fields(ui, &mut self.filter);
            }
            ui.text_input(&mut self.filter.operation)
                .max_length(32)
                .w_fill()
                .clearable()
                .placeholder(tr("操作 ID 或前缀"))
                .aria_label(tr("日志操作 ID"));
            if ui
                .button(tr("刷新"))
                .outline()
                .disabled(self.loading || !self.filter.valid())
                .clicked()
            {
                request = true;
            }
        });
        if self.filter != before {
            self.reset();
        }
        if request && self.filter.valid() {
            self.reset();
            self.loading = true;
            return Some(SettingEvent::ReadLogs(self.filter.clone()));
        }
        None
    }
    pub(super) fn logs(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        writing: &str,
    ) -> Option<SettingEvent> {
        let t = ui.theme();
        let narrow = ui.window_size().0 < 934.;
        ui.row().w_fill().items_center().gap(10).children(|ui| {
            ui.text(writing)
                .font_semibold()
                .text_size(13)
                .text_color(if s.log_failed {
                    t.danger
                } else {
                    crate::accent_text(t)
                });
            ui.text(language::log_dropped(s.dropped))
                .muted()
                .text_size(12);
            ui.spacer();
            ui.text(tr("最多 7 天 · 20 MiB")).muted().text_size(12);
        });
        let mut event = self.filters(ui, narrow);
        let per_page = if ui.window_size().1 < 605. { 4 } else { 8 };
        let count = self.report.as_ref().map_or(0, |r| r.entries.len());
        let pages = count.div_ceil(per_page).max(1);
        self.page = self.page.min(pages - 1);
        ui.column()
            .fill()
            .bg(t.surface)
            .border(1, t.border)
            .rounded(10)
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .h(32)
                    .px(8)
                    .gap(6)
                    .items_center()
                    .children(|ui| {
                        for (title, width) in
                            [(tr("时间 UTC"), 108), (tr("模块"), 57), (tr("级别"), 48)]
                        {
                            ui.text(title).text_size(12).muted().w(width);
                        }
                        if !narrow {
                            ui.text(tr("阶段")).text_size(12).muted().w(80);
                        }
                        ui.text(tr("错误码")).text_size(12).muted().w_fill();
                        ui.text(tr("操作 ID")).w(84).text_size(12).muted();
                    });
                divider(ui);
                if let Some(report) = self.report.as_ref().filter(|r| !r.entries.is_empty()) {
                    let start = self.page * per_page;
                    ui.key(self.page, |ui| {
                        ui.list(per_page.min(count - start))
                            .fill()
                            .row_height(36)
                            .show(|ui, i| {
                                row(ui, &report.entries[start + i], narrow);
                            });
                    });
                } else {
                    let msg = if !self.filter.valid() {
                        tr("操作 ID 只能包含十六进制字符。")
                    } else if self.loading {
                        tr("正在读取本机日志…")
                    } else if self.report.is_some() {
                        tr("此时间范围内没有匹配记录。")
                    } else {
                        tr("请刷新以应用筛选条件。")
                    };
                    ui.column().center().fill().children(|ui| {
                        ui.text(msg).text_size(13).muted();
                    });
                }
            });
        if let Some(report) = &self.report
            && report.skipped > 0
        {
            ui.text(language::log_skipped(report.skipped))
                .text_size(12)
                .muted();
        }
        if self.confirm {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                ui.text(tr("清空全部本机诊断日志？"))
                    .font_semibold()
                    .text_size(13)
                    .w_fill();
                if ui.button(tr("取消")).outline().clicked() {
                    self.confirm = false;
                }
                if ui.button(tr("确认清空日志")).danger().clicked() {
                    self.reset();
                    event = Some(SettingEvent::ClearLogs);
                }
            });
        } else {
            ui.row().w_fill().items_center().gap(6).children(|ui| {
                if ui
                    .button(tr("上一页"))
                    .small()
                    .outline()
                    .disabled(self.page == 0)
                    .clicked()
                {
                    self.page = self.page.saturating_sub(1);
                }
                ui.text(language::log_page(self.page + 1, pages, count))
                    .text_size(12)
                    .muted();
                if ui
                    .button(tr("下一页"))
                    .small()
                    .outline()
                    .disabled(self.page + 1 >= pages)
                    .clicked()
                {
                    self.page += 1;
                }
                ui.spacer();
                if ui.button(tr("打开目录")).small().outline().clicked() {
                    event = Some(SettingEvent::OpenLogs);
                }
                if ui
                    .button(tr("清空"))
                    .small()
                    .outline()
                    .disabled(self.loading)
                    .clicked()
                {
                    self.confirm = true;
                }
                if ui
                    .button(tr("脱敏预览"))
                    .small()
                    .primary()
                    .disabled(!self.ready())
                    .clicked()
                {
                    self.preview = true;
                    self.note = None;
                }
            });
        }
        event
    }
}

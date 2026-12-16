use super::*;
use flowgo_core::Language;
use flowgo_core::recovery::{Mode, Summary};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Point(usize),
    Basic,
}

pub(in crate::settings) struct Points {
    mode: Mode,
    rows: Vec<Summary>,
    review: Option<Choice>,
    message: Option<String>,
}

impl Settings {
    pub fn show_recovery(&mut self, mode: Mode, rows: Vec<Summary>, message: Option<String>) {
        self.filter.clear();
        self.page = 4;
        self.close_overview();
        self.close_logs();
        self.repair = None;
        self.confirm = None;
        self.points = Some(Points {
            mode,
            rows,
            review: None,
            message,
        });
    }
    pub fn close_recovery(&mut self) {
        self.points = None;
    }
    pub fn recovery_open(&self) -> bool {
        self.page == 4 && self.points.is_some()
    }
    pub fn protected_start(&self) -> bool {
        self.points.as_ref().is_some_and(|v| v.mode != Mode::Normal)
    }
    pub fn recovery_choice(&self) -> Option<Choice> {
        if self.page != 4 || self.log_view.is_some() {
            return None;
        }
        self.points.as_ref()?.review
    }
    pub fn preview_recovery(&mut self, choice: Choice) -> bool {
        let Some(v) = self.points.as_mut() else {
            return false;
        };
        if self.page != 4 || self.log_view.is_some() || !v.can_preview(choice) {
            return false;
        }
        v.review = Some(choice);
        true
    }
    pub fn recovery_failed(&mut self, message: String) {
        if let Some(v) = &mut self.points {
            v.message = Some(message);
            v.review = None;
        }
    }
    pub(in crate::settings) fn back_from_recovery(&mut self) -> bool {
        let Some(v) = self.points.as_mut() else {
            return false;
        };
        if v.review.take().is_none() {
            self.close_recovery();
        }
        true
    }
    pub(in crate::settings) fn recovery_page(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
    ) -> Option<SettingEvent> {
        let v = self.points.as_mut()?;
        let t = ui.theme();
        let mut back = false;
        let mut preview = None;
        let mut event = None;
        let mut logs = false;
        let title = if v.review.is_some() {
            tr("恢复变更确认")
        } else {
            match v.mode {
                Mode::Normal => tr("本机恢复点"),
                Mode::Newer => tr("新版配置受保护"),
                Mode::Recovered => tr("配置已恢复"),
                Mode::Manual => tr("手动安全模式"),
                _ => tr("启动安全模式与本机恢复点"),
            }
        };
        ui.column().fill().children(|ui| {
            ui.row()
                .w_fill()
                .h(66)
                .px(18)
                .gap(10)
                .items_center()
                .children(|ui| {
                    if ui.button(tr("返回")).outline().clicked() {
                        back = true;
                    }
                    ui.column().w_fill().gap(2).children(|ui| {
                        ui.text(tr("隐私与诊断 · 数据恢复")).text_size(12).muted();
                        ui.text(title)
                            .font_semibold()
                            .text_size(20)
                            .w_fill()
                            .truncate();
                    });
                    if s.read_only {
                        ui.text(tr("只读安全模式"))
                            .font_semibold()
                            .text_size(12)
                            .text_color(crate::accent_text(t));
                    }
                });
            divider(ui);
            let compact = v.review.is_some() && ui.window_size().1 < 605.;
            ui.scroll().fill().children(|ui| {
                ui.column()
                    .w_fill()
                    .gap(if compact { 8 } else { 14 })
                    .px(18)
                    .py(if compact { 8 } else { 18 })
                    .children(|ui| {
                        if let Some(message) = &v.message {
                            ui.text(message)
                                .text_color(t.danger)
                                .text_size(13)
                                .w_fill()
                                .line_clamp(4);
                        }
                        if let Some(choice) = v.review {
                            v.preview(ui, choice, compact);
                        } else {
                            preview = v.list(ui);
                        }
                    });
            });
            divider(ui);
            ui.row()
                .w_fill()
                .px(16)
                .h(62)
                .gap(8)
                .items_center()
                .children(|ui| {
                    if let Some(choice) = v.review {
                        ui.spacer();
                        if ui.button(tr("取消")).outline().clicked() {
                            back = true;
                        }
                        let allow = v.can_preview(choice)
                            && match v.mode {
                                Mode::Normal => !s.read_only,
                                Mode::Corrupt => s.read_only && s.damaged,
                                _ => false,
                            };
                        if ui
                            .button(tr("确认恢复"))
                            .primary()
                            .disabled(!allow)
                            .clicked()
                        {
                            event = Some(SettingEvent::Restore(choice));
                        }
                        return;
                    }
                    if v.mode == Mode::Corrupt && ui.button(tr("新建基础配置")).outline().clicked()
                    {
                        preview = Some(Choice::Basic);
                    }
                    if ui.button(tr("打开本机日志")).outline().clicked() {
                        logs = true;
                    }
                    ui.spacer();
                    if s.read_only && ui.button(tr("退出")).outline().clicked() {
                        event = Some(SettingEvent::Quit);
                    }
                    if ui
                        .button(if s.read_only {
                            tr("继续只读")
                        } else {
                            tr("关闭")
                        })
                        .primary()
                        .clicked()
                    {
                        back = true;
                    }
                });
        });
        if back {
            self.back_from_recovery();
        } else if let Some(choice) = preview {
            self.preview_recovery(choice);
        }
        if logs {
            return Some(self.open_logs());
        }
        event
    }
}
fn home_name(home: Home) -> &'static str {
    match home {
        Home::Grid => tr("收藏宫格"),
        Home::List => tr("命令列表"),
        Home::Minimal => tr("极简首页"),
    }
}

impl Points {
    fn can_preview(&self, choice: Choice) -> bool {
        match (self.mode, choice) {
            (Mode::Corrupt | Mode::Normal, Choice::Point(i)) => i < self.rows.len(),
            (Mode::Corrupt, Choice::Basic) => true,
            _ => false,
        }
    }
    fn list(&self, ui: &mut Ui<'_>) -> Option<Choice> {
        let mut selected = None;
        let t = ui.theme();
        let detail = match self.mode {
            Mode::Normal => tr(
                "仅恢复语言、外观、首页、窗口行为、热键、收藏和别名。请先预览，确认后会保留当前配置的恢复点。",
            ),
            Mode::Corrupt => tr(
                "检测到配置损坏。已暂停扩展来源、历史记录与配置写入，可选择本机恢复点或继续只读。",
            ),
            Mode::Newer => tr(
                "此配置来自更高版本，当前程序无法读取。已禁止降级和覆盖，请使用兼容的新版本打开。",
            ),
            Mode::Manual => {
                tr("本次启动跳过已保存的设置和授权。退出后正常启动即可重新使用原配置。")
            }
            Mode::Recovered => {
                tr("已保留损坏原件并写入基础配置。当前会话仍为只读，请彻底退出 flowGo 并重新启动。")
            }
            Mode::Unavailable => {
                tr("无法安全读取配置，已保留原文件。请检查数据目录权限、文件大小及占用状态后重试。")
            }
        };
        ui.column()
            .w_fill()
            .rounded(10)
            .border(1, t.border)
            .bg(t.surface)
            .p(14)
            .children(|ui| {
                ui.text(detail).text_size(14).w_fill().line_clamp(4);
            });
        if matches!(self.mode, Mode::Normal | Mode::Corrupt) {
            group(ui, tr("最近 5 个可用恢复点"), |ui| {
                if self.rows.is_empty() {
                    settings_row(
                        ui,
                        tr("没有可用的恢复点"),
                        tr("保存新的配置版本时会保留更改前的基础设置。"),
                        68,
                        |_| {},
                    );
                }
                for (i, item) in self.rows.iter().enumerate() {
                    if i > 0 {
                        divider(ui);
                    }
                    let name = crate::settings::manager::display_date(item.saved);
                    let detail =
                        language::restore_list(home_name(item.home), item.favorites, item.aliases);
                    settings_row(ui, &name, &detail, 60, |ui| {
                        if ui.button(tr("预览")).outline().small().clicked() {
                            selected = Some(Choice::Point(i));
                        }
                    });
                }
            });
            ui.text(tr(
                "本地恢复点不含文件索引、历史、目录授权、启动参数或凭据。",
            ))
            .text_size(12)
            .muted()
            .w_fill()
            .line_clamp(2);
        } else {
            group(ui, tr("当前会话"), |ui| {
                for (i, (label, state)) in [
                    (tr("基础应用搜索与启动"), tr("可用")),
                    (tr("本地诊断日志"), tr("可查看")),
                    (tr("配置保存、历史和索引更新"), tr("已停止")),
                    (tr("剪贴板、书签与 MCP 服务"), tr("已停用")),
                ]
                .into_iter()
                .enumerate()
                {
                    if i > 0 {
                        divider(ui);
                    }
                    settings_row(ui, label, "", 52, |ui| {
                        ui.text(state).muted().text_size(13);
                    });
                }
            });
        }
        selected
    }
    fn preview(&self, ui: &mut Ui<'_>, choice: Choice, compact: bool) {
        let basic = Summary::new(&Preferences::safe_start(), 0);
        let point = match choice {
            Choice::Point(i) => &self.rows[i],
            Choice::Basic => &basic,
        };
        let title = if choice == Choice::Basic {
            tr("基础配置").to_string()
        } else {
            language::restore_date(&crate::settings::manager::display_date(point.saved))
        };
        let selected_language = match point.language {
            Language::System => tr("跟随系统"),
            Language::SimplifiedChinese => tr("简体中文"),
            Language::English => "English",
        };
        let appearance = match point.appearance {
            Appearance::Light => tr("浅色"),
            Appearance::Dark => tr("深色"),
            Appearance::System => tr("跟随系统"),
        };
        group(ui, &title, |ui| {
            for (i, (label, desc)) in [
                (
                    tr("外观和首页"),
                    format!("{appearance} · {}", home_name(point.home)),
                ),
                (tr("界面语言"), selected_language.to_owned()),
                (tr("唤醒热键"), point.shortcut.label().to_owned()),
                (
                    tr("收藏和分类"),
                    language::restore_favorites(point.favorites, point.categories),
                ),
                (tr("别名"), language::restore_aliases(point.aliases)),
            ]
            .into_iter()
            .enumerate()
            {
                if i > 0 {
                    divider(ui);
                }
                settings_row(ui, label, "", if compact { 35 } else { 48 }, |ui| {
                    ui.text(desc).text_size(13).muted();
                });
            }
        });
        let note = if self.mode == Mode::Corrupt {
            tr(
                "原文件将单独保留在本机 quarantine 目录，可能包含原有私密设置。重启后使用隐私模式，不恢复历史、目录与账号授权、启动参数或开机启动。",
            )
        } else {
            tr(
                "保留当前隐私设置、授权、历史、启动配置与开机启动选项。仅替换上述基础设置，热键冲突或保存失败时保留原配置。",
            )
        };
        ui.text(note).w_fill().line_clamp(5).text_size(13);
    }
}

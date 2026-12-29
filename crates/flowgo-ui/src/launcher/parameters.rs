//! Keep the complete input for routing, but expose only the editable suffix
//! to the text field once the user has entered a parameter provider.
use super::{Icon, Launcher, Preferences, Ui, tool_button, tr};
use flowgo_core::parameters::ParameterInput;

pub(super) struct Header {
    prefix: usize,
    title: String,
    github: bool,
}

impl Header {
    pub(super) fn hint(&self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        ui.row()
            .w_fill()
            .h(32)
            .px(18)
            .gap(8)
            .items_center()
            .bg(t.secondary)
            .children(|ui| {
                let text = if self.github {
                    tr("空格进入参数模式，清空后按退格退出")
                } else {
                    tr("临时参数仅用于本次启动，按回车运行，清空后按退格退出")
                };
                ui.text(text)
                    .w_fill()
                    .text_color(crate::accent_text(t))
                    .text_size(12)
                    .truncate()
                    .tooltip(text);
                if self.github {
                    ui.text(tr("gh + 空格"))
                        .mono()
                        .text_size(12)
                        .text_color(crate::accent_text(t));
                }
            });
    }
    fn chip(&self, ui: &mut Ui<'_>) -> bool {
        let t = ui.theme();
        let mut close = false;
        ui.row()
            .h(32)
            .rounded(8)
            .border(1, t.border)
            .bg(t.secondary)
            .items_center()
            .px(5)
            .children(|ui| {
                let label = if self.title.chars().count() > 12 {
                    format!("{}…", self.title.chars().take(11).collect::<String>())
                } else {
                    self.title.clone()
                };
                ui.text(&label)
                    .text_color(crate::accent_text(t))
                    .font_semibold()
                    .text_size(13)
                    .tooltip(&self.title);
                close = tool_button(ui, Icon::Close, tr("退出参数模式"), false);
            });
        close
    }
}

impl Launcher {
    pub fn parameter_input<'a>(&'a self, p: &'a Preferences) -> Option<ParameterInput<'a>> {
        if self.filter != 0 || self.location.is_some() {
            return None;
        }
        p.parameter_input(&self.query)
    }
    pub(super) fn parameter_header(&self, p: &Preferences) -> Option<Header> {
        let input = self.parameter_input(p)?;
        let github = input.target.is_none();
        Some(Header {
            prefix: self.query.len() - input.text.len(),
            title: if github {
                "GitHub".into()
            } else {
                crate::language::parameters(input.alias)
            },
            github,
        })
    }
    pub(super) fn leave_parameters(&mut self, input: &Header) {
        self.query.truncate(input.prefix - 1);
        self.selection = None;
        self.focus = true;
        self.select_all = false;
        self.cursor_end = true;
        self.interrupt_quick();
    }
    pub(super) fn search_input(
        &mut self,
        ui: &mut Ui<'_>,
        scope: Option<&Header>,
        input_size: i32,
    ) -> (bool, bool, bool) {
        let mut changed = false;
        let mut offset = 0;
        if let Some(header) = scope {
            if header.chip(ui) && self.menu.is_none() {
                self.leave_parameters(header);
                changed = true;
            } else {
                offset = header.prefix;
            }
        }
        let mut suffix = (offset != 0).then(|| self.query.split_off(offset));
        let value = suffix.as_mut().unwrap_or(&mut self.query);
        let label = match scope {
            Some(header) if header.github => tr("搜索 GitHub"),
            Some(_) => tr("输入临时参数"),
            None if self.location.is_some() => tr("仅在当前目录筛选名称"),
            None => tr("搜索应用、文件或命令"),
        };
        let mut theme = ui.theme();
        theme.font_size = input_size.clamp(16, 21) as f32;
        let input = ui.key("launcher-text", |ui| {
            ui.with_theme(theme, |ui| {
                // Keep the editable area and caret fixed when system contrast changes.
                ui.row()
                    .w_fill()
                    .h(40)
                    .items_center()
                    .when(crate::contrast::active(theme), |r| {
                        r.rounded(6)
                            .border(1, theme.border)
                            .focus_within(|s| s.ring(2, theme.ring))
                    })
                    .children(|ui| {
                        ui.text_input(value)
                            .aria_label(label)
                            .w_fill()
                            .large()
                            .unframed()
                            .when(self.menu.is_some(), |input| input.read_only())
                            .autofocus()
                            .max_length(1024usize.saturating_sub(offset))
                            .response()
                    })
            })
        });
        // An input without a context menu of its own gets the built-in edit menu,
        // which the launcher is too short to show. Claim it with a response that
        // never carries the right click, so that no empty panel opens instead.
        let secondary_clicked = input.secondary_clicked();
        if !secondary_clicked {
            self.search_box = Some(input);
        }
        if let Some(target) = &self.search_box {
            ui.context_menu(target).children(|_| ());
        }
        if self.focus && self.menu.is_none() {
            ui.focus(&input);
            if self.select_all {
                ui.select_text(&input, 0..value.len());
            } else if self.cursor_end {
                ui.select_text(&input, value.len()..value.len());
            }
            self.cursor_end = false;
            self.select_all = false;
            self.focus = false;
        }
        if let Some(suffix) = suffix {
            self.query.push_str(&suffix);
        }
        self.selection = ui.text_selection(&input).map(|s| {
            let range = s.range();
            (range.start + offset)..(range.end + offset)
        });
        (input.focused(), changed || input.changed(), secondary_clicked)
    }
}

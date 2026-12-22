//! A short-lived local tool view. It owns only the active conversion, never
//! sends input to the app catalog, and discards unfinished work on exit.
use super::*;
use cpui::Bitmap;
use flowgo_tools::{MAX_INPUT, Output, Tool, Visual};
use std::sync::mpsc::{self, Receiver};
mod view;

/// Which sides of the window a drag moves, as (x, y): -1 is left or top, 1 right or bottom.
pub type Edge = (i32, i32);

/// Logical size of the tool window, kept between visits and restarts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolSize {
    pub width: i32,
    pub height: i32,
}

impl ToolSize {
    pub const MIN: Self = Self {
        width: 640,
        height: 480,
    };
    const MAX: i32 = 16_384;

    pub fn valid(self) -> bool {
        (Self::MIN.width..=Self::MAX).contains(&self.width)
            && (Self::MIN.height..=Self::MAX).contains(&self.height)
    }
}

impl Default for ToolSize {
    fn default() -> Self {
        Self {
            width: 920,
            height: 680,
        }
    }
}

type Reply = Result<Output, flowgo_tools::Error>;

pub(super) struct Panel {
    resize: Option<Edge>,
    tool: Tool,
    op: usize,
    input: String,
    output: Option<Output>,
    image: Option<(u32, Bitmap)>,
    notice: Option<flowgo_tools::Error>,
    focus: bool,
    pending: Option<Instant>,
    task: Option<(u64, Receiver<Reply>)>,
    generation: u64,
    dialog: bool,
    pub(super) back: bool,
    pub(super) from_clipboard: bool,
}

impl Panel {
    pub(super) fn new(tool: Tool, input: String, op: usize) -> Self {
        let mut panel = Self {
            resize: None,
            tool,
            op,
            input,
            output: None,
            image: None,
            notice: None,
            focus: true,
            pending: None,
            task: None,
            generation: 0,
            dialog: false,
            back: false,
            from_clipboard: false,
        };
        panel.schedule(Instant::now());
        panel
    }
    fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
        self.output = None;
        self.image = None;
        self.notice = None;
    }
    fn schedule(&mut self, at: Instant) {
        self.cancel();
        if self.input.len() > MAX_INPUT {
            self.notice = Some("输入超过 32 KiB，请缩短内容。".into());
        } else if !self.input.is_empty() {
            self.pending = Some(at);
        }
    }
    fn busy(&self) -> bool {
        self.pending.is_some()
            || self
                .task
                .as_ref()
                .is_some_and(|(id, _)| *id == self.generation)
    }
    fn accept(&mut self, reply: Reply) {
        match reply {
            Err(e) => self.notice = Some(e),
            Ok(output) => {
                self.image = output.visual.as_ref().and_then(|v| v.bitmap(164)).and_then(
                    |(side, pixels)| Bitmap::from_rgba(side, side, pixels).map(|img| (side, img)),
                );
                self.output = Some(output);
            }
        }
    }
    fn tick(&mut self, now: Instant) {
        if let Some((id, rx)) = self.task.as_ref() {
            let response = match rx.try_recv() {
                Ok(value) => value,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => Err("转换未完成，请重试。".into()),
            };
            let current = *id == self.generation;
            self.task = None;
            if current {
                self.accept(response);
            }
        }
        if !self.pending.is_some_and(|at| at <= now) {
            return;
        }
        self.pending = None;
        if self.input.len() <= 2048 && self.tool != Tool::Qr {
            self.accept(self.tool.convert(&self.input, self.op));
            return;
        }
        // Only one bounded conversion runs, even while input is being edited.
        let (tool, op, text) = (self.tool, self.op, self.input.clone());
        let (tx, rx) = mpsc::sync_channel(1);
        if std::thread::Builder::new()
            .name("flowgo-convert".into())
            .spawn(move || {
                let _ = tx.send(tool.convert(&text, op));
            })
            .is_ok()
        {
            self.task = Some((self.generation, rx));
        } else {
            self.notice = Some("无法启动本地转换，请重试。".into());
        }
    }
    fn continue_with_result(&mut self, now: Instant) {
        if let Some(out) = &self.output {
            if out.text.len() > MAX_INPUT {
                self.notice = Some("结果超过下一次转换的输入上限。".into());
                return;
            }
            self.input.clone_from(&out.text);
            self.focus = true;
            self.schedule(now);
        }
    }
}

impl Launcher {
    pub fn open_tool(&mut self, item: &Target, p: &Preferences) -> bool {
        if !p.modules.tools {
            return false;
        }
        let (key, input, op) = if let Some(key) = item.id.strip_prefix("temporary:tool:")
            && item.destination == Destination::Tool
        {
            let input = self
                .query
                .trim_start()
                .strip_prefix(':')
                .and_then(|s| s.trim_start().split_once(char::is_whitespace))
                .map_or("", |(_, v)| v);
            (key, input.to_owned(), 0)
        } else if let Some(key) = item.id.strip_prefix("temporary:suggest:")
            && p.modules.suggestions
        {
            let decode = key == "color"
                || key == "base64"
                || (key == "url" && matches!(item.destination, Destination::Copy(_)));
            (key, self.query.trim().to_owned(), usize::from(decode))
        } else {
            return false;
        };
        let Some(tool) = Tool::named(key) else {
            return false;
        };
        self.close_menu();
        self.interrupt_quick();
        self.preview = Default::default();
        self.batch = Default::default();
        self.tools = Some(Panel::new(tool, input, op));
        self.focus = false;
        self.notice = None;
        true
    }
    pub fn tools_open(&self) -> bool {
        self.tools.is_some()
    }
    /// The window edge held by the pointer in the last frame.
    pub fn tool_resize(&self) -> Option<Edge> {
        self.tools.as_ref().and_then(|p| p.resize)
    }
    pub fn tool_dialog(&self) -> bool {
        self.tools.as_ref().is_some_and(|p| p.dialog)
    }
    pub fn tool_exported(&mut self, success: bool) {
        if let Some(panel) = &mut self.tools {
            panel.notice = Some(
                if success {
                    "已保存二维码 PNG。"
                } else {
                    "另存失败，请选择新的本机 PNG 文件名。"
                }
                .into(),
            );
        }
    }
}

pub(super) fn suggestion(
    ui: &mut Ui<'_>,
    item: &Target,
    active: bool,
    blocked: bool,
    index: usize,
) -> (Response, Option<Intent>) {
    let t = ui.theme();
    let mut event = None;
    let website = matches!(item.destination, Destination::Website(_));
    let (_, response) = ui
        .row()
        .w_fill()
        .h(96)
        .rounded(12)
        .px(14)
        .gap(12)
        .items_center()
        .bg(t.surface)
        .border(1, if active { t.accent } else { t.border })
        .children_with_response(|ui| {
            ui.column().w_fill().gap(5).children(|ui| {
                ui.text(if website {
                    tr("本地建议 · 网址")
                } else {
                    tr("本地建议 · 离线转换")
                })
                .text_color(crate::accent_text(t))
                .text_size(12)
                .font_semibold();
                ui.text(&item.title)
                    .font_semibold()
                    .text_size(16)
                    .truncate()
                    .w_fill();
                ui.text(&item.keywords)
                    .muted()
                    .text_size(12)
                    .truncate()
                    .w_fill();
            });
            if ui
                .button(if website {
                    tr("打开网址")
                } else {
                    tr("复制结果")
                })
                .primary()
                .small()
                .disabled(blocked)
                .clicked()
            {
                event = Some(Intent::Act(Action::Open, index));
            }
            if ui
                .button(tr("在本地工具中打开"))
                .small()
                .outline()
                .disabled(blocked)
                .clicked()
            {
                event = Some(Intent::Tool(index));
            }
        });
    (response, event)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_or_older_work_cannot_overwrite_the_new_value() {
        let now = Instant::now();
        let mut panel = Panel::new(Tool::Text, "old".into(), 0);
        let (tx, rx) = mpsc::sync_channel(1);
        panel.task = Some((panel.generation, rx));
        panel.cancel();
        assert!(!panel.busy());
        panel.input = "new".into();
        panel.schedule(now);
        tx.send(Tool::Text.convert("old", 0)).unwrap();
        panel.tick(now);
        assert_eq!(panel.output.as_ref().unwrap().text, "NEW");
        panel.continue_with_result(now);
        assert_eq!(panel.input, "NEW");
        panel.cancel();
        assert!(!panel.busy() && panel.output.is_none());
    }
}

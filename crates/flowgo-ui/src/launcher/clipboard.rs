use super::*;
use flowgo_core::clipboard::{Content, History};
use flowgo_tools::Tool;

/// Only send bounded previews to the launcher. The history owns the full contents.
pub fn clip_targets(history: &History, term: &str, now: u64) -> Vec<Target> {
    history
        .query(term, now)
        .into_iter()
        .map(|entry| {
            let (kind, glyph, title, size) = match &entry.data {
                Content::Text(text) => (
                    tr("文本"),
                    Glyph::Pen,
                    text.split_whitespace().collect::<Vec<_>>().join(" "),
                    match text.chars().count() {
                        1 => tr("1 字").into(),
                        n => language::clip_chars(n),
                    },
                ),
                Content::Files(paths) => (
                    tr("文件引用"),
                    Glyph::File,
                    paths
                        .iter()
                        .filter_map(|p| p.file_name()?.to_str())
                        .collect::<Vec<_>>()
                        .join(if language::english() { ", " } else { "、" }),
                    match paths.len() {
                        1 => tr("1 项文件").into(),
                        n => language::clip_files(n),
                    },
                ),
                Content::Bitmap {
                    width,
                    height,
                    pixels,
                } => (
                    tr("图片"),
                    Glyph::Palette,
                    language::clip_image(*width, *height),
                    format!("{} KiB", pixels.len().div_ceil(1024)),
                ),
            };
            let age = language::clip_age(now.saturating_sub(entry.time));
            let mut detail = format!("{kind} · {age} · {size}");
            if entry.favorite {
                detail.push_str(" · ");
                detail.push_str(tr("已收藏"));
            }
            Target::new(
                format!("temporary:clip:{}", entry.id),
                title.chars().take(144).collect::<String>(),
                glyph,
                Destination::Clip {
                    favorite: entry.favorite,
                },
                detail,
            )
        })
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub enum ClipAction {
    Pause,
    Clear,
    Settings,
    Delete(usize),
    Paste(usize),
    UseSuggestion,
}

pub(super) struct Suggestion {
    input: String,
    hint: &'static str,
    preview: String,
    tool: Tool,
    op: usize,
}
impl Launcher {
    pub fn has_clip_suggestion(&self) -> bool {
        self.clip_suggestion.is_some() && self.home()
    }
    pub fn clear_clip_suggestion(&mut self) {
        self.clip_suggestion = None;
    }
    /// Closing the card alone does not discard an open tool's private copy.
    pub fn revoke_clip_suggestion(&mut self) {
        self.clear_clip_suggestion();
        if self
            .tools
            .as_ref()
            .is_some_and(|panel| panel.from_clipboard)
        {
            self.tools = None;
            self.focus = true;
        }
    }
    pub fn set_clip_suggestion(&mut self, text: String) {
        if !self.home()
            || self.tools.is_some()
            || text.len() > 2048
            || !flowgo_core::clipboard::safe_text(&text)
        {
            return;
        }
        let (tool, op, hint, local_time) = if let Some(v) = flowgo_tools::suggest(&text) {
            (
                v.tool,
                usize::from(matches!(v.tool, Tool::Color | Tool::Base64 | Tool::Url)),
                v.hint,
                v.local_time,
            )
        } else if text.starts_with("https://") || text.starts_with("http://") {
            (Tool::Qr, 0, "生成二维码", None)
        } else {
            (Tool::Text, 0, "文本转换", None)
        };
        let title = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let title = title.chars().take(64).collect::<String>();
        let preview = match local_time {
            Some(time) => format!("  {time} · {title}"),
            None => format!(" · {title}"),
        };
        self.clip_suggestion = Some(Suggestion {
            input: text,
            hint,
            preview,
            tool,
            op,
        });
    }
    pub fn open_clip_suggestion(&mut self) {
        if let Some(s) = self.clip_suggestion.take() {
            self.interrupt_quick();
            self.close_menu();
            self.batch = Default::default();
            self.preview = Default::default();
            let mut panel = tools::Panel::new(s.tool, s.input, s.op);
            panel.from_clipboard = true;
            self.tools = Some(panel);
            self.focus = false;
        }
    }
}

pub(super) fn card(ui: &mut Ui<'_>, s: &Suggestion, blocked: bool) -> Option<Intent> {
    let t = ui.theme();
    let mut event = None;
    ui.row()
        .w_fill()
        .h(60)
        .px(14)
        .gap(10)
        .items_center()
        .rounded(12)
        .bg(t.secondary)
        .children(|ui| {
            ui.icon(Icon::Copy).size(20).text_color(t.accent);
            ui.column().w_fill().gap(3).children(|ui| {
                ui.text(tr("当前剪贴板 · 本地建议"))
                    .text_size(12)
                    .text_color(crate::accent_text(t));
                ui.text(format!("{}{}", tr(s.hint), s.preview))
                    .text_size(14)
                    .w_fill()
                    .truncate();
            });
            if ui
                .button(tr("在本地工具中打开"))
                .outline()
                .small()
                .disabled(blocked)
                .clicked()
            {
                event = Some(Intent::Clip(ClipAction::UseSuggestion));
            }
        });
    event
}
pub(super) fn header(
    ui: &mut Ui<'_>,
    p: &Preferences,
    results: &Results,
    blocked: bool,
) -> Option<Intent> {
    let t = ui.theme();
    let mut event = None;
    ui.text(results.source.unwrap_or(tr("剪贴板历史")))
        .w_fill()
        .truncate()
        .text_color(crate::accent_text(t))
        .text_size(12);
    ui.text(language::clipboard_count(results.items.len()))
        .text_size(12)
        .muted();
    ui.row().items_center().gap(6).px(6).children(|ui| {
        if p.clipboard.history && !p.private {
            if ui
                .button(if p.clipboard.paused {
                    tr("继续监听")
                } else {
                    tr("暂停监听")
                })
                .outline()
                .small()
                .disabled(blocked)
                .clicked()
            {
                event = Some(Intent::Clip(ClipAction::Pause));
            }
            if ui
                .button(tr("清空"))
                .outline()
                .small()
                .disabled(blocked)
                .clicked()
            {
                event = Some(Intent::Clip(ClipAction::Clear));
            }
        }
        if ui
            .button(tr("剪贴板设置"))
            .outline()
            .small()
            .disabled(blocked)
            .clicked()
        {
            event = Some(Intent::Clip(ClipAction::Settings));
        }
    });
    event
}
pub(super) fn row(
    ui: &mut Ui<'_>,
    item: &Target,
    active: bool,
    blocked: bool,
    index: usize,
) -> (Response, Option<Intent>) {
    let t = ui.theme();
    let mut event = None;
    let (_, r) = ui
        .row()
        .w_fill()
        .h(48)
        .items_center()
        .gap(8)
        .px(10)
        .rounded(10)
        .bg(if active { t.secondary } else { t.surface })
        .border(1, if active { t.accent } else { t.border })
        .children_with_response(|ui| {
            ui.column()
                .size(30, 30)
                .center()
                .rounded(8)
                .bg(if active { t.accent } else { t.secondary })
                .children(|ui| {
                    ui.icon(if item.glyph == Glyph::File {
                        Icon::FolderOpen
                    } else {
                        Icon::Copy
                    })
                    .size(17)
                    .text_color(if active {
                        t.accent_foreground
                    } else {
                        crate::accent_text(t)
                    });
                });
            ui.column().w_fill().gap(2).children(|ui| {
                ui.text(&item.title)
                    .font_semibold()
                    .text_size(14)
                    .w_fill()
                    .truncate();
                ui.text(&item.keywords)
                    .muted()
                    .text_size(12)
                    .w_fill()
                    .truncate();
            });
            if active {
                if ui
                    .button(tr("复制"))
                    .primary()
                    .small()
                    .disabled(blocked)
                    .clicked()
                {
                    event = Some(Intent::Act(Action::Copy, index));
                }
                if item.glyph != Glyph::Palette
                    && ui
                        .button(tr("纯文本"))
                        .outline()
                        .small()
                        .tooltip(tr("回填至唤醒前的标准编辑框 · Ctrl+Shift+V"))
                        .disabled(blocked)
                        .clicked()
                {
                    event = Some(Intent::Clip(ClipAction::Paste(index)));
                }
                if ui
                    .button(
                        if matches!(item.destination, Destination::Clip { favorite: true }) {
                            tr("取消收藏")
                        } else {
                            tr("收藏")
                        },
                    )
                    .outline()
                    .small()
                    .disabled(blocked)
                    .clicked()
                {
                    event = Some(Intent::Act(Action::Favorite, index));
                }
                if ui
                    .button(tr("删除"))
                    .outline()
                    .small()
                    .disabled(blocked)
                    .clicked()
                {
                    event = Some(Intent::Clip(ClipAction::Delete(index)));
                }
            }
        });
    (r, event)
}

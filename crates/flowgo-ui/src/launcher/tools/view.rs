use super::*;
use cpui::{CursorIcon, FileDialog};

const EDGE: i32 = 6;
const CORNER: i32 = 14;
// Corners come last, so that they win where they overlap the edges.
const HANDLES: [(Edge, CursorIcon); 8] = [
    ((-1, 0), CursorIcon::ResizeHorizontal),
    ((1, 0), CursorIcon::ResizeHorizontal),
    ((0, -1), CursorIcon::ResizeVertical),
    ((0, 1), CursorIcon::ResizeVertical),
    ((-1, -1), CursorIcon::ResizeNwse),
    ((1, 1), CursorIcon::ResizeNwse),
    ((1, -1), CursorIcon::ResizeNesw),
    ((-1, 1), CursorIcon::ResizeNesw),
];

impl Panel {
    pub(in crate::launcher) fn render(&mut self, ui: &mut Ui<'_>, gated: bool) -> Option<Intent> {
        let now = ui.input().time.unwrap_or_else(Instant::now);
        if self.dialog && ui.file_dialog_outcome("qr-export").is_some() {
            self.dialog = false;
            if let Some(path) = ui.file_dialog_result("qr-export").and_then(|p| p.first())
                && let Some((side, pixels)) = self
                    .output
                    .as_ref()
                    .and_then(|o| o.visual.as_ref())
                    .and_then(|q| q.bitmap(768))
            {
                return Some(Intent::SaveCode(
                    path.clone(),
                    cpui_render::png::encode(side, side, &pixels),
                ));
            }
        }
        let blocked = gated || self.dialog;
        if !blocked && ui.take_key(Key::Escape) {
            if ui.input().shift {
                return Some(Intent::Hide);
            }
            self.back = true;
        }
        let copy = !blocked && ui.input().command && ui.take_key(Key::Enter);
        if !blocked && ui.take_key(Key::Tab) {
            let n = self.tool.operations().len();
            self.op = if ui.input().shift {
                (self.op + n - 1) % n
            } else {
                (self.op + 1) % n
            };
            self.schedule(now);
        }
        self.tick(now);
        let t = ui.theme();
        // Extra height is shared by the input and the output.
        let spare = (ui.window_size().1 - 530.).max(0.);
        let input_height = 84 + (spare * 0.4) as i32;
        ui.column()
            .fill()
            .bg(t.background)
            .border(1, t.border)
            .rounded(14)
            .overflow_hidden()
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .h(50)
                    .px(16)
                    .items_center()
                    .gap(12)
                    .bg(t.surface)
                    .children(|ui| {
                        if ui
                            .button(tr("‹  返回"))
                            .small()
                            .outline()
                            .aria_label(tr("返回主搜索"))
                            .clicked()
                        {
                            self.back = true;
                        }
                        let (_, bar) = ui
                            .row()
                            .fill()
                            .items_center()
                            .gap(12)
                            .children_with_response(|ui| {
                                ui.text(tr("本地工具")).font_semibold().text_size(16);
                                ui.text(tr("离线处理"))
                                    .font_semibold()
                                    .text_color(crate::accent_text(t))
                                    .text_size(12);
                                ui.spacer();
                                keycap(ui, "Esc");
                                ui.text(tr("返回主搜索")).text_size(12).muted();
                            });
                        if bar.pressed() {
                            ui.drag_window();
                        }
                    });
                ui.row().w_fill().h(1).bg(t.border).children(|_| {});
                ui.row().fill().children(|ui| {
                    ui.column().w(150).h_fill().p(12).gap(5).children(|ui| {
                        for tool in Tool::ALL {
                            let active = tool == self.tool;
                            let (pressed, response) = ui
                                .row()
                                .h(35)
                                .w_fill()
                                .px(10)
                                .items_center()
                                .rounded(8)
                                .when(active, |b| b.bg(t.secondary))
                                .when(!active, |b| b.hover(|s| s.bg(t.muted)))
                                .children_with_response(|ui| {
                                    ui.with_theme(
                                        cpui::Theme {
                                            muted: t.muted.alpha(0.),
                                            foreground: if active {
                                                crate::accent_text(t)
                                            } else {
                                                t.foreground
                                            },
                                            ..t
                                        },
                                        |ui| ui.button(tr(tool.name())).small().ghost().clicked(),
                                    )
                                });
                            if !blocked && (pressed || response.clicked()) {
                                self.select(tool, now);
                            }
                        }
                    });
                    ui.column().w(1).h_fill().bg(t.border).children(|_| {});
                    ui.column()
                        .fill()
                        .p(16)
                        .gap(10)
                        .bg(t.surface)
                        .children(|ui| {
                            ui.row().w_fill().items_center().gap(12).children(|ui| {
                                ui.text(language::tool_input(tr(self.tool.name())))
                                    .font_semibold()
                                    .text_size(14);
                                ui.spacer();
                                ui.text(language::tool_bytes(self.input.len()))
                                    .text_size(12)
                                    .muted();
                                if ui.button(tr("清空")).small().ghost().clicked() {
                                    self.input.clear();
                                    self.cancel();
                                    self.focus = true;
                                }
                            });
                            let r = ui
                                .textarea(&mut self.input)
                                .multiline(3)
                                .h(input_height)
                                .w_fill()
                                .mono()
                                .placeholder(tr(self.tool.hint()))
                                .max_length(MAX_INPUT + 1)
                                .aria_label(tr("本地工具输入"))
                                .response();
                            if self.focus {
                                ui.focus(&r);
                                self.focus = false;
                            }
                            if r.changed() {
                                self.schedule(now + Duration::from_millis(85));
                            }
                            ui.row().w_fill().items_center().gap(4).children(|ui| {
                                for (op, name) in self.tool.operations().iter().enumerate() {
                                    let picked = op == self.op;
                                    if ui
                                        .button(tr(name))
                                        .small()
                                        .when(picked, |b| b.primary())
                                        .when(!picked, |b| b.outline())
                                        .clicked()
                                    {
                                        self.op = op;
                                        self.schedule(now);
                                    }
                                }
                                ui.spacer();
                                if self.busy() && ui.button(tr("取消")).small().outline().clicked()
                                {
                                    self.cancel();
                                    self.notice = Some("已取消，输入已保留。".into());
                                }
                            });
                            self.tick(now);
                            ui.row().w_fill().items_center().gap(6).children(|ui| {
                                ui.text(tr("输出 · 只读")).text_size(13).font_semibold();
                                ui.spacer();
                                let ready = self.output.is_some();
                                if self.tool == Tool::Qr {
                                    if ui
                                        .button(tr("另存 PNG"))
                                        .outline()
                                        .small()
                                        .disabled(!ready || blocked)
                                        .clicked()
                                    {
                                        self.dialog = true;
                                        ui.show_file_dialog(
                                            "qr-export",
                                            FileDialog::save_file()
                                                .file_name("flowGo-qr.png")
                                                .filter(tr("PNG 图片"), &["png"]),
                                        );
                                    }
                                } else if ui
                                    .button(tr("继续处理"))
                                    .outline()
                                    .small()
                                    .disabled(!ready)
                                    .clicked()
                                {
                                    self.continue_with_result(now);
                                }
                                if (ui
                                    .button(if self.tool == Tool::Qr {
                                        tr("复制原文")
                                    } else {
                                        tr("复制结果")
                                    })
                                    .small()
                                    .primary()
                                    .disabled(!ready || blocked)
                                    .clicked()
                                    || copy)
                                    && let Some(value) = self.output.as_ref()
                                {
                                    ui.copy_text(&value.text);
                                    self.notice = Some("已提交复制".into());
                                }
                            });
                            self.render_output(ui);
                            let notice = self.notice.map(language::tool_message);
                            let hint = if self.busy() {
                                tr("正在转换…")
                            } else {
                                notice.as_deref().unwrap_or_else(|| tr(self.tool.hint()))
                            };
                            ui.text(hint)
                                .text_size(12)
                                .text_color(
                                    if self.notice.is_some()
                                        && self.output.is_none()
                                        && !self.input.is_empty()
                                    {
                                        t.danger
                                    } else {
                                        t.muted_foreground
                                    },
                                )
                                .w_fill()
                                .truncate()
                                .tooltip(hint);
                        });
                });
                ui.row().w_fill().h(1).bg(t.border).children(|_| {});
                ui.row()
                    .w_fill()
                    .h(40)
                    .px(16)
                    .gap(8)
                    .items_center()
                    .bg(t.surface)
                    .children(|ui| {
                        keycap(ui, "Ctrl+Enter");
                        ui.text(if self.tool == Tool::Qr {
                            tr("复制原文")
                        } else {
                            tr("复制结果")
                        })
                        .text_size(12)
                        .muted();
                        keycap(ui, "Tab");
                        ui.text(tr("切换操作")).text_size(12).muted();
                        ui.spacer();
                        ui.text(tr("纯本地计算 · 无网络请求"))
                            .text_size(12)
                            .text_color(crate::accent_text(t));
                    });
                self.resize = resize_handles(ui);
            });
        if self.busy() {
            ui.request_repaint_after(Duration::from_millis(24));
        }
        None
    }
    fn select(&mut self, tool: Tool, now: Instant) {
        self.tool = tool;
        self.op = 0;
        self.focus = true;
        self.schedule(now);
    }
    fn render_output(&mut self, ui: &mut Ui<'_>) {
        let t = ui.theme();
        ui.row()
            .fill()
            .gap(12)
            .items_center()
            .overflow_hidden()
            .children(|ui| {
                if let Some((side, image)) = &self.image {
                    ui.image(image)
                        .size(*side as i32, *side as i32)
                        .alt(tr("本地二维码"));
                }
                if let Some(out) = &mut self.output {
                    if let Some(Visual::Swatch([r, g, b])) = &out.visual {
                        let color = Color::hex(u32::from_be_bytes([0, *r, *g, *b]));
                        ui.column()
                            .size(104, 104)
                            .rounded(10)
                            .bg(color)
                            .border(1, t.border)
                            .children(|_| {});
                    }
                    ui.textarea(&mut out.text)
                        .mono()
                        .multiline(6)
                        .h_fill()
                        .w_fill()
                        .read_only()
                        .aria_label(tr("本地工具输出"));
                } else {
                    ui.column()
                        .fill()
                        .rounded(10)
                        .bg(t.muted)
                        .center()
                        .children(|ui| {
                            ui.text(if self.busy() {
                                tr("正在处理…")
                            } else {
                                tr("转换结果将在这里显示")
                            })
                            .muted()
                            .text_size(13);
                        });
                }
            });
    }
}

/// Invisible strips over the borders. Returns the one being dragged.
fn resize_handles(ui: &mut Ui<'_>) -> Option<Edge> {
    let mut held = None;
    let mut cursor = None;
    for ((x, y), icon) in HANDLES {
        let (_, r) = ui
            .column()
            .absolute()
            .when(x == 0, |b| b.inset_x(CORNER).h(EDGE))
            .when(y == 0, |b| b.inset_y(CORNER).w(EDGE))
            .when(x != 0 && y != 0, |b| b.size(CORNER, CORNER))
            .when(x < 0, |b| b.left(0))
            .when(x > 0, |b| b.right(0))
            .when(y < 0, |b| b.top(0))
            .when(y > 0, |b| b.bottom(0))
            .children_with_response(|_| {});
        if r.pressed() {
            held = Some((x, y));
        }
        if r.hovered() && held.is_none() || r.pressed() {
            cursor = Some(icon);
        }
    }
    if let Some(icon) = cursor {
        ui.set_cursor(icon);
    }
    held
}

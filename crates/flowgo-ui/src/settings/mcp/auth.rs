use super::*;
impl Editor {
    pub(super) fn reveal(&mut self, key: String) {
        self.reset();
        self.page = McpPage::Authorization;
        self.key = Some((key, Instant::now() + Duration::from_secs(60)));
    }
    pub(super) fn review(&self, ui: &mut Ui<'_>, r: &Registry) {
        let Some(pending) = r.pending() else {
            return;
        };
        let t = ui.theme();
        let left = pending
            .until
            .saturating_duration_since(Instant::now())
            .as_secs()
            + 1;
        ui.request_repaint_after(Duration::from_millis(250));
        ui.column()
            .w_fill()
            .p(14)
            .gap(6)
            .rounded(12)
            .bg(t.secondary)
            .border(1, t.border)
            .children(|ui| {
                ui.text(language::client_request(&pending.client, left))
                    .font_semibold()
                    .w_fill()
                    .text_size(13);
                ui.text(&pending.pattern).mono().w_fill().text_size(13);
                for path in &pending.roots {
                    ui.text(path.display()).text_size(12).w_fill();
                }
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(tr("仅允许这一次名称查询"))
                        .muted()
                        .text_size(12)
                        .w_fill();
                    if ui.button(tr("拒绝")).outline().clicked() {
                        r.answer(pending.id, false);
                    }
                    if ui.button(tr("允许本次")).primary().clicked() {
                        r.answer(pending.id, true);
                    }
                });
            });
    }
    pub(in crate::settings) fn authorize(
        &mut self,
        ui: &mut Ui<'_>,
        s: &Status<'_>,
        index: &IndexSettings,
    ) {
        if ui.input().preedit.is_empty() && ui.take_key(Key::Escape) {
            self.reset();
            return;
        }
        let t = ui.theme();
        if s.server.is_some() {
            ui.request_repaint_after(Duration::from_millis(400));
        }
        ui.column().fill().bg(t.background).children(|ui| {
            ui.row()
                .w_fill()
                .h(72)
                .px(24)
                .gap(12)
                .items_center()
                .children(|ui| {
                    super::super::brand(ui, tr("客户端授权"), 30);
                    ui.text(tr("仅限所选目录 · 本机只读"))
                        .w_fill()
                        .muted()
                        .text_size(12);
                    if ui.button(tr("返回服务管理")).outline().clicked() {
                        self.reset();
                    }
                });
            divider(ui);
            if let Some((key, until)) = &self.key {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    self.reset();
                    self.notice = tr("凭据已隐藏。如未保存，请轮换凭据。").into();
                    return;
                }
                ui.request_repaint_after(Duration::from_millis(500));
                let mut done = false;
                ui.column().w_fill().p(24).gap(12).children(|ui| {
                    section(
                        ui,
                        tr("已生成本次会话凭据"),
                        |ui| {
                            ui.text(language::client_hide(left.as_secs() + 1))
                                .muted()
                                .text_size(12);
                        },
                        |ui| {
                            ui.column().w_fill().p(16).gap(12).children(|ui| {
                                ui.text(tr("仅展示一次。将凭据交给指定客户端，停服或退出后失效。"))
                                    .text_size(13)
                                    .w_fill();
                                ui.text(key).mono().text_size(13).w_fill();
                                ui.row().w_fill().items_center().gap(10).children(|ui| {
                                    ui.text(tr("复制后请留意系统剪贴板历史。"))
                                        .w_fill()
                                        .text_size(12)
                                        .muted();
                                    if ui.button(tr("立即隐藏")).outline().clicked() {
                                        done = true;
                                    }
                                    if ui.button(tr("复制并隐藏")).primary().clicked() {
                                        ui.copy_text(key);
                                        done = true;
                                    }
                                });
                            });
                        },
                    );
                });
                if done {
                    self.reset();
                    self.notice = tr("凭据已隐藏，可前往配置诊断复制模板。").into();
                }
                return;
            }
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().px(24).py(14).gap(12).children(|ui| {
                    self.review(ui, s.mcp);
                    self.form(ui, index);
                });
            });
            divider(ui);
            ui.row()
                .w_fill()
                .h(60)
                .px(24)
                .gap(10)
                .items_center()
                .children(|ui| {
                    let grant = &self.grant;
                    let incomplete = grant.name.trim().is_empty()
                        || grant.roots.is_empty()
                        || !grant.tools.iter().any(|t| *t);
                    let hint = if !self.notice.is_empty() {
                        &self.notice
                    } else if index.roots.is_empty() {
                        tr("请先到「文件索引」添加可授权的目录。")
                    } else if incomplete {
                        tr("请输入客户端名称，至少选择一个目录和一项工具。")
                    } else {
                        tr("本次会话有效。凭据仅显示一次，复制后立即隐藏。")
                    };
                    ui.text(hint).w_fill().text_size(12).muted().line_clamp(2);
                    if ui
                        .button(tr("生成一次凭据"))
                        .primary()
                        .disabled(s.read_only || incomplete)
                        .clicked()
                    {
                        match s.mcp.create(grant.clone()) {
                            Ok((_, key)) => self.reveal(key),
                            Err(_) => {
                                self.notice =
                                    tr("授权失败。请检查重名、目录身份和授权范围。").into()
                            }
                        }
                    }
                });
        });
    }
    fn form(&mut self, ui: &mut Ui<'_>, index: &IndexSettings) {
        let g = &mut self.grant;
        g.roots.retain(|r| index.roots.contains(r));
        section(
            ui,
            tr("新建客户端授权"),
            |ui| {
                ui.text(tr("不开放写入")).text_size(12).muted();
            },
            |ui| {
                row(
                    ui,
                    tr("客户端名称"),
                    tr("用于区分本机调用方"),
                    |ui| {
                        ui.text_input(&mut g.name)
                            .w(240)
                            .max_length(48)
                            .placeholder(tr("输入名称"))
                            .aria_label(tr("客户端名称"));
                    },
                );
                divider(ui);
                if index.roots.is_empty() {
                    row(ui, tr("选择已索引的目录"), tr("还没有可授权的目录"), |_| {});
                } else {
                    ui.column().w_fill().px(16).py(10).gap(7).children(|ui| {
                        ui.text(tr("选择已索引的目录"))
                            .font_semibold()
                            .text_size(14);
                        for r in &index.roots {
                            let mut selected = g.roots.contains(r);
                            let path = r.path.display().to_string();
                            if ui
                                .checkbox(&mut selected, &path)
                                .aria_label(&path)
                                .changed()
                            {
                                if selected {
                                    g.roots.push(r.clone());
                                } else {
                                    g.roots.retain(|old| old != r);
                                }
                            }
                        }
                    });
                }
                divider(ui);
                toggle(
                    ui,
                    tr("目录名称权限"),
                    tr("允许查询名称、路径与文件属性"),
                    &mut g.names,
                );
                divider(ui);
                toggle(
                    ui,
                    tr("正文权限"),
                    tr("允许读取文本。grep 和正文计数还需要名称权限。"),
                    &mut g.content,
                );
                divider(ui);
                toggle(
                    ui,
                    tr("索引变更历史权限"),
                    tr("仅返回当前仍可核验的授权路径"),
                    &mut g.history,
                );
                divider(ui);
                row(
                    ui,
                    tr("全局名称搜索"),
                    tr("仅在勾选的目录内查名。逐次审核超时自动拒绝。"),
                    |ui| {
                        ui.segmented(&mut g.global)
                            .aria_label(tr("全局名称搜索"))
                            .small()
                            .children(|group| {
                                group.item(Global::Deny, tr("拒绝"));
                                group.item(Global::Ask, tr("逐次审核"));
                                group.item(Global::Allow, tr("允许"));
                            });
                    },
                );
            },
        );
        if !g.names {
            g.global = Global::Deny;
        }
        let allowed = [
            g.names,
            g.names,
            g.names,
            g.names && g.global != Global::Deny,
            g.history,
            g.content,
            g.names && g.content,
            true,
        ];
        for (i, a) in allowed.iter().enumerate() {
            g.tools[i] &= a;
        }
        let selected = g.tools.iter().filter(|on| **on).count();
        let columns = if ui.available_width() < 810. { 2 } else { 4 };
        section(
            ui,
            tr("允许使用的工具"),
            |ui| {
                ui.text(language::client_tools(selected))
                    .text_size(12)
                    .muted();
            },
            |ui| {
                ui.column().w_fill().p(12).gap(8).children(|ui| {
                    for from in (0..8).step_by(columns) {
                        ui.row().w_fill().gap(8).children(|ui| {
                            for i in from..from + columns {
                                ui.row().w_fill().h(30).items_center().children(|ui| {
                                    ui.checkbox(&mut g.tools[i], NAMES[i])
                                        .disabled(!allowed[i])
                                        .aria_label(NAMES[i]);
                                });
                            }
                        });
                    }
                });
            },
        );
    }
}

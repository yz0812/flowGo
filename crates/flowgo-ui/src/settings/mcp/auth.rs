use super::*;
use cpui::Response;

fn file_grant(name: String, index: &IndexSettings) -> Grant {
    Grant {
        name,
        roots: index.roots.clone(),
        names: true,
        content: true,
        history: true,
        global: Global::Allow,
        tools: [true; NAMES.len()],
        extra: [true; flowgo_mcp::EXTRA.len()],
        management: [false; MANAGEMENT.len()],
    }
}

// CPUI normally cycles through visible controls. The authorization form is a
// single scrollable sequence, including controls hidden by its fixed footer.
// Collect enabled responses for the current Tab press only. A pending review
// can vanish at any time, so never retain response IDs between frames.
fn advance_tab(ui: &mut Ui<'_>, order: &[Response]) {
    if order.is_empty() || !ui.key_pressed(Key::Tab) {
        return;
    }
    let index = order.iter().position(Response::focused);
    let next = match (index, ui.input().shift) {
        (None, false) => 0,
        (None, true) => order.len() - 1,
        (Some(i), false) => (i + 1) % order.len(),
        (Some(i), true) => (i + order.len() - 1) % order.len(),
    };
    // Focus before consuming Tab so the keyboard focus ring stays visible.
    ui.focus(&order[next]);
    ui.take_key(Key::Tab);
}

impl Editor {
    pub(super) fn reveal(&mut self, key: String) {
        self.reset();
        self.page = McpPage::Authorization;
        self.key = Some((key, Instant::now() + Duration::from_secs(60)));
    }
    pub(super) fn review(&self, ui: &mut Ui<'_>, r: &Registry, stop: &mut impl FnMut(Response)) {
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
                let write = !pending.changes.is_empty();
                ui.text(if write {
                    language::client_change(&pending.client, left)
                } else {
                    language::client_request(&pending.client, left)
                })
                .font_semibold()
                .w_fill()
                .text_size(13);
                ui.text(&pending.pattern).mono().w_fill().text_size(13);
                for line in &pending.changes {
                    ui.text(line).mono().text_size(12).w_fill();
                }
                for path in &pending.roots {
                    ui.text(path.display()).text_size(12).w_fill();
                }
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.text(if write {
                        tr("仅允许本次变更")
                    } else {
                        tr("仅允许这一次名称查询")
                    })
                    .muted()
                    .text_size(12)
                    .w_fill();
                    let action = ui.button(tr("拒绝")).outline().response();
                    stop(action);
                    if action.clicked() {
                        r.answer(pending.id, false);
                    }
                    let allow = ui.button(tr("允许本次")).primary().response();
                    stop(allow);
                    if allow.clicked() {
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
        let tab = ui.input().preedit.is_empty() && ui.key_pressed(Key::Tab);
        ui.column().fill().bg(t.background).children(|ui| {
            let mut order = Vec::new();
            let mut stop = |response| {
                if tab {
                    order.push(response);
                }
            };
            ui.row()
                .w_fill()
                .h(72)
                .px(24)
                .gap(12)
                .items_center()
                .children(|ui| {
                    super::super::brand(ui, tr("客户端授权"), 30);
                    ui.text(tr("本机连接 · 仅本次会话有效"))
                        .w_fill()
                        .muted()
                        .text_size(12);
                    let back = ui.button(tr("返回服务管理")).outline().response();
                    stop(back);
                    if back.clicked() {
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
                    self.review(ui, s.mcp, &mut stop);
                    self.form(ui, index, &mut stop);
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
                    let Some(grant) = &self.grant else { return };
                    let incomplete = !grant.complete();
                    let hint = if !self.notice.is_empty() {
                        &self.notice
                    } else if grant.needs_folder() && index.roots.is_empty() {
                        tr("未发现可授权的本机固定磁盘。")
                    } else if incomplete {
                        tr("请填写客户端名称并选择工具。文件查询还需选择目录。")
                    } else {
                        tr("本次会话有效。凭据仅显示一次，复制后立即隐藏。")
                    };
                    ui.text(hint).w_fill().text_size(12).muted().line_clamp(2);
                    let create = ui
                        .button(tr("生成一次凭据"))
                        .primary()
                        .disabled(s.read_only || incomplete)
                        .response();
                    if !s.read_only && !incomplete {
                        stop(create);
                    }
                    if create.clicked() {
                        match s.mcp.create(grant.clone()) {
                            Ok((_, key)) => self.reveal(key),
                            Err(_) => {
                                self.notice =
                                    tr("授权失败。请检查重名、目录身份和授权范围。").into()
                            }
                        }
                    }
                });
            advance_tab(ui, &order);
        });
    }
    fn form(&mut self, ui: &mut Ui<'_>, index: &IndexSettings, stop: &mut impl FnMut(Response)) {
        // Snapshot roots once so a redraw never restores a deselected directory.
        let g = self.grant.get_or_insert_with(|| Grant {
            management: [true; MANAGEMENT.len()],
            ..file_grant(String::new(), index)
        });
        g.roots.retain(|r| index.roots.contains(r));
        let write = [1, 3, 4, 6].iter().any(|&i| g.management[i]);
        section(
            ui,
            tr("新建客户端授权"),
            |ui| {
                ui.text(if write {
                    tr("已授权设置写入")
                } else {
                    tr("设置写入已关闭")
                })
                .text_size(12)
                .muted();
            },
            |ui| {
                let previous = self.preset;
                row(
                    ui,
                    tr("客户端名称"),
                    tr("用于区分本机调用方"),
                    |ui| {
                        stop(
                            ui.text_input(&mut g.name)
                                .w(180)
                                .max_length(48)
                                .placeholder(tr("输入名称"))
                                .aria_label(tr("客户端名称"))
                                .response(),
                        );
                        ui.segmented(&mut self.preset)
                            .small()
                            .aria_label(tr("授权预设"))
                            .children(|group| {
                                for (value, label) in [
                                    (Preset::Files, "文件搜索"),
                                    (Preset::Software, "软件管理"),
                                    (Preset::Custom, "自定义"),
                                ] {
                                    let item = group.item(value, tr(label)).response();
                                    if previous == value {
                                        stop(item);
                                    }
                                }
                            });
                    },
                );
                if self.preset != previous {
                    self.notice.clear();
                    match self.preset {
                        Preset::Files => *g = file_grant(g.name.clone(), index),
                        Preset::Software => *g = Grant::software(g.name.clone()),
                        Preset::Custom => (),
                    }
                }
                if self.preset == Preset::Software {
                    return;
                }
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
                            let directory = ui
                                .checkbox(&mut selected, &path)
                                .aria_label(&path)
                                .response();
                            stop(directory);
                            if directory.changed() {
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
                for (label, hint, value) in [
                    ("目录名称权限", "允许查询名称、路径与文件属性", &mut g.names),
                    (
                        "正文权限",
                        "允许读取文本。grep 和正文计数还需要名称权限。",
                        &mut g.content,
                    ),
                    (
                        "索引变更历史权限",
                        "仅返回当前仍可核验的授权路径",
                        &mut g.history,
                    ),
                ] {
                    row(ui, tr(label), tr(hint), |ui| {
                        stop(
                            crate::toggle::switch(ui, value)
                                .aria_label(tr(label))
                                .response(),
                        );
                    });
                    divider(ui);
                }
                row(
                    ui,
                    tr("全局名称搜索"),
                    tr("仅在勾选的目录内查名。逐次审核超时自动拒绝。"),
                    |ui| {
                        let current = g.global;
                        ui.segmented(&mut g.global)
                            .aria_label(tr("全局名称搜索"))
                            .small()
                            .children(|group| {
                                for (value, label) in [
                                    (Global::Deny, "拒绝"),
                                    (Global::Ask, "逐次审核"),
                                    (Global::Allow, "允许"),
                                ] {
                                    let item = group.item(value, tr(label)).response();
                                    if value == current {
                                        stop(item);
                                    }
                                }
                            });
                    },
                );
            },
        );
        if self.preset != Preset::Files {
            management_permissions(ui, g, stop);
        }
        if self.preset == Preset::Software {
            return;
        }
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
        let permissions = [
            g.names,
            g.names,
            g.names,
            g.names,
            g.names,
            g.names,
            g.names && g.content,
            true,
            true,
            g.names && g.content,
        ];
        for (flag, allowed) in g.extra.iter_mut().zip(permissions) {
            *flag &= allowed
        }
        let selected = g.tools.iter().chain(&g.extra).filter(|on| **on).count();
        let all = selected == allowed.iter().chain(&permissions).filter(|on| **on).count();
        let action = std::cell::Cell::new(None);
        section(
            ui,
            tr("允许使用的工具"),
            |ui| {
                ui.text(language::client_tools(selected))
                    .text_size(12)
                    .muted();
                let label = if all {
                    tr("取消全选")
                } else {
                    tr("全选")
                };
                action.set(Some(ui.button(label).small().outline().response()));
            },
            |ui| {
                if let Some(button) = action.take() {
                    stop(button);
                    if button.clicked() {
                        g.tools = allowed.map(|enabled| enabled && !all);
                        g.extra = permissions.map(|enabled| enabled && !all);
                        ui.request_repaint();
                    }
                }
                ui.column().w_fill().p(12).gap(8).children(|ui| {
                    ui.text(if language::english() {
                        "Optional tools · Apps and bookmarks expose titles only"
                    } else {
                        "额外授权 · 应用和书签仅返回标题"
                    })
                    .muted();
                    tool_rows(ui, &mut g.extra, permissions, flowgo_mcp::EXTRA, stop);
                    tool_rows(ui, &mut g.tools, allowed, NAMES, stop);
                });
            },
        );
    }
}

fn management_permissions(ui: &mut Ui<'_>, g: &mut Grant, stop: &mut impl FnMut(Response)) {
    let labels = [
        "读取设置",
        "修改设置",
        "查看应用与普通别名",
        "改名、隐藏和恢复",
        "管理普通别名",
        "查看收藏",
        "增删和排序收藏",
    ];
    for (heading, range) in [("软件设置", 0..2), ("应用和收藏", 2..7)] {
        section(
            ui,
            tr(heading),
            |_| {},
            |ui| {
                if range.start == 0 {
                    ui.column().w_fill().px(16).pt(8).children(|ui| {
                        ui.text(tr(
                            "无需授权文件目录。系统设置、使用历史、窗口检索和别名变更需逐次确认。",
                        ))
                        .text_size(12)
                        .muted()
                        .w_fill();
                    });
                }
                for i in range {
                    let label = tr(labels[i]);
                    let enabled = match i {
                        1 => g.management[0],
                        3 | 4 => g.management[2],
                        6 => g.management[2] && g.management[5],
                        _ => true,
                    };
                    if !enabled {
                        g.management[i] = false;
                    }
                    row(ui, label, MANAGEMENT[i], |ui| {
                        let toggle = ui
                            .switch(&mut g.management[i], "")
                            .aria_label(label)
                            .disabled(!enabled)
                            .response();
                        if enabled {
                            stop(toggle);
                        }
                    });
                }
            },
        );
    }
}

fn tool_rows<const N: usize>(
    ui: &mut Ui<'_>,
    selected: &mut [bool; N],
    allowed: [bool; N],
    names: [&str; N],
    stop: &mut impl FnMut(Response),
) {
    for from in (0..N).step_by(2) {
        ui.row().w_fill().gap(8).children(|ui| {
            for i in from..(from + 2).min(N) {
                ui.row().w_fill().h(30).items_center().children(|ui| {
                    let tool = ui
                        .checkbox(&mut selected[i], names[i])
                        .disabled(!allowed[i])
                        .aria_label(names[i])
                        .response();
                    if allowed[i] {
                        stop(tool);
                    }
                });
            }
        });
    }
}

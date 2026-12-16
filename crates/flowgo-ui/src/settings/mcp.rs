//! Management, one-time credentials and local diagnostics share the desktop registry.
use super::{Key, SettingEvent, Settings, Status, Ui, divider, index::section};
use crate::language::{self, tr};
use flowgo_core::index::IndexSettings;
use flowgo_mcp::{Client, Global, Grant, MANAGEMENT, NAMES, Registry, Stats, VERSION};
use std::time::{Duration, Instant};
mod auth;
mod diagnostics;
mod install;

fn row(ui: &mut Ui<'_>, label: &str, desc: &str, content: impl FnOnce(&mut Ui<'_>)) {
    super::settings_row(ui, label, desc, 55, content);
}

#[derive(Default, PartialEq, Eq, Clone, Copy)]
pub enum McpPage {
    #[default]
    Manage,
    Authorization,
    Diagnostics,
    Install,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Transport {
    Http,
    Stdio,
    Both,
}
#[derive(PartialEq, Eq, Clone, Copy)]
enum Confirm {
    Restart,
    Stop,
    Clear,
    Revoke(Client),
    Rotate(Client),
}

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Preset {
    Files,
    Software,
    #[default]
    Custom,
}
pub(super) struct Editor {
    preset: Preset,
    pub page: McpPage,
    mode: Transport,
    port: String,
    grant: Option<Grant>,
    notice: String,
    key: Option<(String, Instant)>,
    confirm: Option<Confirm>,
    replace_agent: Option<install::Agent>,
    template: usize,
    stdio: bool,
}
impl Default for Editor {
    fn default() -> Self {
        Self {
            page: McpPage::Manage,
            mode: Transport::Http,
            port: "8286".into(),
            grant: None,
            preset: Preset::default(),
            notice: String::new(),
            key: None,
            confirm: None,
            replace_agent: None,
            template: 0,
            stdio: false,
        }
    }
}
impl Settings {
    pub fn open_mcp(&mut self, page: McpPage) {
        self.page = 7;
        self.mcp.reset();
        self.mcp.page = page;
    }
    pub fn mcp_notice(&mut self, message: String) {
        self.mcp.notice = message;
    }
    pub fn clear_mcp(&mut self) {
        self.mcp.reset();
    }
}

fn metrics(ui: &mut Ui<'_>, items: &[(&str, String)]) {
    let t = ui.theme();
    ui.row().w_fill().gap(10).children(|ui| {
        for (name, value) in items {
            ui.column()
                .w_fill()
                .px(14)
                .py(11)
                .bg(t.surface)
                .rounded(12)
                .border(1, t.border)
                .gap(3)
                .children(|ui| {
                    ui.text(value)
                        .mono()
                        .font_semibold()
                        .text_color(crate::accent_text(t))
                        .text_size(16)
                        .w_fill()
                        .truncate();
                    ui.text(name).text_size(12).muted().w_fill().truncate();
                });
        }
    });
}
fn tools(ui: &mut Ui<'_>, stats: Option<&Stats>) {
    let t = ui.theme();
    let labels = [
        tr("名称"),
        tr("名称"),
        tr("名称"),
        tr("全局名称"),
        tr("变更历史"),
        tr("正文"),
        tr("名称和正文"),
        tr("诊断"),
    ];
    section(
        ui,
        tr("工具与权限"),
        |ui| {
            ui.text(if stats.is_some() {
                tr("本次会话调用次数")
            } else {
                tr("按客户端单独授权")
            })
            .muted()
            .text_size(12);
        },
        |ui| {
            ui.column().w_fill().p(12).gap(7).children(|ui| {
                let names: Vec<_> = NAMES
                    .iter()
                    .chain(&flowgo_mcp::EXTRA)
                    .chain(&MANAGEMENT)
                    .copied()
                    .collect();
                for pair in (0..names.len()).step_by(2) {
                    ui.row().w_fill().gap(10).children(|ui| {
                        for (i, &name) in names.iter().enumerate().skip(pair).take(2) {
                            ui.row()
                                .w_fill()
                                .px(10)
                                .h(34)
                                .rounded(7)
                                .bg(t.background)
                                .border(1, t.border)
                                .items_center()
                                .children(|ui| {
                                    ui.text(name).mono().text_size(12).w_fill().truncate();
                                    let label = stats.map_or_else(
                                        || {
                                            labels
                                                .get(i)
                                                .copied()
                                                .unwrap_or_else(|| match name {
                                                    "update_settings" | "set_app_display"
                                                    | "set_app_alias" | "set_favorite" => {
                                                        tr("修改设置")
                                                    }
                                                    _ => tr("按客户端单独授权"),
                                                })
                                                .to_owned()
                                        },
                                        |s| {
                                            language::tool_calls(
                                                *s.by_tool
                                                    .iter()
                                                    .chain(&s.by_extra)
                                                    .chain(&s.by_management)
                                                    .nth(i)
                                                    .unwrap(),
                                            )
                                        },
                                    );
                                    ui.text(label)
                                        .text_size(12)
                                        .text_color(crate::accent_text(t));
                                });
                        }
                    });
                }
            });
        },
    );
}

impl Editor {
    pub fn reset(&mut self) {
        self.replace_agent = None;
        self.page = McpPage::Manage;
        self.grant = None;
        self.preset = Preset::default();
        self.key = None;
        self.confirm = None;
        self.notice.clear();
    }
    fn address(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }
    fn start(&mut self) -> Option<SettingEvent> {
        let port = if self.mode == Transport::Stdio {
            None
        } else if let Ok(n @ 1..=65535) = self.port.parse::<u16>() {
            self.port = n.to_string();
            Some(n)
        } else {
            self.notice = tr("请输入 1 到 65535 之间的本机端口。").into();
            return None;
        };
        Some(SettingEvent::McpStart {
            port,
            stdio: self.mode != Transport::Http,
        })
    }
    pub fn show(&mut self, ui: &mut Ui<'_>, s: &Status<'_>) -> Option<SettingEvent> {
        let t = ui.theme();
        let mut event = None;
        let running = s.server.is_some();
        let diagnostic = self.page == McpPage::Diagnostics;
        if running {
            ui.request_repaint_after(Duration::from_millis(400));
        }
        ui.column().fill().children(|ui| {
            ui.row()
                .w_fill()
                .h(80)
                .px(26)
                .items_center()
                .gap(10)
                .children(|ui| {
                    ui.column().w_fill().gap(4).children(|ui| {
                        ui.text(if diagnostic {
                            tr("MCP 本机连接与诊断")
                        } else {
                            tr("MCP")
                        })
                        .font_semibold()
                        .text_size(20);
                        ui.text(if diagnostic {
                            tr("复制配置模板，查看工具状态与脱敏统计")
                        } else {
                            tr("仅限本机客户端。停服或退出时撤销全部授权。")
                        })
                        .text_size(12)
                        .muted()
                        .w_fill()
                        .line_clamp(2);
                    });
                    if ui.button(tr("安装到 AI Agent")).outline().clicked() {
                        self.reset();
                        self.page = McpPage::Install;
                        self.stdio = self.mode == Transport::Stdio;
                    }
                    if diagnostic {
                        if ui.button(tr("返回服务管理")).outline().clicked() {
                            self.reset();
                        }
                    } else {
                        ui.text(if running {
                            tr("运行中")
                        } else {
                            tr("已停止")
                        })
                        .text_size(12)
                        .text_color(if running {
                            crate::accent_text(t)
                        } else {
                            t.muted_foreground
                        });
                        if running {
                            if ui.button(tr("停止服务")).outline().clicked() {
                                self.confirm = Some(Confirm::Stop);
                            }
                        } else if s.elevated {
                            if ui
                                .button(tr("以普通权限重启"))
                                .primary()
                                .disabled(s.read_only)
                                .clicked()
                            {
                                self.confirm = Some(Confirm::Restart);
                            }
                        } else if ui
                            .button(tr("启动服务"))
                            .primary()
                            .disabled(s.read_only)
                            .clicked()
                        {
                            event = self.start();
                        }
                    }
                });
            divider(ui);
            if let Some(action) = self.confirm {
                event = self.confirm(ui, s.mcp, action);
            }
            ui.scroll().fill().children(|ui| {
                ui.column()
                    .w_fill()
                    .px(26)
                    .py(if diagnostic { 9 } else { 14 })
                    .gap(14)
                    .children(|ui| {
                        self.review(ui, s.mcp, &mut |_| {});
                        if s.read_only {
                            ui.text(tr("只读模式下不能启动服务或新增授权。"))
                                .text_color(t.danger);
                        }
                        if s.elevated {
                            ui.text(tr(
                                "当前以管理员身份运行。MCP 仅支持普通权限，请重启后再启动服务。",
                            ))
                            .w_fill()
                            .text_size(13)
                            .text_color(t.danger);
                        }
                        if !self.notice.is_empty() {
                            ui.text(&self.notice).w_fill().text_size(12).line_clamp(3);
                        }
                        if diagnostic {
                            self.diagnostics(ui, s);
                        } else {
                            self.management(ui, s);
                        }
                    });
            });
        });
        event
    }
    fn management(&mut self, ui: &mut Ui<'_>, s: &Status<'_>) {
        let stats = s.mcp.stats();
        let clients = s.mcp.clients();
        let running = s.server.is_some();
        metrics(
            ui,
            &[
                (tr("本次调用"), stats.calls.to_string()),
                (tr("策略拒绝次数"), stats.denied.to_string()),
                (tr("已授权客户端"), clients.len().to_string()),
            ],
        );
        if let Some((code, op)) = stats.last_failure {
            ui.text(language::client_failure(code, &op.id()))
                .text_size(12)
                .w_fill()
                .muted();
        }
        let mut diagnostics = false;
        section(
            ui,
            tr("传输方式、回环端口与配置诊断"),
            |ui| {
                ui.text(if running {
                    tr("服务已启动")
                } else {
                    tr("服务未启动")
                })
                .text_size(12)
                .muted();
            },
            |ui| {
                row(
                    ui,
                    tr("传输协议"),
                    tr("仅允许本机普通用户访问"),
                    |ui| {
                        if running {
                            ui.text(match self.mode {
                                Transport::Http => tr("HTTP 回环"),
                                Transport::Stdio => tr("stdio 管道"),
                                Transport::Both => tr("HTTP 回环 + stdio 管道"),
                            })
                            .text_size(13);
                        } else {
                            ui.segmented(&mut self.mode)
                                .aria_label(tr("服务传输方式"))
                                .small()
                                .children(|g| {
                                    g.item(Transport::Http, tr("HTTP 回环"));
                                    g.item(Transport::Stdio, tr("stdio 管道"));
                                    g.item(Transport::Both, tr("两者"));
                                });
                        }
                    },
                );
                divider(ui);
                if self.mode != Transport::Stdio {
                    let address = self.address();
                    super::settings_row(ui, tr("本机回环端点"), &address, 66, |ui| {
                        if !running {
                            ui.text_input(&mut self.port)
                                .w(72)
                                .max_length(5)
                                .aria_label(tr("本机端口"));
                        }
                        if ui.button(tr("复制地址")).ghost().clicked() {
                            ui.copy_text(&address);
                        }
                        if ui.button(tr("运行配置诊断")).outline().clicked() {
                            diagnostics = true;
                        }
                    });
                } else {
                    row(
                        ui,
                        tr("本机标准输入输出"),
                        "flowgo.exe --mcp-stdio",
                        |ui| {
                            if ui.button(tr("运行配置诊断")).outline().clicked() {
                                diagnostics = true;
                            }
                        },
                    );
                }
                divider(ui);
                ui.row()
                    .w_fill()
                    .px(16)
                    .h(36)
                    .items_center()
                    .children(|ui| {
                        ui.text(crate::language::protocol(
                            VERSION,
                            s.files.coverage.iter().filter(|c| c.visible()).count(),
                        ))
                        .text_size(12)
                        .muted()
                        .w_fill()
                        .truncate();
                    });
            },
        );
        if diagnostics {
            self.page = McpPage::Diagnostics;
            self.stdio = self.mode == Transport::Stdio;
            self.notice.clear();
        }
        let mut create = false;
        section(
            ui,
            tr("已授权客户端"),
            |ui| {
                if ui
                    .button(tr("创建授权"))
                    .primary()
                    .disabled(s.read_only)
                    .clicked()
                {
                    create = true;
                }
            },
            |ui| {
                if clients.is_empty() {
                    ui.column().p(16).children(|ui| {
                        ui.text(tr("创建授权后，客户端可在本次会话内使用选定的工具。"))
                            .text_size(12)
                            .muted()
                            .w_fill();
                    });
                }
                for (i, (id, g)) in clients.iter().enumerate() {
                    if i > 0 {
                        divider(ui);
                    }
                    let mut rights = vec![];
                    if g.names {
                        rights.push(tr("名称"));
                    }
                    if g.content {
                        rights.push(tr("正文"));
                    }
                    if g.history {
                        rights.push(tr("历史"));
                    }
                    if g.extra[7] {
                        rights.push("search_apps")
                    }
                    if g.extra[8] {
                        rights.push("search_bookmarks")
                    }
                    if g.management[0] {
                        rights.push(tr("读取设置"));
                    }
                    if g.management[1] {
                        rights.push(tr("修改设置"));
                    }
                    if g.management[2..].iter().any(|enabled| *enabled) {
                        rights.push(tr("应用和收藏"));
                    }
                    let global = match g.global {
                        Global::Deny => tr("拒绝"),
                        Global::Ask => tr("逐次审核"),
                        Global::Allow => tr("允许"),
                    };
                    let hint = if g.roots.is_empty() {
                        rights.join(tr("、"))
                    } else {
                        language::client_rights(g.roots.len(), &rights.join(tr("、")), global)
                    };
                    row(
                        ui,
                        &format!("{}   ·   {}", g.name, id.label()),
                        &hint,
                        |ui| {
                            if ui.button(tr("详情")).outline().clicked() {
                                self.notice = language::client_details(
                                    &g.name,
                                    &g.roots
                                        .iter()
                                        .map(|r| r.path.display().to_string())
                                        .collect::<Vec<_>>()
                                        .join(tr("、")),
                                    &NAMES
                                        .iter()
                                        .chain(&flowgo_mcp::EXTRA)
                                        .chain(&MANAGEMENT)
                                        .copied()
                                        .filter(|n| g.enabled(n))
                                        .collect::<Vec<_>>()
                                        .join(tr("、")),
                                );
                            }
                            if ui.button(tr("轮换凭据")).outline().clicked() {
                                self.confirm = Some(Confirm::Rotate(*id));
                            }
                            if ui.button(tr("撤权")).outline().clicked() {
                                self.confirm = Some(Confirm::Revoke(*id));
                            }
                        },
                    );
                }
            },
        );
        if create {
            self.reset();
            self.page = McpPage::Authorization;
        }
        tools(ui, None);
    }
    fn confirm(&mut self, ui: &mut Ui<'_>, r: &Registry, action: Confirm) -> Option<SettingEvent> {
        let mut event = None;
        let t = ui.theme();
        let label = match action {
            Confirm::Restart => {
                tr("重启将关闭当前窗口并清除会话授权。以普通权限重新打开 MCP 页面？")
            }
            Confirm::Clear => tr("撤销所有客户端凭据并取消正在执行的请求？"),
            Confirm::Stop => tr("停止服务并撤销全部授权？"),
            Confirm::Revoke(_) => tr("撤销该客户端并取消其正在执行的请求？"),
            Confirm::Rotate(_) => tr("生成新凭据？旧凭据和进行中的请求将立即失效。"),
        };
        ui.row()
            .w_fill()
            .p(12)
            .rounded(10)
            .bg(t.muted)
            .gap(8)
            .items_center()
            .children(|ui| {
                ui.text(label).w_fill().text_size(13);
                if ui.button(tr("取消")).outline().clicked() {
                    self.confirm = None;
                }
                if ui.button(tr("确认")).primary().clicked() {
                    self.confirm = None;
                    self.notice.clear();
                    match action {
                        Confirm::Restart => event = Some(SettingEvent::McpRestartStandard),
                        Confirm::Clear => r.clear(),
                        Confirm::Stop => event = Some(SettingEvent::McpStop),
                        Confirm::Revoke(id) => r.revoke(id),
                        Confirm::Rotate(id) => {
                            if let Ok(key) = r.rotate(id) {
                                self.reveal(key);
                            }
                        }
                    }
                }
            });
        event
    }
}

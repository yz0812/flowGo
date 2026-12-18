use super::install::{AGENTS, Agent};
use super::*;
use serde_json::json;

pub(super) fn configuration(client: usize, stdio: bool, url: &str) -> String {
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.into_os_string().into_string().ok())
        .unwrap_or_else(|| "flowgo.exe".to_owned());
    if client == 1 {
        let body = if stdio {
            format!("command = {}\nargs = [\"--mcp-stdio\"]", json!(exe))
        } else {
            format!(
                "url = {}\nhttp_headers = {{ X-FlowGo-Agent = \"Codex\" }}",
                json!(url)
            )
        };
        return format!("[mcp_servers.flowgo]\n{body}");
    }
    let mut spec = if stdio {
        json!({"command":exe,"args":["--mcp-stdio"]})
    } else {
        json!({"url":url})
    };
    if !stdio && let Some((_, name)) = AGENTS.iter().find(|(agent, _)| *agent as usize == client) {
        spec["headers"] = json!({"X-FlowGo-Agent": name.replace(' ', "-")});
    }
    if client == Agent::OpenCode as usize {
        if stdio {
            spec = json!({"type":"local","command":[exe,"--mcp-stdio"]});
        } else {
            spec["type"] = json!("remote");
            spec["oauth"] = json!(false);
        }
        return serde_json::to_string_pretty(&json!({"mcp":{"servers":{"flowgo":spec}}}))
            .unwrap_or_default();
    }
    if client == Agent::Antigravity as usize && !stdio {
        spec.as_object_mut().unwrap().remove("url");
        spec["serverUrl"] = json!(url);
    }
    if client == 2 {
        spec["type"] = json!(if stdio { "stdio" } else { "http" });
    }
    serde_json::to_string_pretty(&json!({"mcpServers":{"flowgo":spec}})).unwrap_or_default()
}
fn detail(ui: &mut Ui<'_>, label: &str, value: impl FnOnce(&mut Ui<'_>)) {
    ui.row()
        .w_fill()
        .min_h(22)
        .gap(8)
        .items_center()
        .children(|ui| {
            ui.text(label).w(64).text_size(12).muted();
            value(ui);
        });
}
fn chip(ui: &mut Ui<'_>, text: &str) {
    let t = ui.theme();
    ui.row()
        .h(22)
        .px(7)
        .items_center()
        .bg(t.muted)
        .border(1, t.border)
        .rounded(6)
        .children(|ui| {
            ui.text(text).mono().text_size(11);
        });
}
impl Editor {
    pub(super) fn diagnostics(&mut self, ui: &mut Ui<'_>, s: &Status<'_>) {
        let t = ui.theme();
        let state = if let Some(server) = s.server {
            match (server.port(), server.stdio()) {
                (Some(_), true) => tr("HTTP 和 stdio 已启动。客户端可按当前权限直接连接。"),
                (Some(_), _) => tr("仅 HTTP 回环已启动。客户端可按当前权限直接连接。"),
                _ => tr("仅 stdio 已启动。转发进程必须与桌面程序使用同一账户和程序文件。"),
            }
        } else {
            tr("服务已停止。当前没有监听端口，也不接受 stdio 转发。")
        };
        ui.column()
            .w_fill()
            .p(12)
            .rounded(10)
            .border(1, t.border)
            .bg(t.secondary)
            .children(|ui| {
                ui.text(state)
                    .w_fill()
                    .text_color(t.secondary_foreground)
                    .text_size(13);
            });
        ui.row().w_fill().gap(10).items_center().children(|ui| {
            ui.text(tr("客户端配置模板"))
                .text_size(14)
                .font_semibold()
                .w_fill();
            ui.segmented(&mut self.stdio)
                .aria_label(tr("模板传输方式"))
                .small()
                .children(|group| {
                    group.item(false, tr("HTTP 回环模板"));
                    group.item(true, tr("stdio 管道模板"));
                });
        });
        let url = self.address();
        let data = configuration(self.template, self.stdio, &url);
        let valid = self
            .port
            .parse::<u16>()
            .is_ok_and(|v| v != 0 && v.to_string() == self.port);
        ui.column()
            .w_fill()
            .bg(t.surface)
            .rounded(12)
            .border(1, t.border)
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .min_h(44)
                    .px(14)
                    .py(8)
                    .gap(10)
                    .items_center()
                    .children(|ui| {
                        ui.text(tr("目标客户端")).text_size(12).muted().w_fill();
                        ui.segmented(&mut self.template)
                            .aria_label(tr("客户端模板"))
                            .small()
                            .children(|group| {
                                group.item(0, tr("通用"));
                                for (agent, name) in AGENTS {
                                    group.item(agent as usize, name);
                                }
                            });
                    });
                divider(ui);
                ui.row()
                    .w_fill()
                    .px(14)
                    .py(12)
                    .items_center()
                    .gap(12)
                    .children(|ui| {
                        let location = match self.template {
                            1 => Some("~/.codex/config.toml"),
                            2 => Some("~/.claude.json"),
                            3 => Some("~/.cursor/mcp.json"),
                            4 => Some("~/.gemini/config/mcp_config.json"),
                            5 => Some("~/.pi/agent/mcp.json"),
                            6 => Some("~/.config/opencode/opencode.json"),
                            _ => None,
                        };
                        ui.column().w_fill().gap(6).children(|ui| {
                            detail(ui, tr("配置位置"), |ui| match location {
                                Some(path) => chip(ui, path),
                                None => {
                                    ui.text(tr("客户端的 MCP 配置")).text_size(12);
                                }
                            });
                            detail(ui, tr("认证方式"), |ui| {
                                ui.text(tr("本机直连 · 无需凭据")).text_size(12).muted();
                            });
                        });
                        if ui
                            .button(tr("复制配置模板"))
                            .primary()
                            .small()
                            .disabled(!valid && !self.stdio)
                            .clicked()
                        {
                            ui.copy_text(&data);
                            self.notice = tr("模板已复制，未修改任何客户端配置。").into();
                        }
                    });
            });
        let stats = s.mcp.stats();
        let port = s
            .server
            .and_then(|server| server.port())
            .map_or_else(|| tr("未监听").into(), |p| p.to_string());
        let mut action = None;
        section(
            ui,
            tr("本机诊断摘要"),
            |ui| {
                if ui
                    .button(tr("停止服务"))
                    .outline()
                    .disabled(s.server.is_none())
                    .clicked()
                {
                    action = Some(Confirm::Stop);
                }
            },
            |ui| {
                ui.column().p(12).w_fill().gap(10).children(|ui| {
                    metrics(
                        ui,
                        &[
                            (tr("回环端口"), port),
                            (tr("协议版本"), VERSION.into()),
                            (tr("在途请求"), s.mcp.running().to_string()),
                        ],
                    );
                    let success = if stats.calls == 0 {
                        tr("暂无调用").to_string()
                    } else {
                        format!("{:.1}%", stats.succeeded as f64 / stats.calls as f64 * 100.)
                    };
                    ui.text(language::client_stats(
                        &success,
                        stats.average_ms(),
                        stats.p95_ms(),
                        stats.bytes,
                    ))
                    .text_size(12)
                    .w_fill();
                    ui.text(stats.last_failure.map_or_else(
                        || language::client_error(stats.last_error.unwrap_or(tr("无"))),
                        |(code, id)| language::client_failure(code, &id.id()),
                    ))
                    .text_size(12)
                    .muted()
                    .w_fill();
                });
            },
        );
        if action.is_some() {
            self.confirm = action;
        }
        ui.column()
            .w_fill()
            .p(14)
            .bg(t.surface)
            .rounded(12)
            .border(1, t.border)
            .children(|ui| {
                ui.text(tr("配置模板预览")).text_size(13).font_semibold();
                ui.text(if valid || self.stdio {
                    &data
                } else {
                    tr("请先设置有效端口")
                })
                .w_fill()
                .mono()
                .text_size(12);
            });
        tools(ui, Some(&stats));
    }
}

#[test]
fn templates_are_parseable_and_do_not_embed_credentials() {
    for client in 0..=AGENTS.len() {
        for pipe in [true, false] {
            let text = configuration(client, pipe, "http://127.0.0.1:8286/mcp");
            assert!(!text.contains("fg_"));
            assert!(!text.contains("Authorization"));
            assert!(!text.contains("FLOWGO_MCP_TOKEN"));
            assert_eq!(text.contains("--mcp-stdio"), pipe);
            if pipe {
                assert!(text.contains(&json!(std::env::current_exe().unwrap()).to_string()));
            }
            if client != 1 {
                assert!(serde_json::from_str::<serde_json::Value>(&text).is_ok());
            }
        }
    }
}

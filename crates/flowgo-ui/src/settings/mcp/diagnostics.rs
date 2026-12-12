use super::*;
use serde_json::json;

fn configuration(client: usize, stdio: bool, url: &str) -> String {
    if client == 1 {
        let body = if stdio {
            "command = \"flowgo.exe\"\nargs = [\"--mcp-stdio\"]\nenv_vars = [\"FLOWGO_MCP_TOKEN\"]"
                .to_string()
        } else {
            format!("url = \"{url}\"\nbearer_token_env_var = \"FLOWGO_MCP_TOKEN\"")
        };
        return format!("[mcp_servers.flowgo]\n{body}");
    }
    let placeholder = match client {
        2 => "${FLOWGO_MCP_TOKEN}",
        3 => "${env:FLOWGO_MCP_TOKEN}",
        _ => "<PLACEHOLDER_TOKEN>",
    };
    let mut spec = if stdio {
        json!({"command":"flowgo.exe","args":["--mcp-stdio"],"env":{"FLOWGO_MCP_TOKEN":placeholder}})
    } else {
        json!({"url":url,"headers":{"Authorization":format!("Bearer {placeholder}")}})
    };
    if client == 2 {
        spec["type"] = json!(if stdio { "stdio" } else { "http" });
    }
    serde_json::to_string_pretty(&json!({"mcpServers":{"flowgo":spec}})).unwrap_or_default()
}
impl Editor {
    pub(super) fn diagnostics(&mut self, ui: &mut Ui<'_>, s: &Status<'_>) {
        let t = ui.theme();
        let state = if let Some(server) = s.server {
            match (server.port(), server.stdio()) {
                (Some(_), true) => "HTTP 和 stdio 已启动。连接需要本次会话的客户端凭据。",
                (Some(_), _) => "仅 HTTP 回环已启动。请使用当前端口和授权凭据。",
                _ => "仅 stdio 已启动。转发进程必须与桌面程序使用同一账户和程序文件。",
            }
        } else {
            "服务已停止。当前没有监听端口，也不接受 stdio 转发。"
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
            ui.text("客户端配置模板")
                .text_size(14)
                .font_semibold()
                .w_fill();
            ui.segmented(&mut self.stdio).small().children(|group| {
                group.item(false, "HTTP 回环模板");
                group.item(true, "stdio 管道模板");
            });
        });
        let url = self.address();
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
                    .px(14)
                    .h(48)
                    .items_center()
                    .children(|ui| {
                        ui.segmented(&mut self.template).small().children(|group| {
                            for (i, name) in ["通用", "Codex", "Claude Code", "Cursor"]
                                .iter()
                                .enumerate()
                            {
                                group.item(i, *name);
                            }
                        });
                    });
                divider(ui);
                let data = configuration(self.template, self.stdio, &url);
                ui.column().w_fill().p(14).bg(t.background).children(|ui| {
                    ui.text(if valid || self.stdio {
                        &data
                    } else {
                        "请先设置有效端口"
                    })
                    .w_fill()
                    .mono()
                    .text_size(12);
                });
                divider(ui);
                ui.row()
                    .w_fill()
                    .min_h(54)
                    .px(14)
                    .py(8)
                    .items_center()
                    .gap(10)
                    .children(|ui| {
                        let hint = if self.template == 0 {
                            "替换凭据占位符。stdio 请指定当前程序的完整路径。"
                        } else {
                            "在客户端环境设置 FLOWGO_MCP_TOKEN。stdio 请指定当前程序路径。"
                        };
                        ui.text(hint).w_fill().text_size(12).muted().line_clamp(3);
                        if ui
                            .button("复制配置模板")
                            .primary()
                            .disabled(!valid && !self.stdio)
                            .clicked()
                        {
                            ui.copy_text(&data);
                            self.notice = "模板已复制，未修改任何客户端配置。".into();
                        }
                    });
            });
        let stats = s.mcp.stats();
        let port = s
            .server
            .and_then(|server| server.port())
            .map_or_else(|| "未监听".into(), |p| p.to_string());
        let mut action = None;
        section(
            ui,
            "本机诊断摘要",
            |ui| {
                if ui
                    .button("停止服务")
                    .outline()
                    .disabled(s.server.is_none())
                    .clicked()
                {
                    action = Some(Confirm::Stop);
                }
                if ui
                    .button("全部撤权")
                    .outline()
                    .disabled(s.mcp.clients().is_empty())
                    .clicked()
                {
                    action = Some(Confirm::Clear);
                }
            },
            |ui| {
                ui.column().p(12).w_fill().gap(10).children(|ui| {
                    metrics(
                        ui,
                        &[
                            ("回环端口", port),
                            ("协议版本", VERSION.into()),
                            ("在途请求", s.mcp.running().to_string()),
                        ],
                    );
                    let success = if stats.calls == 0 {
                        "暂无调用".to_string()
                    } else {
                        format!("{:.1}%", stats.succeeded as f64 / stats.calls as f64 * 100.)
                    };
                    ui.text(format!(
                        "成功率 {success}  ·  平均 {} ms  ·  P95 {} ms  ·  结果 {} B",
                        stats.average_ms(),
                        stats.p95_ms(),
                        stats.bytes
                    ))
                    .text_size(12)
                    .w_fill();
                    ui.text(stats.last_failure.map_or_else(
                        || format!("最近错误类别  {}", stats.last_error.unwrap_or("无")),
                        |(code, id)| format!("最近调用失败  {code}  ·  {}", id.id()),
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
        tools(ui, Some(&stats));
    }
}

#[test]
fn templates_are_parseable_and_do_not_embed_credentials() {
    for client in 0..4 {
        for pipe in [true, false] {
            let text = configuration(client, pipe, "http://127.0.0.1:8286/mcp");
            assert!(!text.contains("fg_"));
            assert_eq!(text.contains("--mcp-stdio"), pipe);
            if client != 1 {
                assert!(serde_json::from_str::<serde_json::Value>(&text).is_ok());
            }
        }
    }
}

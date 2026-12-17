use super::diagnostics::configuration;
use super::*;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use toml_edit::DocumentMut;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Agent {
    Codex = 1,
    Claude,
    Cursor,
}

impl Agent {
    fn path(self, home: &Path) -> PathBuf {
        match self {
            Self::Codex => env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".codex"))
                .join("config.toml"),
            Self::Claude => env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.to_owned())
                .join(".claude.json"),
            Self::Cursor => home.join(".cursor").join("mcp.json"),
        }
    }

    fn merge(self, old: &str, spec: &str, replace: bool) -> io::Result<Option<String>> {
        let invalid = io::ErrorKind::InvalidData;
        if self == Self::Codex {
            let mut doc = old.parse::<DocumentMut>().map_err(|_| invalid)?;
            let config = spec.parse::<DocumentMut>().map_err(|_| invalid)?;
            let servers = doc
                .entry("mcp_servers")
                .or_insert(toml_edit::Item::Table(Default::default()))
                .as_table_mut()
                .ok_or(invalid)?;
            let entry = config["mcp_servers"]["flowgo"].clone();
            if let Some(existing) = servers.get("flowgo") {
                if existing.to_string() == entry.to_string() {
                    return Ok(None);
                }
                if !replace {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
            }
            servers.insert("flowgo", entry);
            Ok(Some(doc.to_string()))
        } else {
            let mut doc: Value = serde_json::from_str(old).map_err(|_| invalid)?;
            let mut config: Value = serde_json::from_str(spec).map_err(|_| invalid)?;
            let servers = doc
                .as_object_mut()
                .ok_or(invalid)?
                .entry("mcpServers")
                .or_insert(json!({}))
                .as_object_mut()
                .ok_or(invalid)?;
            let entry = config["mcpServers"]["flowgo"].take();
            if let Some(existing) = servers.get("flowgo") {
                if existing == &entry {
                    return Ok(None);
                }
                if !replace {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
            }
            servers.insert("flowgo".into(), entry);
            Ok(Some(serde_json::to_string_pretty(&doc)? + "\n"))
        }
    }

    fn install(self, path: &Path, spec: &str, replace: bool) -> io::Result<bool> {
        let parent = path
            .parent()
            .filter(|_| path.is_absolute())
            .ok_or(io::ErrorKind::InvalidInput)?;
        let old = match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() && meta.len() <= 16 * 1024 * 1024 => {
                Some(fs::read_to_string(path)?)
            }
            Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let empty = if self == Self::Codex { "" } else { "{}" };
        let Some(next) = self.merge(old.as_deref().unwrap_or(empty), spec, replace)? else {
            return Ok(false);
        };
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(next.as_bytes())?;
        temp.as_file().sync_all()?;
        if let Some(old) = old {
            if fs::read_to_string(path)? != old {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            temp.persist(path)?;
        } else {
            temp.persist_noclobber(path)?;
        }
        Ok(true)
    }
}

impl Editor {
    fn save_agent(&mut self, agent: Agent, name: &str, path: &Path, replace: bool, url: &str) {
        self.replace_agent = None;
        let spec = configuration(agent as usize, self.stdio, url);
        let result = match agent.install(path, &spec, replace) {
            Ok(true) => tr("已安装，请重新加载客户端。"),
            Ok(false) => tr("当前配置已安装。"),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                self.replace_agent = Some(agent);
                tr("已有不同的 flowgo 配置。确认替换将覆盖该项。")
            }
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                tr("配置文件格式不受支持，未写入。")
            }
            Err(_) => tr("写入失败，请检查文件权限或关闭客户端后重试。"),
        };
        self.notice = format!("{name} · {result}");
    }

    fn agent_list(&mut self, ui: &mut Ui<'_>, ready: bool, url: &str) {
        section(
            ui,
            tr("选择客户端"),
            |_| {},
            |ui| {
                for (agent, name) in [
                    (Agent::Codex, "Codex"),
                    (Agent::Claude, "Claude Code"),
                    (Agent::Cursor, "Cursor"),
                ] {
                    if agent != Agent::Codex {
                        divider(ui);
                    }
                    let path = env::home_dir()
                        .map(|home| agent.path(&home))
                        .unwrap_or_default();
                    let replace = self.replace_agent == Some(agent);
                    row(ui, name, &path.display().to_string(), |ui| {
                        if replace && ui.button(tr("取消")).ghost().clicked() {
                            self.replace_agent = None;
                            self.notice.clear();
                        }
                        if ui
                            .button(if replace {
                                tr("确认替换")
                            } else {
                                tr("安装")
                            })
                            .outline()
                            .disabled(!ready || !path.is_absolute())
                            .clicked()
                        {
                            self.save_agent(agent, name, &path, replace, url);
                        }
                    });
                }
            },
        );
    }

    pub(in crate::settings) fn install_page(&mut self, ui: &mut Ui<'_>, s: &Status<'_>) {
        if ui.take_key(Key::Escape) {
            self.reset();
            return;
        }
        let hint = tr(
            "安装只写入连接配置。为每个客户端单独创建授权，将会话凭据设为该客户端进程的 FLOWGO_MCP_TOKEN，再重启客户端。",
        );
        let t = ui.theme();
        let port = s.server.and_then(|v| v.port());
        let pipe = s.server.is_some_and(|v| v.stdio());
        let ready = (port.is_some() || pipe) && !s.read_only;
        let url = format!("http://127.0.0.1:{}/mcp", port.unwrap_or_default());
        ui.column().fill().bg(t.background).children(|ui| {
            ui.row()
                .w_fill()
                .h(72)
                .px(24)
                .gap(12)
                .items_center()
                .children(|ui| {
                    super::super::brand(ui, tr("安装到 AI Agent"), 30);
                    ui.text(tr("用户配置 · 仅本机"))
                        .w_fill()
                        .muted()
                        .text_size(12);
                    if ui.button(tr("返回服务管理")).outline().clicked() {
                        self.reset();
                    }
                });
            divider(ui);
            ui.scroll().fill().children(|ui| {
                ui.column().w_fill().p(24).gap(16).children(|ui| {
                    if !ready {
                        ui.text(if s.read_only {
                            tr("只读模式下不能安装客户端配置。")
                        } else {
                            tr("请先返回服务管理，启动 MCP。")
                        })
                        .text_color(t.danger)
                        .w_fill()
                        .text_size(13);
                    } else {
                        if port.is_none() || !pipe {
                            self.stdio = pipe;
                        }
                        let before = self.stdio;
                        section(
                            ui,
                            tr("传输协议"),
                            |ui| {
                                if port.is_some() && pipe {
                                    ui.segmented(&mut self.stdio)
                                        .aria_label(tr("服务传输方式"))
                                        .small()
                                        .children(|g| {
                                            g.item(false, tr("HTTP 回环"));
                                            g.item(true, tr("stdio 管道"));
                                        });
                                }
                            },
                            |ui| {
                                ui.column().w_fill().p(14).children(|ui| {
                                    ui.text(if before {
                                        "flowgo.exe --mcp-stdio"
                                    } else {
                                        &url
                                    })
                                    .mono()
                                    .text_size(13)
                                    .w_fill();
                                });
                            },
                        );
                        if before != self.stdio {
                            self.replace_agent = None;
                            self.notice.clear();
                        }
                    }
                    self.agent_list(ui, ready, &url);
                    if !self.notice.is_empty() {
                        ui.text(&self.notice).font_medium().text_size(13).w_fill();
                    }
                    ui.column()
                        .w_fill()
                        .rounded(12)
                        .bg(t.secondary)
                        .p(16)
                        .gap(6)
                        .children(|ui| {
                            ui.text(tr("客户端授权")).font_semibold().text_size(14);
                            ui.text(hint).w_fill().text_size(13);
                            ui.text(tr("停服或退出后，请重新授权并更新环境变量。"))
                                .muted()
                                .text_size(12)
                                .w_fill();
                        });
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const URL: &str = "http://127.0.0.1:8286/mcp";

    #[test]
    fn install_preserves_other_servers_and_requires_explicit_replacement() {
        let dir = tempfile::tempdir().unwrap();
        for agent in [Agent::Codex, Agent::Claude, Agent::Cursor] {
            let path = dir.path().join(format!("agent-{}/config", agent as usize));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let old = if agent == Agent::Codex {
                "# keep\nmodel = 'test'\n[mcp_servers.other]\ncommand = 'other-command'\n"
            } else {
                r#"{"model":"test","mcpServers":{"other":{"command":"other-command"}}}"#
            };
            fs::write(&path, old).unwrap();
            let http = configuration(agent as usize, false, URL);
            let pipe = configuration(agent as usize, true, URL);
            assert!(agent.install(&path, &http, false).unwrap());
            assert!(!agent.install(&path, &http, false).unwrap());
            let saved = fs::read_to_string(&path).unwrap();
            assert!(saved.contains(URL));
            assert_eq!(
                agent.install(&path, &pipe, false).unwrap_err().kind(),
                io::ErrorKind::AlreadyExists
            );
            assert_eq!(saved, fs::read_to_string(&path).unwrap());
            assert!(agent.install(&path, &pipe, true).unwrap());
            let new = fs::read_to_string(&path).unwrap();
            assert!(
                new.contains("other-command")
                    && new.contains("model")
                    && new.contains("--mcp-stdio")
                    && !new.contains(URL)
            );
            if agent == Agent::Codex {
                assert!(new.contains("# keep"));
            }
        }
    }

    #[test]
    fn creates_missing_configs_and_leaves_invalid_files_untouched() {
        let dir = tempfile::tempdir().unwrap();
        for agent in [Agent::Codex, Agent::Claude, Agent::Cursor] {
            let path = dir.path().join(format!("agent-{}/config", agent as usize));
            let spec = configuration(agent as usize, false, URL);
            assert!(agent.install(&path, &spec, false).unwrap());
            assert!(!agent.install(&path, &spec, false).unwrap());
            fs::write(&path, "[invalid").unwrap();
            assert!(agent.install(&path, &spec, true).is_err());
            assert_eq!(fs::read_to_string(path).unwrap(), "[invalid");
        }
    }
}

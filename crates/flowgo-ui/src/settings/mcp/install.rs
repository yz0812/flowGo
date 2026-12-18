use super::diagnostics::configuration;
use super::*;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
};
use toml_edit::DocumentMut;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AgentState {
    NotInstalled,
    Installed,
    Outdated,
    Other,
}

pub(super) struct ScanCache {
    stdio: bool,
    url: String,
    states: [AgentState; AGENTS.len()],
}

fn read_config_file(path: &Path) -> io::Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() <= 16 * 1024 * 1024 => {
            fs::read_to_string(path).map(Some)
        }
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Agent {
    Codex = 1,
    Claude,
    Cursor,
    Antigravity,
    Pi,
    OpenCode,
}

pub(super) const AGENTS: [(Agent, &str); 6] = [
    (Agent::Codex, "Codex"),
    (Agent::Claude, "Claude Code"),
    (Agent::Cursor, "Cursor"),
    (Agent::Antigravity, "Antigravity"),
    (Agent::Pi, "Pi"),
    (Agent::OpenCode, "OpenCode"),
];

impl Agent {
    fn icon(self) -> &'static cpui::Bitmap {
        static ICONS: std::sync::OnceLock<[cpui::Bitmap; AGENTS.len()]> =
            std::sync::OnceLock::new();
        &ICONS.get_or_init(|| {
            let images: [&[u8]; AGENTS.len()] = [
                include_bytes!("../../../assets/agents/codex.png"),
                include_bytes!("../../../assets/agents/claude.png"),
                include_bytes!("../../../assets/agents/cursor.png"),
                include_bytes!("../../../assets/agents/antigravity.png"),
                include_bytes!("../../../assets/agents/pi.png"),
                include_bytes!("../../../assets/agents/opencode.png"),
            ];
            images.map(|bytes| {
                let pixels = image::ImageReader::with_format(
                    io::Cursor::new(bytes),
                    image::ImageFormat::Png,
                )
                .decode()
                .expect("embedded agent icon")
                .into_rgba8();
                cpui::Bitmap::from_rgba(pixels.width(), pixels.height(), pixels.into_raw())
                    .expect("valid agent icon dimensions")
            })
        })[self as usize - 1]
    }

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
            Self::Antigravity => {
                let current = home.join(".gemini/config/mcp_config.json");
                let legacy = home.join(".gemini/antigravity/mcp_config.json");
                if !current.exists() && legacy.exists() {
                    legacy
                } else {
                    current
                }
            }
            Self::Pi => env::var_os("PI_CODING_AGENT_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".pi/agent"))
                .join("mcp.json"),
            Self::OpenCode => {
                let dir = env::var_os("XDG_CONFIG_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".config"))
                    .join("opencode");
                let path = dir.join("opencode.json");
                let jsonc = dir.join("opencode.jsonc");
                if !path.exists() && jsonc.exists() {
                    jsonc
                } else {
                    path
                }
            }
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
            let mut servers = &mut doc;
            let keys: &[&str] = if self == Self::OpenCode {
                &["mcp", "servers"]
            } else {
                &["mcpServers"]
            };
            for &key in keys {
                servers = servers
                    .as_object_mut()
                    .ok_or(invalid)?
                    .entry(key)
                    .or_insert(json!({}));
                config = config.get_mut(key).ok_or(invalid)?.take();
            }
            let servers = servers.as_object_mut().ok_or(invalid)?;
            let entry = config.get_mut("flowgo").ok_or(invalid)?.take();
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

    fn inspect(self, path: &Path, spec: &str) -> AgentState {
        if !path.is_absolute() {
            return AgentState::NotInstalled;
        }
        let old = match read_config_file(path) {
            Ok(Some(text)) => text,
            Ok(None) => return AgentState::NotInstalled,
            Err(_) => return AgentState::Other,
        };
        match self.merge(&old, spec, false) {
            Ok(None) => AgentState::Installed,
            Ok(Some(_)) => AgentState::NotInstalled,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => AgentState::Outdated,
            Err(_) => {
                if old.contains("flowgo") {
                    AgentState::Other
                } else {
                    AgentState::NotInstalled
                }
            }
        }
    }

    fn install(self, path: &Path, spec: &str, replace: bool) -> io::Result<bool> {
        let parent = path
            .parent()
            .filter(|_| path.is_absolute())
            .ok_or(io::ErrorKind::InvalidInput)?;
        let old = read_config_file(path)?;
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
    fn save_agent(&mut self, agent: Agent, path: &Path, replace: bool, url: &str) {
        self.replace_agent = None;
        let name = AGENTS[agent as usize - 1].1;
        let spec = configuration(agent as usize, self.stdio, url);
        let result = match agent.install(path, &spec, replace) {
            Ok(_) => tr("已安装，请重新加载客户端。"),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                self.replace_agent = Some(agent);
                tr("已有不同的 flowgo 配置。确认替换将覆盖该项。")
            }
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                tr("配置文件格式不受支持，未写入。")
            }
            Err(_) => tr("写入失败，请检查文件权限或关闭客户端后重试。"),
        };
        self.scanned_agents = None;
        self.notice = format!("{name} · {result}");
    }

    fn agent_states(&mut self, url: &str) -> [AgentState; AGENTS.len()] {
        if let Some(cache) = &self.scanned_agents
            && cache.stdio == self.stdio
            && cache.url == url
        {
            return cache.states;
        }
        let home = env::home_dir();
        let states = AGENTS.map(|(agent, _)| match &home {
            Some(home) => {
                let spec = configuration(agent as usize, self.stdio, url);
                agent.inspect(&agent.path(home), &spec)
            }
            None => AgentState::NotInstalled,
        });
        self.scanned_agents = Some(ScanCache {
            stdio: self.stdio,
            url: url.to_owned(),
            states,
        });
        states
    }

    fn agent_list(
        &mut self,
        ui: &mut Ui<'_>,
        ready: bool,
        url: &str,
        states: &[AgentState; AGENTS.len()],
    ) {
        let t = ui.theme();
        let mut recheck = false;
        section(
            ui,
            tr("选择客户端"),
            |ui| {
                if ui.button(tr("重新检查")).ghost().clicked() {
                    recheck = true;
                }
            },
            |ui| {
                for ((agent, name), &state) in AGENTS.iter().zip(states.iter()) {
                    if *agent != Agent::Codex {
                        divider(ui);
                    }
                    let path = env::home_dir()
                        .map(|home| agent.path(&home))
                        .unwrap_or_default();
                    let replace = self.replace_agent == Some(*agent);
                    super::super::settings_row_with_icon(
                        ui,
                        name,
                        &path.display().to_string(),
                        55,
                        Some(agent.icon()),
                        |ui| {
                            match state {
                                AgentState::Installed => {
                                    ui.text(tr("已安装"))
                                        .text_size(12)
                                        .text_color(crate::accent_text(t));
                                }
                                AgentState::Outdated => {
                                    ui.text(tr("配置需更新")).text_size(12).text_color(t.danger);
                                }
                                AgentState::Other => {
                                    ui.text(tr("已有其他配置")).text_size(12).muted();
                                }
                                AgentState::NotInstalled => {}
                            }
                            if replace && ui.button(tr("取消")).ghost().clicked() {
                                self.replace_agent = None;
                                self.notice.clear();
                            }
                            if ui
                                .button(if replace {
                                    tr("确认替换")
                                } else if state == AgentState::Installed {
                                    tr("重新安装")
                                } else {
                                    tr("安装")
                                })
                                .outline()
                                .disabled(!ready || !path.is_absolute())
                                .clicked()
                            {
                                self.save_agent(*agent, &path, replace, url);
                            }
                        },
                    );
                }
            },
        );
        if recheck {
            self.scanned_agents = None;
            self.replace_agent = None;
            self.notice.clear();
        }
    }

    pub(in crate::settings) fn install_page(&mut self, ui: &mut Ui<'_>, s: &Status<'_>) {
        if ui.take_key(Key::Escape) {
            self.reset();
            return;
        }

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
                            self.scanned_agents = None;
                            self.notice.clear();
                        }
                    }
                    let states = self.agent_states(&url);
                    self.agent_list(ui, ready, &url, &states);
                    if !self.notice.is_empty() {
                        ui.text(&self.notice).font_medium().text_size(13).w_fill();
                    }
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
    fn every_agent_has_an_embedded_icon_and_stable_index() {
        for (index, (agent, _)) in AGENTS.iter().enumerate() {
            assert_eq!(*agent as usize, index + 1);
            agent.icon();
        }
    }

    #[test]
    fn install_preserves_other_servers_and_requires_explicit_replacement() {
        let dir = tempfile::tempdir().unwrap();
        for (agent, _) in AGENTS {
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
            assert_eq!(agent.inspect(&path, &http), AgentState::NotInstalled);
            assert!(agent.install(&path, &http, false).unwrap());
            assert!(!agent.install(&path, &http, false).unwrap());
            assert_eq!(agent.inspect(&path, &http), AgentState::Installed);
            let saved = fs::read_to_string(&path).unwrap();
            assert!(saved.contains(URL));
            assert!(!saved.contains("Authorization"));
            assert!(!saved.contains("fg_"));
            assert_eq!(agent.inspect(&path, &pipe), AgentState::Outdated);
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
                    && !new.contains("FLOWGO_MCP_TOKEN")
            );
            assert_eq!(agent.inspect(&path, &pipe), AgentState::Installed);
            if agent == Agent::Codex {
                assert!(new.contains("# keep"));
            }
        }
    }

    #[test]
    fn creates_missing_configs_and_detects_legacy_credentials_as_outdated() {
        let dir = tempfile::tempdir().unwrap();
        for (agent, _) in AGENTS {
            let path = dir.path().join(format!("agent-{}/config", agent as usize));
            let spec = configuration(agent as usize, false, URL);
            assert_eq!(agent.inspect(&path, &spec), AgentState::NotInstalled);
            assert!(agent.install(&path, &spec, false).unwrap());
            assert!(!agent.install(&path, &spec, false).unwrap());
            assert_eq!(agent.inspect(&path, &spec), AgentState::Installed);

            let legacy = if agent == Agent::Codex {
                "[mcp_servers.flowgo]\nurl = \"http://127.0.0.1:8286/mcp\"\nhttp_headers = { Authorization = \"Bearer fg_old\" }\n".to_owned()
            } else if agent == Agent::OpenCode {
                r#"{"mcp":{"servers":{"flowgo":{"type":"remote","url":"http://127.0.0.1:8286/mcp","headers":{"Authorization":"Bearer fg_old"}}}}}"#.to_owned()
            } else {
                r#"{"mcpServers":{"flowgo":{"url":"http://127.0.0.1:8286/mcp","headers":{"Authorization":"Bearer fg_old"}}}}"#.to_owned()
            };
            fs::write(&path, legacy).unwrap();
            assert_eq!(agent.inspect(&path, &spec), AgentState::Outdated);

            let mut editor = Editor::default();
            editor.save_agent(agent, &path, false, URL);
            assert_eq!(editor.replace_agent, Some(agent));
            editor.save_agent(agent, &path, true, URL);
            assert_eq!(editor.replace_agent, None);
            assert_eq!(agent.inspect(&path, &spec), AgentState::Installed);

            fs::write(&path, "// comment\n{\"other\": 1}\n").unwrap();
            assert_eq!(agent.inspect(&path, &spec), AgentState::NotInstalled);
            fs::write(&path, "// comment\n{\"flowgo\": {}}\n").unwrap();
            assert_eq!(agent.inspect(&path, &spec), AgentState::Other);
            assert!(agent.install(&path, &spec, true).is_err());
        }
    }
}

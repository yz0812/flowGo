use super::diagnostics::agent_config;
#[cfg(test)]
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
    fn save_agent(
        &mut self,
        registry: &Registry,
        agent: Agent,
        path: &Path,
        replace: bool,
        url: &str,
    ) {
        self.replace_agent = None;
        let Some(id) = self.selected else {
            return;
        };
        let name = AGENTS[agent as usize - 1].1;
        let result = match registry.install_credential(id, name, |key| {
            let spec = agent_config(agent as usize, self.stdio, url, Some(key));
            agent.install(path, &spec, replace)
        }) {
            Ok(_) => {
                self.key = None;
                tr("已安装，请重新加载客户端。")
            }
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

    fn agent_list(&mut self, registry: &Registry, ui: &mut Ui<'_>, ready: bool, url: &str) {
        let installed = self
            .selected
            .map(|id| registry.installed_agents(id))
            .unwrap_or_default();
        section(
            ui,
            tr("选择客户端"),
            |_| {},
            |ui| {
                for (agent, name) in AGENTS {
                    if agent != Agent::Codex {
                        divider(ui);
                    }
                    let path = env::home_dir()
                        .map(|home| agent.path(&home))
                        .unwrap_or_default();
                    let replace = self.replace_agent == Some(agent);
                    super::super::settings_row_with_icon(
                        ui,
                        name,
                        &path.display().to_string(),
                        55,
                        Some(agent.icon()),
                        |ui| {
                            if replace && ui.button(tr("取消")).ghost().clicked() {
                                self.replace_agent = None;
                                self.notice.clear();
                            }
                            if ui
                                .button(if replace {
                                    tr("确认替换")
                                } else if installed.iter().any(|n| n == name) {
                                    tr("重新安装")
                                } else {
                                    tr("安装")
                                })
                                .outline()
                                .disabled(!ready || self.selected.is_none() || !path.is_absolute())
                                .clicked()
                            {
                                self.save_agent(registry, agent, &path, replace, url);
                            }
                        },
                    );
                }
            },
        );
    }

    fn grant_picker(&mut self, ui: &mut Ui<'_>, s: &Status<'_>, ready: bool) -> bool {
        let clients = s.mcp.clients();
        if !clients.iter().any(|(id, _)| Some(*id) == self.selected) {
            self.selected = None;
            self.replace_agent = None;
        }
        let mut create = false;
        section(
            ui,
            tr("选择授权"),
            |ui| {
                if ui
                    .button(tr("创建授权"))
                    .outline()
                    .disabled(s.read_only)
                    .clicked()
                {
                    create = true;
                }
            },
            |ui| {
                ui.column().w_fill().p(16).gap(6).children(|ui| {
                    ui.text(tr("同一凭证可安装到多个客户端，共享权限和调用统计。"))
                        .w_fill()
                        .text_size(13);
                    ui.text(tr(
                        "Token 会明文写入配置。轮换或撤销凭证会影响所有共用它的客户端。",
                    ))
                    .muted()
                    .text_size(12)
                    .w_fill();
                });
                for (id, g) in &clients {
                    divider(ui);
                    let selected = self.selected == Some(*id);
                    let mut title = format!("{} · {}", g.name, id.label());
                    let agents = s.mcp.installed_agents(*id);
                    if !agents.is_empty() {
                        title.push_str(" · ");
                        title.push_str(&agents.join(" / "));
                    }
                    row(ui, &title, &grant_summary(g), |ui| {
                        if ui.button(tr("详情")).ghost().clicked() {
                            self.open_grant(Some((*id, g.clone())));
                        }
                        if ui
                            .button(if selected {
                                tr("已选中")
                            } else {
                                tr("选择")
                            })
                            .outline()
                            .disabled(!ready || selected)
                            .clicked()
                        {
                            self.selected = Some(*id);
                            self.replace_agent = None;
                            self.notice.clear();
                        }
                    });
                }
            },
        );
        create
    }

    pub(in crate::settings) fn install_page(&mut self, ui: &mut Ui<'_>, s: &Status<'_>) {
        if !self.auth_open && ui.take_key(Key::Escape) {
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
                            self.notice.clear();
                        }
                    }
                    if self.grant_picker(ui, s, ready) {
                        self.open_grant(None);
                        return;
                    }
                    self.agent_list(s.mcp, ui, ready, &url);
                    if !self.auth_open && !self.notice.is_empty() {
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
    fn one_credential_installs_all_agents_and_tracks_replacements() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::new(dir.path().join("private"));
        let (id, key) = registry.create(Grant::software("shared".into())).unwrap();
        for (agent, name) in AGENTS {
            let path = dir.path().join(name);
            let mut editor = Editor {
                selected: Some(id),
                stdio: agent as usize % 2 == 0,
                ..Default::default()
            };
            for _ in 0..2 {
                editor.save_agent(&registry, agent, &path, false, URL);
                assert!(fs::read_to_string(&path).unwrap().contains(&key));
            }
        }
        assert_eq!(registry.installed_agents(id), AGENTS.map(|(_, name)| name));
        assert_eq!(registry.authenticate(&key), Ok(id));
        let (other, _) = registry.create(Grant::software("other".into())).unwrap();
        let mut editor = Editor {
            selected: Some(other),
            ..Default::default()
        };
        let path = dir.path().join("Cursor");
        editor.save_agent(&registry, Agent::Cursor, &path, false, URL);
        assert!(registry.installed_agents(other).is_empty());
        assert!(registry.installed_agents(id).iter().any(|n| n == "Cursor"));
        editor.save_agent(&registry, Agent::Cursor, &path, true, URL);
        assert_eq!(registry.installed_agents(other), ["Cursor"]);
        assert!(!registry.installed_agents(id).iter().any(|n| n == "Cursor"));
        assert_eq!(registry.installed_agents(id).len(), 5);
        let new_key = registry.rotate(id).unwrap();
        assert!(registry.authenticate(&key).is_err());
        let new_id = registry.authenticate(&new_key).unwrap();
        assert!(registry.installed_agents(new_id).is_empty());
        registry.revoke(new_id);
        assert!(
            registry
                .install_credential(new_id, "Cursor", |_| Ok(()))
                .is_err()
        );
    }

    #[test]
    fn installation_binds_only_the_selected_grant() {
        let dir = tempfile::tempdir().unwrap();
        let r = Registry::new(dir.path().join("private"));
        let (_, other) = r.create(Grant::software("other".into())).unwrap();
        for (agent, _) in AGENTS {
            for stdio in [false, true] {
                let path = dir.path().join("config");
                let (id, old) = r
                    .create(Grant::software(format!("test{}{}", agent as usize, stdio)))
                    .unwrap();
                let mut editor = Editor {
                    stdio,
                    ..Default::default()
                };
                editor.save_agent(&r, agent, &path, false, URL);
                assert!(!path.exists());
                fs::write(&path, configuration(agent as usize, stdio, URL)).unwrap();
                editor.selected = Some(id);
                editor.save_agent(&r, agent, &path, false, URL);
                assert!(editor.replace_agent == Some(agent));
                assert_eq!(r.authenticate(&old), Ok(id));
                editor.save_agent(&r, agent, &path, true, URL);
                assert_eq!(editor.selected, Some(id));
                let data = fs::read_to_string(&path).unwrap();
                let raw = if agent == Agent::Codex {
                    let doc = data.parse::<DocumentMut>().unwrap();
                    let entry = &doc["mcp_servers"]["flowgo"];
                    if stdio {
                        &entry["env"]["FLOWGO_MCP_TOKEN"]
                    } else {
                        &entry["http_headers"]["Authorization"]
                    }
                    .as_str()
                    .unwrap()
                    .to_owned()
                } else {
                    let doc: Value = serde_json::from_str(&data).unwrap();
                    let entry = if agent == Agent::OpenCode {
                        &doc["mcp"]["servers"]["flowgo"]
                    } else {
                        &doc["mcpServers"]["flowgo"]
                    };
                    if stdio && agent == Agent::OpenCode {
                        &entry["environment"]["FLOWGO_MCP_TOKEN"]
                    } else if stdio {
                        &entry["env"]["FLOWGO_MCP_TOKEN"]
                    } else {
                        &entry["headers"]["Authorization"]
                    }
                    .as_str()
                    .unwrap()
                    .to_owned()
                };
                let key = if stdio {
                    raw.as_str()
                } else {
                    raw.strip_prefix("Bearer ").unwrap()
                };
                let active = r.authenticate(key).unwrap();
                assert_eq!(active, id);
                assert!(key == old);
                assert_ne!(r.authenticate(&other).unwrap(), active);
                assert!(!editor.notice.contains(key));
                r.revoke(active);
                fs::remove_file(path).unwrap();
            }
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
        for (agent, _) in AGENTS {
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

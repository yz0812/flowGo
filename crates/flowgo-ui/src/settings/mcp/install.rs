use super::diagnostics::configuration;
use super::*;
use flowgo_mcp::{SKILL, SKILL_NAME};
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SkillState {
    Missing,
    Current,
    Outdated,
}

pub(super) struct ScanCache {
    stdio: bool,
    url: String,
    states: [AgentState; AGENTS.len()],
    skills: [SkillState; AGENTS.len()],
}

fn skill_state(file: &Path) -> SkillState {
    match read_config_file(file) {
        Ok(Some(text)) if text == SKILL => SkillState::Current,
        Ok(None) => SkillState::Missing,
        _ => SkillState::Outdated,
    }
}

/// The `flowgo` skill folder belongs to flowGo, so a stale copy is replaced without asking.
fn install_skill(file: &Path) -> io::Result<bool> {
    let dir = file
        .parent()
        .filter(|_| file.is_absolute())
        .ok_or(io::ErrorKind::InvalidInput)?;
    let old = read_config_file(file)?;
    if old.as_deref() == Some(SKILL) {
        return Ok(false);
    }
    fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(SKILL.as_bytes())?;
    temp.as_file().sync_all()?;
    if old.is_some() {
        temp.persist(file)?;
    } else {
        temp.persist_noclobber(file)?;
    }
    Ok(true)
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

    /// Codex, Cursor, Pi and OpenCode all read the shared `~/.agents/skills` root, so one
    /// copy serves them without duplicate skill names. The others only read their own root.
    fn skill_path(self, home: &Path) -> PathBuf {
        let root = match self {
            Self::Claude => env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".claude"))
                .join("skills"),
            Self::Antigravity => {
                let legacy = home.join(".gemini/antigravity");
                if self.path(home).starts_with(&legacy) {
                    legacy.join("skills")
                } else {
                    home.join(".gemini/config/skills")
                }
            }
            Self::Codex | Self::Cursor | Self::Pi | Self::OpenCode => home.join(".agents/skills"),
        };
        root.join(SKILL_NAME).join("SKILL.md")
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
    fn save_agent(&mut self, agent: Agent, path: &Path, skill: &Path, replace: bool, url: &str) {
        self.replace_agent = None;
        let name = AGENTS[agent as usize - 1].1;
        let spec = configuration(agent as usize, self.stdio, url);
        let result = match agent.install(path, &spec, replace) {
            Ok(_) => match install_skill(skill) {
                Ok(_) => tr("已安装 MCP 和 Skill，请重新加载客户端。"),
                Err(_) => tr("MCP 已安装，Skill 写入失败。请按下方步骤手动安装 Skill。"),
            },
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

    fn agent_states(
        &mut self,
        url: &str,
    ) -> ([AgentState; AGENTS.len()], [SkillState; AGENTS.len()]) {
        if let Some(cache) = &self.scanned_agents
            && cache.stdio == self.stdio
            && cache.url == url
        {
            return (cache.states, cache.skills);
        }
        let home = env::home_dir();
        let states = AGENTS.map(|(agent, _)| match &home {
            Some(home) => {
                let spec = configuration(agent as usize, self.stdio, url);
                agent.inspect(&agent.path(home), &spec)
            }
            None => AgentState::NotInstalled,
        });
        let skills = AGENTS.map(|(agent, _)| match &home {
            Some(home) => skill_state(&agent.skill_path(home)),
            None => SkillState::Missing,
        });
        self.scanned_agents = Some(ScanCache {
            stdio: self.stdio,
            url: url.to_owned(),
            states,
            skills,
        });
        (states, skills)
    }

    fn agent_list(
        &mut self,
        ui: &mut Ui<'_>,
        ready: bool,
        url: &str,
        (states, skills): &([AgentState; AGENTS.len()], [SkillState; AGENTS.len()]),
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
                for (((agent, name), &state), &skill_state) in
                    AGENTS.iter().zip(states.iter()).zip(skills.iter())
                {
                    if *agent != Agent::Codex {
                        divider(ui);
                    }
                    let home = env::home_dir();
                    let path = home
                        .as_deref()
                        .map(|home| agent.path(home))
                        .unwrap_or_default();
                    let skill = home
                        .as_deref()
                        .map(|home| agent.skill_path(home))
                        .unwrap_or_default();
                    let replace = self.replace_agent == Some(*agent);
                    let installed = state == AgentState::Installed;
                    super::super::settings_row_with_icon(
                        ui,
                        name,
                        &path.display().to_string(),
                        55,
                        Some(agent.icon()),
                        |ui| {
                            match (state, skill_state) {
                                (AgentState::Installed, SkillState::Current) => {
                                    ui.text(tr("已安装"))
                                        .text_size(12)
                                        .text_color(crate::accent_text(t));
                                }
                                (AgentState::Installed, SkillState::Missing) => {
                                    ui.text(tr("Skill 未安装")).text_size(12).muted();
                                }
                                (AgentState::Installed, SkillState::Outdated) => {
                                    ui.text(tr("Skill 需更新"))
                                        .text_size(12)
                                        .text_color(t.danger);
                                }
                                (AgentState::Outdated, _) => {
                                    ui.text(tr("配置需更新")).text_size(12).text_color(t.danger);
                                }
                                (AgentState::Other, _) => {
                                    ui.text(tr("已有其他配置")).text_size(12).muted();
                                }
                                (AgentState::NotInstalled, _) => {}
                            }
                            if replace && ui.button(tr("取消")).ghost().clicked() {
                                self.replace_agent = None;
                                self.notice.clear();
                            }
                            if ui
                                .button(if replace {
                                    tr("确认替换")
                                } else if !installed {
                                    tr("安装")
                                } else if skill_state == SkillState::Current {
                                    tr("重新安装")
                                } else {
                                    tr("同步 Skill")
                                })
                                .outline()
                                .disabled(!ready || !path.is_absolute() || !skill.is_absolute())
                                .clicked()
                            {
                                self.save_agent(*agent, &path, &skill, replace, url);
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

    fn manual_install(&mut self, ui: &mut Ui<'_>, ready: bool, url: &str) {
        let t = ui.theme();
        let home = env::home_dir();
        let stdio = self.stdio;
        let mut skill_copied = false;
        let mut notice = None;
        section(
            ui,
            tr("手动安装"),
            |ui| {
                if ui.button(tr("复制 Skill")).ghost().clicked() {
                    ui.copy_text(SKILL);
                    skill_copied = true;
                }
            },
            |ui| {
                ui.column().w_fill().px(14).py(12).gap(6).children(|ui| {
                    for step in [
                        tr("1. 复制客户端配置，将其中的 flowgo 项合并到上方列出的配置文件。"),
                        tr("2. 复制 Skill，在下列 Skill 目录中保存为 SKILL.md，文件夹名须为 flowgo。"),
                        tr("3. 重新加载客户端。Agent 查找文件时会按 Skill 指引调用 flowGo MCP。"),
                    ] {
                        ui.text(step).text_size(12).w_fill();
                    }
                    if !ready {
                        ui.text(tr("启动 MCP 服务后才能复制客户端配置。"))
                            .text_size(12)
                            .text_color(t.danger)
                            .w_fill();
                    }
                });
                for (agent, name) in AGENTS {
                    divider(ui);
                    let skill = home
                        .as_deref()
                        .map(|home| agent.skill_path(home))
                        .unwrap_or_default();
                    super::super::settings_row_with_icon(
                        ui,
                        name,
                        &skill.display().to_string(),
                        55,
                        Some(agent.icon()),
                        |ui| {
                            if ui
                                .button(tr("复制配置"))
                                .outline()
                                .small()
                                .disabled(!ready)
                                .clicked()
                            {
                                ui.copy_text(&configuration(agent as usize, stdio, url));
                                notice = Some(format!(
                                    "{name} · {}",
                                    tr("配置已复制，未修改任何客户端配置。")
                                ));
                            }
                        },
                    );
                }
            },
        );
        if skill_copied {
            self.notice = tr("Skill 已复制，请保存为对应目录下的 SKILL.md。").into();
        }
        if let Some(notice) = notice {
            self.notice = notice;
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
                    self.manual_install(ui, ready, &url);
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

            let skill = dir
                .path()
                .join(format!("skills-{}/flowgo/SKILL.md", agent as usize));
            let mut editor = Editor::default();
            editor.save_agent(agent, &path, &skill, false, URL);
            assert_eq!(editor.replace_agent, Some(agent));
            assert_eq!(skill_state(&skill), SkillState::Missing);
            editor.save_agent(agent, &path, &skill, true, URL);
            assert_eq!(editor.replace_agent, None);
            assert_eq!(agent.inspect(&path, &spec), AgentState::Installed);
            assert_eq!(skill_state(&skill), SkillState::Current);

            fs::write(&path, "// comment\n{\"other\": 1}\n").unwrap();
            assert_eq!(agent.inspect(&path, &spec), AgentState::NotInstalled);
            fs::write(&path, "// comment\n{\"flowgo\": {}}\n").unwrap();
            assert_eq!(agent.inspect(&path, &spec), AgentState::Other);
            assert!(agent.install(&path, &spec, true).is_err());
        }
    }

    #[test]
    fn skill_is_written_once_and_stale_copies_are_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("skills/flowgo/SKILL.md");
        assert_eq!(skill_state(&file), SkillState::Missing);
        assert!(install_skill(&file).unwrap());
        assert!(!install_skill(&file).unwrap());
        assert_eq!(skill_state(&file), SkillState::Current);
        fs::write(
            &file,
            "---
name: flowgo
---
old",
        )
        .unwrap();
        assert_eq!(skill_state(&file), SkillState::Outdated);
        assert!(install_skill(&file).unwrap());
        assert_eq!(fs::read_to_string(&file).unwrap(), SKILL);
        assert_eq!(
            install_skill(Path::new("relative/SKILL.md"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn skill_roots_follow_each_client_without_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let shared = home.join(".agents/skills/flowgo/SKILL.md");
        for agent in [Agent::Codex, Agent::Cursor, Agent::Pi, Agent::OpenCode] {
            assert_eq!(agent.skill_path(home), shared);
        }
        if env::var_os("CLAUDE_CONFIG_DIR").is_none() {
            assert_eq!(
                Agent::Claude.skill_path(home),
                home.join(".claude/skills/flowgo/SKILL.md")
            );
        }
        assert_eq!(
            Agent::Antigravity.skill_path(home),
            home.join(".gemini/config/skills/flowgo/SKILL.md")
        );
        let legacy = home.join(".gemini/antigravity/mcp_config.json");
        fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        fs::write(&legacy, "{}").unwrap();
        assert_eq!(
            Agent::Antigravity.skill_path(home),
            home.join(".gemini/antigravity/skills/flowgo/SKILL.md")
        );
    }
}

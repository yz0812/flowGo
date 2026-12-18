//! Explicit, profile-scoped browser connections. No URLs, profile directories
//! or browser session files enter the desktop search cache.
use super::ui_helpers::{button, field, hint, l};
use super::*;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};
mod install;
#[cfg(test)]
mod tests;
mod transport;
pub(crate) use transport::native_host;

#[derive(Default, Deserialize, serde::Serialize, Debug, Clone, Copy, PartialEq, Eq)]
enum Browser {
    #[default]
    Edge,
    Chrome,
    Firefox,
}
#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Tab {
    token: String,
    title: String,
    host: String,
    window: u32,
    position: u32,
}
fn printable(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
impl Tab {
    fn valid(rows: &[Self]) -> bool {
        let mut tokens = BTreeSet::new();
        rows.len() <= 512
            && rows.iter().all(|r| {
                r.token.len() == 32
                    && r.token.bytes().all(|c| c.is_ascii_hexdigit())
                    && tokens.insert(&r.token)
                    && r.position > 0
                    && !r.title.is_empty()
                    && r.title.len() <= 768
                    && printable(&r.title)
                    && !r.host.is_empty()
                    && r.host.len() <= 255
                    && url::Host::parse(&r.host).is_ok_and(|v| v.to_string() == r.host)
            })
    }
}
pub(super) enum Event {
    Trust(SyncSender<String>),
    Revoke,
    Ready,
    Snapshot(std::sync::Arc<[Tab]>, bool),
    Activated(bool),
    Closed,
}
enum Command {
    Revoke,
    Refresh,
    Select(Tab),
}
#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    browser: Browser,
    label: String,
    key: String,
    #[serde(default)]
    paused: bool,
}
const CONTEXT: &[u8] = b"flowGo/browser-trust/v1";
const TRUST_FILE: &str = "browser-trust-v1.bin";

fn read_grants(root: &Path) -> io::Result<Vec<Grant>> {
    use std::io::Read;
    let file = match std::fs::File::open(root.join(TRUST_FILE)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    let mut bytes = vec![];
    file.take(16384).read_to_end(&mut bytes)?;
    let grants: Vec<Grant> = serde_json::from_slice(&windows::unprotect_local(&bytes, CONTEXT)?)?;
    if grants.len() > 8
        || grants.iter().enumerate().any(|(i, g)| {
            g.label.trim().is_empty()
                || g.label.chars().count() > 32
                || !printable(&g.label)
                || g.key.len() != 64
                || !g.key.bytes().all(|b| b.is_ascii_hexdigit())
                || grants[..i].iter().any(|other| {
                    other.key == g.key
                        || (other.browser == g.browser
                            && other.label.eq_ignore_ascii_case(&g.label))
                })
        })
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(grants)
}

struct Session {
    connected: bool,
    browser: Browser,
    label: String,
    generation: Generation,
    code: Option<String>,
    since: Instant,
    commands: SyncSender<Command>,
    tabs: std::sync::Arc<[Tab]>,
    partial: bool,
    switching: Option<String>,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.generation.cancel();
    }
}
#[derive(Default)]
pub(super) struct Hub {
    grants: BTreeMap<String, Grant>,
    loaded: bool,
    sessions: BTreeMap<String, Session>,
    browser: Browser,
    label: String,
    filter: String,
    note: String,
}
impl Hub {
    fn save(&mut self, root: &Path, grants: BTreeMap<String, Grant>) -> Result<(), String> {
        let write = || -> io::Result<()> {
            let data = serde_json::to_vec(&grants.values().collect::<Vec<_>>())?;
            atomic_write(
                &root.join(TRUST_FILE),
                &windows::protect_local(&data, CONTEXT)?,
            )
        };
        write().map_err(|_| {
            l(
                "无法保存浏览器授权，更改未生效。",
                "Cannot save browser trust. Changes were not applied.",
            )
            .to_owned()
        })?;
        self.grants = grants;
        Ok(())
    }

    fn forget(&mut self, root: &Path, id: &str) -> Result<(), String> {
        let mut grants = self.grants.clone();
        if grants.remove(id).is_some() {
            self.save(root, grants)?;
        }
        if let Some(session) = self.sessions.remove(id) {
            let _ = session.commands.try_send(Command::Revoke);
        }
        Ok(())
    }

    fn resume(&mut self, id: &str, port: Port) {
        let Some(grant) = self.grants.get(id) else {
            return;
        };
        if grant.paused || self.sessions.contains_key(id) {
            return;
        }
        let generation = Generation::default();
        let since = Instant::now();
        // A fresh event ID isolates queued messages from the previous pipe.
        let next = Operation::begin().id();
        let Ok(commands) = transport::listen(
            grant.key.clone(),
            since,
            grant.browser,
            next.clone(),
            port,
            generation.begin(),
        ) else {
            self.note = l(
                "无法监听可信连接，请重试。",
                "Cannot listen for trusted profile. Retry.",
            )
            .into();
            return;
        };
        self.sessions.insert(
            next.clone(),
            Session {
                browser: grant.browser,
                label: grant.label.clone(),
                connected: false,
                generation,
                since,
                commands,
                code: None,
                tabs: Default::default(),
                partial: false,
                switching: None,
            },
        );
        let grant = self.grants.remove(id).unwrap();
        self.grants.insert(next, grant);
    }
    fn listen(&mut self, port: Port) -> Result<(), String> {
        let label = self.label.trim();
        if !self.loaded {
            return Err(self.note.clone());
        }
        if label.is_empty()
            || label.chars().count() > 32
            || !printable(label)
            || self.grants.len()
                + self
                    .sessions
                    .keys()
                    .filter(|id| !self.grants.contains_key(*id))
                    .count()
                >= 8
            || self
                .grants
                .values()
                .any(|g| g.browser == self.browser && g.label.eq_ignore_ascii_case(label))
            || self
                .sessions
                .values()
                .any(|s| s.browser == self.browser && s.label.eq_ignore_ascii_case(label))
        {
            return Err(l(
                "请填写同一浏览器下唯一的配置名，最多 32 个字符、8 个连接。",
                "Use a unique profile name per browser. Up to 32 characters and 8 sessions.",
            )
            .into());
        }
        // Skip the UUID version and variant bits in the middle.
        let random = Operation::begin().id();
        let code = format!("{}{}", &random[..8], &random[24..]);
        let id = Operation::begin().id();
        let generation = Generation::default();
        let since = Instant::now();
        let commands = transport::listen(
            code.clone(),
            since,
            self.browser,
            id.clone(),
            port,
            generation.begin(),
        )
        .map_err(|_| {
            l(
                "无法建立本机连接，请使用普通用户权限。",
                "Cannot start local connection. Run without elevation.",
            )
        })?;
        self.sessions.insert(
            id,
            Session {
                browser: self.browser,
                label: label.into(),
                generation,
                code: Some(code),
                connected: false,
                since,
                commands,
                tabs: Default::default(),
                partial: false,
                switching: None,
            },
        );
        self.note.clear();
        self.label.clear();
        Ok(())
    }
    fn row(id: &str, s: &Session, t: &Tab) -> Target {
        Target::new(
            format!("temporary:tab:{id}:{}", t.token),
            &t.title,
            flowgo_core::Glyph::Globe,
            Destination::Window,
            format!(
                "{} · {:?} / {} · {} {} · #{}",
                t.host,
                s.browser,
                s.label,
                l("窗口", "Window"),
                t.window,
                t.position
            ),
        )
    }
    pub(super) fn results(&self, term: &str) -> Results {
        let text = term.to_lowercase();
        let words = text.split_whitespace().collect::<Vec<_>>();
        let mut found = Vec::new();
        let mut connected = 0;
        let mut partial = false;
        for (id, s) in &self.sessions {
            if !s.connected || s.code.is_some() {
                continue;
            }
            connected += 1;
            partial |= s.partial;
            for t in s.tabs.iter() {
                let title = t.title.to_lowercase();
                let source = format!("{} {:?} {}", t.host, s.browser, s.label).to_lowercase();
                if words
                    .iter()
                    .all(|w| title.contains(w) || source.contains(w))
                {
                    let score = if title == text {
                        0
                    } else if title.starts_with(&text) {
                        1
                    } else if words.iter().all(|w| title.contains(w)) {
                        2
                    } else {
                        3
                    };
                    found.push((score, Self::row(id, s, t)));
                }
            }
        }
        found.sort_by_key(|(score, _)| *score);
        let warning = if connected == 0 {
            Some(
                l(
                    "暂无标签连接。请到 设置 → 插件与模块 → 配对浏览器。",
                    "No connected tabs. Pair in Settings → Plugins & modules → Pair browser.",
                )
                .into(),
            )
        } else if partial || found.len() > 256 {
            Some(
                l(
                    "标签页仅部分覆盖，最多显示 256 项。",
                    "Partial tab coverage. Showing up to 256 matches.",
                )
                .into(),
            )
        } else {
            None
        };
        Results {
            items: found.into_iter().take(256).map(|(_, t)| t).collect(),
            source: Some(l(
                "浏览器标签页 · 仅本次会话",
                "Browser tabs · this session",
            )),
            warning,
            ..Default::default()
        }
    }
    pub(super) fn select(&mut self, item: &Target) -> Result<(), String> {
        let stale = l(
            "标签页已变化、连接中断或正在切换，请刷新。",
            "Tab changed, disconnected or busy. Refresh.",
        );
        let (id, key) = item
            .id
            .strip_prefix("temporary:tab:")
            .and_then(|s| s.split_once(':'))
            .ok_or(stale)?;
        let session = self.sessions.get_mut(id).ok_or(stale)?;
        if !session.connected || session.code.is_some() || session.switching.is_some() {
            return Err(stale.into());
        }
        let selected = session
            .tabs
            .iter()
            .find(|t| t.token == key && Self::row(id, session, t) == *item)
            .ok_or(stale)?;
        session
            .commands
            .try_send(Command::Select(selected.clone()))
            .map_err(|_| stale)?;
        session.switching = Some(item.id.clone());
        Ok(())
    }
}
impl Desktop {
    pub(super) fn restore_tab_pairings(&mut self) {
        if self.prefs.private || !self.prefs.onboarded || self.read_only || self.tabs.loaded {
            return;
        }
        let Some(port) = self.port.clone() else {
            return;
        };
        let Ok(grants) = read_grants(&self.root) else {
            self.tabs.note = l(
                "无法读取浏览器授权，已保留原文件。",
                "Cannot read browser trust. Original file preserved.",
            )
            .into();
            return;
        };
        self.tabs.loaded = true;
        for grant in grants {
            let id = Operation::begin().id();
            self.tabs.grants.insert(id.clone(), grant);
            self.tabs.resume(&id, port.clone());
        }
    }

    pub(super) fn refresh_tabs(&mut self) {
        let q = self.launcher.effective_query();
        if let Route::Tabs(term) = route(&q, &self.prefs) {
            self.launcher.replace(self.tabs.results(term), true);
        }
    }
    pub(super) fn tab_event(&mut self, app: &mut AppControl<'_>, id: String, event: Event) {
        if self.prefs.private || self.read_only {
            return;
        }
        let Some(s) = self.tabs.sessions.get_mut(&id) else {
            return;
        };
        let mut hide = false;
        match event {
            Event::Trust(reply) => {
                if s.code.is_none() {
                    return;
                }
                let key = format!("{}{}", Operation::begin().id(), Operation::begin().id());
                let mut grants = self.tabs.grants.clone();
                grants.insert(
                    id.clone(),
                    Grant {
                        browser: s.browser,
                        label: s.label.clone(),
                        key: key.clone(),
                        paused: false,
                    },
                );
                if let Err(error) = self.tabs.save(&self.root, grants) {
                    self.tabs.sessions.remove(&id);
                    self.tabs.note = error;
                } else if reply.send(key).is_err()
                    && let Err(error) = self.tabs.forget(&self.root, &id)
                {
                    self.tabs.note = error;
                }
            }
            Event::Revoke => {
                if let Err(error) = self.tabs.forget(&self.root, &id) {
                    self.tabs.note = error;
                }
            }
            Event::Ready => {
                self.tabs.note.clear();
                s.connected = true;
                s.code = None;
            }
            Event::Snapshot(rows, partial) => {
                s.tabs = rows;
                s.partial = partial;
            }
            Event::Activated(ok) => {
                let pending = s.switching.take();
                let focused = self.active
                    && self
                        .launcher
                        .results
                        .items
                        .get(self.launcher.selected)
                        .is_some_and(|t| Some(&t.id) == pending.as_ref());
                self.tabs.note = if ok {
                    l("已切换到标签页。", "Tab activated.")
                } else {
                    l(
                        "页面已变化或浏览器拒绝切换，请刷新后重选。",
                        "Tab changed or switch refused. Refresh and reselect.",
                    )
                }
                .into();
                if focused {
                    self.launcher.notice = Some(self.tabs.note.clone());
                    hide = ok && !self.launcher.pinned;
                }
            }
            Event::Closed => {
                self.tabs.note = format!(
                    "{:?} · {} · {}",
                    s.browser,
                    s.label,
                    l(
                        "配对超时或连接中断，已清除该配置的标签。",
                        "Pairing expired or disconnected. Tabs cleared."
                    )
                );
                if s.switching.is_some()
                    && matches!(
                        route(&self.launcher.effective_query(), &self.prefs),
                        Route::Tabs(_)
                    )
                {
                    self.launcher.notice = Some(self.tabs.note.clone());
                }
                self.tabs.sessions.remove(&id);
                if let Some(port) = self.port.clone() {
                    self.tabs.resume(&id, port);
                }
            }
        }
        if hide {
            self.hide(false);
            app.hide_window(Window::MAIN);
        } else {
            self.refresh_tabs();
        }
    }

    pub(super) fn tab_sources(&mut self, ui: &mut Ui<'_>) -> Result<(), String> {
        self.restore_tab_pairings();
        let hub = &mut self.tabs;
        ui.text(l("浏览器标签页", "Browser tabs")).font_semibold();
        hint(
            ui,
            l(
                "单独安装扩展，在目标浏览器配置中输入本次配对码。仅共享普通网页的标题、域名、窗口编号、标签位置和切换标识。新版扩展会记住授权并自动重连。断开可暂停，撤销会删除授权。主搜索输入 tab 加空格。",
                "Load the extension in the desired profile, then pair. Shares regular web tab titles, domains and switch identifiers. Updated extensions reconnect automatically. Disconnect to pause or revoke to forget. Search with tab and a space.",
            ),
        );
        if ui
            .button(format!(
                "{} · {:?}",
                l("选择浏览器", "Browser"),
                hub.browser
            ))
            .outline()
            .clicked()
        {
            hub.browser = match hub.browser {
                Browser::Edge => Browser::Chrome,
                Browser::Chrome => Browser::Firefox,
                Browser::Firefox => Browser::Edge,
            };
            hub.note.clear();
        }
        let browser = hub.browser;
        let dir = install::folder(&self.root, browser);
        let firefox = browser == Browser::Firefox;
        if let Some(id) = transport::store_id(browser) {
            hint(
                ui,
                &format!(
                    "{} · {id}",
                    l(
                        "使用商店扩展并核对 ID，再注册本机连接",
                        "Check the store extension ID before registering the host"
                    )
                ),
            );
        } else {
            hint(
                ui,
                if firefox {
                    l(
                        "Firefox 在 about:debugging 临时载入扩展目录中的 manifest.json。重启后需重新载入。",
                        "Firefox: load manifest.json temporarily from about:debugging. Reload after restart.",
                    )
                } else {
                    l(
                        "在浏览器扩展管理页打开开发者模式，选择「加载已解压的扩展程序」，指定下方目录。",
                        "Enable developer mode on the extensions page and load the unpacked folder below.",
                    )
                },
            );
            hint(ui, &dir.display().to_string());
        }
        if button(
            ui,
            "生成扩展并注册当前用户的本机连接",
            "Create extension and register for this Windows user",
        ) {
            install::register(&self.root, browser, true)?;
            hub.note = if transport::store_id(browser).is_some() {
                l(
                    "已注册商店扩展连接，请在扩展中配对。",
                    "Host registered. Pair from the store extension.",
                )
            } else {
                l(
                    "已生成扩展，请在需要的浏览器配置中载入。",
                    "Extension created. Load it in the intended browser profile.",
                )
            }
            .into();
        }
        if button(ui, "复制扩展目录", "Copy extension folder") {
            ui.copy_text(dir.display().to_string())
        }
        if button(ui, "注销该浏览器的本机连接", "Unregister this browser host") {
            if !hub.loaded {
                return Err(hub.note.clone());
            }
            let mut grants = hub.grants.clone();
            grants.retain(|_, g| g.browser != browser);
            hub.save(&self.root, grants)?;
            hub.sessions.retain(|_, s| {
                if s.browser != browser {
                    return true;
                }
                let _ = s.commands.try_send(Command::Revoke);
                false
            });
            install::register(&self.root, browser, false)?;
            hub.note = l(
                "已注销。请在浏览器中移除已载入的扩展。",
                "Unregistered. Remove the extension in your browser.",
            )
            .into();
            self.refresh_tabs();
            return Ok(());
        }
        field(ui, l("配置名 · 本机自定", "Profile label"), &mut hub.label);
        if button(
            ui,
            "生成配对码 · 两分钟有效",
            "Pairing code · valid for 2 min",
        ) {
            hub.listen(
                self.port
                    .clone()
                    .ok_or_else(|| l("尚未就绪", "Not ready").to_owned())?,
            )?;
        }
        let mut remove = None;
        let mut toggle = None;
        for (id, g) in &hub.grants {
            if hub.sessions.contains_key(id) {
                continue;
            }
            ui.text(format!(
                "{:?} · {} · {}",
                g.browser,
                g.label,
                l("已断开", "Disconnected")
            ));
            if button(ui, "重新连接", "Reconnect") {
                toggle = Some((id.clone(), false));
            }
            if button(ui, "撤销并清除该配置", "Revoke and clear profile") {
                remove = Some(id.clone());
            }
        }
        for (id, s) in &hub.sessions {
            ui.text(format!(
                "{:?} · {} · {} {}",
                s.browser,
                s.label,
                s.tabs.len(),
                l("个标签页", "tabs")
            ))
            .w_fill();
            if let Some(code) = &s.code {
                hint(
                    ui,
                    &format!(
                        "{}  {code} · {} s",
                        l("配对码", "Pairing code"),
                        transport::PAIR_WINDOW
                            .as_secs()
                            .saturating_sub(s.since.elapsed().as_secs())
                    ),
                );
                ui.request_repaint_after(Duration::from_secs(1));
            } else if !s.connected {
                hint(
                    ui,
                    l("已信任，等待扩展重连", "Trusted · waiting for extension"),
                );
            } else if button(ui, "刷新标签页", "Refresh tabs") {
                s.commands
                    .try_send(Command::Refresh)
                    .map_err(|_| l("连接忙或已断开。", "Connection busy or closed."))?;
            }
            if s.connected && !hub.grants.contains_key(id) {
                hint(
                    ui,
                    l(
                        "旧版扩展仅支持本次会话，请升级扩展后配对一次。",
                        "Session only. Update the extension and pair once to enable reconnect.",
                    ),
                );
            }
            if hub.grants.contains_key(id)
                && button(ui, "断开并暂停自动重连", "Disconnect and pause reconnect")
            {
                toggle = Some((id.clone(), true));
            }
            if button(ui, "撤销并清除该配置", "Revoke and clear profile") {
                remove = Some(id.clone());
            }
        }
        if let Some(id) = remove {
            hub.forget(&self.root, &id)?;
            hub.note.clear();
            self.refresh_tabs();
            return Ok(());
        }
        if let Some((id, paused)) = toggle {
            let mut grants = hub.grants.clone();
            if let Some(g) = grants.get_mut(&id) {
                g.paused = paused;
            }
            hub.save(&self.root, grants)?;
            hub.sessions.remove(&id);
            if let Some(port) = self.port.clone() {
                hub.resume(&id, port);
            }
            self.refresh_tabs();
            return Ok(());
        }
        if !hub.note.is_empty() {
            hint(ui, &hub.note)
        }
        if hub.sessions.values().any(|s| s.connected) {
            field(
                ui,
                l("查标题、域名或配置", "Find tab or profile"),
                &mut hub.filter,
            );
            let matches = hub.results(&hub.filter);
            if let Some(v) = matches.warning {
                hint(ui, &v)
            }
            if matches.items.len() > 32 {
                hint(
                    ui,
                    l(
                        "此处显示前 32 项，请按配置名筛选或在主搜索使用 tab 加空格。",
                        "First 32 shown here. Filter by profile or use tab in the launcher.",
                    ),
                );
            }
            for item in matches.items.into_iter().take(32) {
                if ui.button(&item.title).outline().w_fill().clicked() {
                    hub.select(&item)?
                }
                hint(ui, &item.keywords);
            }
        }
        Ok(())
    }
}

pub(super) fn pairing_window() -> Window {
    Window::named("browser-tabs")
}
impl Desktop {
    pub(super) fn open_tab_pairing(&mut self, app: &mut AppControl<'_>) {
        self.present(
            app,
            pairing_window(),
            self.window("flowGo", 760, 620)
                .min_size(560, 420)
                .decorations(false),
        );
    }
    pub(super) fn tab_pairing_ui(&mut self, ui: &mut Ui<'_>) {
        ui.scroll().w_fill().h_fill().children(|ui| {
            ui.column().w_fill().p(16).gap(10).children(|ui| {
                if let Err(e) = self.tab_sources(ui) {
                    let danger = ui.theme().danger;
                    ui.text(&e).text_size(12).text_color(danger);
                }
            });
        });
    }
}

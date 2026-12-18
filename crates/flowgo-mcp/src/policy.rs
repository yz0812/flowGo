//! Desktop registries restore encrypted grants. Pending requests never survive a session.
mod persistence;
use crate::{Access, MANAGEMENT, NAMES, Result, access};
pub use persistence::ServiceSettings;
use serde::{Deserialize, Serialize};
mod desktop;
pub use desktop::{DesktopReply, DesktopRequest};
use flowgo_core::diagnostics::{Code, Diagnostics, Event, Level, Module, Operation, Stage};
use flowgo_core::{
    Generation, Ticket,
    index::{IndexSettings, Root, covered},
};
use flowgo_files::{FileView, text::sensitive};
use flowgo_platform::windows::directory_identity;
use std::{
    collections::{BTreeMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, mpsc},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use uuid::Uuid;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Global {
    #[default]
    Deny,
    Ask,
    Allow,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub name: String,
    pub roots: Vec<Root>,
    pub names: bool,
    pub content: bool,
    pub history: bool,
    pub global: Global,
    pub tools: [bool; 8],
    pub extra: [bool; 10],
    pub management: [bool; 7],
}
impl Default for Grant {
    fn default() -> Self {
        Self {
            name: String::new(),
            roots: vec![],
            names: true,
            content: false,
            history: false,
            global: Global::Deny,
            extra: [false; 10],
            management: [false; 7],
            tools: [true, true, true, false, false, false, false, true],
        }
    }
}
impl Grant {
    pub fn software(name: String) -> Self {
        Self {
            name,
            names: false,
            tools: [false; 8],
            management: [true; 7],
            ..Self::default()
        }
    }
    pub fn needs_folder(&self) -> bool {
        NAMES
            .iter()
            .chain(&crate::EXTRA)
            .any(|name| self.enabled(name) && !matches!(access(name), Some(Access::Diagnostics)))
    }
    pub fn complete(&self) -> bool {
        let [read, update, apps, display, alias, favorites, edit] = self.management;
        !self.name.trim().is_empty()
            && self
                .tools
                .iter()
                .chain(&self.extra)
                .chain(&self.management)
                .any(|v| *v)
            && (!self.needs_folder() || !self.roots.is_empty())
            && (!update || read)
            && (!(display || alias) || apps)
            && (!edit || (apps && favorites))
    }
    pub fn enabled(&self, tool: &str) -> bool {
        NAMES
            .iter()
            .position(|n| *n == tool)
            .is_some_and(|i| self.tools[i])
            || crate::EXTRA
                .iter()
                .position(|n| *n == tool)
                .is_some_and(|i| self.extra[i])
            || MANAGEMENT
                .iter()
                .position(|n| *n == tool)
                .is_some_and(|i| self.management[i])
    }
    fn permits(&self, tool: &str, body: bool) -> Result<()> {
        let category = access(tool).ok_or("UNKNOWN_TOOL")?;
        if !self.enabled(tool) {
            return Err("TOOL_DISABLED");
        }
        match category {
            Access::GlobalNames if !self.names || self.global == Global::Deny => {
                return Err("GLOBAL_SEARCH_DISABLED");
            }
            Access::GlobalNames if body => return Err("INVALID_PARAMS"),
            Access::History if !self.history => return Err("HISTORY_DISABLED"),
            Access::Names if !self.names => return Err("PATH_DENIED"),
            Access::Content if !self.content => return Err("PATH_DENIED"),
            _ => (),
        }
        if (body && !self.content)
            || (matches!(tool, "grep" | "find_duplicates" | "search_documents") && !self.names)
        {
            return Err("PATH_DENIED");
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Client(Uuid);
impl Client {
    pub fn label(self) -> String {
        self.0.simple().to_string()[..8].to_owned()
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Account {
    key: String,
    installed_agents: Vec<String>,
    grant: Grant,
    stats: Stats,
}
fn issue() -> String {
    format!("fg_{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Stats {
    pub calls: u64,
    pub denied: u64,
    pub succeeded: u64,
    pub bytes: u64,
    #[serde(skip)]
    pub last_error: Option<&'static str>,
    #[serde(skip)]
    pub last_failure: Option<(&'static str, Operation)>,
    pub by_tool: [u64; 8],
    pub by_extra: [u64; 10],
    pub by_management: [u64; 7],
    #[serde(skip)]
    pub last_tool: Option<&'static str>,
    elapsed: u64,
    recent: VecDeque<u64>,
}
impl Stats {
    pub fn average_ms(&self) -> u64 {
        self.elapsed / self.calls.max(1)
    }
    pub fn p95_ms(&self) -> u64 {
        let mut v = Vec::from(self.recent.clone());
        v.sort_unstable();
        v.get((v.len() * 95).div_ceil(100).saturating_sub(1))
            .copied()
            .unwrap_or(0)
    }
    fn record(&mut self, tool: &str, error: Option<&'static str>, bytes: usize, ms: u64) {
        self.last_tool = NAMES
            .iter()
            .chain(&crate::EXTRA)
            .chain(&MANAGEMENT)
            .copied()
            .find(|n| *n == tool);
        self.calls += 1;
        self.succeeded += u64::from(error.is_none());
        if let Some(e) = error {
            self.last_error = Some(e);
            self.denied += u64::from(matches!(
                e,
                "PATH_DENIED"
                    | "GLOBAL_SEARCH_DISABLED"
                    | "TOOL_DISABLED"
                    | "HISTORY_DISABLED"
                    | "REVIEW_DENIED"
            ));
        }
        if let Some(i) = NAMES.iter().position(|n| *n == tool) {
            self.by_tool[i] += 1;
        } else if let Some(i) = crate::EXTRA.iter().position(|n| *n == tool) {
            self.by_extra[i] += 1;
        } else if let Some(i) = MANAGEMENT.iter().position(|n| *n == tool) {
            self.by_management[i] += 1;
        }
        self.bytes += bytes as u64;
        self.elapsed += ms;
        if self.recent.len() == 256 {
            self.recent.pop_front();
        }
        self.recent.push_back(ms);
    }
}
#[derive(Clone)]
pub struct Review {
    pub id: Uuid,
    pub client: String,
    pub pattern: String,
    pub changes: Vec<String>,
    pub roots: Vec<PathBuf>,
    pub until: Instant,
}
struct Pending {
    info: Review,
    response: mpsc::SyncSender<bool>,
}
struct Task {
    tool: String,
    committing: bool,
    generation: Generation,
    content: bool,
    review: Option<Pending>,
}
#[derive(Default)]
struct State {
    disk: persistence::Disk,
    titles: [Arc<Vec<String>>; 2],
    diagnostics: Option<Arc<dyn Diagnostics>>,
    desktop: Option<desktop::Handler>,
    review_waker: Option<Arc<dyn Fn() + Send + Sync>>,
    accounts: BTreeMap<Client, Account>,
    running: BTreeMap<(Client, String), Task>,
    stats: Stats,
    index: IndexSettings,
    view: FileView,
    private: PathBuf,
}
impl State {
    fn validate_grant(&self, grant: &mut Grant, editing: Option<Client>) -> Result<()> {
        grant.name = grant.name.trim().to_owned();
        if !grant.complete()
            || grant.name.chars().count() > 48
            || grant.name.chars().any(char::is_control)
            || (editing.is_none() && self.accounts.len() >= 32)
            || self.accounts.iter().any(|(id, a)| {
                Some(*id) != editing && a.grant.name.eq_ignore_ascii_case(&grant.name)
            })
            || grant.roots.iter().enumerate().any(|(i, r)| {
                !self.index.roots.contains(r)
                    || grant.roots[..i].contains(r)
                    || covered(&r.path, &self.private)
                    || sensitive(&r.path)
                    || directory_identity(&r.path).ok().as_ref() != Some(&r.identity)
            })
        {
            return Err("INVALID_GRANT");
        }
        Ok(())
    }

    fn cancel(&mut self, client: Option<Client>) {
        for ((id, _), task) in self.running.iter_mut() {
            if client.is_none_or(|target| target == *id) {
                task.generation.cancel();
                task.review = None;
            }
        }
    }
    fn record(
        &mut self,
        id: Client,
        tool: &str,
        error: Option<&'static str>,
        bytes: usize,
        ms: u64,
    ) {
        self.disk.dirty = true;
        self.stats.record(tool, error, bytes, ms);
        if let Some(ac) = self.accounts.get_mut(&id) {
            ac.stats.record(tool, error, bytes, ms);
        }
    }
}

#[derive(Clone)]
pub struct Registry(Arc<Mutex<State>>);
impl Registry {
    pub fn new(private: PathBuf) -> Self {
        Self(Arc::new(Mutex::new(State {
            private: flowgo_core::portable::data_boundary(&private).to_owned(),
            ..Default::default()
        })))
    }
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().expect("MCP policy lock")
    }
    pub fn stats(&self) -> Stats {
        self.lock().stats.clone()
    }
    pub fn set_diagnostics(&self, writer: impl Diagnostics + 'static) {
        self.lock().diagnostics = Some(Arc::new(writer));
    }
    pub(crate) fn report(
        &self,
        id: Client,
        operation: Operation,
        start: Instant,
        error: Option<&'static str>,
    ) {
        let mut state = self.lock();
        let (stage, level, code) = match error {
            Some("CANCELLED" | "TIMEOUT" | "INVALID_PARAMS" | "UNKNOWN_TOOL" | "BUSY") => return,
            Some(kind) => {
                state.stats.last_failure = Some((kind, operation));
                if let Some(account) = state.accounts.get_mut(&id) {
                    account.stats.last_failure = Some((kind, operation));
                }
                if matches!(
                    kind,
                    "GLOBAL_SEARCH_DISABLED"
                        | "TOOL_DISABLED"
                        | "PATH_DENIED"
                        | "REVIEW_DENIED"
                        | "HISTORY_DISABLED"
                        | "UNAUTHORIZED"
                ) {
                    (Stage::Authorize, Level::Error, Some(Code::AccessDenied))
                } else {
                    (Stage::Query, Level::Error, Some(Code::SearchFailed))
                }
            }
            None if state.stats.succeeded % 64 == 1 => (Stage::Finish, Level::Info, None),
            None => return,
        };
        let writer = state.diagnostics.clone();
        drop(state);
        if let Some(writer) = writer {
            writer.record(Event {
                operation,
                module: Module::Mcp,
                level,
                stage,
                code,
                elapsed_ms: start.elapsed().as_millis() as u64,
                os_error: None,
            });
        }
    }
    pub fn on_review(&self, wake: impl Fn() + Send + Sync + 'static) {
        self.lock().review_waker = Some(Arc::new(wake));
    }
    pub(crate) fn grant(&self, id: Client) -> Option<Grant> {
        self.lock().accounts.get(&id).map(|a| a.grant.clone())
    }
    pub(crate) fn cancel_channel(&self, id: Client, prefix: &str) {
        for ((client, request), task) in self.lock().running.iter_mut() {
            if id == *client && request.starts_with(prefix) {
                task.generation.cancel();
                task.review = None;
            }
        }
    }
    pub fn clients(&self) -> Vec<(Client, Grant)> {
        self.lock()
            .accounts
            .iter()
            .map(|(id, a)| (*id, a.grant.clone()))
            .collect()
    }
    pub fn running(&self) -> usize {
        self.lock().running.len()
    }
    pub fn publish_titles(&self, bookmarks: bool, rows: Vec<String>) {
        let mut s = self.lock();
        let idx = usize::from(bookmarks);
        if *s.titles[idx] != rows {
            for ((id, _), task) in &s.running {
                if task.tool == crate::EXTRA[7 + idx] && s.accounts.contains_key(id) {
                    task.generation.cancel()
                }
            }
            s.titles[idx] = Arc::new(rows);
        }
    }
    pub fn publish(&self, index: &IndexSettings, view: &FileView) {
        let mut s = self.lock();
        let next = if index.valid() {
            index.clone()
        } else {
            IndexSettings::default()
        };
        if s.index != next {
            let before = s.accounts.len();
            s.accounts
                .retain(|_, a| a.grant.roots.iter().all(|r| next.roots.contains(r)));
            if before != s.accounts.len() {
                // A narrowed scope must take effect even on a read-only disk.
                let _ = s.persist();
            }
            let State {
                running, accounts, ..
            } = &mut *s;
            for ((client, _), task) in running {
                if !MANAGEMENT.contains(&task.tool.as_str()) || !accounts.contains_key(client) {
                    task.generation.cancel();
                    task.review = None;
                }
            }
            s.index = next;
        }
        s.view = if s.index.enabled {
            let mut authorized = view.clone();
            authorized
                .coverage
                .retain(|c| s.index.roots.contains(&c.root));
            authorized
        } else {
            FileView::default()
        };
    }
    pub fn update_grant(&self, id: Client, mut grant: Grant) -> Result<()> {
        let mut s = self.lock();
        if !s.accounts.contains_key(&id) {
            return Err("UNAUTHORIZED");
        }
        s.validate_grant(&mut grant, Some(id))?;
        s.cancel(Some(id));
        let previous = std::mem::replace(&mut s.accounts.get_mut(&id).unwrap().grant, grant);
        if s.persist().is_err() {
            s.accounts.get_mut(&id).unwrap().grant = previous;
            return Err("SAVE_FAILED");
        }
        Ok(())
    }

    pub fn create(&self, mut grant: Grant) -> Result<(Client, String)> {
        let mut s = self.lock();
        s.validate_grant(&mut grant, None)?;
        let id = Client(Uuid::new_v4());
        let key = issue();
        s.accounts.insert(
            id,
            Account {
                key: key.clone(),
                installed_agents: Vec::new(),
                grant,
                stats: Stats::default(),
            },
        );
        if s.persist().is_err() {
            s.accounts.remove(&id);
            return Err("SAVE_FAILED");
        }
        Ok((id, key))
    }
    pub fn installed_agents(&self, id: Client) -> Vec<String> {
        self.lock()
            .accounts
            .get(&id)
            .map(|a| a.installed_agents.clone())
            .unwrap_or_default()
    }

    /// Serialize installation with rotation and revocation. A failed write
    /// (including a pending overwrite prompt) leaves the previous installation intact.
    /// The writer must not reenter this registry.
    pub fn install_credential<T>(
        &self,
        id: Client,
        agent: &'static str,
        write: impl FnOnce(&str) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        let mut s = self.lock();
        let account = s
            .accounts
            .get_mut(&id)
            .ok_or(std::io::ErrorKind::PermissionDenied)?;
        let result = write(&account.key)?;
        // Each agent has one flowgo entry, but a credential can serve many agents.
        if !account.installed_agents.iter().any(|a| a == agent) {
            account.installed_agents.push(agent.to_owned());
            for (other, account) in &mut s.accounts {
                if *other != id {
                    account.installed_agents.retain(|name| name != agent);
                }
            }
            s.persist()?;
        }
        Ok(result)
    }

    pub fn rotate(&self, id: Client) -> Result<String> {
        let mut s = self.lock();
        let mut account = s.accounts.remove(&id).ok_or("UNAUTHORIZED")?;
        s.cancel(Some(id));
        let key = issue();
        let old_key = std::mem::replace(&mut account.key, key.clone());
        let installed = std::mem::take(&mut account.installed_agents);
        let replacement = Client(Uuid::new_v4());
        s.accounts.insert(replacement, account);
        if s.persist().is_err() {
            let mut old = s.accounts.remove(&replacement).unwrap();
            old.key = old_key;
            old.installed_agents = installed;
            s.accounts.insert(id, old);
            return Err("SAVE_FAILED");
        }
        Ok(key)
    }
    pub fn revoke(&self, id: Client) {
        let mut s = self.lock();
        s.cancel(Some(id));
        s.accounts.remove(&id);
        let _ = s.persist();
    }
    pub fn clear(&self) {
        let mut s = self.lock();
        s.cancel(None);
        s.accounts.clear();
        let _ = s.persist();
    }
    pub fn authenticate(&self, key: &str) -> Result<Client> {
        if key.len() != 67 || !key.starts_with("fg_") {
            return Err("UNAUTHORIZED");
        }
        let mut found = None;
        let state = self.lock();
        if state.disk.stopped {
            return Err("UNAUTHORIZED");
        }
        for (id, a) in &state.accounts {
            if bool::from(a.key.as_bytes().ct_eq(key.as_bytes())) {
                found = Some(*id);
            }
        }
        found.ok_or("UNAUTHORIZED")
    }
    pub fn pending(&self) -> Option<Review> {
        self.lock()
            .running
            .values()
            .filter_map(|task| task.review.as_ref())
            .filter(|p| p.info.until > Instant::now())
            .min_by_key(|p| p.info.until)
            .map(|p| p.info.clone())
    }
    pub fn answer(&self, id: Uuid, allow: bool) {
        for task in self.lock().running.values_mut() {
            if task.review.as_ref().is_some_and(|p| p.info.id == id) {
                if let Some(p) = task.review.take() {
                    let _ = p.response.try_send(allow && p.info.until > Instant::now());
                }
                break;
            }
        }
    }
    pub fn cancel(&self, id: Client, request: &str) {
        if let Some(t) = self.lock().running.get_mut(&(id, request.into())) {
            t.generation.cancel();
            t.review = None;
        }
    }
    pub fn begin(
        &self,
        id: Client,
        request: &str,
        tool: &str,
        body: bool,
        timeout_ms: u64,
    ) -> Result<Call> {
        let mut s = self.lock();
        if s.disk.stopped {
            return Err("UNAUTHORIZED");
        }
        let account = s.accounts.get(&id).ok_or("UNAUTHORIZED")?;
        if let Err(e) = account.grant.permits(tool, body) {
            s.record(id, tool, Some(e), 0, 0);
            return Err(e);
        }
        let grant = account.grant.clone();
        if request.len() > 512 || !(1..=300_000).contains(&timeout_ms) {
            return Err("INVALID_PARAMS");
        }
        let key = (id, request.to_owned());
        let content = body || access(tool) == Some(Access::Content);
        if s.running.contains_key(&key)
            || s.running.len() >= 16
            || s.running
                .iter()
                .filter(|((i, _), t)| *i == id && (!content || t.content))
                .count()
                >= if content { 2 } else { 4 }
        {
            return Err("BUSY");
        }
        let started = Instant::now();
        let end = started + Duration::from_millis(timeout_ms);
        let generation = Generation::default();
        let ticket = generation.begin().until(end);
        let mut view = s.view.clone();
        view.coverage.retain(|c| grant.roots.contains(&c.root));
        s.running.insert(
            key.clone(),
            Task {
                tool: tool.into(),
                committing: false,
                generation,
                content,
                review: None,
            },
        );
        Ok(Call {
            registry: self.clone(),
            key,
            tool: tool.into(),
            grant,
            view,
            index: s.index.clone(),
            private: s.private.clone(),
            started,
            end,
            ticket,
            recorded: false,
        })
    }
}

pub struct Call {
    registry: Registry,
    key: (Client, String),
    tool: String,
    pub(crate) grant: Grant,
    pub(crate) view: FileView,
    pub(crate) index: IndexSettings,
    private: PathBuf,
    started: Instant,
    end: Instant,
    pub(crate) ticket: Ticket,
    recorded: bool,
}
impl Call {
    pub(crate) fn titles(&self, tool: &str) -> Result<Arc<Vec<String>>> {
        self.status()?;
        Ok(self.registry.lock().titles[usize::from(tool == "search_bookmarks")].clone())
    }
    pub fn status(&self) -> Result<()> {
        if Instant::now() >= self.end {
            Err("TIMEOUT")
        } else if self.ticket.current() {
            Ok(())
        } else {
            Err("CANCELLED")
        }
    }
    pub fn check_global(&self, pattern: &str) -> Result<()> {
        self.status()?;
        if self.tool != "search_everywhere" {
            return Err("PATH_DENIED");
        }
        match self.grant.global {
            Global::Allow => return Ok(()),
            Global::Deny => return Err("GLOBAL_SEARCH_DISABLED"),
            Global::Ask => (),
        }
        self.review(pattern, Vec::new())
    }
    fn review(&self, pattern: &str, changes: Vec<String>) -> Result<()> {
        let until = self.end.min(Instant::now() + Duration::from_secs(30));
        let info = Review {
            id: Uuid::new_v4(),
            client: self.grant.name.clone(),
            pattern: pattern.into(),
            roots: if changes.is_empty() {
                self.grant.roots.iter().map(|r| r.path.clone()).collect()
            } else {
                vec![]
            },
            changes,
            until,
        };
        let (response, rx) = mpsc::sync_channel(1);
        let wake = {
            let mut s = self.registry.lock();
            self.status()?;
            s.running.get_mut(&self.key).ok_or("CANCELLED")?.review =
                Some(Pending { info, response });
            s.review_waker.clone()
        };
        if let Some(notify) = wake {
            notify();
        }
        loop {
            self.status()?;
            let now = Instant::now();
            if now >= until {
                return Err("REVIEW_DENIED");
            }
            match rx.recv_timeout((until - now).min(Duration::from_millis(40))) {
                Ok(true) if Instant::now() < until => return self.status(),
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                _ => {
                    self.status()?;
                    return Err("REVIEW_DENIED");
                }
            }
        }
    }
    pub fn allowed(&self, root: &Root, path: &Path) -> bool {
        path.starts_with(&root.path)
            && self.grant.roots.contains(root)
            && !covered(path, &self.private)
            && !self.index.excludes(path)
            && !sensitive(path)
            && path.to_str().is_some_and(|p| {
                !p.chars().any(char::is_control)
                    && !p
                        .split(['\\', '/'])
                        .any(|part| matches!(part, "." | "..") || part.ends_with([' ', '.']))
            })
            && path.strip_prefix(&root.path).is_ok_and(|rel| {
                rel.to_str()
                    .is_some_and(|p| !p.contains([':', '*', '?', '"', '<', '>', '|']))
            })
    }
    pub fn root(&self, path: &Path) -> Result<&Root> {
        let r = self
            .grant
            .roots
            .iter()
            .find(|r| self.allowed(r, path))
            .ok_or("PATH_DENIED")?;
        if directory_identity(&r.path).ok().as_ref() != Some(&r.identity) {
            return Err("PATH_DENIED");
        }
        Ok(r)
    }
    pub fn coverage_count(&self) -> usize {
        self.view.coverage.iter().filter(|c| c.visible()).count()
    }
    pub fn stats(&self) -> Result<Stats> {
        self.registry
            .lock()
            .accounts
            .get(&self.key.0)
            .map(|a| a.stats.clone())
            .ok_or("UNAUTHORIZED")
    }
    pub fn finish(mut self, error: Option<&'static str>, bytes: usize) -> Result<()> {
        let mut s = self.registry.lock();
        let status = if s.running.get(&self.key).is_some_and(|t| t.committing) {
            Ok(())
        } else {
            self.status()
        };
        s.record(
            self.key.0,
            &self.tool,
            status.err().or(error),
            bytes,
            self.started.elapsed().as_millis() as u64,
        );
        self.recorded = true;
        status
    }
}
impl Drop for Call {
    fn drop(&mut self) {
        let mut s = self.registry.lock();
        if let Some(task) = s.running.remove(&self.key) {
            task.generation.cancel();
        }
        if !self.recorded {
            s.record(
                self.key.0,
                &self.tool,
                Some("CANCELLED"),
                0,
                self.started.elapsed().as_millis() as u64,
            );
        }
    }
}

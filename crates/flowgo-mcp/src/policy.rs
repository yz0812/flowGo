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
            roots: vec![],
            names: false,
            content: false,
            history: false,
            global: Global::Deny,
            extra: [false; 10],
            management: [false; 7],
            tools: [false; 8],
        }
    }
}
impl Grant {
    pub fn software() -> Self {
        Self {
            management: [true; 7],
            ..Self::default()
        }
    }
    pub fn enabled_count(&self) -> usize {
        NAMES
            .iter()
            .chain(&crate::EXTRA)
            .chain(&MANAGEMENT)
            .filter(|n| self.enabled(n))
            .count()
    }
    pub fn needs_folder(&self) -> bool {
        NAMES
            .iter()
            .chain(&crate::EXTRA)
            .any(|name| self.enabled(name) && !matches!(access(name), Some(Access::Diagnostics)))
    }
    pub fn complete(&self) -> bool {
        let [read, update, apps, display, alias, favorites, edit] = self.management;
        (!self.needs_folder() || !self.roots.is_empty())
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

fn hash_app_id(salt: Uuid, target: &str) -> String {
    let mut hash = sha2::Sha256::new();
    use sha2::Digest;
    hash.update(salt.as_bytes());
    hash.update(target.as_bytes());
    format!("{:x}", hash.finalize())
}

fn request_source(request: &str) -> String {
    request
        .strip_prefix("http:")
        .and_then(|rest| rest.split_once(':'))
        .map(|(agent, _)| agent)
        .filter(|agent| !agent.is_empty())
        .unwrap_or("MCP")
        .to_owned()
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
    grant: Grant,
    salt: Uuid,
    running: BTreeMap<String, Task>,
    stats: Stats,
    index: IndexSettings,
    view: FileView,
    private: PathBuf,
}
impl State {
    fn valid_root(&self, r: &Root) -> bool {
        self.index.roots.contains(r)
            && !covered(&r.path, &self.private)
            && !sensitive(&r.path)
            && directory_identity(&r.path).ok().as_ref() == Some(&r.identity)
    }

    fn prune_roots(&self, grant: &mut Grant) -> bool {
        let before = grant.roots.clone();
        let mut kept = Vec::with_capacity(grant.roots.len());
        for r in &grant.roots {
            if self.valid_root(r) && !kept.contains(r) {
                kept.push(r.clone());
            }
        }
        grant.roots = kept;
        let changed = grant.roots != before;
        if changed && grant.roots.is_empty() {
            grant.names = false;
            grant.content = false;
            grant.history = false;
            grant.global = Global::Deny;
            for (flag, name) in grant.tools.iter_mut().zip(NAMES) {
                if !matches!(access(name), Some(Access::Diagnostics)) {
                    *flag = false;
                }
            }
            for (flag, name) in grant.extra.iter_mut().zip(crate::EXTRA) {
                if !matches!(access(name), Some(Access::Diagnostics)) {
                    *flag = false;
                }
            }
        }
        changed
    }

    fn validate_grant(&self, grant: &Grant) -> Result<()> {
        if !grant.complete()
            || grant
                .roots
                .iter()
                .enumerate()
                .any(|(i, r)| grant.roots[..i].contains(r) || !self.valid_root(r))
        {
            return Err("INVALID_GRANT");
        }
        Ok(())
    }

    fn cancel(&mut self) {
        for task in self.running.values_mut() {
            task.generation.cancel();
            task.review = None;
        }
    }
    fn record(&mut self, tool: &str, error: Option<&'static str>, bytes: usize, ms: u64) {
        self.disk.dirty = true;
        self.stats.record(tool, error, bytes, ms);
    }
}

#[derive(Clone)]
pub struct Registry(Arc<Mutex<State>>);
impl Registry {
    pub fn new(private: PathBuf) -> Self {
        Self(Arc::new(Mutex::new(State {
            salt: Uuid::new_v4(),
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
    pub(crate) fn report(&self, operation: Operation, start: Instant, error: Option<&'static str>) {
        let mut state = self.lock();
        let (stage, level, code) = match error {
            Some("CANCELLED" | "TIMEOUT" | "INVALID_PARAMS" | "UNKNOWN_TOOL" | "BUSY") => return,
            Some(kind) => {
                state.stats.last_failure = Some((kind, operation));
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
    pub fn grant(&self) -> Grant {
        self.lock().grant.clone()
    }
    pub(crate) fn is_stopped(&self) -> bool {
        self.lock().disk.stopped
    }
    pub fn app_id(&self, target: &str) -> String {
        hash_app_id(self.lock().salt, target)
    }
    pub(crate) fn cancel_channel(&self, prefix: &str) {
        for (request, task) in self.lock().running.iter_mut() {
            if request.starts_with(prefix) {
                task.generation.cancel();
                task.review = None;
            }
        }
    }
    pub fn running(&self) -> usize {
        self.lock().running.len()
    }
    pub fn publish_titles(&self, bookmarks: bool, rows: Vec<String>) {
        let mut s = self.lock();
        let idx = usize::from(bookmarks);
        if *s.titles[idx] != rows {
            for task in s.running.values_mut() {
                if task.tool == crate::EXTRA[7 + idx] {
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
            s.index = next;
            let mut grant = s.grant.clone();
            if s.prune_roots(&mut grant) {
                s.grant = grant;
                // A narrowed scope must take effect even on a read-only disk.
                let _ = s.persist();
            }
            for task in s.running.values_mut() {
                if !MANAGEMENT.contains(&task.tool.as_str()) {
                    task.generation.cancel();
                    task.review = None;
                }
            }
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
    pub fn save_grant(&self, grant: Grant) -> Result<()> {
        let mut s = self.lock();
        if s.disk.unreadable {
            return Err("SAVE_FAILED");
        }
        s.validate_grant(&grant)?;
        s.cancel();
        let previous = std::mem::replace(&mut s.grant, grant);
        if s.persist().is_err() {
            s.grant = previous;
            return Err("SAVE_FAILED");
        }
        Ok(())
    }
    pub fn clear_grant(&self) {
        let mut s = self.lock();
        s.cancel();
        s.grant = Grant::default();
        let _ = s.persist();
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
    pub fn cancel(&self, request: &str) {
        if let Some(t) = self.lock().running.get_mut(request) {
            t.generation.cancel();
            t.review = None;
        }
    }
    pub fn begin(&self, request: &str, tool: &str, body: bool, timeout_ms: u64) -> Result<Call> {
        let mut s = self.lock();
        if s.disk.stopped {
            return Err("UNAUTHORIZED");
        }
        if let Err(e) = s.grant.permits(tool, body) {
            s.record(tool, Some(e), 0, 0);
            return Err(e);
        }
        let grant = s.grant.clone();
        if request.len() > 512 || !(1..=300_000).contains(&timeout_ms) {
            return Err("INVALID_PARAMS");
        }
        let key = request.to_owned();
        let content = body || access(tool) == Some(Access::Content);
        if s.running.contains_key(&key)
            || s.running.len() >= 16
            || (content && s.running.values().filter(|t| t.content).count() >= 2)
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
            salt: s.salt,
            source: request_source(&key),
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
    salt: Uuid,
    source: String,
    key: String,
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
            client: self.source.clone(),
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
        Ok(self.registry.lock().stats.clone())
    }
    pub fn finish(mut self, error: Option<&'static str>, bytes: usize) -> Result<()> {
        let mut s = self.registry.lock();
        let status = if s.running.get(&self.key).is_some_and(|t| t.committing) {
            Ok(())
        } else {
            self.status()
        };
        s.record(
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
                &self.tool,
                Some("CANCELLED"),
                0,
                self.started.elapsed().as_millis() as u64,
            );
        }
    }
}

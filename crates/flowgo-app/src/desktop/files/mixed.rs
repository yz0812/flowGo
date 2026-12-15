//! Each source has one running task and at most one replaceable pending query.
//! Editing, changing scopes and hiding invalidate both generations. Index
//! updates restart only the name lookup, preserving live window selections.
use super::*;
use flowgo_core::search::WindowScope;
use flowgo_platform::windows::tasks::{SearchWindow, searchable_windows};
use flowgo_search::mixed::{equivalents, matching_windows, merge};
use flowgo_ui::language::tr;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

pub(in crate::desktop) enum Supplement {
    Files(Result<Page, Error>),
    Bookmarks(Vec<Target>, bool),
    Windows(io::Result<(Vec<SearchWindow>, bool)>),
}
impl From<Supplement> for Answer {
    fn from(reply: Supplement) -> Self {
        Self::Supplement(Box::new(reply))
    }
}
type Work = Box<dyn FnOnce() + Send>;
#[derive(Default)]
pub(super) struct Worker {
    job: Arc<Mutex<Option<Work>>>,
    wake: Option<SyncSender<()>>,
}
impl Worker {
    fn clear(&self) {
        self.job.lock().unwrap().take();
    }
    pub(super) fn submit<R: Into<Answer>>(
        &mut self,
        port: Port,
        ticket: Ticket,
        work: impl FnOnce(&Ticket) -> R + Send + 'static,
    ) -> io::Result<()> {
        if self.wake.is_none() {
            let job = self.job.clone();
            let (tx, rx) = mpsc::sync_channel(1);
            thread::Builder::new()
                .name("flowgo-search-source".into())
                .spawn(move || {
                    while rx.recv().is_ok() {
                        let next = job.lock().unwrap().take();
                        if let Some(run) = next {
                            run();
                        }
                    }
                })?;
            self.wake = Some(tx);
        }
        *self.job.lock().unwrap() = Some(Box::new(move || {
            if !ticket.current() {
                return;
            }
            let result = work(&ticket);
            if ticket.current() && port.tx.send(Message::File(ticket, result.into())).is_ok() {
                port.wake.wake();
            }
        }));
        match self.wake.as_ref().unwrap().try_send(()) {
            Ok(()) | Err(mpsc::TrySendError::Full(_)) => Ok(()),
            Err(mpsc::TrySendError::Disconnected(_)) => {
                self.wake = None;
                self.clear();
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Mixed,
    Windows,
    Bookmarks,
}

struct Query {
    term: String,
    scope: Scope,
    bookmarks: Vec<Target>,
    waiting_bookmarks: bool,
    bookmark_note: Option<&'static str>,
    local: Vec<Target>,
    windows: Vec<(Target, SearchWindow)>,
    waiting_files: bool,
    waiting_windows: bool,
    file_partial: bool,
    window_partial: bool,
    file_error: Option<&'static str>,
    window_error: Option<&'static str>,
}

impl Query {
    fn status(&self) -> &'static str {
        match (self.waiting_files, self.waiting_windows) {
            (true, true) => tr("正在检索文件和窗口…"),
            (true, false) => tr("正在检索文件和目录…"),
            (false, true) => tr("正在检索窗口…"),
            _ if self.waiting_bookmarks => tr("正在检索书签…"),
            _ => self
                .file_error
                .or(self.window_error)
                .or(self.bookmark_note)
                .unwrap_or(if self.file_partial || self.window_partial {
                    tr("部分来源未完成")
                } else if self.scope == Scope::Bookmarks {
                    tr("书签范围 · 已隐藏网址参数")
                } else if self.scope == Scope::Windows {
                    tr("窗口范围")
                } else {
                    tr("普通搜索就绪")
                }),
        }
    }
}

#[derive(Default)]
pub(super) struct Mixed {
    pub(super) files: Worker,
    file_generation: Generation,
    windows: Worker,
    bookmarks: Worker,
    query: Option<Query>,
}
impl Mixed {
    pub(super) fn clear(&mut self) {
        self.file_generation.cancel();
        self.files.clear();
        self.windows.clear();
        self.bookmarks.clear();
        self.query = None;
    }
}

fn included(app: &Application, catalog: &Catalog) -> bool {
    app.program_id.is_some()
        && catalog
            .get(&app.target.id)
            .is_some_and(|t| t.destination == app.target.destination)
}

impl Desktop {
    fn window_programs(&self) -> Option<BTreeMap<PathBuf, String>> {
        (self.prefs.search.window_scope == WindowScope::Included).then(|| {
            self.applications
                .iter()
                .filter(|app| included(app, &self.catalog))
                .filter_map(|app| Some((app.program.clone(), app.program_id.clone()?)))
                .collect()
        })
    }
    fn window_target(&self, hit: &SearchWindow) -> Target {
        let executable = hit.path.file_name().unwrap_or_default().to_string_lossy();
        let app = self.applications.iter().find(|a| {
            a.program_id.as_ref() == Some(&hit.program_id)
                && a.program == hit.path
                && included(a, &self.catalog)
        });
        let mut keywords = executable.to_string();
        if let Some(app) = app {
            keywords.push(' ');
            keywords.push_str(&app.display(&self.prefs));
        }
        if let Some(profile) = self
            .sessions
            .id(&hit.window)
            .and_then(|id| self.prefs.launch_profiles.get(id))
            .filter(|p| p.program_id == hit.program_id && app.is_some_and(|a| p.matches(a)))
        {
            keywords.push(' ');
            keywords.push_str(&profile.name);
            if let Some(path) = &profile.working_dir {
                keywords.push(' ');
                keywords.push_str(&path.to_string_lossy());
            }
        }
        Target::new(
            hit.id(),
            hit.window.title.replace(['\r', '\n', '\t'], " "),
            flowgo_core::Glyph::Application,
            Destination::Window,
            keywords,
        )
    }

    pub(super) fn start_mixed(&mut self, ticket: Ticket) {
        let Some(port) = self.port.clone() else {
            return;
        };
        let input = self.launcher.effective_query();
        let (term, scope) = match route(&input, &self.prefs) {
            Route::Windows(term) => (term, Scope::Windows),
            Route::Bookmarks(term) => (term, Scope::Bookmarks),
            Route::Mixed(term) => (term, Scope::Mixed),
            _ => return,
        };
        let find_windows = scope != Scope::Bookmarks
            && self.prefs.search.windows
            && !self.prefs.private
            && !self.read_only;
        let find_files = scope == Scope::Mixed && self.can_search() && self.prefs.search.files;
        let find_bookmarks = scope != Scope::Windows && self.bookmarks_active();
        if !find_windows && !find_files && !find_bookmarks {
            if self.read_only {
                if scope == Scope::Windows && self.prefs.search.windows {
                    self.launcher.results.warning = Some(tr("只读模式下已暂停窗口检索").into());
                } else if scope == Scope::Bookmarks && self.prefs.bookmarks.enabled {
                    self.launcher.results.warning = Some(tr("只读模式下已暂停书签检索").into());
                }
            }
            return;
        }
        let mut q = Query {
            term: term.to_owned(),
            scope,
            bookmarks: vec![],
            waiting_bookmarks: false,
            bookmark_note: None,
            local: self.launcher.results.items.clone(),
            windows: vec![],
            waiting_files: false,
            waiting_windows: false,
            file_partial: false,
            window_partial: false,
            file_error: None,
            window_error: None,
        };
        if find_bookmarks {
            let catalogs = self.bookmarks.catalogs();
            q.bookmark_note = self.bookmarks.status();
            if !catalogs.is_empty() {
                let search = q.term.clone();
                let limit = if scope == Scope::Bookmarks { 256 } else { 32 };
                q.waiting_bookmarks = self
                    .file_ops
                    .mixed
                    .bookmarks
                    .submit(port.clone(), ticket.clone(), move |ticket| {
                        let rows = Catalog::matching_bookmarks(
                            catalogs.iter().map(Arc::as_ref),
                            &search,
                            limit + 1,
                            || ticket.current(),
                        );
                        Supplement::Bookmarks(rows, scope == Scope::Bookmarks)
                    })
                    .is_ok();
                if !q.waiting_bookmarks {
                    q.bookmark_note = Some(tr("书签来源不可用"));
                }
            }
        }
        if find_windows {
            let included = self.window_programs();
            q.waiting_windows = self
                .file_ops
                .mixed
                .windows
                .submit(port, ticket, move |ticket| {
                    let timed = ticket
                        .clone()
                        .until(Instant::now() + Duration::from_millis(450));
                    Supplement::Windows(searchable_windows(included.as_ref(), || timed.current()))
                })
                .is_ok();
            if !q.waiting_windows {
                q.window_error = Some(tr("窗口来源不可用"));
            }
        }
        self.launcher.results.source = Some(q.status());
        self.file_ops.mixed.query = Some(q);
        if find_files {
            self.update_suggestions();
        }
    }

    pub(super) fn update_suggestions(&mut self) {
        if !self.can_search() || !self.prefs.search.files {
            return;
        }
        let mixed = &mut self.file_ops.mixed;
        let Some(q) = mixed.query.as_mut().filter(|q| q.scope == Scope::Mixed) else {
            return;
        };
        let Some(port) = self.port.clone() else {
            return;
        };
        let view = self.files.clone();
        let covered = equivalents(&q.local, &self.prefs);
        let search = q.term.clone();
        q.file_partial = false;
        q.file_error = None;
        let ticket = mixed.file_generation.begin();
        q.waiting_files = mixed
            .files
            .submit(port, ticket, move |ticket| {
                Supplement::Files(view.suggest(
                    &search,
                    &covered,
                    ticket,
                    Duration::from_millis(300),
                ))
            })
            .is_ok();
        if !q.waiting_files {
            q.file_error = Some(tr("文件来源不可用"));
        }
        self.launcher.results.source = Some(q.status());
    }

    pub(super) fn supplement(&mut self, reply: Supplement) {
        let Some(mut q) = self.file_ops.mixed.query.take() else {
            return;
        };
        if !self.active {
            return;
        }
        match reply {
            Supplement::Files(page) => {
                q.waiting_files = false;
                let prior_page = self.file_ops.quick.take();
                match page {
                    Ok(page)
                        if self.prefs.search.files
                            && self.can_search()
                            && page.revision == self.files.revision =>
                    {
                        q.file_partial = page.partial;
                        self.file_ops.quick = Some(page);
                    }
                    Err(Error::Unavailable) => q.file_error = Some(tr("文件索引尚未就绪")),
                    _ => q.file_error = Some(tr("文件检索未完成")),
                }
                if let Some(prior) = prior_page {
                    let changed = |index: usize| {
                        self.launcher
                            .results
                            .items
                            .get(index)
                            .filter(|t| t.id.starts_with("temporary:file:"))
                            .and_then(|t| t.destination.path())
                            .and_then(|path| prior.items.iter().find(|hit| hit.path == path))
                            .is_some_and(|old| {
                                !self
                                    .file_ops
                                    .quick
                                    .as_ref()
                                    .is_some_and(|page| page.items.contains(old))
                            })
                    };
                    if self.launcher.batch.rows.iter().any(|i| changed(*i)) {
                        self.launcher.batch.clear();
                    }
                    if changed(self.launcher.selected) {
                        self.launcher.require_reselection();
                    }
                }
            }
            Supplement::Bookmarks(mut rows, exclusive) => {
                q.waiting_bookmarks = false;
                if self.bookmarks_active() {
                    let limit = if exclusive { 256 } else { 32 };
                    if rows.len() > limit {
                        rows.truncate(limit);
                        if exclusive {
                            q.bookmark_note = Some(tr("仅显示前 256 项，请缩小书签范围"));
                        }
                    }
                    q.bookmarks = rows;
                }
            }
            Supplement::Windows(windows) => {
                q.waiting_windows = false;
                match windows {
                    Ok((hits, partial))
                        if self.prefs.search.windows && !self.prefs.private && !self.read_only =>
                    {
                        q.window_partial = partial;
                        let mut hits: BTreeMap<_, _> =
                            hits.into_iter().map(|hit| (hit.id(), hit)).collect();
                        let candidates = hits.values().map(|hit| self.window_target(hit));
                        let mut ranked = matching_windows(&q.term, candidates);
                        if q.scope == Scope::Mixed {
                            ranked.truncate(32);
                        }
                        q.windows = ranked
                            .into_iter()
                            .filter_map(|target| hits.remove(&target.id).map(|hit| (target, hit)))
                            .collect();
                    }
                    _ => q.window_error = Some(tr("窗口检索未完成")),
                }
            }
        }
        let files: Vec<_> = self
            .file_ops
            .quick
            .iter()
            .flat_map(|p| p.items.iter().map(Hit::as_target))
            .collect();
        let windows: Vec<_> = q.windows.iter().map(|(t, _)| t.clone()).collect();
        let mut results = Results {
            window_icons: q
                .windows
                .iter()
                .map(|(t, hit)| (t.id.clone(), Destination::Program(hit.path.clone())))
                .collect(),
            exact_alias: self.launcher.results.exact_alias,
            require_choice: self.launcher.results.require_choice,
            warning: self.launcher.results.warning.clone(),
            source: Some(q.status()),
            ..Default::default()
        };
        if q.scope == Scope::Bookmarks {
            results.items.clone_from(&q.bookmarks);
        } else if q.scope == Scope::Windows {
            results.items = windows;
        } else {
            let ordered = merge(
                &q.term,
                &self.prefs,
                &q.local,
                &files,
                &windows,
                &q.bookmarks,
            );
            results.items = ordered.items;
            results.groups = ordered.groups;
        }
        let previous = if q.waiting_files {
            None
        } else {
            self.file_ops.previous.take()
        };
        self.launcher.supplement(results, previous.as_deref());
        self.file_ops.mixed.query = Some(q);
    }

    pub(in crate::desktop) fn switch_result(
        &mut self,
        target: &Target,
        action: Action,
    ) -> Result<(), String> {
        let stale = tr("窗口已变化，请重新检索。");
        if action != Action::Open
            || !self.active
            || !self.prefs.search.windows
            || self.prefs.private
            || self.read_only
        {
            return Err(tr("此窗口只能在启用窗口检索后切换。").into());
        }
        let q = self.file_ops.mixed.query.as_ref().ok_or(stale)?;
        let (_, hit) = q.windows.iter().find(|(t, _)| t == target).ok_or(stale)?;
        if self.prefs.search.window_scope == WindowScope::Included
            && !self.applications.iter().any(|a| {
                included(a, &self.catalog)
                    && a.program == hit.path
                    && a.program_id.as_ref() == Some(&hit.program_id)
                    && a.state_at(&self.prefs, now()) == AppState::Included
            })
        {
            return Err(stale.into());
        }
        hit.activate()
            .map_err(|_| tr("窗口已变化或系统拒绝切换，请核对窗口。"))?;
        self.sessions.remember(hit.window.key);
        Ok(())
    }
}

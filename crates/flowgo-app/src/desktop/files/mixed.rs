//! Each source has one running task and at most one replaceable pending query.
//! Editing, changing scopes and hiding invalidate all generations. Index
//! updates only prune stale hits or fill in newly ready roots.
use super::*;
use flowgo_core::search::WindowScope;
use flowgo_files::Phase;
use flowgo_platform::windows::tasks::{SearchWindow, WindowResults, launcher_windows};
use flowgo_search::mixed::{equivalents, matching_windows, merge};
use flowgo_ui::language::tr;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
    time::Duration,
};

pub(in crate::desktop) enum Supplement {
    Files(Result<Page, Error>),
    Prune,
    Bookmarks(Vec<Target>, bool),
    Windows(io::Result<WindowResults>),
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

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    Mixed,
    Windows,
    Bookmarks,
}

#[derive(Default)]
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
    ready_roots: BTreeSet<String>,
    window_partial: bool,
    file_error: Option<&'static str>,
    window_error: Option<&'static str>,
}

impl Query {
    fn status(&self) -> &'static str {
        match (self.waiting_files, self.waiting_windows) {
            (true, _) if let Some(note) = self.file_error => note,
            (true, true) => tr("正在检索文件和窗口…"),
            (true, false) => tr("正在检索文件和目录…"),
            (false, true) => tr("正在检索窗口…"),
            _ if self.waiting_bookmarks => tr("正在检索书签…"),
            _ => self
                .file_error
                .or(self.window_error)
                .or(self.bookmark_note)
                .unwrap_or(if self.window_partial {
                    tr("窗口检索未完成")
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

fn current_hit(view: &FileView, hit: &Hit) -> bool {
    view.coverage.iter().any(|row| {
        row.visible()
            && row.root.identity == hit.root
            && hit
                .path
                .strip_prefix(&row.root.path)
                .ok()
                .and_then(|rel| row.entries.get(rel))
                == Some(hit.entry)
    })
}

fn file_note(view: &FileView, partial: bool) -> Option<&'static str> {
    if view
        .coverage
        .iter()
        .any(|r| matches!(r.phase, Phase::Failed | Phase::Offline))
    {
        Some(tr("部分文件来源不可用"))
    } else if view.coverage.iter().any(|r| {
        matches!(
            r.phase,
            Phase::Waiting | Phase::Building | Phase::CatchingUp
        )
    }) {
        Some(tr("文件索引构建中"))
    } else if view.coverage.iter().any(|r| r.phase == Phase::Paused) {
        Some(tr("文件索引已暂停"))
    } else {
        partial.then(|| tr("文件检索超时，仅显示部分结果"))
    }
}

fn newly_ready(view: &FileView, seen: &mut BTreeSet<String>) -> bool {
    let before = seen.len();
    for row in &view.coverage {
        if row.visible() && row.phase == Phase::Ready && !seen.contains(&row.root.identity) {
            seen.insert(row.root.identity.clone());
        }
    }
    seen.len() != before
}

#[derive(Default)]
pub(super) struct Mixed {
    pub(super) files: Worker,
    file_generation: Generation,
    windows: Worker,
    bookmarks: Worker,
    bookmark_generation: Generation,
    query: Option<Query>,
}
impl Mixed {
    pub(super) fn clear(&mut self) {
        self.file_generation.cancel();
        self.bookmark_generation.cancel();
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
        if self.plugins.exclusive(&input, &self.prefs) {
            return;
        }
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
            local: self.launcher.results.items.clone(),
            ..Default::default()
        };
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
                    Supplement::Windows(launcher_windows(included.as_ref(), || timed.current()))
                })
                .is_ok();
            if !q.waiting_windows {
                q.window_error = Some(tr("窗口来源不可用"));
            }
        }
        self.launcher.results.source = Some(q.status());
        self.file_ops.mixed.query = Some(q);
        if find_bookmarks {
            self.update_bookmark_results();
        }
        if find_files {
            self.update_suggestions(true);
        }
    }

    pub(in crate::desktop) fn update_bookmark_results(&mut self) {
        let mixed = &mut self.file_ops.mixed;
        let Some(q) = mixed.query.as_mut().filter(|q| q.scope != Scope::Windows) else {
            return;
        };
        let Some(port) = self.port.clone() else {
            return;
        };
        let ticket = mixed.bookmark_generation.begin();
        let catalogs = self.bookmarks.catalogs();
        q.bookmark_note = self.bookmarks.status();
        if catalogs.is_empty() {
            q.waiting_bookmarks = false;
        } else {
            let search = q.term.clone();
            let exclusive = q.scope == Scope::Bookmarks;
            let mode = self.prefs.search.match_mode;
            let limit = if exclusive { 256 } else { 32 };
            q.waiting_bookmarks = mixed
                .bookmarks
                .submit(port, ticket, move |ticket| {
                    let rows = Catalog::matching_bookmarks(
                        catalogs.iter().map(Arc::as_ref),
                        &search,
                        mode,
                        limit + 1,
                        || ticket.current(),
                    );
                    Supplement::Bookmarks(rows, exclusive)
                })
                .is_ok();
            if !q.waiting_bookmarks {
                q.bookmark_note = Some(tr("书签来源不可用"));
            }
        }
        self.launcher.results.source = Some(q.status());
    }

    pub(in crate::desktop) fn has_mixed_query(&self) -> bool {
        self.file_ops
            .mixed
            .query
            .as_ref()
            .is_some_and(|q| q.scope == Scope::Mixed)
    }

    pub(super) fn update_suggestions(&mut self, initial: bool) {
        if !self.can_search() || !self.prefs.search.files {
            return;
        }
        if !initial
            && self.has_mixed_query()
            && self
                .file_ops
                .quick
                .as_ref()
                .is_some_and(|p| p.items.iter().any(|h| !current_hit(&self.files, h)))
        {
            self.supplement(Supplement::Prune);
        }
        let mixed = &mut self.file_ops.mixed;
        let Some(q) = mixed.query.as_mut().filter(|q| q.scope == Scope::Mixed) else {
            return;
        };
        if !self.files.coverage.iter().any(|row| row.visible()) {
            mixed.file_generation.cancel();
            q.waiting_files = false;
            q.file_error = file_note(&self.files, false).or(Some(tr("文件索引尚未就绪")));
            self.launcher.results.source = Some(q.status());
            return;
        }
        if !newly_ready(&self.files, &mut q.ready_roots) && !initial {
            return;
        }
        let Some(port) = self.port.clone() else {
            return;
        };
        let view = self.files.clone();
        let covered = equivalents(&q.local, &self.prefs);
        let search = q.term.clone();
        let ticket = mixed.file_generation.begin();
        let submitted = mixed
            .files
            .submit(port, ticket, move |ticket| {
                // Short ASCII queries (< 3 bytes) cannot use the trigram index and scan
                // every block; wait briefly so rapid typing cancels before scanning disk.
                // A scan checks its ticket at every block, so one started in vain is short.
                if initial && search.len() < 3 && search.is_ascii() {
                    thread::sleep(Duration::from_millis(15));
                    if !ticket.current() {
                        return Supplement::Files(Err(Error::Cancelled));
                    }
                }
                // A single wall-clock cutoff can starve every drive after C:.
                // The worker checks the query ticket throughout the scan.
                Supplement::Files(view.suggest(&search, &covered, ticket, Duration::MAX))
            })
            .is_ok();
        if !submitted {
            q.waiting_files = false;
            q.file_error = Some(tr("文件来源不可用"));
        } else if initial {
            q.waiting_files = true;
            q.file_error = file_note(&self.files, false);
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
            Supplement::Files(_) | Supplement::Prune => {
                let prior_page = self.file_ops.quick.take();
                if let Supplement::Files(page) = reply {
                    q.waiting_files = false;
                    match page {
                        Ok(page) if self.prefs.search.files && self.can_search() => {
                            q.file_error = file_note(&self.files, page.partial);
                            self.file_ops.quick = Some(page);
                        }
                        Err(Error::Unavailable) => {
                            q.file_error =
                                file_note(&self.files, false).or(Some(tr("文件索引尚未就绪")));
                        }
                        _ => q.file_error = Some(tr("文件检索未完成")),
                    }
                }
                if self.file_ops.quick.is_none() && self.prefs.search.files && self.can_search() {
                    self.file_ops.quick.clone_from(&prior_page);
                }
                // An unrelated index revision can land while a query is running.
                // Validate each bounded hit against the current authorized snapshot.
                if let Some(page) = &mut self.file_ops.quick {
                    page.items.retain(|hit| current_hit(&self.files, hit));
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
                    Ok(WindowResults {
                        hits,
                        partial,
                        denied,
                    }) if self.prefs.search.windows && !self.prefs.private && !self.read_only => {
                        q.window_partial = partial;
                        let mut hits: BTreeMap<_, _> =
                            hits.into_iter().map(|hit| (hit.id(), hit)).collect();
                        let candidates = hits.values().map(|hit| self.window_target(hit));
                        let mut ranked =
                            matching_windows(&q.term, candidates, self.prefs.search.match_mode);
                        if q.scope == Scope::Mixed {
                            ranked.truncate(32);
                        }
                        q.windows = ranked
                            .into_iter()
                            .filter_map(|target| hits.remove(&target.id).map(|hit| (target, hit)))
                            .collect();
                        if q.scope == Scope::Windows && q.windows.is_empty() && !partial {
                            if self.prefs.search.window_scope == WindowScope::Included {
                                q.window_error = Some(tr("仅搜索已收录应用，可改为“当前用户”"));
                            } else if denied {
                                q.window_error = Some(tr("部分窗口无法核验，已跳过"));
                            }
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                        q.window_error = Some(tr("无权读取窗口信息"));
                    }
                    _ => q.window_error = Some(tr("窗口检索未完成")),
                }
            }
        }
        let results = Results {
            exact_alias: self.launcher.results.exact_alias,
            require_choice: self.launcher.results.require_choice,
            warning: self.launcher.results.warning.clone(),
            ..Default::default()
        };
        self.merge_sources(q, results);
    }

    pub(in crate::desktop) fn update_mixed_local(&mut self, mut results: Results) {
        let Some(mut q) = self.file_ops.mixed.query.take() else {
            return;
        };
        q.local = std::mem::take(&mut results.items);
        self.merge_sources(q, results);
    }

    fn merge_sources(&mut self, q: Query, mut results: Results) {
        let files: Vec<_> = self
            .file_ops
            .quick
            .iter()
            .flat_map(|p| p.items.iter().map(Hit::as_target))
            .collect();
        let windows: Vec<_> = q.windows.iter().map(|(t, _)| t.clone()).collect();
        results.window_icons = q
            .windows
            .iter()
            .map(|(t, hit)| (t.id.clone(), Destination::Program(hit.path.clone())))
            .collect();
        results.source = Some(q.status());
        if q.scope == Scope::Bookmarks {
            results.items.clone_from(&q.bookmarks);
        } else if q.scope == Scope::Windows {
            results.items = windows;
        } else {
            // Leading plugin rows (calculator, time, ...) are answers, not title matches:
            // keep them above files instead of ranking them by title.
            let pinned = q
                .local
                .iter()
                .take_while(|t| t.id.starts_with(flowgo_plugin::TARGET_PREFIX))
                .count();
            let mut ordered = merge(
                &q.term,
                &self.prefs,
                &q.local[pinned..],
                &files,
                &windows,
                &q.bookmarks,
            );
            if pinned > 0 {
                if let Some(first) = ordered.groups.first_mut() {
                    first.count += pinned;
                }
                for g in ordered.groups.iter_mut().skip(1) {
                    g.start += pinned;
                }
            }
            results.items = q.local[..pinned].to_vec();
            results.items.append(&mut ordered.items);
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
        hit.activate().map_err(|error| match error.kind() {
            io::ErrorKind::PermissionDenied => tr("系统拒绝切换，请用 Alt+Tab 切换窗口。"),
            io::ErrorKind::NotFound => stale,
            _ => tr("窗口已变化或系统拒绝切换，请核对窗口。"),
        })?;
        self.sessions.remember(hit.window.key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_files::{Coverage, Entry, Snapshot};

    fn indexed() -> Coverage {
        let mut entries = Snapshot::new();
        entries.insert(
            "cmd.exe",
            Entry {
                number: None,
                directory: false,
                size: 1,
                attributes: 0,
                created: None,
                modified: None,
            },
        );
        Coverage {
            root: Root {
                path: r"C:\work".into(),
                identity: "dir:work".into(),
                alias: "work".into(),
            },
            phase: Phase::Ready,
            verified: true,
            watching: true,
            updated: 1,
            visited: 1,
            entries: Arc::new(entries),
        }
    }

    #[test]
    fn each_root_only_triggers_one_silent_fill_per_query() {
        let mut view = FileView::default();
        let mut seen = BTreeSet::new();
        view.coverage.push(indexed());
        view.coverage[0].phase = Phase::Building;
        assert!(!newly_ready(&view, &mut seen));
        assert_eq!(file_note(&view, true), Some(tr("文件索引构建中")));
        view.coverage[0].phase = Phase::Ready;
        assert!(newly_ready(&view, &mut seen));
        assert_eq!(
            file_note(&view, true),
            Some(tr("文件检索超时，仅显示部分结果"))
        );
        for phase in [
            Phase::Ready,
            Phase::Building,
            Phase::Ready,
            Phase::Offline,
            Phase::Ready,
        ] {
            view.revision += 1;
            view.coverage[0].phase = phase;
            assert!(!newly_ready(&view, &mut seen));
        }
        assert!(newly_ready(&view, &mut BTreeSet::new()));
    }

    #[test]
    fn background_scans_keep_results_until_the_last_drive_is_searchable() -> io::Result<()> {
        let dir = std::env::temp_dir().join(Operation::begin().id());
        std::fs::create_dir(&dir)?;
        let mut desktop = Desktop::new(
            dir.clone(),
            Log::open(dir.join("logs")),
            Store::new(&dir),
            Preferences::default(),
            None,
            None,
        );
        let (tx, rx) = mpsc::sync_channel(8);
        desktop.port = Some(Port {
            tx,
            wake: Waker::new(|| {}),
        });
        desktop.active = true;
        desktop.prefs.files.enabled = true;
        desktop.prefs.search.files = true;
        let term = "portable-01691d605bdc4763b4ac298659fc52f";
        for (drive, suffix) in [("C", "9"), ("F", "0")] {
            let mut row = indexed();
            row.root = Root {
                path: format!(r"{drive}:\").into(),
                identity: format!("dir:{drive}"),
                alias: drive.to_lowercase(),
            };
            row.phase = Phase::Building;
            row.verified = false;
            let mut entry = row.entries.values().next().unwrap();
            entry.directory = true;
            row.entries = Arc::new(
                [(PathBuf::from(format!(r"target\{term}{suffix}")), entry)]
                    .into_iter()
                    .collect(),
            );
            desktop.prefs.files.roots.push(row.root.clone());
            desktop.files.coverage.push(row);
        }
        desktop.launcher.prefill(term.into());
        desktop.refresh(false);
        let building = Some(tr("文件索引构建中"));
        assert_eq!(desktop.launcher.results.source, building);
        assert!(rx.try_recv().is_err());
        for i in 0..2 {
            desktop.files.coverage[i].phase = Phase::Ready;
            desktop.files.coverage[i].verified = true;
            desktop.reload_files(false);
            let Message::File(ticket, answer) = rx.recv_timeout(Duration::from_secs(5)).unwrap()
            else {
                panic!("expected file results");
            };
            let before = desktop.launcher.results.items.clone();
            for _ in 0..3 {
                desktop.files.revision += 1;
                desktop.reload_files(false);
                desktop.publish(Batch::default());
                desktop.update_bookmark_results();
                assert!(ticket.current());
                assert_eq!(desktop.launcher.results.source, building);
                assert_eq!(desktop.launcher.results.items, before);
            }
            desktop.file_answer(answer);
            if i == 0 {
                assert_eq!(desktop.launcher.results.source, building);
                assert_eq!(desktop.file_ops.quick.as_ref().unwrap().items.len(), 1);
                let index = desktop
                    .launcher
                    .results
                    .items
                    .iter()
                    .position(|t| t.title == format!("{term}9"))
                    .unwrap();
                desktop.launcher.selected = index;
                desktop.launcher.batch.toggle(index);
            }
        }
        assert_eq!(desktop.launcher.results.source, Some(tr("普通搜索就绪")));
        let selected = desktop.launcher.selected;
        assert!(desktop.launcher.batch.rows.contains(&selected));
        assert_eq!(
            desktop.launcher.results.items[selected].title,
            format!("{term}9")
        );
        let target = PathBuf::from(format!(r"F:\target\{term}0"));
        assert!(
            desktop.launcher.results.items.iter().any(|t| {
                matches!(&t.destination, Destination::Folder(path) if path == &target)
            })
        );
        assert!(rx.try_recv().is_err());
        drop(desktop);
        std::fs::remove_dir_all(dir)
    }

    #[test]
    fn cmd_survives_revision_changes_but_not_file_removal() -> io::Result<()> {
        let dir = std::env::temp_dir().join(Operation::begin().id());
        std::fs::create_dir(&dir)?;
        let mut desktop = Desktop::new(
            dir.clone(),
            Log::open(dir.join("logs")),
            Store::new(&dir),
            Preferences::default(),
            None,
            None,
        );
        desktop.active = true;
        desktop.prefs.files.enabled = true;
        desktop.prefs.search.files = true;
        desktop.files.coverage.push(indexed());
        desktop
            .prefs
            .files
            .roots
            .push(desktop.files.coverage[0].root.clone());
        desktop.launcher.prefill("cmd".into());
        let mut q = Query {
            term: "cmd".into(),
            waiting_files: true,
            ..Default::default()
        };
        newly_ready(&desktop.files, &mut q.ready_roots);
        desktop.file_ops.mixed.query = Some(q);
        let page = desktop
            .files
            .suggest(
                "cmd",
                &Default::default(),
                &Generation::default().begin(),
                Duration::from_secs(1),
            )
            .unwrap();
        desktop.files.revision += 1;
        desktop.supplement(Supplement::Files(Ok(page)));
        assert_eq!(desktop.launcher.results.items[0].title, "cmd.exe");
        let status = desktop.launcher.results.source;
        assert_eq!(status, Some(tr("普通搜索就绪")));
        for _ in 0..10 {
            desktop.files.revision += 1;
            desktop.reload_files(false);
            assert_eq!(desktop.launcher.results.source, status);
            assert_eq!(desktop.launcher.results.items[0].title, "cmd.exe");
        }
        desktop.files.coverage[0].entries = Arc::default();
        desktop.reload_files(false);
        assert!(desktop.launcher.results.items.is_empty());
        assert!(desktop.file_ops.quick.as_ref().unwrap().items.is_empty());
        drop(desktop);
        std::fs::remove_dir_all(dir)
    }
}

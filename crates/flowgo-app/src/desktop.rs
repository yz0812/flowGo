use cpui::{App, AppControl, Options, Ui, Waker, Window};
mod appearance;
mod arguments;
mod batch;
mod bookmarks;
mod clipboard;
mod diagnostics;
mod display_profile;
mod favorites;
mod files;
mod hotkey;
mod launcher_position;
mod management;
mod migrate;
mod plugins;
mod portable;
mod quick;
mod recovery;
mod settings_position;
pub(crate) mod tabs;
mod task_windows;
mod tool_window;
mod ui_helpers;
mod update;
mod upgrades;
mod workspaces;
use files::{FileOps, file_window};
use flowgo_actions::{
    Action, Outcome, PendingLaunch, Prepared, PreparedProfile, arguments, perform,
};
use flowgo_app::logging::Log;
use flowgo_core::applications::{AppState, Application, Source, SourceKey, SourceReport};
use flowgo_core::hotkeys::HotkeySlot;
use flowgo_core::launch::{LaunchProfile, is_profile};
use flowgo_core::search::{Route, route};
use flowgo_core::{
    Appearance, Destination, Generation, Preferences, Shortcut, Target, Ticket, diagnostics::*, now,
};
use flowgo_files::{Controller, FileView};
use flowgo_platform::windows::{self, DesktopEvent, Hotkey, Tray, WorkArea};
use flowgo_providers::{Batch, builtin};
use flowgo_search::Catalog;
use flowgo_storage::applications::AppCache;
use flowgo_storage::{Store, atomic_write};
use flowgo_ui::{
    language::{self, tr},
    launcher::{Intent, Launcher, Results},
    settings::{Guide, HotkeyStatus, LaunchTab, PAGE_HOTKEYS, SettingEvent, Settings, Status},
};
use std::{
    io,
    num::NonZeroIsize,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::Instant,
};

fn save_code(path: &std::path::Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    if !windows::fixed_path(path)
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    windows::directory_identity(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let mut file = std::fs::File::options()
        .create_new(true)
        .write(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[test]
fn qr_save_rejects_overwrites_and_non_png_extensions() -> io::Result<()> {
    let dir = std::env::temp_dir().join(Operation::begin().id());
    std::fs::create_dir(&dir)?;
    let path = dir.join("test.png");
    assert!(save_code(&dir.join("test.exe"), b"data").is_err());
    save_code(&path, b"original")?;
    assert!(save_code(&path, b"replacement").is_err());
    assert_eq!(std::fs::read(path)?, b"original");
    std::fs::remove_dir_all(dir)
}

fn settings_window() -> Window {
    Window::named("settings")
}
fn guide_window() -> Window {
    Window::named("guide")
}

enum Message {
    Wallpaper {
        key: windows::WallpaperKey,
        changed: bool,
        data: Option<windows::DesktopWallpaper>,
    },
    Plugins(plugins::Answer),
    PluginAction(plugins::ActionAnswer),
    WorkspaceTick,
    TabPairing,
    BrowserTabs(String, tabs::Event),
    Update(Ticket, Box<update::Answer>),
    Release(Ticket, io::Result<update::release::ResultPage>),
    SilentUpdateTick,
    SilentUpdate(Ticket, Box<update::SilentOutcome>),
    Display(Ticket, io::Result<display_profile::ResultPage>),
    McpReview,
    McpRequest(Box<flowgo_mcp::DesktopRequest>),
    Bookmarks(Ticket, bookmarks::Loaded),
    Clipboard(Ticket, clipboard::Answer),
    ManageFavorites(Option<String>),
    ManageProfiles(String, Option<String>),
    File(Ticket, files::Answer),
    Event(DesktopEvent),
    Hotkey(HotkeySlot, std::sync::Arc<()>),
    Batch(Ticket, Batch),
    Signatures(Ticket, upgrades::Checks),
    Indexed(Ticket, portable::Found),
    Usage(
        Ticket,
        io::Result<flowgo_core::applications::DirectoryUsage>,
    ),
    Hide,
    LaunchError(&'static str, io::Error),
    Launched {
        id: String,
        temporary: bool,
        result: Result<
            Option<flowgo_platform::windows::tasks::ProcessStamp>,
            (&'static str, io::Error),
        >,
    },
}

#[derive(Default)]
struct HistorySaveState {
    next: Option<Preferences>,
    saving: bool,
    shutdown: bool,
}

#[derive(Default)]
struct HistorySaver {
    state: Arc<(Mutex<HistorySaveState>, Condvar)>,
    worker: Option<thread::JoinHandle<()>>,
}

impl HistorySaver {
    fn schedule(&mut self, root: &Path, prefs: Preferences) {
        if self.worker.is_none() {
            let shared = self.state.clone();
            let dir = root.to_path_buf();
            self.worker = thread::Builder::new()
                .name("flowgo-history-save".into())
                .spawn(move || {
                    let store = Store::new(&dir);
                    let (lock, cvar) = &*shared;
                    loop {
                        let mut guard = lock.lock().unwrap();
                        while guard.next.is_none() && !guard.shutdown {
                            guard = cvar.wait(guard).unwrap();
                        }
                        let Some(next) = guard.next.take() else {
                            break;
                        };
                        guard.saving = true;
                        drop(guard);
                        let _ = store.save(&next);
                        let mut guard = lock.lock().unwrap();
                        guard.saving = false;
                        cvar.notify_all();
                    }
                })
                .ok();
        }
        if self.worker.is_some() {
            let (lock, cvar) = &*self.state;
            let mut guard = lock.lock().unwrap();
            guard.next = Some(prefs);
            cvar.notify_one();
        } else {
            let _ = Store::new(root).save(&prefs);
        }
    }

    fn cancel_and_wait(&self) {
        let (lock, cvar) = &*self.state;
        let mut guard = lock.lock().unwrap();
        guard.next = None;
        while guard.saving {
            guard = cvar.wait(guard).unwrap();
        }
    }

    fn flush_and_join(&mut self) {
        if let Some(handle) = self.worker.take() {
            {
                let (lock, cvar) = &*self.state;
                let mut guard = lock.lock().unwrap();
                guard.shutdown = true;
                cvar.notify_all();
            }
            let _ = handle.join();
        }
    }
}
#[derive(Clone)]
struct Port {
    tx: SyncSender<Message>,
    wake: Waker,
}
impl Port {
    fn send(&self, msg: Message) {
        if self.tx.try_send(msg).is_ok() {
            self.wake.wake();
        }
    }
    /// False once the desktop is gone. A full queue counts as delivered.
    fn send_checked(&self, msg: Message) -> bool {
        match self.tx.try_send(msg) {
            Ok(()) => {
                self.wake.wake();
                true
            }
            Err(mpsc::TrySendError::Full(_)) => true,
            Err(mpsc::TrySendError::Disconnected(_)) => false,
        }
    }
}
// Source and index warnings survive a language change. Keep their original operation IDs.
struct ServiceWarning {
    key: &'static str,
    diagnostic: String,
}

impl ServiceWarning {
    fn message(&self) -> String {
        format!("{} · {}", tr(self.key), self.diagnostic)
    }
}

// A failed source is actionable in Settings. Only a catalog with no usable
// application targets warrants interrupting every launcher search.
fn app_search_unavailable(reports: &[SourceReport], targets: &[Target]) -> bool {
    reports.iter().any(|r| r.errors > 0 || r.limited)
        && !reports.iter().any(|r| r.entries > 0)
        && !targets.iter().any(is_application)
}

fn is_application(target: &Target) -> bool {
    matches!(
        target.destination,
        Destination::Program(_) | Destination::Link(_) | Destination::Packaged(_)
    )
}

pub struct Desktop {
    plugins: plugins::Plugins,
    workspaces: workspaces::Workspaces,
    pending_copy: Option<String>,
    tabs: tabs::Hub,
    root: PathBuf,
    log: Log,
    store: Store,
    prefs: Preferences,
    initial: Option<DesktopEvent>,
    pub(super) background: bool,
    read_only: bool,
    damaged: bool,
    repair: recovery::Repair,
    display: display_profile::Session,
    updates: update::Session,
    appearance: appearance::AppearanceState,
    tray: Option<Tray>,
    hotkey: hotkey::Session,
    port: Option<Port>,
    inbox: Option<Receiver<Message>>,
    scan: Generation,
    scanning: bool,
    rescan_tx: Option<SyncSender<SourceKey>>,
    rescanning: Option<SourceKey>,
    indexed: portable::Indexed,
    bookmarks: bookmarks::Cache,
    clips: clipboard::Clips,
    applications: Vec<Application>,
    reports: Vec<SourceReport>,
    app_cache: AppCache,
    upgrades: upgrades::Verifier,
    index: Option<Controller>,
    file_ops: FileOps,
    files: FileView,
    mcp: flowgo_mcp::Registry,
    mcp_version: u32,
    server: Option<flowgo_mcp::Server>,
    index_error: Option<ServiceWarning>,
    index_paused: bool,
    catalog: Catalog,
    next_expiry: Option<u64>,
    programs: Vec<(String, String)>,
    source_warning: Option<ServiceWarning>,
    app_search_unavailable: bool,
    launcher: Launcher,
    sessions: task_windows::Sessions,
    settings: Settings,
    launcher_position: launcher_position::LauncherPosition,
    wake_monitor: Option<WorkArea>,
    settings_position: settings_position::SettingsPosition,
    tool_window: tool_window::ToolWindow,
    reports_io: diagnostics::Reports,
    runtime: diagnostics::Runtime,
    guide: Guide,
    active: bool,
    position: bool,
    activation: Option<(Window, Instant)>,
    was_focused: bool,
    pin_applied: bool,
    history_saver: HistorySaver,
}
fn view(
    catalog: &Catalog,
    q: &str,
    p: &Preferences,
    (problem, unavailable): (Option<&ServiceWarning>, bool),
    (clips, tabs, plugins): (&clipboard::Clips, &tabs::Hub, &plugins::Plugins),
    read_only: bool,
    category: &flowgo_core::favorites::Filter,
) -> Results {
    match route(q, p) {
        Route::Path(_) => {
            return Results {
                source: Some(tr("正在检索本机文件…")),
                ..Default::default()
            };
        }
        Route::Tabs(_) if p.private || read_only => {
            return Results {
                warning: Some(tr("标签页连接已暂停").into()),
                ..Default::default()
            };
        }
        Route::Tabs(term) => return tabs.results(term),
        Route::Clipboard(term) => return clips.results(term, p, read_only),
        Route::File(_) => return files::loading(p, q),
        _ => {}
    }
    let (exclusive, top, bottom) = if q.is_empty() || read_only {
        (false, vec![], vec![])
    } else {
        plugins.view(q, p)
    };
    if exclusive {
        return Results {
            items: top,
            ..Default::default()
        };
    }
    let mut m = if q.is_empty() {
        catalog.home_in(p, now(), category)
    } else {
        catalog.query_with_labels(q, p, now(), tr)
    };
    if !top.is_empty() || !bottom.is_empty() {
        let mut items = top;
        items.append(&mut m.items);
        items.extend(bottom);
        m.items = items;
    }
    Results {
        items: m.items,
        tiles: m.tiles,
        require_choice: m.require_choice,
        exact_alias: m.exact_alias,
        warning: m
            .warning
            .map(tr)
            .map(str::to_owned)
            .or_else(|| problem.map(ServiceWarning::message))
            .or_else(|| {
                unavailable.then(|| tr("应用搜索暂不可用，请在设置中查看来源状态。").to_owned())
            }),
        ..Default::default()
    }
}
fn handle(ui: &Ui<'_>) -> Option<NonZeroIsize> {
    use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match ui.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(win) => Some(win.hwnd),
        _ => None,
    }
}

impl Desktop {
    pub fn new(
        root: PathBuf,
        log: Log,
        store: Store,
        prefs: Preferences,
        initial: Option<DesktopEvent>,
        protection: Option<crate::Protection>,
    ) -> Self {
        let prefs = if protection.is_none() && !prefs.private {
            migrate::studio(&root, &store, prefs)
        } else {
            prefs
        };
        let mut settings = Settings::for_prefs(&prefs);
        let read_only = protection.is_some();
        settings.publisher_pinned = flowgo_storage::update::PUBLISHER.is_some();
        settings.portable = flowgo_core::portable::data_boundary(&root) != root;
        let mut guide = Guide::new(&prefs);
        guide.portable = settings.portable;
        let app_cache = if read_only {
            AppCache::default()
        } else {
            AppCache::load(&root).unwrap_or_else(|e| {
                log.writer().record(Event::failure(
                    Module::Provider,
                    Stage::Start,
                    Code::LoadFailed,
                    e.raw_os_error(),
                ));
                AppCache::default()
            })
        };
        let mut app = Self {
            plugins: plugins::Plugins::new(&root, &prefs),
            workspaces: Default::default(),
            pending_copy: None,
            tabs: Default::default(),
            mcp: flowgo_mcp::Registry::new(root.clone()),
            mcp_version: 1,
            server: None,
            index_error: None,
            root,
            log,
            store,
            prefs,
            initial,
            background: false,
            read_only,
            damaged: read_only,
            repair: Default::default(),
            display: Default::default(),
            updates: Default::default(),
            appearance: Default::default(),
            tray: None,
            hotkey: Default::default(),
            port: None,
            inbox: None,
            scan: Generation::default(),
            scanning: false,
            rescan_tx: None,
            rescanning: None,
            indexed: Default::default(),
            bookmarks: Default::default(),
            clips: Default::default(),
            applications: vec![],
            reports: vec![],
            app_cache,
            upgrades: Default::default(),
            index: None,
            file_ops: Default::default(),
            files: FileView::default(),
            index_paused: false,
            catalog: Catalog::default(),
            next_expiry: None,
            programs: vec![],
            source_warning: None,
            app_search_unavailable: false,
            launcher: Launcher::default(),
            sessions: Default::default(),
            settings,
            launcher_position: Default::default(),
            wake_monitor: None,
            settings_position: Default::default(),
            tool_window: Default::default(),
            reports_io: Default::default(),
            runtime: Default::default(),
            guide,
            active: false,
            position: true,
            activation: None,
            was_focused: false,
            pin_applied: false,
            history_saver: Default::default(),
        };
        app.launcher.tool_size = tool_window::load(&app.root);
        if !app.read_only {
            app.launcher_position.load(&app.root);
        }
        app.sync_language();
        app.rebuild();
        app.mcp.set_diagnostics(app.log.writer());
        app.publish_mcp();
        if let Some(start) = protection {
            app.startup_mode(start);
        }
        app
    }
    pub fn options(&self) -> Options {
        self.window(
            "flowGo",
            self.prefs.layout.width,
            self.launcher.height(&self.prefs),
        )
        .decorations(false)
        .resizable(false)
        .skip_taskbar(true)
        .visible(false)
        .transparent(true)
    }
    fn failure(
        &self,
        module: Module,
        stage: Stage,
        code: Code,
        error: &io::Error,
        hint: &str,
    ) -> String {
        let diagnostic = self.log_failure(module, stage, code, error);
        format!("{hint} · {diagnostic}")
    }

    fn log_failure(&self, module: Module, stage: Stage, code: Code, error: &io::Error) -> String {
        let e = Event::failure(module, stage, code, error.raw_os_error());
        self.log.writer().record(e);
        format!("{code:?} · {}", e.operation.id())
    }
    fn publish(&mut self, mut batch: Batch) {
        self.scanning = false;
        // An earlier automatic update may be in flight ahead of the requested scan.
        if self.rescanning == batch.requested {
            self.rescanning = None;
        }
        self.source_warning = None;
        // A watch may publish the same partial result repeatedly. Log only
        // newly affected sources, without recording any local paths.
        let new_problem = batch.failed > 0
            && batch.reports.iter().any(|r| {
                (r.errors > 0 || r.limited)
                    && !self.reports.iter().any(|old| {
                        old.kind == r.kind
                            && old.root == r.root
                            && old.errors == r.errors
                            && old.limited == r.limited
                            && old.first_error == r.first_error
                    })
            });
        self.app_cache.reconcile(
            &mut batch.apps,
            &batch.scopes,
            &batch.unavailable,
            &self.prefs,
        );
        self.save_app_cache();
        self.reports = batch.reports;
        if self.prefs.source_options.system {
            let start = Instant::now();
            self.reports.push(SourceReport {
                kind: flowgo_core::applications::SourceKind::System,
                entries: builtin()
                    .iter()
                    .filter(|t| flowgo_providers::is_system_builtin(t))
                    .count(),
                elapsed: Some(start.elapsed()),
                refreshed: now(),
                ..Default::default()
            });
        }
        if self.prefs.source_options.control_panel {
            let start = Instant::now();
            self.reports.push(SourceReport {
                kind: flowgo_core::applications::SourceKind::ControlPanel,
                entries: flowgo_providers::control_panel().len(),
                elapsed: Some(start.elapsed()),
                refreshed: now(),
                ..Default::default()
            });
        }
        self.applications = batch.apps;
        self.check_signatures();
        self.indexed
            .attach(&mut self.applications, &mut self.reports);
        self.rebuild_catalog(now());
        self.refresh_app_results();
        if new_problem {
            let mut event =
                Event::failure(Module::Provider, Stage::Scan, Code::SourceUnavailable, None);
            if !self.app_search_unavailable {
                event.level = Level::Warn;
            }
            self.log.writer().record(event);
        }
    }
    fn rebuild(&mut self) {
        self.rebuild_at(now());
    }
    fn expire_rules(&mut self, stamp: u64) {
        if self.next_expiry.is_some_and(|end| end <= stamp) {
            self.launcher.close_menu();
            self.rebuild_at(stamp);
        }
    }
    fn rebuild_at(&mut self, stamp: u64) {
        self.rebuild_catalog(stamp);
        self.refresh(true);
    }
    fn rebuild_catalog(&mut self, stamp: u64) {
        self.next_expiry = self.prefs.display_rules.next_expiry(stamp);
        self.settings.invalidate_rule_preview();
        self.settings.validate_measurement(&self.applications);
        let apps = self
            .applications
            .iter()
            .filter(|a| a.state_at(&self.prefs, stamp) == AppState::Included)
            .map(|a| a.launch_target(&self.prefs));
        let mut profiles = Vec::new();
        if !self.prefs.launch_profiles.is_empty() {
            let by_id: std::collections::HashMap<_, _> = self
                .applications
                .iter()
                .map(|a| (a.target.id.as_str(), a))
                .collect();
            profiles.extend(self.prefs.launch_profiles.iter().filter_map(|(id, v)| {
                v.target(id, by_id.get(v.application.as_str())?, &self.prefs)
            }));
        }
        let all: Vec<_> = builtin()
            .into_iter()
            .filter(|t| self.prefs.source_options.system || !flowgo_providers::is_system_builtin(t))
            .chain(
                self.prefs
                    .source_options
                    .control_panel
                    .then(flowgo_providers::control_panel)
                    .into_iter()
                    .flatten(),
            )
            .map(|mut target| {
                if let Some(title) = flowgo_ui::language::builtin_translation(&target.title) {
                    flowgo_search::rename_builtin(&mut target, title);
                }
                target
            })
            .chain(apps)
            .chain(profiles)
            .collect();
        self.app_search_unavailable = app_search_unavailable(&self.reports, &all);
        self.programs = all
            .iter()
            .map(|t| (t.id.clone(), t.title.clone()))
            .collect();
        self.catalog = Catalog::new(
            all.into_iter()
                .map(|target| self.prefs.collection.decorate(target)),
        )
        .with_pending_updates(
            self.applications
                .iter()
                .filter(|a| a.changed && a.state_at(&self.prefs, stamp) == AppState::Review)
                .map(|a| a.target.title.as_str()),
        )
        .with_versions(flowgo_core::applications::inferred_versions(
            &self.applications,
            &self.prefs,
        ));
        self.mcp.publish_titles(
            false,
            if self.read_only || self.prefs.private {
                vec![]
            } else {
                self.catalog
                    .targets()
                    .filter(|t| {
                        matches!(
                            t.destination,
                            Destination::Program(_)
                                | Destination::Packaged(_)
                                | Destination::Link(_)
                        )
                    })
                    .take(20000)
                    .map(|t| t.title.chars().take(200).collect())
                    .collect()
            },
        );
    }
    fn local_results(&self) -> Results {
        view(
            &self.catalog,
            &self.launcher.effective_query(),
            &self.prefs,
            (self.source_warning.as_ref(), self.app_search_unavailable),
            (&self.clips, &self.tabs, &self.plugins),
            self.read_only,
            &self.launcher.category,
        )
    }
    // Application watchers can publish repeatedly while the same file query is
    // running. Replace just the local portion without cancelling other sources.
    fn refresh_app_results(&mut self) {
        if self.active && self.has_mixed_query() {
            self.update_mixed_local(self.local_results());
        } else {
            self.refresh(true);
        }
    }
    fn refresh(&mut self, preserve: bool) {
        // Refreshing application sources must not silently move a path selection.
        if preserve && self.active && self.has_current_path() {
            return;
        }
        self.file_ops.previous = self
            .launcher
            .results
            .items
            .get(self.launcher.selected)
            .filter(|t| preserve && t.id.starts_with("temporary:file:"))
            .and_then(|t| t.destination.path())
            .map(PathBuf::from);
        let start = Instant::now();
        let results = self.local_results();
        if !self.prefs.private && !self.launcher.query.is_empty() && !preserve {
            self.runtime.search(start.elapsed(), results.items.len());
        }
        self.launcher.replace(results, preserve);
        if self.active {
            self.query_files(true);
        }
    }
    fn rescan_source(&mut self, key: SourceKey) {
        if self.scanning || self.rescanning.is_some() {
            return;
        }
        let current = self
            .reports
            .iter()
            .any(|r| r.supports_rescan() && r.kind == key.0 && r.root == key.1);
        if current
            && self
                .rescan_tx
                .as_ref()
                .is_some_and(|tx| tx.try_send(key.clone()).is_ok())
        {
            self.rescanning = Some(key);
            self.settings.error = None;
        } else {
            self.settings.error =
                Some(tr("此来源已变化或扫描服务不可用，请刷新来源后再试。").into());
        }
    }
    fn rescan(&mut self) {
        self.upgrades.cancel();
        let ticket = self.scan.begin();
        let Some(port) = self.port.clone() else {
            return;
        };
        self.scanning = true;
        self.rescanning = None;
        let (tx, requests) = mpsc::sync_channel(1);
        self.rescan_tx = Some(tx);
        let p = Preferences {
            folders: self.prefs.folders.clone(),
            folder_rules: self.prefs.folder_rules.clone(),
            source_options: if self.prefs.onboarded {
                self.prefs.source_options.clone()
            } else {
                Default::default()
            },
            manual_apps: self.prefs.manual_apps.clone(),
            primary_sources: self.prefs.primary_sources.clone(),
            shortcuts: self.prefs.shortcuts,
            ..Default::default()
        };
        let meta_cache =
            (!self.read_only && !self.prefs.private).then(|| self.root.join("app-meta-v1.cache"));
        let result = thread::Builder::new()
            .name("flowgo-discovery".into())
            .spawn(move || {
                flowgo_providers::monitor_sources_cached(
                    &p,
                    &ticket,
                    Some(requests),
                    meta_cache,
                    |batch| {
                        if port.tx.send(Message::Batch(ticket.clone(), batch)).is_err() {
                            return false;
                        }
                        port.wake.wake();
                        true
                    },
                );
            });
        if let Err(e) = result {
            self.scanning = false;
            self.source_start_failure("无法扫描应用目录", &e);
        }
    }
    fn source_start_failure(&mut self, key: &'static str, error: &io::Error) {
        self.settings.error = Some(self.failure(
            Module::Provider,
            Stage::Start,
            Code::SourceUnavailable,
            error,
            tr(key),
        ));
        if !self.catalog.targets().any(is_application) {
            self.app_search_unavailable = true;
            self.refresh_app_results();
        }
    }
    fn attach(&mut self, app: &mut AppControl<'_>) {
        // Queue the first page before tray registration and application scanning.
        if self.launcher.results.tiles > 0
            && let Ok(area) = WorkArea::at_cursor().or_else(|_| WorkArea::primary())
        {
            self.launcher.prefetch_home_icons(
                &self.prefs,
                self.appearance.colors(self.prefs.accent)[0],
                area.dpi as f32 / 96.,
            );
        }
        let (tx, rx) = mpsc::sync_channel(64);
        let port = Port {
            tx,
            wake: app.waker(),
        };
        self.port = Some(port.clone());
        let desktop = port.clone();
        self.mcp
            .on_desktop(move |req| desktop.send(Message::McpRequest(Box::new(req))));
        let review = port.clone();
        self.mcp.on_review(move || review.send(Message::McpReview));
        self.inbox = Some(rx);
        let key = Operation::begin().id();
        let events = port.clone();
        match Tray::create(
            key.clone(),
            !self.prefs.hide_tray_icon,
            flowgo_ui::language::tray_labels,
            move |e| events.send(Message::Event(e)),
        ) {
            Ok(tray) => {
                let info = format!("{} {key}", tray.endpoint);
                if atomic_write(&self.root.join("desktop.endpoint"), info.as_bytes()).is_err() {
                    self.settings.error = Some(tr("无法建立重复启动唤醒通道").into());
                }
                self.tray = Some(tray);
            }
            Err(e) => {
                self.settings.error = Some(self.failure(
                    Module::Desktop,
                    Stage::Register,
                    Code::TrayUnavailable,
                    &e,
                    tr("托盘不可用"),
                ))
            }
        }
        self.start_hotkeys(&port);
        if !self.settings.portable
            && !self.read_only
            && self.prefs.autostart
            && self.prefs.run_as_admin
            && windows::is_elevated()
        {
            let _ = windows::set_elevated_startup(true);
        }
        if !self.read_only {
            update::release::cleanup_staged(&self.root.join("updates"));
            self.rescan();
        }
        self.resume_silent_update();
        self.sync_silent_updater();
        self.sync_bookmarks(None);
        self.sync_clips();
        if !self.read_only && (self.prefs.files.enabled || flowgo_files::has_cache(&self.root)) {
            self.configure_index(self.prefs.index_paused);
        }
        self.restore_mcp();
        self.restore_tab_pairings();
        // Logon still registers the tray and hotkeys. Wait for user input to open any UI.
        if self.background {
            return;
        }
        if !self.prefs.onboarded {
            self.open_guide(app);
        } else if let Some(event) = self.initial.take() {
            self.event(app, event);
        } else if (!self.hotkey.active() && !self.hotkey.paused()) || !self.has_tray() {
            if !self.hotkey.active() {
                self.settings.page = PAGE_HOTKEYS;
            }
            self.open_settings(app);
        }
    }
    fn has_tray(&self) -> bool {
        self.tray.as_ref().is_some_and(|t| t.available)
    }
    fn present(&mut self, app: &mut AppControl<'_>, key: Window, options: Options) {
        self.activation = Some((key, Instant::now()));
        app.open_window(key, options.focused(false));
    }
    fn activate_visible(&mut self, ui: &mut Ui<'_>) {
        let Some((key, start)) = self.activation else {
            return;
        };
        if start.elapsed() >= std::time::Duration::from_millis(500) {
            self.activation = None;
        } else if key == ui.window() {
            // CPUI can draw the first frame before the native window is visible.
            // Only wait for visibility. Never retry a declined foreground request.
            if ui.window_focused() || handle(ui).is_some_and(windows::tasks::activate_own_window) {
                self.activation = None;
            } else {
                ui.request_repaint_after(std::time::Duration::from_millis(8));
            }
        }
    }
    fn open_guide(&mut self, app: &mut AppControl<'_>) {
        if !app.windows().contains(&guide_window()) {
            self.guide = Guide::new(&self.prefs);
            self.guide.portable = self.settings.portable;
        }
        self.present(
            app,
            guide_window(),
            self.window("flowGo · 首次引导", 720, 494)
                .decorations(false)
                .resizable(false)
                .transparent(true),
        );
    }
    pub fn open_mcp_settings(&mut self) {
        self.settings.open_mcp(flowgo_ui::settings::McpPage::Manage);
    }
    fn open_settings(&mut self, app: &mut AppControl<'_>) {
        if self.active && !self.launcher.pinned && self.prefs.hide_on_blur {
            self.hide(true);
            app.hide_window(Window::MAIN);
        }
        let mut options = self
            .window("flowGo 设置", 1000, 720)
            .min_size(780, 500)
            .decorations(false);
        if !app.windows().contains(&settings_window()) {
            options = self.settings_position.open(options, &self.root);
            self.settings.reset_app_editor();
            self.settings.clear_hotkey_ui();
            self.settings.draft = self.prefs.clone();
            self.settings.saved = false;
        }
        self.refresh_wallpaper();
        self.present(app, settings_window(), options);
    }
    fn show(&mut self, app: &mut AppControl<'_>, input: String, user_wake: bool) {
        self.runtime.begin_wake(self.prefs.private);
        // Capture the active external window's display before showing flowGo itself.
        self.wake_monitor = WorkArea::at_foreground().ok();
        self.clips.paste = if user_wake
            && !self.active
            && (self.prefs.clipboard.history || !self.prefs.plugins.snippets.is_empty())
            && !self.read_only
            && !self.prefs.private
        {
            windows::tasks::PasteTarget::remember(|path| self.prefs.clipboard.accepts_owner(path))
        } else {
            None
        };
        self.sessions.wake(self.prefs.private);
        self.launcher.close_picker();
        self.active = true;
        self.position = true;
        self.was_focused = false;
        self.launcher.batch = Default::default();
        self.launcher.preview = Default::default();
        self.launcher.resume(Instant::now());
        if !input.is_empty() || self.launcher.location.is_some() {
            self.launcher.notice = None;
            self.launcher.prefill(input);
        }
        self.refresh(false);
        if user_wake {
            self.suggest_clip();
        } else {
            self.clips.focus.cancel();
            self.launcher.clear_clip_suggestion();
        }
        self.activation = Some((Window::MAIN, Instant::now()));
        app.show_window(Window::MAIN);
    }
    fn hide(&mut self, restore: bool) {
        self.launcher_position
            .save(&self.root, self.read_only, self.prefs.private);
        if self.activation.is_some_and(|(key, _)| key == Window::MAIN) {
            self.activation = None;
        }
        self.sessions.reset_picker();
        self.file_ops.hide();
        self.plugins.cancel();
        self.clips.paste = None;
        self.clips.focus.cancel();
        self.launcher.clear_clip_suggestion();
        self.active = false;
        self.was_focused = false;
        let restore =
            restore && !self.prefs.private && self.launcher.parameter_input(&self.prefs).is_none();
        self.launcher.suspend(Instant::now(), restore);
    }
    fn event(&mut self, app: &mut AppControl<'_>, event: DesktopEvent) {
        if !matches!(
            event,
            DesktopEvent::Clipboard | DesktopEvent::VisualSettings | DesktopEvent::WorkArea
        ) {
            self.launcher.interrupt_quick();
        }
        match event {
            DesktopEvent::VisualSettings | DesktopEvent::WorkArea => {
                if self.sync_language() {
                    self.rebuild();
                }
                self.appearance.refresh();
                if event == DesktopEvent::VisualSettings
                    && (app.windows().contains(&settings_window())
                        || self.settings.wallpaper.is_some())
                {
                    self.refresh_wallpaper();
                }
                if event == DesktopEvent::WorkArea && self.active {
                    self.position = true;
                }
            }
            DesktopEvent::Quit => app.quit(),
            DesktopEvent::Clipboard => self.clip_changed(),
            DesktopEvent::Pause(paused) => self.set_hotkey_paused(paused, app),
            DesktopEvent::Settings => self.open_settings(app),
            _ if !self.prefs.onboarded => self.open_guide(app),
            DesktopEvent::Version => {
                self.settings.open_version();
                self.open_settings(app);
            }
            DesktopEvent::Toggle if self.active => {
                self.hide(true);
                app.hide_window(Window::MAIN);
            }
            DesktopEvent::Toggle | DesktopEvent::Wake => self.show(app, String::new(), true),
            DesktopEvent::Show(q) => self.show(app, q, false),
            DesktopEvent::Files(q) => self.show_file_query(app, q),
        }
    }
    fn restore_mcp(&mut self) {
        if self.read_only {
            return;
        }
        self.publish_mcp();
        match self.mcp.restore(&self.root) {
            Ok(config) => {
                self.settings.restore_mcp(config);
                if config.enabled {
                    self.start_mcp(config.http.then_some(config.port), config.stdio);
                }
            }
            Err(e) => {
                self.settings.error = Some(self.failure(
                    Module::Mcp,
                    Stage::Start,
                    Code::LoadFailed,
                    &e,
                    tr("无法读取 MCP 配置，已保留原文件并暂停服务。"),
                ));
            }
        }
    }

    fn start_mcp(&mut self, port: Option<u16>, stdio: bool) {
        if self.read_only || self.server.is_some() {
            return;
        }
        self.publish_mcp();
        match flowgo_mcp::Server::start(&self.mcp, port, stdio.then_some(self.root.as_path())) {
            Ok(service) => {
                let config = flowgo_mcp::ServiceSettings {
                    enabled: true,
                    port: service.port().unwrap_or(self.mcp.service_settings().port),
                    http: port.is_some(),
                    stdio,
                };
                if self.mcp.save_service(config).is_err() {
                    self.settings
                        .mcp_notice(tr("无法保存 MCP 配置，请检查本机数据目录。").into());
                    return;
                }
                self.server = Some(service);
                self.settings
                    .mcp_notice(tr("服务已启动，下次启动 flowGo 时将自动恢复。").into());
            }
            Err(e) => {
                let message = match e.kind() {
                    io::ErrorKind::AddrInUse => tr("端口已被占用，请更换端口"),
                    io::ErrorKind::PermissionDenied if e.raw_os_error() == Some(10013) => {
                        tr("系统拒绝绑定端口，请更换本机端口。")
                    }
                    io::ErrorKind::PermissionDenied if stdio => {
                        tr("管道被占用或拒绝访问，请关闭其他实例或改用 HTTP。")
                    }
                    _ => tr("无法启动本机服务，请检查端口与传输方式"),
                };
                let error = self.failure(
                    Module::Mcp,
                    Stage::Start,
                    Code::SourceUnavailable,
                    &e,
                    message,
                );
                self.settings.mcp_notice(error);
            }
        }
    }
    fn publish_mcp(&self) {
        let mut scope = self.prefs.files.clone();
        scope.history &= !self.prefs.private;
        self.mcp.publish(&scope, &self.files);
    }
    fn save_pause_state(&mut self, hotkeys: bool, index: bool) -> bool {
        if self.read_only {
            self.settings.error = Some(tr("当前处于只读安全模式，未更改配置。").into());
            self.settings.saved = false;
            return false;
        }
        let mut next = self.prefs.clone();
        next.hotkeys_paused = hotkeys;
        next.index_paused = index;
        if next != self.prefs {
            self.history_saver.cancel_and_wait();
            if let Err(e) = self.store.save(&next) {
                self.settings.error = Some(self.failure(
                    Module::Settings,
                    Stage::Commit,
                    Code::SaveFailed,
                    &e,
                    tr("保存失败，已保留原配置"),
                ));
                self.settings.saved = false;
                return false;
            }
            self.prefs = next;
            self.mcp_version = self.mcp_version.wrapping_add(1);
        }
        self.settings.draft.hotkeys_paused = hotkeys;
        self.settings.draft.index_paused = index;
        true
    }
    fn configure_index(&mut self, paused: bool) {
        self.index_error = None;
        self.reset_previews();
        let Some(port) = self.port.as_ref() else {
            return;
        };
        let wake = port.wake.clone();
        self.index_paused = paused && self.prefs.files.enabled;
        let mut scope = self.prefs.files.clone();
        scope.history &= !self.prefs.private;
        let start = (|| -> io::Result<()> {
            if self.index.is_none() {
                self.index = Some(Controller::start(self.root.clone(), move || wake.wake())?);
            }
            self.index
                .as_ref()
                .unwrap()
                .configure(scope, self.index_paused)
        })();
        if let Err(e) = start {
            self.files = FileView::default();
            self.index_error = Some(ServiceWarning {
                key: "无法启动本机文件索引",
                diagnostic: self.log_failure(Module::Index, Stage::Start, Code::IndexFallback, &e),
            });
        }
    }
    fn exclude_directories(&mut self, paths: Vec<PathBuf>) -> Result<(), String> {
        let mut next = self.prefs.clone();
        for path in paths {
            if next.files.excludes(&path)
                || !next.files.roots.iter().any(|r| {
                    flowgo_core::index::covered(&path, &r.path)
                        && !flowgo_core::index::covered(&r.path, &path)
                })
                || windows::directory_identity(&path).is_err()
            {
                return Err(tr("请选择已授权范围内尚未排除的本机子目录。").into());
            }
            next.files.excluded.push(path);
        }
        self.commit(next)
    }
    fn commit(&mut self, next: Preferences) -> Result<(), String> {
        self.commit_settings(next, false)
    }
    fn commit_settings(&mut self, mut next: Preferences, binding: bool) -> Result<(), String> {
        // A settings or onboarding draft can predate a tray action.
        next.hotkeys_paused = self.prefs.hotkeys_paused;
        next.index_paused = self.prefs.index_paused && next.files.enabled;
        if next.files.enabled && !self.prefs.files.enabled && !self.read_only {
            crate::refresh_index_drives(&self.root, &mut next);
        }
        self.prepare_grants(&mut next, binding)?;
        if self.read_only {
            return Err(tr("当前处于只读安全模式，未更改配置。").into());
        }
        if !next.hotkeys.valid(next.shortcut) {
            return Err(language::hotkey_conflict_switch_msg(
                &next.launcher_hotkey_label(),
            ));
        }
        let changed_slots: Vec<HotkeySlot> = HotkeySlot::ALL
            .into_iter()
            .filter(|&slot| {
                next.hotkey_chord(slot) != self.prefs.hotkey_chord(slot)
                    || next.hotkeys.override_enabled(slot)
                        != self.prefs.hotkeys.override_enabled(slot)
            })
            .collect();
        let stale_launcher = !changed_slots.contains(&HotkeySlot::Launcher)
            && self.hotkey.slot_status(HotkeySlot::Launcher) == HotkeyStatus::Unavailable;
        let needs_port = changed_slots
            .iter()
            .any(|&slot| next.hotkey_chord(slot).is_some());
        let hotkey_port = if needs_port {
            Some(
                self.port
                    .clone()
                    .ok_or(tr("快捷键不可用，请更换或使用托盘"))?,
            )
        } else {
            self.port.clone()
        };
        let needed_chords: Vec<_> = changed_slots
            .iter()
            .filter_map(|&slot| next.hotkey_chord(slot))
            .collect();
        let mut released = Vec::new();
        for &slot in &changed_slots {
            if let Some(old_chord) = self.prefs.hotkey_chord(slot)
                && needed_chords.contains(&old_chord)
                && self.hotkey.slot_status(slot).is_active()
            {
                let was_override = self.hotkey.slot_status(slot) == HotkeyStatus::ActiveOverride;
                self.hotkey.clear_slot(slot);
                released.push((slot, old_chord, was_override));
            }
        }
        let restore_released = |hotkey: &mut hotkey::Session, port: &Option<Port>| {
            if let Some(port) = port {
                for &(rel_slot, rel_chord, was_override) in &released {
                    if let Ok(restored) = hotkey::Binding::register_with_policy(
                        rel_chord,
                        was_override,
                        rel_slot,
                        hotkey.ignore_fullscreen(),
                        port.clone(),
                    ) {
                        hotkey.install_slot(rel_slot, restored);
                    }
                }
            }
        };
        let mut new_bindings = Vec::new();
        for &slot in &changed_slots {
            if let Some(chord) = next.hotkey_chord(slot) {
                let port = hotkey_port.as_ref().unwrap().clone();
                match hotkey::Binding::register_with_policy(
                    chord,
                    next.hotkeys.override_enabled(slot),
                    slot,
                    self.hotkey.ignore_fullscreen(),
                    port,
                ) {
                    Ok(b) => new_bindings.push((slot, b)),
                    Err(e) => {
                        drop(new_bindings);
                        restore_released(&mut self.hotkey, &hotkey_port);
                        self.log_failure(
                            Module::Desktop,
                            Stage::Register,
                            Code::HotkeyConflict,
                            &e,
                        );
                        self.settings.set_hotkey_conflict(Some(slot));
                        return Err(language::hotkey_conflict_switch_msg(&chord.label()));
                    }
                }
            }
        }
        if stale_launcher && let Some(port) = hotkey_port.as_ref() {
            let chord = next.launcher_hotkey();
            match hotkey::Binding::register_with_policy(
                chord,
                next.hotkeys.launcher_override,
                HotkeySlot::Launcher,
                self.hotkey.ignore_fullscreen(),
                port.clone(),
            ) {
                Ok(b) => new_bindings.push((HotkeySlot::Launcher, b)),
                Err(e) if next == self.prefs => {
                    self.log_failure(Module::Desktop, Stage::Register, Code::HotkeyConflict, &e);
                    self.settings
                        .set_hotkey_conflict(Some(HotkeySlot::Launcher));
                    return Err(language::hotkey_conflict_still_busy_msg(&chord.label()));
                }
                Err(_) => (),
            }
        }
        let commit_disk = (|| -> Result<(), String> {
            for folder in next
                .folders
                .iter()
                .filter(|path| !self.prefs.folders.contains(path))
            {
                if windows::directory_identity(folder).is_err()
                    || std::fs::read_dir(folder).is_err()
                {
                    return Err(tr("目录不可读，请选择可访问的本机文件夹。").into());
                }
            }
            let startup = next.autostart != self.prefs.autostart;
            let startup_mode = !self.settings.portable
                && next.autostart
                && next.run_as_admin != self.prefs.run_as_admin
                && (!next.run_as_admin || windows::is_elevated());
            if startup && self.settings.portable {
                return Err(tr("便携版不修改 Windows 开机启动设置。").into());
            }
            let changed_startup = (startup || startup_mode)
                && windows::set_startup_mode(
                    next.autostart,
                    next.run_as_admin && windows::is_elevated(),
                )
                .map_err(|e| {
                    self.failure(
                        Module::Settings,
                        Stage::Commit,
                        Code::SaveFailed,
                        &e,
                        if e.kind() == io::ErrorKind::AlreadyExists {
                            tr("开机启动项 flowGo 已存在，已保留原命令")
                        } else {
                            tr("无法修改开机启动")
                        },
                    )
                })?;
            self.history_saver.cancel_and_wait();
            if let Err(e) = self.store.save(&next) {
                if changed_startup
                    && windows::set_startup_mode(
                        self.prefs.autostart,
                        self.prefs.run_as_admin && windows::is_elevated(),
                    )
                    .is_err()
                {
                    return Err(tr("保存失败，开机启动回退失败，请核对系统设置").into());
                }
                return Err(self.failure(
                    Module::Settings,
                    Stage::Commit,
                    Code::SaveFailed,
                    &e,
                    tr("保存失败，已保留原配置"),
                ));
            }
            Ok(())
        })();
        if let Err(err) = commit_disk {
            drop(new_bindings);
            restore_released(&mut self.hotkey, &hotkey_port);
            return Err(err);
        }
        for &slot in &changed_slots {
            if next.hotkey_chord(slot).is_none() {
                self.hotkey.clear_slot(slot);
            }
        }
        for (slot, b) in new_bindings {
            self.hotkey.install_slot(slot, b);
        }
        if self.hotkey.active() {
            self.launcher.notice = None;
        }
        if !changed_slots.is_empty() || self.hotkey.active() {
            self.settings.set_hotkey_conflict(None);
        }
        let sources = !self.prefs.same_folder_scan(&next)
            || self.prefs.source_options != next.source_options
            || self.prefs.onboarded != next.onboarded
            || self.prefs.shortcuts != next.shortcuts
            || self.prefs.manual_apps != next.manual_apps
            || self.prefs.primary_sources != next.primary_sources;
        let groups_changed = self.prefs.environment_groups != next.environment_groups;
        let collection_changed = self.prefs.collection != next.collection;
        let rules = groups_changed
            || collection_changed
            || self.prefs.discovery != next.discovery
            || self.prefs.folder_rules != next.folder_rules
            || self.prefs.app_names != next.app_names
            || self.prefs.version_groups != next.version_groups
            || self.prefs.auto_versions != next.auto_versions
            || self.prefs.separate_versions != next.separate_versions
            || self.prefs.arguments != next.arguments
            || self.prefs.launch_profiles != next.launch_profiles
            || self.prefs.display_rules != next.display_rules
            || self.prefs.hidden_apps != next.hidden_apps
            || self.prefs.approved_apps != next.approved_apps;
        let index_changed = self.prefs.files != next.files
            || (next.files.enabled && next.private != self.prefs.private);
        let indexed_changed = self.prefs.indexed_apps != next.indexed_apps
            || self.prefs.discovery != next.discovery
            || self.prefs.onboarded != next.onboarded;
        let alias_changed = self.prefs.aliases != next.aliases
            || self.prefs.alias_defaults != next.alias_defaults
            || self.prefs.quick_aliases != next.quick_aliases
            || self.prefs.parameter_aliases != next.parameter_aliases;
        if alias_changed
            || collection_changed
            || groups_changed
            || self.prefs.launch_profiles != next.launch_profiles
            || self.prefs.favorites != next.favorites
        {
            self.launcher.close_menu();
        }
        if alias_changed
            && self.launcher.parameter_input(&self.prefs) != self.launcher.parameter_input(&next)
            || (next.private != self.prefs.private
                || next.search.windows != self.prefs.search.windows)
                && (next.private || !next.search.windows)
                && matches!(
                    route(&self.launcher.effective_query(), &self.prefs),
                    Route::Windows(_)
                )
        {
            self.launcher.prefill(String::new());
        }
        self.sessions.on_commit(&self.prefs, &next);
        if groups_changed || self.prefs.private != next.private {
            self.dismiss_picker();
        }
        let bookmarks_changed =
            self.prefs.bookmarks != next.bookmarks || self.prefs.private != next.private;
        if bookmarks_changed
            && matches!(
                route(&self.launcher.effective_query(), &next),
                Route::Bookmarks(_)
            )
        {
            self.launcher.prefill(String::new());
        }
        let clips_changed = self.prefs.clipboard != next.clipboard
            || self.prefs.private != next.private
            || self.prefs.onboarded != next.onboarded
            || self.prefs.modules.tools != next.modules.tools;
        if next.private {
            self.runtime.reset();
        }
        let language_changed = self.prefs.language != next.language;
        let mode_changed =
            self.prefs.private != next.private || self.prefs.onboarded != next.onboarded;
        let approvals_changed = self.prefs.approved_apps != next.approved_apps;
        if mode_changed {
            self.tabs = Default::default();
            if matches!(
                route(&self.launcher.effective_query(), &next),
                Route::Tabs(_)
            ) {
                self.launcher.prefill(String::new());
            }
        }
        if mode_changed || index_changed {
            self.file_ops.clear_text();
            for old in &self.prefs.files.roots {
                if (!next.files.enabled
                    || next.files.excluded != self.prefs.files.excluded
                    || !next.files.roots.contains(old))
                    && flowgo_files::text::cache::remove(&self.root, &old.identity).is_err()
                {
                    self.settings.error = Some(
                        if flowgo_ui::language::english() {
                            "Could not remove the local text cache."
                        } else {
                            "本机正文索引未能清除，请在诊断页重试。"
                        }
                        .into(),
                    );
                }
            }
        }
        if self.prefs != next {
            self.mcp_version = self.mcp_version.wrapping_add(1);
        }
        let tray_visibility_changed = self.prefs.hide_tray_icon != next.hide_tray_icon;
        let window_position_changed = self.prefs.window_position != next.window_position;
        self.prefs = next;
        self.hotkey
            .set_ignore_fullscreen(self.prefs.hotkeys.ignore_in_fullscreen);
        if window_position_changed && self.active {
            self.position = true;
        }
        if tray_visibility_changed && let Some(tray) = &self.tray {
            tray.set_visible(!self.prefs.hide_tray_icon);
        }
        if mode_changed {
            self.restore_tab_pairings();
        }
        self.plugins.configure(&self.prefs);
        if mode_changed || index_changed {
            self.file_ops.browser.tabs.clear();
            self.file_ops.browser.tab = 0;
        }
        if language_changed {
            self.sync_language();
            self.guide.draft.language = self.prefs.language;
        }
        if !self.launcher.category.available(&self.prefs.collection) {
            self.launcher.set_category(Default::default());
        }
        if clips_changed {
            self.sync_clips();
        }
        if bookmarks_changed {
            self.sync_bookmarks(None);
        }
        self.log.configure(self.prefs.errors, self.prefs.private);
        self.sync_silent_updater();
        self.settings.draft = self.prefs.clone();
        if index_changed {
            self.launcher.batch = Default::default();
            self.file_ops.browser.batch = Default::default();
            self.files = FileView::default();
            self.publish_mcp();
            self.configure_index(self.prefs.index_paused);
            self.reload_files(true);
        }
        if indexed_changed || index_changed {
            self.refresh_indexed_apps(true);
        }
        if sources {
            self.applications.clear();
            self.reports.clear();
            self.rebuild();
            self.rescan();
        } else if rules || language_changed || mode_changed {
            self.rebuild();
        } else {
            self.refresh(!alias_changed);
        }
        if !sources && (mode_changed || approvals_changed) {
            self.check_signatures();
        }
        Ok(())
    }
    fn check_display(&self, item: &Target, stamp: u64) -> Result<(), String> {
        if (item.id.starts_with("app:") || item.id.starts_with("appx:"))
            && !self.applications.iter().any(|app| {
                app.target.id == item.id
                    && app.target.destination == item.destination
                    && app.state_at(&self.prefs, stamp) == AppState::Included
            })
        {
            return Err(tr("应用状态已变化，请重新选择。").into());
        }
        Ok(())
    }
    fn profile_app(&self, profile: &LaunchProfile) -> Result<&Application, String> {
        let owner = self
            .applications
            .iter()
            .find(|a| profile.matches(a) && a.can_configure(&self.prefs))
            .ok_or(tr("配置的应用不可用，请重新核对。"))?;
        self.check_display(&owner.target, now())?;
        self.check_app_source(&owner.target)?;
        Ok(owner)
    }
    pub(super) fn dispatch_pending(
        &mut self,
        job: PendingLaunch,
        hint: &'static str,
    ) -> Result<(), String> {
        if let Some(port) = self.port.clone() {
            let spawned = thread::Builder::new()
                .name("flowgo-launch".into())
                .spawn(move || {
                    if let Err(e) = job.execute() {
                        port.send(Message::LaunchError(hint, e));
                    }
                });
            if let Err(e) = spawned {
                return Err(self.failure(
                    Module::Action,
                    Stage::Execute,
                    Code::LaunchFailed,
                    &e,
                    tr(hint),
                ));
            }
            Ok(())
        } else {
            job.execute().map_err(|e| {
                self.failure(
                    Module::Action,
                    Stage::Execute,
                    Code::LaunchFailed,
                    &e,
                    tr(hint),
                )
            })
        }
    }
    pub(super) fn dispatch_profile_launch(
        &mut self,
        id: String,
        temporary: bool,
        job: PreparedProfile,
    ) -> Result<(), String> {
        if let Some(port) = self.port.clone() {
            let spawned = thread::Builder::new()
                .name("flowgo-launch".into())
                .spawn(move || {
                    let result = job.execute();
                    port.send(Message::Launched {
                        id,
                        temporary,
                        result,
                    });
                });
            if let Err(e) = spawned {
                return Err(self.failure(
                    Module::Action,
                    Stage::Execute,
                    Code::LaunchFailed,
                    &e,
                    tr("操作失败，请检查目标与参数"),
                ));
            }
            Ok(())
        } else {
            let stamp = job.execute().map_err(|(hint, e)| {
                self.failure(
                    Module::Action,
                    Stage::Execute,
                    Code::LaunchFailed,
                    &e,
                    tr(hint),
                )
            })?;
            if !temporary
                && !self.prefs.private
                && let Some(process) = stamp
            {
                self.sessions.associate(process, id);
            }
            Ok(())
        }
    }
    fn profile_action(&self, profile: &LaunchProfile, action: Action) -> Result<Outcome, String> {
        let owner = self.profile_app(profile)?;
        flowgo_actions::perform_profile(owner, &self.prefs, profile, action).map_err(|(hint, e)| {
            self.failure(
                Module::Action,
                Stage::Execute,
                Code::LaunchFailed,
                &e,
                tr(hint),
            )
        })
    }
    fn prepare_profile_action(
        &self,
        profile: &LaunchProfile,
        action: Action,
    ) -> Result<Result<(PreparedProfile, String, bool), Prepared>, String> {
        let owner = self.profile_app(profile)?;
        let map_err = |(hint, e): (&'static str, io::Error)| {
            self.failure(
                Module::Action,
                Stage::Execute,
                Code::LaunchFailed,
                &e,
                tr(hint),
            )
        };
        if action == Action::Open {
            let prepared =
                flowgo_actions::prepare_profile(owner, &self.prefs, profile).map_err(map_err)?;
            return Ok(Ok((prepared, profile.application.clone(), false)));
        }
        let verified =
            flowgo_actions::verify_profile(owner, &self.prefs, profile).map_err(map_err)?;
        let mut program = owner.target.clone();
        program.id.clone_from(&verified.program_id);
        program.destination = Destination::Program(owner.program.clone());
        let prepared = flowgo_actions::prepare(&program, action, &[])
            .map_err(|e| map_err(("操作失败，请检查程序位置。", e)))?;
        Ok(Err(prepared))
    }
    fn action(
        &mut self,
        ui: &mut Ui<'_>,
        item: &Target,
        action: Action,
        manual: Option<(String, bool)>,
    ) -> Result<(), String> {
        if item.id.starts_with("temporary:path:") {
            if manual.is_some() {
                return Err(tr("目标已变化，请重新选择。").into());
            }
            return self.path_action(ui, item, action);
        }
        if action == Action::EditFavorite && manual.is_none() {
            if !item.persistent()
                || !self.prefs.favorite(&item.id)
                || self.catalog.get(&item.id) != Some(item)
            {
                return Err(tr("收藏已变化，请重新选择。").into());
            }
            self.manage_favorites(Some(item.id.clone()));
            return Ok(());
        }
        if item.destination.is_clip() {
            if manual.is_some() {
                return Err(tr("剪贴板记录不能作为启动参数执行。").into());
            }
            return self.clip_entry(ui, item, clipboard::OperationKind::Act(action));
        }
        if let Destination::Plugin(target) = &item.destination {
            if manual.is_some() || action != Action::Open {
                return Err(tr("插件结果不支持该操作。").into());
            }
            let target = target.clone();
            self.launcher.close_menu();
            return self.plugin_action(ui, item, &target);
        }
        if let Destination::SystemAction(id) = item.destination
            && action == Action::Open
        {
            if !self.active
                || !self.prefs.source_options.system
                || self.catalog.get(&item.id) != Some(item)
                || manual.is_some()
                || self.launcher.query.contains(" -- ")
            {
                return Err(tr("系统操作不可用，请重新选择。").into());
            }
            let owner = handle(ui).ok_or(tr("系统操作不可用，请重新选择。"))?;
            self.launcher.close_menu();
            match windows::system_actions::execute(id, owner.get(), flowgo_ui::language::english())
            {
                Ok(Some(value)) => ui.copy_text(value),
                Ok(None) => (),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(()),
                Err(e) => return Err(format!("{} · {e}", tr("系统操作失败"))),
            }
            self.finish_open(ui, item, true);
            return Ok(());
        }
        if item.destination == Destination::Bookmark {
            if manual.is_some() {
                return Err(tr("书签不支持启动参数。").into());
            }
            match self.prepare_bookmark_action(item, action)? {
                Prepared::Immediate(Outcome::Copy(value)) => {
                    ui.copy_text(value);
                    self.launcher.close_menu();
                    self.finish_open(ui, item, false);
                }
                Prepared::Immediate(_) => {
                    self.launcher.close_menu();
                    self.finish_open(ui, item, false);
                }
                Prepared::Launch(pending) => {
                    self.launcher.close_menu();
                    self.finish_open(ui, item, false);
                    self.dispatch_pending(pending, "无法处理书签，请检查默认浏览器。")?;
                }
            }
            return Ok(());
        }
        if item.destination == Destination::Tool {
            return if action == Action::Open
                && manual.is_none()
                && self.launcher.open_tool(item, &self.prefs)
            {
                Ok(())
            } else {
                Err(tr("本地工具已关闭或操作不可用。").into())
            };
        }
        if item.destination == Destination::Window {
            if manual.is_some() {
                return Err(tr("窗口不支持启动参数。").into());
            }
            if item.id.starts_with("temporary:tab:") {
                if !self.active
                    || self.prefs.private
                    || self.read_only
                    || action != Action::Open
                    || !matches!(
                        route(&self.launcher.effective_query(), &self.prefs),
                        Route::Tabs(_)
                    )
                {
                    return Err(tr("标签页连接已暂停").into());
                }
                self.tabs.select(item)?;
                self.launcher.close_menu();
                self.launcher.notice = Some(tr("正在切换标签页…").into());
                return Ok(());
            }
            self.switch_result(item, action)?;
            self.launcher.close_menu();
            self.finish_open(ui, item, false);
            return Ok(());
        }
        let use_dispatch = (action == Action::Open && item.configurable)
            || matches!(
                action,
                Action::Windows | Action::NewWindow | Action::Administrator
            );
        self.check_display(item, now())?;
        if !use_dispatch {
            self.check_app_source(item)?;
        }
        if item.id.starts_with("temporary:directory:") {
            files::verify_directory_target(&self.prefs, &self.launcher.effective_query(), item)?;
        }
        if item.id.starts_with("temporary:file:") {
            self.current_folder(true)?;
            let hit = self
                .file_ops
                .quick
                .as_ref()
                .and_then(|p| {
                    p.items
                        .iter()
                        .find(|h| Some(h.path.as_path()) == item.destination.path())
                })
                .ok_or(tr("当前文件结果已过期"))?;
            if !self.prefs.files.enabled
                || self.prefs.files.excludes(&hit.path)
                || !self
                    .prefs
                    .files
                    .roots
                    .iter()
                    .any(|r| r.identity == hit.root && hit.path.starts_with(&r.path))
            {
                return Err(tr("文件目录授权已变化，请重新选择。").into());
            }
            self.files
                .verify_hit(hit)
                .map_err(|_| tr("文件状态已改变，请更新索引"))?;
        }
        let mut p = self.prefs.clone();
        let profile = if is_profile(&item.id) {
            let v = p
                .launch_profiles
                .get(&item.id)
                .ok_or(tr("启动配置已移除。"))?;
            let owner = self.profile_app(v)?;
            if item.destination.path() != Some(owner.program.as_path()) {
                return Err(tr("启动目标已变化，请重新选择。").into());
            }
            Some(v)
        } else {
            None
        };
        let inferred = match self.launcher.parameter_input(&p) {
            Some(scope) if scope.target.is_some() => {
                let current = p
                    .parameter_target(&scope.alias.to_lowercase(), &self.applications)
                    .map_err(tr)?;
                if scope.target != Some(item.id.as_str())
                    || current != item.id
                    || !item.configurable
                {
                    return Err(tr("空格传参目标已变化，请重新选择。").into());
                }
                if action == Action::Administrator {
                    return Err(tr("空格传参仅支持普通权限启动。").into());
                }
                scope.arguments()
            }
            Some(_) => None,
            None if matches!(
                item.destination,
                Destination::Program(_) | Destination::Link(_)
            ) =>
            {
                self.launcher.query.split_once(" -- ").map(|(_, text)| text)
            }
            None => None,
        };
        let input = manual.or_else(|| inferred.map(|text| (text.to_owned(), false)));
        let temporary = input.is_some();
        let (args, save) = match input {
            Some((params, save)) => (
                arguments(&params).map_err(|_| tr("参数格式有误，请检查双引号"))?,
                save,
            ),
            None => (
                profile
                    .map(|v| &v.arguments)
                    .or_else(|| p.arguments.get(&item.id))
                    .cloned()
                    .unwrap_or_default(),
                false,
            ),
        };
        if save {
            if use_dispatch {
                self.check_app_source(item)?;
            }
            if profile.is_some() {
                return Err(tr("请在启动配置中保存参数。").into());
            }
            if args.is_empty() {
                p.arguments.remove(&item.id);
            } else {
                p.arguments.insert(item.id.clone(), args);
            }
            self.commit(p)?;
            self.launcher.close_menu();
            return Ok(());
        }
        if use_dispatch {
            match self.dispatch_program(
                item,
                action,
                args,
                temporary,
                task_windows::Input::Manual(&|| ui.clipboard_text()),
            )? {
                task_windows::DispatchOutcome::Picker => (),
                task_windows::DispatchOutcome::Activated => {
                    self.launcher.close_menu();
                    self.finish_open(ui, item, true);
                }
                task_windows::DispatchOutcome::Launch(prepared) => {
                    self.launcher.close_menu();
                    self.finish_open(ui, item, true);
                    self.run_prepared_program(prepared)?;
                }
            }
            return Ok(());
        }
        if let Some(profile) = profile {
            let mut transient = profile.clone();
            transient.arguments = args;
            match self.prepare_profile_action(&transient, action)? {
                Ok((prepared, id, temp)) => {
                    self.launcher.close_menu();
                    self.finish_open(ui, item, true);
                    self.dispatch_profile_launch(id, temp, prepared)?;
                }
                Err(Prepared::Immediate(outcome)) => {
                    self.launcher.close_menu();
                    match outcome {
                        Outcome::Settings => {
                            self.port
                                .as_ref()
                                .unwrap()
                                .send(Message::Event(DesktopEvent::Settings));
                        }
                        Outcome::Favorite => {
                            p.toggle_favorite(&item.id);
                            return self.commit(p);
                        }
                        Outcome::Opened | Outcome::Copy(_) => {
                            if let Outcome::Copy(value) = outcome {
                                ui.copy_text(value);
                            }
                        }
                    }
                    self.finish_open(ui, item, action == Action::Open);
                }
                Err(Prepared::Launch(pending)) => {
                    self.launcher.close_menu();
                    self.finish_open(ui, item, action == Action::Open);
                    self.dispatch_pending(pending, "操作失败，请检查程序位置。")?;
                }
            }
            return Ok(());
        }
        let prepared = flowgo_actions::prepare(item, action, &args).map_err(|e| {
            self.failure(
                Module::Action,
                Stage::Execute,
                Code::LaunchFailed,
                &e,
                tr("操作失败，请检查目标与参数"),
            )
        })?;
        self.launcher.close_menu();
        match prepared {
            Prepared::Immediate(outcome) => {
                match outcome {
                    Outcome::Settings => {
                        self.port
                            .as_ref()
                            .unwrap()
                            .send(Message::Event(DesktopEvent::Settings));
                    }
                    Outcome::Favorite => {
                        p.toggle_favorite(&item.id);
                        return self.commit(p);
                    }
                    Outcome::Opened | Outcome::Copy(_) => {
                        if let Outcome::Copy(value) = outcome {
                            ui.copy_text(value);
                        }
                    }
                }
                self.finish_open(ui, item, action == Action::Open);
            }
            Prepared::Launch(pending) => {
                self.finish_open(ui, item, action == Action::Open);
                self.dispatch_pending(pending, "操作失败，请检查目标与参数")?;
            }
        }
        Ok(())
    }
    fn finish_open(&mut self, ui: &mut Ui<'_>, item: &Target, record: bool) {
        if !self.launcher.pinned {
            self.hide(false);
            ui.hide_window();
        }
        if record && item.persistent() && !self.prefs.private && !self.read_only {
            if self.port.is_some() {
                self.prefs.record_success(&item.id, now());
                self.settings.draft.history.clone_from(&self.prefs.history);
                self.history_saver.schedule(&self.root, self.prefs.clone());
            } else {
                let mut p = self.prefs.clone();
                p.record_success(&item.id, now());
                if let Err(e) = self.commit(p) {
                    self.launcher.notice = Some(e);
                }
            }
        }
    }
    fn launcher(&mut self, ui: &mut Ui<'_>) {
        if !self.active {
            return;
        }
        self.runtime.end_wake();
        if !ui.window_focused() && self.was_focused {
            self.clips.paste = None;
        }
        if ui.window_focused() {
            self.was_focused = true;
        } else if self.was_focused
            && self.prefs.hide_on_blur
            && !self.launcher.pinned
            && !self.tray.as_ref().is_some_and(Tray::menu_open)
            && self.launcher.batch.plan.is_none()
            && !self.launcher.tool_dialog()
            && !self.launcher.composing()
        {
            self.hide(true);
            ui.hide_window();
            return;
        }
        let mut changed = false;
        let keyboard = handle(ui)
            .filter(|_| {
                ui.window_focused() && !self.read_only && !self.prefs.quick_aliases.is_empty()
            })
            .map(windows::keyboard_frame)
            .unwrap_or_default();
        let category = self.launcher.category.clone();
        let event =
            self.launcher
                .show_with_apps(ui, &self.prefs, keyboard, &self.applications, |q| {
                    changed = true;
                    let start = Instant::now();
                    let results = view(
                        &self.catalog,
                        q,
                        &self.prefs,
                        (self.source_warning.as_ref(), self.app_search_unavailable),
                        (&self.clips, &self.tabs, &self.plugins),
                        self.read_only,
                        &category,
                    );
                    if !q.is_empty() && !self.prefs.private {
                        self.runtime.search(start.elapsed(), results.items.len());
                    }
                    results
                });
        if changed {
            self.clips.focus.cancel();
            self.launcher.clear_clip_suggestion();
            self.file_ops.previous = None;
            self.query_files(true);
            let input = self.launcher.effective_query().into_owned();
            if !self.read_only {
                self.plugins.start(&input, &self.prefs, self.port.as_ref());
            }
        }
        if let Some(text) = self.pending_copy.take() {
            ui.copy_text(text);
        }
        match event {
            Some(Intent::ManageFavorites) => self.manage_favorites(None),
            Some(Intent::Category(filter)) if filter.available(&self.prefs.collection) => {
                self.launcher.set_category(filter);
                self.refresh(false);
            }
            Some(Intent::Category(_)) => self.launcher.notice = Some(tr("分类已被移除。").into()),
            Some(Intent::MoveFavorite(id, to)) => {
                if let Err(e) = self.move_favorite(&id, &to) {
                    self.launcher.notice = Some(e);
                }
            }
            Some(Intent::AssignFavorite(id, group)) => {
                if let Err(e) = self.assign_favorite(&id, &group) {
                    self.launcher.notice = Some(e);
                }
            }
            Some(Intent::Clip(action)) => {
                if let Err(e) = self.clip_intent(ui, action) {
                    self.launcher.notice = Some(e);
                }
            }
            Some(Intent::Tool(i)) => {
                if let Some(item) = self.launcher.results.items.get(i).cloned() {
                    self.launcher.open_tool(&item, &self.prefs);
                }
            }
            Some(Intent::SaveCode(path, bytes)) => {
                let ok = self.prefs.modules.tools && save_code(&path, &bytes).is_ok();
                self.launcher.tool_exported(ok);
            }
            Some(Intent::Navigate(nav)) => {
                if let Err(message) = self.navigate(true, nav) {
                    self.launcher.notice = Some(message);
                }
                ui.request_repaint();
            }
            Some(Intent::Batch(op)) => {
                if let Err(e) = self.start_batch(true, op) {
                    self.launcher.notice = Some(e);
                }
            }
            Some(Intent::Files) => {
                self.open_files(ui);
                return;
            }
            Some(Intent::FileSettings) => self.index_settings(),
            Some(Intent::Hide) => {
                self.hide(false);
                ui.hide_window();
                return;
            }
            Some(Intent::Settings) => self
                .port
                .as_ref()
                .unwrap()
                .send(Message::Event(DesktopEvent::Settings)),
            Some(Intent::TrayMenu) => {
                if let Some(tray) = &self.tray {
                    tray.show_menu();
                }
            }
            Some(Intent::Pin) => self.launcher.pinned = !self.launcher.pinned,
            Some(Intent::Quick(request)) => {
                if let Err(error) = self.quick_launch(ui, &request) {
                    self.launcher.notice = Some(error);
                }
            }
            Some(Intent::Window(action)) => {
                if let Err(e) = self.window_action(ui, action) {
                    self.was_focused = false;
                    self.launcher.notice = Some(e);
                }
            }
            Some(Intent::Act(action, i)) => {
                if let Some(item) = self.launcher.results.items.get(i).cloned()
                    && let Err(e) = self.action(ui, &item, action, None)
                {
                    self.was_focused = false;
                    self.launcher.notice = Some(e);
                }
            }
            Some(Intent::LaunchProfile(id)) => {
                if let Some(item) = self.catalog.get(&id).cloned() {
                    if let Err(e) = self.action(ui, &item, Action::Open, None) {
                        self.was_focused = false;
                        self.launcher.notice = Some(e);
                    }
                } else {
                    self.launcher.close_menu();
                    self.launcher.notice = Some(tr("该启动配置已不可用，请重新选择。").into());
                }
            }
            Some(Intent::ManageProfiles(i, args)) => {
                if let Some(item) = self
                    .launcher
                    .results
                    .items
                    .get(i)
                    .filter(|t| t.configurable)
                {
                    self.port
                        .as_ref()
                        .unwrap()
                        .send(Message::ManageProfiles(item.id.clone(), args));
                    self.launcher.close_menu();
                }
            }
            Some(Intent::Run(i, args, save)) => {
                if let Some(item) = self.launcher.results.items.get(i).cloned()
                    && let Err(e) = self.action(ui, &item, Action::Open, Some((args, save)))
                {
                    self.was_focused = false;
                    self.launcher.notice = Some(e);
                }
            }
            None => (),
        }
        self.advance_batch(ui, true);
        self.sync_preview(ui, true);
        self.place(ui);
    }
    fn resolve_target_area(&self) -> Option<WorkArea> {
        use flowgo_core::WindowMonitor;
        match self.prefs.window_position.monitor {
            WindowMonitor::Cursor | WindowMonitor::RememberLast => {
                WorkArea::at_cursor().or_else(|_| WorkArea::primary()).ok()
            }
            WindowMonitor::Focused => self
                .wake_monitor
                .or_else(|| WorkArea::at_cursor().ok())
                .or_else(|| WorkArea::primary().ok()),
            WindowMonitor::Primary => WorkArea::primary().or_else(|_| WorkArea::at_cursor()).ok(),
            WindowMonitor::Custom => WorkArea::by_device(&self.prefs.window_position.custom_monitor)
                .or_else(|| WorkArea::primary().ok())
                .or_else(|| WorkArea::at_cursor().ok()),
        }
    }
    fn place(&mut self, ui: &mut Ui<'_>) {
        use flowgo_core::WindowMonitor;
        let mut position = std::mem::take(&mut self.position);
        if self.launcher.tools_open() {
            self.place_tools(ui, position);
            return;
        }
        let left_tools = self.tool_window.leave();
        let pos_cfg = &self.prefs.window_position;
        if let Some(id) = handle(ui) {
            if self.pin_applied != self.launcher.pinned
                && windows::set_pinned(id, self.launcher.pinned).is_ok()
            {
                self.pin_applied = self.launcher.pinned;
            }
            if !position
                && !left_tools
                && let Ok((x, y, _, _)) = windows::window_bounds(id)
            {
                self.launcher_position
                    .observe_drag((x, y), WorkArea::at_point(x, y).is_some());
            }
            if position {
                if pos_cfg.monitor == WindowMonitor::RememberLast
                    && let Some((sx, sy)) = self.launcher_position.saved()
                    && let Some(area) = WorkArea::at_point(sx, sy)
                {
                    let logical = self
                        .launcher
                        .width(&self.prefs, area.width as f32 * 96. / area.dpi as f32);
                    let logical_h = self.launcher.height_for(&self.prefs, logical);
                    let px = |v: i32| {
                        ((i64::from(v) * i64::from(area.dpi) + 48) / 96).clamp(1, i32::MAX as i64)
                            as i32
                    };
                    let w = px(logical).min(area.width);
                    let h = px(logical_h).min(area.height);
                    let x = sx.clamp(area.left, (area.left + area.width - w).max(area.left));
                    let y = sy.clamp(area.top, (area.top + area.height - h).max(area.top));
                    if windows::place_window(id, x, y, w, h).is_ok() {
                        self.launcher_position.set_placed((x, y));
                        return;
                    }
                }
                if let Some(area) = self.resolve_target_area() {
                    let logical = self
                        .launcher
                        .width(&self.prefs, area.width as f32 * 96. / area.dpi as f32);
                    if let Some(p) = flowgo_ui::fit_launcher_anchored(
                        area,
                        self.prefs.layout.width,
                        logical,
                        self.launcher.height_for(&self.prefs, logical),
                        pos_cfg.anchor,
                        pos_cfg.custom_x,
                        pos_cfg.custom_y,
                    ) && windows::place_window(id, p.x, p.y, p.width, p.height).is_ok()
                    {
                        self.launcher_position.set_placed((p.x, p.y));
                        return;
                    }
                }
            }
        }
        // The tool window has bounds of its own. Go back to the usual anchor,
        // on the display it was on.
        position |= left_tools;
        // A disconnected desktop can deny GetCursorPos. CPUI exposes this
        // window's work area in logical coordinates. Never scale the origin again.
        let (current_w, current_h) = ui.window_size();
        let (width, height) = if let Some(monitor) = ui.window_monitor() {
            let work = monitor.work_area;
            let area = WorkArea {
                left: 0,
                top: 0,
                width: work.w.floor() as i32,
                height: work.h.floor() as i32,
                dpi: 96,
            };
            let logical = self.launcher.width(&self.prefs, work.w);
            let Some(p) = flowgo_ui::fit_launcher_anchored(
                area,
                self.prefs.layout.width,
                logical,
                self.launcher.height_for(&self.prefs, logical),
                pos_cfg.anchor,
                pos_cfg.custom_x,
                pos_cfg.custom_y,
            ) else {
                return;
            };
            let (w, h) = (p.width as f32, p.height as f32);
            let anchor = (work.x + p.x as f32, work.y + p.y as f32);
            let current = ui.window_position();
            let (x, y) = current.unwrap_or(anchor);
            let outside = x < work.x - 1.
                || y < work.y - 1.
                || x + w > work.x + work.w + 1.
                || y + h > work.y + work.h + 1.;
            if position || (current_w - w).abs() >= 1. || outside {
                let preserve_x = pos_cfg.monitor == WindowMonitor::RememberLast
                    || (current_w - w).abs() < 1.;
                let next = if position {
                    anchor
                } else {
                    (
                        if preserve_x {
                            x.clamp(work.x, work.x + (work.w - w).max(0.))
                        } else {
                            anchor.0
                        },
                        y.clamp(work.y, work.y + (work.h - h).max(0.)),
                    )
                };
                if current.is_none() || (x - next.0).abs() >= 1. || (y - next.1).abs() >= 1. {
                    ui.set_window_position(next.0, next.1);
                }
            }
            (w, h)
        } else {
            (
                self.prefs.layout.width as f32,
                self.launcher.height(&self.prefs) as f32,
            )
        };

        if (current_w - width).abs() >= 1. || (current_h - height).abs() >= 1. {
            ui.set_window_size(width, height);
        }
        if let Some(id) = handle(ui)
            && let Ok((x, y, _, _)) = windows::window_bounds(id)
        {
            self.launcher_position.set_placed((x, y));
        }
    }
    fn measure_app(&mut self, id: &str) {
        let Some(app) = self.applications.iter().find(|a| a.target.id == id) else {
            self.settings.error = Some(tr("程序已移除，请刷新来源。").into());
            return;
        };
        let Some(ticket) = self.settings.begin_measurement(app) else {
            return;
        };
        if let Err(msg) = self.check_app_source(&app.target) {
            self.settings.finish_measurement(&ticket, Err(msg));
            return;
        }
        self.settings.error = None;
        let Some(port) = self.port.clone() else {
            self.settings
                .finish_measurement(&ticket, Err(tr("后台任务不可用。").into()));
            return;
        };
        let app = app.clone();
        let active = ticket.clone();
        let result = thread::Builder::new()
            .name("flowgo-app-usage".into())
            .spawn(move || {
                let result = flowgo_providers::measure_application(&app, &active);
                if active.current() && port.tx.send(Message::Usage(active, result)).is_ok() {
                    port.wake.wake();
                }
            });
        if let Err(error) = result {
            let message = self.failure(
                Module::Provider,
                Stage::Start,
                Code::SourceUnavailable,
                &error,
                tr("无法启动目录统计"),
            );
            self.settings.finish_measurement(&ticket, Err(message));
        }
    }
    fn choose_primary(&mut self, id: &str, source: Option<&Source>) -> Result<(), String> {
        let mut next = self.prefs.clone();
        if let Some(source) = source {
            let app = self
                .applications
                .iter()
                .find(|a| a.target.id == id)
                .filter(|a| a.accepts_source(source, &next))
                .ok_or(tr("入口已失效或启动参数不兼容，请核对来源。"))?;
            let mut target = app.target.clone();
            target.destination = source.entry().ok_or(tr("此入口不能设为主要来源。"))?;
            flowgo_providers::verify(&target)
                .map_err(|_| tr("文件身份或快捷方式已改变，未更改主要来源。"))?;
            let key = source
                .preference_key()
                .ok_or(tr("临时来源不能设为主要来源。"))?;
            next.primary_sources.insert(id.into(), key);
        } else {
            next.primary_sources.remove(id);
        }
        self.commit(next)
    }
    fn add_single(&mut self, id: &str, path: &std::path::Path) -> Result<(), String> {
        let app = flowgo_providers::inspect_program(path)
            .map_err(|_| tr("无法核对程序，请重新选择。"))?;
        if app.target.id != id
            || app.program != path
            || flowgo_providers::verify(&app.target).is_err()
        {
            return Err(tr("文件已变化，请重新核对程序。").into());
        }
        if let Some(problem) = self.prefs.manual_conflict(&app) {
            return Err(tr(problem).into());
        }
        let mut next = self.prefs.clone();
        next.manual_apps.insert(id.into(), app.program);
        self.commit(next)
    }

    fn rebind(
        &mut self,
        old: &str,
        id: &str,
        manual: Option<PathBuf>,
        text: &str,
    ) -> Result<(), String> {
        let prior = self
            .applications
            .iter()
            .find(|a| a.target.id == old && a.state(&self.prefs) == AppState::Broken)
            .ok_or(tr("应用状态已改变，请刷新后重试"))?;
        let candidate = if let Some(path) = &manual {
            flowgo_providers::inspect_program(path).map_err(|_| tr("无法核实该文件"))?
        } else {
            self.applications
                .iter()
                .find(|a| a.target.id == id)
                .cloned()
                .ok_or(tr("该候选已失效"))?
        };
        if candidate.target.id != id || flowgo_providers::verify(&candidate.target).is_err() {
            return Err(tr("目标已经改变，请重新定位。").into());
        }
        let mut next = self.prefs.clone();
        if let Some(conflict) = next.rebind_conflict(old, id) {
            return Err(flowgo_ui::language::binding_conflict(tr(conflict)));
        }
        let params = arguments(text).map_err(|_| tr("请检查启动参数"))?;
        if params.is_empty() {
            next.arguments.remove(old);
        } else {
            if !matches!(
                candidate.target.destination,
                flowgo_core::Destination::Program(_)
            ) {
                return Err(tr("快捷方式已包含自己的参数，请清除旧参数。").into());
            }
            next.arguments.insert(old.into(), params);
        }
        if !next.rebind(prior, &candidate) {
            return Err(tr("文件身份不一致，或新目标已有独立启动参数。原绑定未改变。").into());
        }
        if let Some(path) = manual {
            next.manual_apps.insert(id.into(), path);
        }
        let refresh = self.prefs.manual_apps == next.manual_apps;
        self.commit(next)?;
        if refresh {
            self.rescan();
        }
        Ok(())
    }
    fn settings(&mut self, ui: &mut Ui<'_>) {
        self.sample_status(ui);
        let (failed, dropped) = self.log.status();
        let index_error = self.index_error.as_ref().map(ServiceWarning::message);
        // Only the plugins page reads these; skip the work elsewhere.
        let plugin_infos = if self.settings.page == 9 {
            self.plugins.infos(&self.settings.draft)
        } else {
            vec![]
        };
        let monitor_items: Vec<(String, String)> = if self.settings.page == 0 {
            windows::monitors()
                .into_iter()
                .enumerate()
                .map(|(i, m)| {
                    (
                        m.device_name,
                        flowgo_ui::language::monitor_label(i + 1, m.primary, m.width, m.height),
                    )
                })
                .collect()
        } else {
            vec![]
        };
        let status = Status {
            bookmarks: &self.bookmarks.states,
            clipboard: self.clips.status(self.launcher.has_clip_suggestion()),
            mcp: &self.mcp,
            server: self.server.as_ref(),
            index_error: index_error.as_deref(),
            files: &self.files,
            paused: self.index_paused,
            count: self.catalog.len(),
            detail: self.log.remaining(),
            log_failed: failed,
            dropped,
            hotkey: self.hotkey.status(),
            hotkey_slots: self.hotkey.all_statuses(),
            elevated: windows::is_elevated(),
            read_only: self.read_only,
            damaged: self.damaged,
            level: self.log.detail_level(),
            programs: &self.programs,
            favorite_target: &|id| self.catalog.get(id),
            applications: &self.applications,
            reports: &self.reports,
            indexed_busy: self.indexed.busy,
            plugins: &plugin_infos,
            plugin_problems: &self.plugins.problems,
            monitors: &monitor_items,
            scanning: self.scanning || self.rescanning.is_some(),
            rescanning: self.rescanning.as_ref(),
        };
        let version_open = self.settings.version_open();
        let preview = self.settings.appearance_preview();
        let event = self.settings.show(ui, status);
        if self.settings.appearance_preview() != preview {
            self.apply_appearance(ui);
            self.activate_visible(ui);
            ui.request_repaint();
            if self.active
                && let Some(port) = &self.port
            {
                port.wake.wake();
            }
        }
        if version_open && !self.settings.version_open() {
            self.leave_display();
            self.leave_update();
        }
        match event {
            Some(SettingEvent::TabPairing) => {
                if let Some(port) = &self.port {
                    port.send(Message::TabPairing);
                }
            }
            Some(SettingEvent::PluginInstall(dir)) => {
                let result = self.install_plugin(ui, &dir);
                self.settings.saved = result.is_ok();
                self.settings.error = result.err();
            }
            Some(SettingEvent::PluginUninstall(id)) => {
                let result = self.uninstall_plugin(ui, &id);
                self.settings.error = result.err();
            }
            Some(SettingEvent::PluginReload) => {
                self.plugins.reload();
                self.settings.error = None;
            }
            Some(SettingEvent::Update(action)) => self.request_update(action),
            Some(SettingEvent::Display(action)) => self.request_display(action),
            Some(SettingEvent::ReplaceFavorite(old, id, title)) => {
                let result = self.replace_favorite(&old, &id, &title);
                if result.is_ok() {
                    self.settings.replaced_favorite();
                }
                self.settings.saved = result.is_ok();
                self.settings.error = result.err();
            }
            Some(SettingEvent::Clipboard(event)) => {
                let result = self.edit_clips(event);
                self.settings.error = result.err();
            }
            Some(SettingEvent::Bookmark(op)) => {
                let authorized = matches!(op, flowgo_ui::settings::BookmarkEvent::Authorize(..));
                let result = self.change_bookmarks(op);
                self.settings.saved = result.is_ok();
                self.settings.error = result.err();
                if authorized && self.settings.saved {
                    self.settings.clear_bookmark_form();
                }
            }
            Some(SettingEvent::McpStart { port, stdio }) => self.start_mcp(port, stdio),
            Some(SettingEvent::McpStop) => {
                self.server = None;
                let mut config = self.mcp.service_settings();
                config.enabled = false;
                let notice = if self.mcp.save_service(config).is_ok() {
                    tr("服务已停止，授权已保留。")
                } else {
                    tr("服务已停止，但未保存开关状态。下次启动可能恢复服务。")
                };
                self.settings.mcp_notice(notice.into());
            }
            Some(SettingEvent::IndexExclude(paths)) => {
                self.settings.error = self.exclude_directories(paths).err();
                self.settings.saved = self.settings.error.is_none();
            }
            Some(SettingEvent::IndexRun(paused)) => {
                if self.save_pause_state(
                    self.prefs.hotkeys_paused,
                    paused && self.prefs.files.enabled,
                ) {
                    self.configure_index(paused);
                    self.refresh_indexed_apps(true);
                }
            }
            Some(SettingEvent::InspectSingle(path)) => {
                self.settings.inspected_single(
                    flowgo_providers::inspect_program(&path)
                        .map_err(|_| tr("请选择本机固定磁盘上可访问的 EXE 文件。").into()),
                );
            }
            Some(SettingEvent::AddSingle { id, path }) => {
                let result = self.add_single(&id, &path);
                self.settings.finish_single_app(result);
            }
            Some(SettingEvent::LocateApp(path)) => {
                self.settings.located(
                    flowgo_providers::inspect_program(&path)
                        .map_err(|_| tr("请选择可访问的本机程序文件。").into()),
                );
            }
            Some(SettingEvent::Rebind {
                old,
                candidate,
                manual,
                arguments,
            }) => {
                let result = self.rebind(&old, &candidate, manual, &arguments);
                self.settings.finish_repair(result);
            }
            Some(
                SettingEvent::CancelRepair
                | SettingEvent::CancelLaunch
                | SettingEvent::CancelVersions
                | SettingEvent::CancelDisplayRules,
            ) => (),
            Some(SettingEvent::MeasureApp(id)) => self.measure_app(&id),
            Some(SettingEvent::OpenWindowsApps) => {
                self.settings.error =
                    windows::shell_open(std::ffi::OsStr::new("ms-settings:appsfeatures"))
                        .err()
                        .map(|e| {
                            self.failure(
                                Module::Action,
                                Stage::Execute,
                                Code::LaunchFailed,
                                &e,
                                tr("无法打开 Windows 已安装应用设置"),
                            )
                        });
            }
            Some(SettingEvent::RescanSource(key)) => self.rescan_source(key),
            Some(SettingEvent::Rescan) => {
                self.settings.error = None;
                self.rescan();
                self.refresh_indexed_apps(false);
            }
            Some(SettingEvent::PrimarySource { id, source }) => {
                self.settings.error = self.choose_primary(&id, source.as_ref()).err();
                self.settings.saved = self.settings.error.is_none();
            }
            Some(SettingEvent::Approve(id)) => {
                let valid = self.applications.iter().any(|app| {
                    app.target.id == id
                        && !self.prefs.hidden_apps.contains(&id)
                        && !matches!(
                            app.state(&self.prefs),
                            AppState::Broken | AppState::FileOnly
                        )
                        && self.check_app_source(&app.target).is_ok()
                        && flowgo_providers::verify(&app.target).is_ok()
                });
                if valid {
                    let mut next = self.prefs.clone();
                    next.approved_apps.insert(id);
                    self.settings.error = self.commit(next).err();
                    self.settings.saved = self.settings.error.is_none();
                } else {
                    self.settings.error = Some(tr("应用已改变，请刷新后重新核对。").into());
                    self.rescan();
                }
            }
            Some(SettingEvent::SaveBindings) => {
                let result = self
                    .settings
                    .binding_candidate(&self.prefs, &self.applications, &self.programs)
                    .and_then(|next| self.commit_settings(next, true));
                self.settings.finish_bindings(result);
            }
            Some(SettingEvent::TestLaunch) => {
                let result = self
                    .settings
                    .launch_draft()
                    .and_then(|v| {
                        let owner = self.profile_app(&v)?;
                        let transient = self.process_profile(
                            owner,
                            &v,
                            arguments::Inputs {
                                query: "",
                                selection: None,
                                clipboard: &|| ui.clipboard_text(),
                            },
                        )?;
                        self.profile_action(&transient, Action::Open)
                    })
                    .map(|_| None);
                self.settings.finish_launch(result, &self.applications);
            }
            Some(
                action
                @ (SettingEvent::SaveEnvironmentGroup | SettingEvent::DeleteEnvironmentGroup),
            ) => {
                let delete = action == SettingEvent::DeleteEnvironmentGroup;
                let result =
                    self.settings
                        .group_candidate(&self.prefs, delete)
                        .and_then(|(next, id)| {
                            self.commit(next)?;
                            Ok(id)
                        });
                self.settings.finish_group(result, delete);
            }
            Some(SettingEvent::SaveLaunch) => {
                let result = self
                    .settings
                    .launch_candidate(&self.prefs)
                    .and_then(|(next, id)| {
                        let v = &next.launch_profiles[&id];
                        let owner = self.profile_app(v)?;
                        flowgo_actions::verify_profile(owner, &next, v)
                            .map_err(|(hint, _)| tr(hint))?;
                        self.commit(next)?;
                        Ok(Some(id))
                    });
                self.settings.finish_launch(result, &self.applications);
            }
            Some(SettingEvent::DeleteLaunch) => {
                let result = self
                    .settings
                    .delete_candidate(&self.prefs)
                    .and_then(|(next, id)| {
                        self.commit(next)?;
                        Ok(Some(id))
                    });
                self.settings.finish_launch(result, &self.applications);
            }
            Some(SettingEvent::SaveDisplayRules) => {
                let result = self
                    .settings
                    .display_rules_candidate()
                    .and_then(|p| self.commit(p));
                self.settings.finish_display_rules(result);
            }
            Some(SettingEvent::SaveVersions) => {
                let result = self
                    .settings
                    .version_candidate(&self.applications)
                    .and_then(|p| self.commit(p));
                self.settings.finish_versions(result);
            }
            Some(SettingEvent::SaveFolder) => {
                let result = self
                    .settings
                    .folder_candidate()
                    .and_then(|p| self.commit(p));
                self.settings.finish_folder(result);
            }
            Some(SettingEvent::SaveAppearance { baseline, values }) => {
                let error = flowgo_ui::settings::AppearancePatch::merge_diff(
                    &self.prefs,
                    baseline,
                    values,
                )
                .and_then(|next| self.commit(next))
                .err();
                self.settings.finish_appearance(error);
                self.apply_appearance(ui);
                self.activate_visible(ui);
                ui.request_repaint();
                if self.active
                    && let Some(port) = &self.port
                {
                    port.wake.wake();
                }
            }
            Some(SettingEvent::Save) => match self.commit(self.settings.draft.clone()) {
                Ok(()) => {
                    self.settings.saved = true;
                    self.settings.error = None;
                    self.apply_appearance(ui);
                    self.activate_visible(ui);
                }
                Err(e) => {
                    // Keep the General/Hotkeys draft for Retry. Windows follow only committed preferences.
                    if matches!(self.settings.page, 2 | 3 | 5 | 9) {
                        self.settings.draft = self.prefs.clone();
                    }
                    self.settings.error = Some(e);
                    self.settings.saved = false;
                }
            },
            Some(SettingEvent::RetryHotkey(slot)) => self.retry_hotkey(slot),
            Some(SettingEvent::OverrideHotkey(slot)) => self.override_hotkey(slot),
            Some(SettingEvent::DisableOverride(slot)) => self.disable_hotkey_override(slot),
            Some(SettingEvent::RevertHotkey(slot)) => self.revert_hotkey(slot),
            Some(SettingEvent::TogglePauseHotkeys) => {
                if let Some(port) = &self.port {
                    port.send(Message::Event(DesktopEvent::Pause(!self.hotkey.paused())));
                }
            }
            Some(SettingEvent::Guide) => {
                self.guide = Guide::new(&self.prefs);
                self.guide.portable = self.settings.portable;
                self.activation = Some((guide_window(), Instant::now()));
                ui.open_window(
                    guide_window(),
                    self.window("flowGo · 首次引导", 720, 494)
                        .focused(false)
                        .decorations(false)
                        .resizable(false)
                        .transparent(true),
                );
            }
            Some(SettingEvent::Detail(level)) => self.log.detail(level),
            Some(SettingEvent::ReadOnly(locked)) if !self.damaged => {
                self.read_only = locked;
                if locked {
                    self.tabs = Default::default();
                }
                self.sync_index_lock(locked);
                self.sync_bookmarks(None);
                self.sync_clips();
                if locked
                    && matches!(
                        route(&self.launcher.effective_query(), &self.prefs),
                        Route::Bookmarks(_) | Route::Tabs(_)
                    )
                {
                    self.launcher.prefill(String::new());
                }
                self.refresh(true);
                self.refresh_indexed_apps(true);
                if locked {
                    self.leave_update();
                    self.leave_display();
                    self.server = None;
                    self.mcp.suspend();
                    self.settings.clear_mcp();
                } else {
                    self.restore_mcp();
                    self.restore_tab_pairings();
                }
                self.settings.draft = self.prefs.clone();
                self.settings.feedback = None;
                self.settings.error = None;
                self.log.detail(None);
                self.sync_silent_updater();
            }
            Some(SettingEvent::ReadOnly(_)) => (),
            Some(SettingEvent::Export(path)) => {
                self.settings.feedback = None;
                match flowgo_storage::export_settings(&self.prefs, &path) {
                    Ok(()) => {
                        self.settings.error = None;
                        self.settings.feedback = Some(tr("已导出本地配置快照").into());
                    }
                    Err(e) => {
                        self.settings.error = Some(self.failure(
                            Module::Settings,
                            Stage::Commit,
                            Code::SaveFailed,
                            &e,
                            if e.kind() == io::ErrorKind::AlreadyExists {
                                tr("文件已存在，请换一个文件名")
                            } else {
                                tr("导出失败，请检查文件名和权限")
                            },
                        ))
                    }
                }
            }
            Some(SettingEvent::OpenRecovery) => {
                self.open_recovery();
                ui.request_repaint();
            }
            Some(SettingEvent::Restore(choice)) => {
                match self.apply_recovery(choice) {
                    Ok(()) => self.apply_appearance(ui),
                    Err(e) => self.settings.recovery_failed(e),
                }
                ui.request_repaint();
            }
            Some(SettingEvent::ClearCaches) => {
                let result = self.purge_caches();
                self.settings.maintenance_result(result);
                ui.request_repaint();
            }
            Some(SettingEvent::RebuildVolume(drive)) => {
                let result = self.rebuild_volume(drive);
                self.settings.maintenance_result(result);
                ui.request_repaint();
            }
            Some(SettingEvent::ReadLogs(filter)) => self.read_logs(filter),
            Some(SettingEvent::SaveReport(path)) => self.save_report(path),
            Some(SettingEvent::ClearLogs) => {
                self.reports_io.cancel();
                let queued = self.log.clear();
                self.settings.logs_cleared(queued);
                if !queued {
                    self.settings.error = Some(tr("日志队列繁忙，请稍后重试").into());
                }
            }
            Some(SettingEvent::OpenLogs) => {
                if windows::shell_open(self.root.join("logs").as_os_str()).is_err() {
                    self.settings.error = Some(tr("无法打开日志目录").into());
                }
            }
            Some(SettingEvent::RestartElevated) => match windows::relaunch_elevated("--relaunch") {
                Ok(()) => ui.quit(),
                Err(e) if e.raw_os_error() == Some(1223) => {
                    self.settings.error = Some(tr("已取消管理员授权，继续以普通权限运行。").into());
                }
                Err(e) => {
                    self.settings.error = Some(self.failure(
                        Module::Settings,
                        Stage::Execute,
                        Code::LaunchFailed,
                        &e,
                        tr("无法以管理员身份重启"),
                    ));
                }
            },
            Some(SettingEvent::Quit) => ui.quit(),
            None => (),
        }
        self.poll_reports(ui);
        self.release_recovery();
    }
}
impl App for Desktop {
    fn update(&mut self, app: &mut AppControl<'_>) {
        if self.port.is_none() {
            self.attach(app);
        }
        self.expire_rules(now());
        if let Some(files) = self.index.as_ref().and_then(Controller::take) {
            if files.cache_failed && !self.files.cache_failed {
                self.log.writer().record(Event::failure(
                    Module::Index,
                    Stage::Commit,
                    Code::SaveFailed,
                    None,
                ));
            }
            let changed = self.files.revision != files.revision
                || self.files.coverage.len() != files.coverage.len()
                || self
                    .files
                    .coverage
                    .iter()
                    .zip(&files.coverage)
                    .any(|(a, b)| a.phase != b.phase);
            let structural_change = self.files.coverage.len() != files.coverage.len()
                || self
                    .files
                    .coverage
                    .iter()
                    .zip(&files.coverage)
                    .any(|(a, b)| a.visible() != b.visible() || a.root != b.root);
            let indexed_changed = structural_change
                || self.files.revision != files.revision
                || self
                    .files
                    .coverage
                    .iter()
                    .zip(&files.coverage)
                    .any(|(a, b)| !std::sync::Arc::ptr_eq(&a.entries, &b.entries));
            self.files = files;
            if indexed_changed && self.prefs.indexed_apps {
                if structural_change {
                    self.refresh_indexed_apps(false);
                } else {
                    self.refresh_indexed_apps_if_due();
                }
            }
            self.publish_mcp();
            if changed {
                self.reload_files(false);
            }
        }
        while let Some(msg) = self.inbox.as_ref().and_then(|rx| rx.try_recv().ok()) {
            match msg {
                Message::Wallpaper { key, changed, data } => {
                    self.apply_wallpaper(key, changed, data)
                }
                Message::McpRequest(request) => {
                    let open = app.windows().contains(&settings_window());
                    let answer = self.manage(&request, open);
                    request.reply(answer);
                }
                Message::McpReview if self.server.is_some() && self.mcp.pending().is_some() => {
                    self.settings.open_mcp(flowgo_ui::settings::McpPage::Manage);
                    self.open_settings(app);
                }
                Message::Release(ticket, result) if ticket.current() => self.release_answer(result),
                Message::SilentUpdateTick => self.tick_silent_update(app),
                Message::SilentUpdate(ticket, outcome) if ticket.current() => {
                    self.silent_update_answer(*outcome, app)
                }
                Message::Update(ticket, answer) if ticket.current() => {
                    self.update_answer(*answer, app)
                }
                Message::Display(ticket, result) if ticket.current() => self.display_answer(result),
                Message::File(ticket, result) if ticket.current() => self.file_answer(result),
                Message::Clipboard(ticket, result) if ticket.current() => self.receive_clip(result),
                Message::Bookmarks(ticket, result) if ticket.current() => {
                    self.receive_bookmarks(result)
                }
                Message::Usage(ticket, result) if ticket.current() => {
                    let totals = result.map_err(|e| {
                        self.failure(
                            Module::Provider,
                            Stage::Scan,
                            Code::SourceUnavailable,
                            &e,
                            tr("程序或目录已变化，无法完成统计"),
                        )
                    });
                    self.settings.finish_measurement(&ticket, totals);
                }
                Message::Batch(ticket, batch) if ticket.current() => self.publish(batch),
                Message::Signatures(ticket, checks) if ticket.current() => {
                    self.apply_signatures(checks)
                }
                Message::Indexed(ticket, batch) if ticket.current() => self.publish_indexed(batch),
                Message::ManageFavorites(id) => {
                    self.open_settings(app);
                    let valid = id.filter(|key| {
                        self.prefs.favorite(key)
                            && self.catalog.get(key).is_some_and(Target::persistent)
                    });
                    self.settings.open_favorites(valid);
                }
                Message::ManageProfiles(id, args) => {
                    let profile = self.prefs.launch_profiles.get(&id);
                    let owner = profile.map_or(id.as_str(), |v| v.application.as_str());
                    let Some(application) = self
                        .applications
                        .iter()
                        .find(|a| {
                            a.target.id == owner
                                && a.can_configure(&self.prefs)
                                && profile.is_none_or(|v| v.matches(a))
                        })
                        .cloned()
                    else {
                        self.launcher.notice = Some(tr("应用已变化，请重新选择。").into());
                        continue;
                    };
                    self.open_settings(app);
                    self.settings.open_launch_profiles(
                        &application,
                        is_profile(&id).then_some(id.as_str()),
                        args,
                        LaunchTab::Basic,
                    );
                }
                Message::Event(event) => self.event(app, event),
                Message::Plugins(answer) => self.plugin_answer(answer),
                Message::TabPairing => self.open_tab_pairing(app),
                Message::PluginAction(answer) => self.plugin_reply(answer),
                Message::WorkspaceTick => {
                    self.tick_workspace();
                }
                Message::BrowserTabs(id, event) => self.tab_event(app, id, event),
                Message::Hotkey(slot, id) if self.hotkey.accepts(slot, &id) => {
                    if self.prefs.hotkeys.ignore_in_fullscreen
                        && !self.active
                        && windows::is_foreground_fullscreen()
                    {
                        continue;
                    }
                    match slot {
                        HotkeySlot::Launcher => self.event(app, DesktopEvent::Toggle),
                        HotkeySlot::Files => self.event(app, DesktopEvent::Files(String::new())),
                        HotkeySlot::Clipboard => {
                            if !self.prefs.onboarded {
                                self.open_guide(app);
                            } else {
                                self.show(app, "clip ".into(), true);
                            }
                        }
                    }
                }
                Message::Hide => {
                    self.hide(false);
                    app.hide_window(Window::MAIN);
                }
                Message::LaunchError(hint, e) => {
                    let msg = self.failure(
                        Module::Action,
                        Stage::Execute,
                        Code::LaunchFailed,
                        &e,
                        tr(hint),
                    );
                    self.launcher.notice = Some(msg);
                }
                Message::Launched {
                    id,
                    temporary,
                    result,
                } => match result {
                    Ok(Some(stamp)) => {
                        if !temporary && !self.prefs.private {
                            self.sessions.associate(stamp, id);
                        }
                    }
                    Ok(None) => (),
                    Err((hint, e)) => {
                        let msg = self.failure(
                            Module::Action,
                            Stage::Execute,
                            Code::LaunchFailed,
                            &e,
                            tr(hint),
                        );
                        self.launcher.notice = Some(msg);
                    }
                },
                _ => (),
            }
            if self.settings.has_update() && !self.settings.version_open() {
                self.leave_update();
            }
        }
    }
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let stamp = now();
        self.expire_rules(stamp);
        if let Some(end) = self.next_expiry
            && (ui.window() == settings_window() || (ui.window() == Window::MAIN && self.active))
        {
            ui.request_repaint_after(std::time::Duration::from_secs((end - stamp).min(3600)));
        }
        self.apply_appearance(ui);
        self.activate_visible(ui);
        let framed = |ui: &mut Ui<'_>,
                      title: &str,
                      subtitle: Option<&str>,
                      body: &mut dyn FnMut(&mut Ui<'_>)| {
            let t = ui.theme();
            ui.column().fill().bg(t.background).children(|ui| {
                // CPUI 0.3 debug-asserts that icon-only buttons have a tooltip,
                // even when the title bar supplies an accessibility label.
                let show_tooltips = cfg!(debug_assertions) || ui.window() != settings_window();
                flowgo_ui::window_bar(ui, title, subtitle, show_tooltips);
                body(ui);
            });
        };
        if ui.window() == tabs::pairing_window() {
            framed(ui, "flowGo", None, &mut |ui| self.tab_pairing_ui(ui));
        } else if ui.window() == Window::MAIN {
            self.launcher(ui);
        } else if ui.window() == file_window() {
            framed(
                ui,
                flowgo_ui::language::tr("flowGo 文件搜索"),
                None,
                &mut |ui| self.file_ui(ui),
            );
        } else if ui.window() == settings_window() {
            self.settings_position.track(ui);
            framed(
                ui,
                flowgo_ui::language::tr("flowGo 设置"),
                Some(env!("CARGO_PKG_VERSION")),
                &mut |ui| self.settings(ui),
            );
        } else if ui.window() == guide_window()
            && let Some(next) = self.guide.show(ui, self.hotkey.status(), &self.prefs)
        {
            match self.commit(next) {
                Ok(()) => {
                    if self.prefs.run_as_admin && !windows::is_elevated() {
                        match windows::relaunch_elevated("--relaunch-show") {
                            Ok(()) => {
                                ui.quit();
                                return;
                            }
                            Err(e) => {
                                self.guide.draft.run_as_admin = false;
                                let mut normal = self.prefs.clone();
                                normal.run_as_admin = false;
                                if let Err(error) = self.commit(normal) {
                                    self.guide.error = Some(error);
                                    return;
                                }
                                if e.raw_os_error() != Some(1223) {
                                    self.guide.error = Some(tr("无法以管理员身份重启").into());
                                    return;
                                }
                            }
                        }
                    }
                    ui.close_window();
                    let event = self
                        .initial
                        .take()
                        .unwrap_or(DesktopEvent::Show(String::new()));
                    self.port.as_ref().unwrap().send(Message::Event(event));
                }
                Err(e) => self.guide.error = Some(e),
            }
        }
    }
    fn close_requested(&mut self, window: Window) -> bool {
        if window == settings_window() {
            self.save_settings_position();
            self.settings.cancel_appearance();
            self.launcher.preview_look = None;
            if self.active
                && let Some(port) = &self.port
            {
                port.wake.wake();
            }
            self.settings.close_app_usage();
            self.reports_io.cancel();
            self.settings.close_logs();
            self.settings.close_overview();
            self.settings.close_recovery();
            self.release_recovery();
            self.runtime.stop_sampling();
            self.settings.close_favorites();
            self.settings.close_bookmarks();
            self.settings.close_clipboard();
            self.leave_display();
            self.leave_update();
            self.settings.clear_mcp();
        }
        if window == file_window() {
            self.file_ops.close();
        }
        if window == Window::MAIN {
            if let Some(ref p) = self.port {
                p.send(Message::Hide);
            }
            false
        } else {
            true
        }
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        self.history_saver.flush_and_join();
        self.launcher_position
            .save(&self.root, self.read_only, self.prefs.private);
        self.save_settings_position();
        self.server = None;
        self.mcp.suspend();
        self.scan.cancel();
        self.upgrades.cancel();
        self.updates.cancel_silent();
        self.indexed.generation.cancel();
        self.clips = Default::default();
        self.hotkey = Default::default();
        self.tray = None;
        let _ = std::fs::remove_file(self.root.join("desktop.endpoint"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_with_wildcard_characters_reaches_the_calculator() {
        let root = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        let p = Preferences::default();
        let plugins = plugins::Plugins::new(&root, &p);
        let catalog = Catalog::default();
        let run = |q: &str| {
            view(
                &catalog,
                q,
                &p,
                (None, false),
                (&Default::default(), &Default::default(), &plugins),
                false,
                &Default::default(),
            )
        };
        for (q, answer) in [
            ("25*25", "625"),
            ("1+2*3", "7"),
            ("(1+2)*3", "9"),
            ("=2^10", "1024"),
        ] {
            let r = run(q);
            assert_eq!(
                r.items.first().map(|t| &t.destination),
                Some(&Destination::Copy(answer.into())),
                "{q}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }
    use std::fs;
    #[test]
    fn remote_desktop_is_searchable_without_shortcut_index() {
        let path =
            PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\mstsc.exe");
        let catalog = Catalog::new(builtin());
        if !path.is_file() {
            assert!(catalog.get("mstsc").is_none());
            return;
        }
        let prefs = Preferences::default();
        for query in [
            "远程控制",
            "远控",
            "远程桌面",
            "mstsc",
            "rdp",
            "remote desktop",
        ] {
            let results = catalog.query(query, &prefs, now());
            assert_eq!(results.items[0].id, "mstsc", "{query}");
        }
    }

    #[test]
    fn windows_settings_are_searchable_with_default_sources() {
        let prefs = Preferences::default();
        let catalog = Catalog::new(builtin());
        for (query, page) in [
            ("输入法", "keyboard-advanced"),
            ("默认输入法", "keyboard-advanced"),
            ("srf", "keyboard-advanced"),
            ("添加输入法", "regionlanguage"),
            ("时间", "dateandtime"),
            ("时区", "dateandtime"),
            ("shijian", "dateandtime"),
            ("set 时间", "dateandtime"),
            ("系统设置", ""),
            ("蓝牙", "bluetooth"),
            ("调时间", "dateandtime"),
            ("改壁纸", "personalization-background"),
            ("连蓝牙", "bluetooth"),
            ("调亮度", "display"),
            ("更改分辨率", "display"),
            ("卸载软件", "appsfeatures"),
            ("电脑配置", "about"),
            ("网络代理", "network-proxy"),
        ] {
            let results = catalog.query(query, &prefs, now());
            assert_eq!(
                results.items[0].id,
                format!("ms-settings:{page}"),
                "{query}"
            );
        }
        assert_eq!(catalog.query("设置", &prefs, now()).items[0].id, "settings");
    }

    #[test]
    fn shell_folders_and_manual_actions_are_system_results() {
        let prefs = Preferences::default();
        let catalog = Catalog::new(builtin());
        for (query, id) in [
            ("我的电脑", "system:this-pc"),
            ("回收站", "system:recycle-bin"),
            ("清空回收站", "system:action:empty-bin"),
            ("重启", "system:action:restart"),
            ("重启资源管理器", "system:action:restart-explorer"),
            ("取消静音", "system:action:unmute"),
            ("本机ip", "system:action:ip"),
            ("关机", "system:action:shutdown"),
            ("静音", "system:action:mute"),
            ("睡眠", "system:action:sleep"),
            ("休眠", "system:action:hibernate"),
            ("显示桌面", "system:action:desktop"),
            ("注销", "system:action:logoff"),
            ("关闭屏幕", "system:action:monitor-off"),
            ("锁定电脑", "system:action:lock"),
            ("电脑名称", "system:action:hostname"),
        ] {
            let result = catalog.query(query, &prefs, now());
            assert_eq!(result.items[0].id, id, "{query}");
            assert!(flowgo_providers::is_system_builtin(&result.items[0]));
        }
    }

    #[test]
    fn system_tools_resolve_localized_names_and_commands() {
        let prefs = Preferences::default();
        let catalog = Catalog::new(
            builtin()
                .into_iter()
                .chain(flowgo_providers::control_panel()),
        );
        let win = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let alias = PathBuf::from(local).join(r"Microsoft\WindowsApps\SnippingTool.exe");
            if alias.is_file() {
                assert_eq!(
                    catalog.get("snip").unwrap().destination.path(),
                    Some(alias.as_path())
                );
            }
        }
        for (query, file) in [
            ("命令提示符", "cmd.exe"),
            ("cmd", "cmd.exe"),
            ("文件资源管理器", "explorer.exe"),
            ("远程协助", "msra.exe"),
            ("屏幕键盘", "osk.exe"),
            ("注册表", "regedit.exe"),
            ("磁盘清理", "cleanmgr.exe"),
            ("设备管理器", "devmgmt.msc"),
            ("diskmgmt.msc", "diskmgmt.msc"),
            ("服务", "services.msc"),
            ("计划任务", "taskschd.msc"),
            ("computer management", "compmgmt.msc"),
        ] {
            if !win.join("System32").join(file).is_file() && !win.join(file).is_file() {
                continue;
            }
            let results = catalog.query(query, &prefs, now());
            let target = catalog.get(&results.items[0].id).unwrap();
            assert!(
                target.destination.path().unwrap().ends_with(file),
                "{query}"
            );
        }
    }

    #[test]
    fn source_warnings_require_an_outage_not_a_partial_scan_or_empty_query() {
        let mut reports = [SourceReport {
            errors: 1,
            ..Default::default()
        }];
        let settings = Target::new(
            "settings",
            "Settings",
            flowgo_core::Glyph::Settings,
            Destination::Settings,
            "",
        );
        let app = Target::new(
            "app",
            "App",
            flowgo_core::Glyph::Application,
            Destination::Program("app.exe".into()),
            "",
        );
        assert!(app_search_unavailable(&reports, &[settings]));
        assert!(!app_search_unavailable(&reports, &[app]));
        reports[0].entries = 5;
        assert!(!app_search_unavailable(&reports, &[]));
        assert!(!app_search_unavailable(&[SourceReport::default()], &[]));
        assert!(!app_search_unavailable(&[], &[]));
    }

    #[test]
    fn partial_scan_is_quiet_and_outage_clears_after_refresh() -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&root)?;
        let mut desktop = Desktop::new(
            root.clone(),
            Log::open(root.join("logs")),
            Store::new(&root),
            Preferences::default(),
            None,
            None,
        );
        desktop.prefs.source_options.system = false;
        desktop.prefs.source_options.control_panel = false;
        let scan = |entries| Batch {
            failed: 1,
            reports: vec![SourceReport {
                errors: 1,
                entries,
                ..Default::default()
            }],
            ..Default::default()
        };
        desktop.launcher.query = "no-matching-app".into();
        desktop.publish(scan(2));
        assert!(desktop.catalog.get("osk").is_none());
        assert!(desktop.catalog.get("ms-settings:dateandtime").is_none());
        assert!(desktop.catalog.get("system:action:shutdown").is_none());
        assert!(desktop.catalog.get("system:this-pc").is_none());
        assert!(desktop.catalog.get("services").is_none());
        assert!(desktop.launcher.results.warning.is_none());
        assert_eq!(desktop.reports[0].errors, 1);
        desktop.publish(scan(0));
        let warning = desktop.launcher.results.warning.as_deref().unwrap();
        assert_eq!(warning, tr("应用搜索暂不可用，请在设置中查看来源状态。"));
        desktop.publish(Batch::default());
        assert!(desktop.launcher.results.warning.is_none());
        drop(desktop);
        fs::remove_dir_all(root)
    }

    #[test]
    fn profile_catalog_and_dispatch_recheck_current_owner_and_scope() -> io::Result<()> {
        use flowgo_core::applications::SourceKind;
        let root = std::env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&root)?;
        let path = root.join("fixture.exe");
        fs::write(&path, b"fixture")?;
        let app = flowgo_providers::inspect_program(&path)?;
        let owner = app.target.id.clone();
        let profile = LaunchProfile {
            dynamic: false,
            application: owner.clone(),
            program_id: app.program_id.clone().unwrap(),
            name: "项目甲".into(),
            arguments: vec![],
            working_dir: None,
            environment: Default::default(),
            independent: false,
            policy: Default::default(),
        };
        let mut d = Desktop::new(
            root.clone(),
            Log::open(root.join("logs")),
            Store::new(&root),
            Preferences::default(),
            None,
            None,
        );
        d.applications.push(app);
        let mut p = d.prefs.clone();
        let id = flowgo_core::launch::new_id();
        p.launch_profiles.insert(id.clone(), profile.clone());
        p.approved_apps.insert(owner.clone());
        d.commit(p).unwrap();
        let entry = d.catalog.get(&id).unwrap();
        assert!(entry.configurable && !entry.path_command);
        assert!(d.profile_action(&profile, Action::Copy).is_ok());
        d.applications[0].sources[0].kind = SourceKind::Indexed;
        assert!(d.profile_action(&profile, Action::Copy).is_err());
        d.applications[0].sources[0].kind = SourceKind::Manual;
        let mut p = d.prefs.clone();
        p.hidden_apps.insert(owner);
        d.commit(p).unwrap();
        assert!(d.catalog.get(&id).is_none());
        assert!(d.profile_action(&profile, Action::Copy).is_err());
        assert!(d.prefs.history.is_empty());
        drop(d);
        fs::remove_dir_all(root)
    }
    #[test]
    fn expired_display_rule_restores_catalog_and_rechecks_old_targets() -> io::Result<()> {
        use flowgo_core::applications::{Condition, DisplayRule, Visibility};
        let root = std::env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&root)?;
        let path = root.join("fixture.exe");
        fs::write(&path, b"fixture")?;
        let app = flowgo_providers::inspect_program(&path)?;
        let target = app.target.clone();
        let mut desktop = Desktop::new(
            root.clone(),
            Log::open(root.join("logs")),
            Store::new(&root),
            Preferences::default(),
            None,
            None,
        );
        desktop.applications.push(app);
        let mut p = desktop.prefs.clone();
        p.display_rules = vec![DisplayRule {
            name: "临时隐藏".into(),
            enabled: true,
            condition: Condition::Application(target.id.clone()),
            action: Visibility::Hide,
            expires: Some(now() + 300),
        }]
        .try_into()
        .unwrap();
        desktop.commit(p).unwrap();
        let end = desktop.next_expiry.unwrap();
        assert!(desktop.check_display(&target, end - 1).is_err());
        assert!(!desktop.programs.iter().any(|t| t.0 == target.id));
        desktop.expire_rules(end);
        assert!(desktop.next_expiry.is_none());
        assert!(desktop.programs.iter().any(|t| t.0 == target.id));
        assert!(desktop.check_display(&target, end).is_ok());
        desktop.applications[0].health = flowgo_core::applications::Health::Missing;
        assert!(desktop.check_display(&target, end).is_err());
        assert!(desktop.prefs.history.is_empty() && desktop.prefs.approved_apps.is_empty());
        drop(desktop);
        fs::remove_file(path)?;
        fs::remove_file(root.join("config/settings.json"))?;
        for folder in [root.join("config"), root.join("logs"), root] {
            if folder.exists() {
                fs::remove_dir(folder)?;
            }
        }
        Ok(())
    }

    #[test]
    fn primary_choice_rechecks_membership_and_live_identity_before_writing() -> io::Result<()> {
        use flowgo_core::applications::SourceKind;
        let root = std::env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&root)?;
        let path = root.join("demo.exe");
        let alias = root.join("alias.exe");
        fs::write(&path, b"fixture")?;
        fs::hard_link(&path, &alias)?;
        let mut app = flowgo_providers::inspect_program(&path)?;
        let id = app.target.id.clone();
        let source = Source {
            kind: SourceKind::Folder,
            root: root.clone(),
            path: alias.clone(),
        };
        let prefs = Preferences {
            folders: vec![root.clone()],
            shortcuts: false,
            source_options: Default::default(),
            ..Default::default()
        };
        let mut desktop = Desktop::new(
            root.clone(),
            Log::open(root.join("logs")),
            Store::new(&root),
            prefs.clone(),
            None,
            None,
        );
        desktop.applications.push(app.clone());
        assert!(desktop.choose_primary(&id, Some(&source)).is_err());
        app.sources.push(source.clone());
        desktop.applications[0] = app;
        fs::remove_file(&alias)?;
        fs::write(&alias, b"replacement")?;
        assert!(desktop.choose_primary(&id, Some(&source)).is_err());
        assert_eq!(desktop.prefs, prefs);
        assert!(!root.join("config/settings.json").exists());
        fs::remove_file(&alias)?;
        fs::hard_link(&path, &alias)?;
        desktop.choose_primary(&id, Some(&source)).unwrap();
        let saved = Store::new(&root).load()?;
        assert_eq!(saved.primary_sources[&id], source.preference_key().unwrap());
        assert!(saved.history.is_empty() && saved.manual_apps.is_empty());
        desktop.choose_primary(&id, None).unwrap();
        assert_eq!(Store::new(&root).load()?, prefs);
        drop(desktop);
        for file in [
            "demo.exe",
            "alias.exe",
            "config/settings.json",
            "config/settings.previous",
        ] {
            fs::remove_file(root.join(file))?;
        }
        for dir in [root.join("logs"), root.join("config"), root] {
            if dir.exists() {
                fs::remove_dir(dir)?;
            }
        }
        Ok(())
    }

    #[test]
    fn relocation_rechecks_the_file_and_only_persists_a_confirmed_match() -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&root)?;
        let old = root.join("fixture.exe");
        let moved = root.join("moved.exe");
        fs::write(&old, b"application identity fixture")?;
        let mut entry = flowgo_providers::inspect_program(&old)?;
        let id = entry.target.id.clone();
        fs::rename(&old, &moved)?;
        entry.health = flowgo_core::applications::Health::Missing;
        let mut prefs = Preferences {
            shortcuts: false,
            source_options: Default::default(),
            ..Default::default()
        };
        prefs.aliases.insert("fix".into(), vec![id.clone()]);
        prefs.favorites.push(id.clone());
        let mut desktop = Desktop::new(
            root.clone(),
            Log::open(root.join("logs")),
            Store::new(&root),
            prefs.clone(),
            None,
            None,
        );
        desktop.applications.push(entry);
        fs::write(&old, b"same name, different file")?;
        let other = flowgo_providers::inspect_program(&old)?;
        for wrong in [&id, &other.target.id] {
            assert!(desktop.rebind(&id, wrong, Some(old.clone()), "").is_err());
            assert_eq!(desktop.prefs, prefs);
        }
        desktop
            .rebind(&id, &id, Some(moved.clone()), r#"--flag "带 空格""#)
            .unwrap();
        let saved = Store::new(&root).load()?;
        assert_eq!(saved.aliases, prefs.aliases);
        assert_eq!(saved.favorites, prefs.favorites);
        assert_eq!(saved.arguments[&id], ["--flag", "带 空格"]);
        assert_eq!(saved.manual_apps[&id], moved);
        assert!(saved.history.is_empty() && saved.folders.is_empty());
        drop(desktop);
        fs::remove_file(old)?;
        fs::remove_file(moved)?;
        fs::remove_file(root.join("config/settings.json"))?;
        fs::remove_dir(root.join("config"))?;
        if root.join("logs").exists() {
            fs::remove_dir(root.join("logs"))?;
        }
        fs::remove_dir(root)
    }

    #[test]
    fn history_saver_coalesces_writes_and_syncs_before_direct_save() -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&root)?;
        let store = Store::new(&root);
        let mut saver = HistorySaver::default();

        let mut p1 = Preferences::default();
        p1.record_success("notepad", 10);
        saver.schedule(&root, p1);

        let mut p2 = Preferences::default();
        p2.record_success("calculator", 20);
        saver.schedule(&root, p2);

        let mut p3 = Preferences::default();
        p3.record_success("explorer", 30);
        saver.schedule(&root, p3);

        saver.flush_and_join();
        let loaded = store.load()?;
        assert_eq!(
            loaded
                .history
                .iter()
                .find(|h| h.id == "explorer")
                .map(|h| h.last),
            Some(30)
        );

        // Ensure cancel_and_wait drains any in-flight save before synchronous commit.
        let mut p4 = loaded.clone();
        p4.record_success("paint", 40);
        saver.schedule(&root, p4);
        saver.cancel_and_wait();

        let mut p5 = loaded;
        p5.hide_on_blur = !p5.hide_on_blur;
        store.save(&p5)?;
        assert_eq!(store.load()?.hide_on_blur, p5.hide_on_blur);

        saver.flush_and_join();
        fs::remove_dir_all(root)
    }
}

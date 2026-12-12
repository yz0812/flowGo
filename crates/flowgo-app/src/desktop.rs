use cpui::{App, AppControl, Options, Ui, Waker, Window};
use flowgo_actions::{Action, Outcome, arguments, perform};
use flowgo_app::logging::Log;
use flowgo_core::applications::{AppState, Application};
use flowgo_core::{
    Appearance, Generation, Preferences, Shortcut, Target, Ticket, diagnostics::*, now,
};
use flowgo_platform::windows::{self, DesktopEvent, Hotkey, Tray, WorkArea};
use flowgo_providers::{Batch, builtin};
use flowgo_search::Catalog;
use flowgo_storage::applications::AppCache;
use flowgo_storage::{Store, atomic_write};
use flowgo_ui::{
    WIDTH,
    launcher::{Intent, Launcher, Results},
    palette,
    settings::{Guide, SettingEvent, Settings, Status},
};
use std::{
    io,
    num::NonZeroIsize,
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::Instant,
};

fn settings_window() -> Window {
    Window::named("settings")
}
fn guide_window() -> Window {
    Window::named("guide")
}

enum Message {
    Event(DesktopEvent),
    Hotkey,
    Batch(Ticket, Batch),
    Hide,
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
}
pub struct Desktop {
    root: PathBuf,
    log: Log,
    store: Store,
    prefs: Preferences,
    initial: Option<DesktopEvent>,
    read_only: bool,
    damaged: bool,
    tray: Option<Tray>,
    key: Option<Hotkey>,
    paused: bool,
    port: Option<Port>,
    inbox: Option<Receiver<Message>>,
    scan: Generation,
    scanning: bool,
    applications: Vec<Application>,
    app_cache: AppCache,
    catalog: Catalog,
    programs: Vec<(String, String)>,
    source_warning: Option<String>,
    launcher: Launcher,
    settings: Settings,
    guide: Guide,
    active: bool,
    position: bool,
    area: Option<WorkArea>,
    was_focused: bool,
    pin_applied: bool,
}
fn appearance(p: &Preferences) -> cpui::Appearance {
    match p.appearance {
        Appearance::System => cpui::Appearance::System,
        Appearance::Light => cpui::Appearance::Light,
        Appearance::Dark => cpui::Appearance::Dark,
    }
}
fn window(title: &str, w: i32, h: i32, p: &Preferences) -> Options {
    Options::new(title)
        .size(w, h)
        .themes(palette(false), palette(true))
        .appearance(appearance(p))
}
fn view(catalog: &Catalog, q: &str, p: &Preferences, problem: &Option<String>) -> Results {
    let m = catalog.query(q, p, now());
    Results {
        items: m.items,
        tiles: m.tiles,
        warning: m.warning.or_else(|| problem.clone()),
    }
}
fn register(key: Shortcut, port: Port) -> io::Result<Hotkey> {
    // Windows MOD_ALT=1, MOD_CONTROL=2, MOD_SHIFT=4.
    let (mods, key) = match key {
        Shortcut::AltSpace => (1, 32),
        Shortcut::CtrlSpace => (2, 32),
        Shortcut::CtrlShiftSpace => (6, 32),
        Shortcut::AltQ => (1, 81),
    };
    Hotkey::register(mods, key, move || port.send(Message::Hotkey))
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
        warning: Option<String>,
    ) -> Self {
        let mut settings = Settings::for_prefs(&prefs);
        let read_only = warning.is_some();
        settings.error = warning;
        let guide = Guide::new(&prefs);
        let app_cache = AppCache::load(&root).unwrap_or_else(|e| {
            log.writer().record(Event::failure(
                Module::Provider,
                Stage::Start,
                Code::LoadFailed,
                e.raw_os_error(),
            ));
            AppCache::default()
        });
        let mut app = Self {
            root,
            log,
            store,
            prefs,
            initial,
            read_only,
            damaged: read_only,
            tray: None,
            key: None,
            paused: false,
            port: None,
            inbox: None,
            scan: Generation::default(),
            scanning: false,
            applications: vec![],
            app_cache,
            catalog: Catalog::default(),
            programs: vec![],
            source_warning: None,
            launcher: Launcher::default(),
            settings,
            guide,
            active: false,
            position: true,
            area: None,
            was_focused: false,
            pin_applied: false,
        };
        app.rebuild();
        app
    }
    pub fn options(&self) -> Options {
        window(
            "flowGo",
            WIDTH,
            self.launcher.height(&self.prefs),
            &self.prefs,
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
        let e = Event::failure(module, stage, code, error.raw_os_error());
        self.log.writer().record(e);
        format!("{hint} · {code:?} · {}", e.operation.id())
    }
    fn publish(&mut self, mut batch: Batch) {
        self.scanning = false;
        if batch.failed > 0 {
            self.source_warning = Some(self.failure(
                Module::Provider,
                Stage::Scan,
                Code::SourceUnavailable,
                &io::ErrorKind::NotFound.into(),
                "部分应用来源不可用",
            ));
        } else {
            self.source_warning = None;
        }
        self.app_cache.reconcile(
            &mut batch.apps,
            &flowgo_providers::roots(&self.prefs),
            &batch.unavailable,
        );
        if !self.read_only
            && let Err(e) = self.app_cache.save(&self.root)
        {
            self.source_warning = Some(self.failure(
                Module::Provider,
                Stage::Commit,
                Code::SaveFailed,
                &e,
                "无法保存本机应用缓存",
            ));
        }
        self.applications = batch.apps;
        self.rebuild();
    }
    fn rebuild(&mut self) {
        let apps = self
            .applications
            .iter()
            .filter(|a| a.state(&self.prefs) == AppState::Included)
            .map(|a| a.target.clone());
        let all: Vec<_> = builtin().into_iter().chain(apps).collect();
        self.programs = all
            .iter()
            .map(|t| (t.id.clone(), t.title.clone()))
            .collect();
        self.catalog = Catalog::new(all);
        self.refresh(true);
    }
    fn refresh(&mut self, preserve: bool) {
        let results = view(
            &self.catalog,
            &self.launcher.effective_query(),
            &self.prefs,
            &self.source_warning,
        );
        self.launcher.replace(results, preserve);
    }
    fn rescan(&mut self) {
        let ticket = self.scan.begin();
        let Some(port) = self.port.clone() else {
            return;
        };
        self.scanning = true;
        let p = Preferences {
            folders: self.prefs.folders.clone(),
            manual_apps: self.prefs.manual_apps.clone(),
            shortcuts: self.prefs.shortcuts,
            ..Default::default()
        };
        let result = thread::Builder::new()
            .name("flowgo-discovery".into())
            .spawn(move || {
                flowgo_providers::monitor(&p, &ticket, |batch| {
                    if port.tx.send(Message::Batch(ticket.clone(), batch)).is_err() {
                        return false;
                    }
                    port.wake.wake();
                    true
                });
            });
        if let Err(e) = result {
            self.scanning = false;
            self.source_warning = Some(self.failure(
                Module::Provider,
                Stage::Start,
                Code::SourceUnavailable,
                &e,
                "无法扫描应用目录",
            ));
        }
    }
    fn attach(&mut self, app: &mut AppControl<'_>) {
        let (tx, rx) = mpsc::sync_channel(64);
        let port = Port {
            tx,
            wake: app.waker(),
        };
        self.port = Some(port.clone());
        self.inbox = Some(rx);
        let key = Operation::begin().id();
        let events = port.clone();
        match Tray::create(key.clone(), move |e| events.send(Message::Event(e))) {
            Ok(tray) => {
                let info = format!("{} {key}", tray.endpoint);
                if atomic_write(&self.root.join("desktop.endpoint"), info.as_bytes()).is_err() {
                    self.settings.error = Some("无法建立重复启动唤醒通道".into());
                }
                self.tray = Some(tray);
            }
            Err(e) => {
                self.settings.error = Some(self.failure(
                    Module::Desktop,
                    Stage::Register,
                    Code::TrayUnavailable,
                    &e,
                    "托盘不可用",
                ))
            }
        }
        match register(self.prefs.shortcut, port) {
            Ok(h) => self.key = Some(h),
            Err(e) => {
                let msg = self.failure(
                    Module::Desktop,
                    Stage::Register,
                    Code::HotkeyConflict,
                    &e,
                    "快捷键被占用，请更换",
                );
                self.launcher.notice = Some(msg.clone());
                self.settings.error = Some(msg);
            }
        }
        self.rescan();
        if !self.prefs.onboarded {
            self.open_guide(app);
        } else if let Some(event) = self.initial.take() {
            self.event(app, event);
        } else if self.key.is_none() || !self.has_tray() {
            self.open_settings(app);
        }
    }
    fn has_tray(&self) -> bool {
        self.tray.as_ref().is_some_and(|t| t.available)
    }
    fn open_guide(&mut self, app: &mut AppControl<'_>) {
        if !app.windows().contains(&guide_window()) {
            self.guide = Guide::new(&self.prefs);
        }
        app.open_window(
            guide_window(),
            window("flowGo · 首次引导", 720, 494, &self.prefs)
                .decorations(false)
                .resizable(false)
                .transparent(true),
        );
    }
    fn open_settings(&mut self, app: &mut AppControl<'_>) {
        if self.active && !self.launcher.pinned && self.prefs.hide_on_blur {
            self.hide(true);
            app.hide_window(Window::MAIN);
        }
        if !app.windows().contains(&settings_window()) {
            self.settings.draft = self.prefs.clone();
            self.settings.saved = false;
        }
        app.open_window(
            settings_window(),
            window("flowGo 设置", 1000, 720, &self.prefs).min_size(780, 500),
        );
    }
    fn show(&mut self, app: &mut AppControl<'_>, input: String) {
        self.active = true;
        self.position = true;
        self.was_focused = false;
        self.launcher.resume(Instant::now());
        if !input.is_empty() {
            self.launcher.notice = None;
            self.launcher.prefill(input);
        }
        self.refresh(false);
        app.focus_window(Window::MAIN);
    }
    fn hide(&mut self, restore: bool) {
        self.active = false;
        self.was_focused = false;
        self.launcher
            .suspend(Instant::now(), restore && !self.prefs.private);
    }
    fn event(&mut self, app: &mut AppControl<'_>, event: DesktopEvent) {
        match event {
            DesktopEvent::Quit => app.quit(),
            DesktopEvent::Pause => self.paused = !self.paused,
            DesktopEvent::Settings => self.open_settings(app),
            _ if !self.prefs.onboarded => self.open_guide(app),
            DesktopEvent::Toggle if self.active => {
                self.hide(true);
                app.hide_window(Window::MAIN);
            }
            DesktopEvent::Toggle => self.show(app, String::new()),
            DesktopEvent::Show(q) => self.show(app, q),
        }
    }
    fn commit(&mut self, next: Preferences) -> Result<(), String> {
        if self.read_only {
            return Err("配置损坏或版本过高，已保留原文件，当前只读。".into());
        }
        let new_key = if next.shortcut != self.prefs.shortcut {
            Some(
                register(next.shortcut, self.port.clone().unwrap()).map_err(|e| {
                    self.failure(
                        Module::Desktop,
                        Stage::Register,
                        Code::HotkeyConflict,
                        &e,
                        "快捷键被占用，已保留原键",
                    )
                })?,
            )
        } else {
            None
        };
        for folder in next
            .folders
            .iter()
            .filter(|path| !self.prefs.folders.contains(path))
        {
            if folder.to_string_lossy().starts_with(r"\\")
                || !folder.is_absolute()
                || std::fs::read_dir(folder).is_err()
            {
                return Err("目录不可读，请选择可访问的本机文件夹。".into());
            }
        }
        let startup = next.autostart != self.prefs.autostart;
        if startup {
            windows::set_startup(next.autostart).map_err(|e| {
                self.failure(
                    Module::Settings,
                    Stage::Commit,
                    Code::SaveFailed,
                    &e,
                    "无法修改开机启动",
                )
            })?;
        }
        if let Err(e) = self.store.save(&next) {
            if startup && windows::set_startup(self.prefs.autostart).is_err() {
                return Err("保存失败，开机启动回退失败，请核对系统设置".into());
            }
            return Err(self.failure(
                Module::Settings,
                Stage::Commit,
                Code::SaveFailed,
                &e,
                "保存失败，已保留原配置",
            ));
        }
        if let Some(h) = new_key {
            self.key = Some(h);
        }
        let sources = self.prefs.folders != next.folders
            || self.prefs.shortcuts != next.shortcuts
            || self.prefs.manual_apps != next.manual_apps;
        let rules = self.prefs.discovery != next.discovery
            || self.prefs.hidden_apps != next.hidden_apps
            || self.prefs.approved_apps != next.approved_apps;
        self.prefs = next;
        self.log.configure(self.prefs.errors, self.prefs.private);
        self.settings.draft = self.prefs.clone();
        if sources {
            self.applications.clear();
            self.rebuild();
            self.rescan();
        } else if rules {
            self.rebuild();
        } else {
            self.refresh(true);
        }
        Ok(())
    }
    fn action(
        &mut self,
        ui: &mut Ui<'_>,
        item: &Target,
        action: Action,
        manual: Option<(String, bool)>,
    ) -> Result<(), String> {
        let mut p = self.prefs.clone();
        let (params, save) = manual.unwrap_or_else(|| {
            let text = self
                .launcher
                .query
                .split_once(" -- ")
                .map(|(_, args)| args)
                .unwrap_or("");
            (text.to_owned(), false)
        });
        let args = if params.is_empty() && !save {
            p.arguments.get(&item.id).cloned().unwrap_or_default()
        } else {
            arguments(&params).map_err(|_| "参数格式有误，请检查双引号")?
        };
        if save {
            if args.is_empty() {
                p.arguments.remove(&item.id);
            } else {
                p.arguments.insert(item.id.clone(), args);
            }
            self.commit(p)?;
            self.launcher.close_menu();
            return Ok(());
        }
        let outcome = perform(item, action, &args).map_err(|e| {
            self.failure(
                Module::Action,
                Stage::Execute,
                Code::LaunchFailed,
                &e,
                "操作失败，请检查目标与参数",
            )
        })?;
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
                if action == Action::Open && item.persistent() && !p.private && !self.read_only {
                    p.record_success(&item.id, now());
                    if let Err(e) = self.commit(p) {
                        self.launcher.notice = Some(e);
                        return Ok(());
                    }
                }
            }
        }
        if !self.launcher.pinned {
            self.hide(false);
            ui.hide_window();
        }
        Ok(())
    }
    fn launcher(&mut self, ui: &mut Ui<'_>) {
        if !self.active {
            return;
        }
        if ui.window_focused() {
            self.was_focused = true;
        } else if self.was_focused
            && self.prefs.hide_on_blur
            && !self.launcher.pinned
            && !self.launcher.composing()
        {
            self.hide(true);
            ui.hide_window();
            return;
        }
        let event = self.launcher.show(ui, &self.prefs, |q| {
            view(&self.catalog, q, &self.prefs, &self.source_warning)
        });
        match event {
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
            Some(Intent::Pin) => self.launcher.pinned = !self.launcher.pinned,
            Some(Intent::Act(action, i)) => {
                if let Some(item) = self.launcher.results.items.get(i).cloned()
                    && let Err(e) = self.action(ui, &item, action, None)
                {
                    self.launcher.notice = Some(e);
                }
            }
            Some(Intent::Run(i, args, save)) => {
                if let Some(item) = self.launcher.results.items.get(i).cloned()
                    && let Err(e) = self.action(ui, &item, Action::Open, Some((args, save)))
                {
                    self.launcher.notice = Some(e);
                }
            }
            None => (),
        }
        self.place(ui);
    }
    fn place(&mut self, ui: &mut Ui<'_>) {
        if self.position {
            self.area = WorkArea::at_cursor().ok();
        }
        let position = std::mem::take(&mut self.position);
        if let Some(id) = handle(ui) {
            if self.pin_applied != self.launcher.pinned
                && windows::set_pinned(id, self.launcher.pinned).is_ok()
            {
                self.pin_applied = self.launcher.pinned;
            }
            if position && let Some(a) = self.area {
                let px = |v: i32| ((i64::from(v) * i64::from(a.dpi) + 48) / 96) as i32;
                let width = px(WIDTH).min(a.width);
                let offset = (a.height as f32 * 0.22).round() as i32;
                let height = px(self.launcher.height(&self.prefs)).min(a.height - offset);
                if windows::place_window(
                    id,
                    a.left + (a.width - width) / 2,
                    a.top + offset,
                    width,
                    height,
                )
                .is_ok()
                {
                    return;
                }
            }
        }
        // A disconnected desktop can deny GetCursorPos. Keep a usable placement
        // from the window's monitor, also when no native handle is available.
        let desired = self.launcher.height(&self.prefs) as f32;
        let (width, height) = if let Some(monitor) = ui.window_monitor() {
            let work = monitor.work_area;
            let width = (WIDTH as f32).min(work.w);
            let top = (work.h * 0.22).round().min((work.h - 154.).max(0.));
            if position {
                ui.set_window_position(work.x + (work.w - width) / 2., work.y + top);
            }
            (width, desired.min(work.h - top))
        } else {
            (WIDTH as f32, desired)
        };
        let (current_w, current_h) = ui.window_size();
        if (current_w - width).abs() >= 1. || (current_h - height).abs() >= 1. {
            ui.set_window_size(width, height);
        }
    }
    fn settings(&mut self, ui: &mut Ui<'_>) {
        let (failed, dropped) = self.log.status();
        let status = Status {
            count: self.catalog.len(),
            detail: self.log.remaining(),
            log_failed: failed,
            dropped,
            hotkey_ok: self.key.is_some(),
            read_only: self.read_only,
            damaged: self.damaged,
            level: self.log.detail_level(),
            programs: &self.programs,
            applications: &self.applications,
            scanning: self.scanning,
        };
        match self.settings.show(ui, status) {
            Some(SettingEvent::Rescan) => self.rescan(),
            Some(SettingEvent::Approve(id)) => {
                let valid = self.applications.iter().any(|app| {
                    app.target.id == id
                        && app.state(&self.prefs) == AppState::Review
                        && flowgo_providers::verify(&app.target).is_ok()
                });
                if valid {
                    let mut next = self.prefs.clone();
                    next.approved_apps.insert(id);
                    self.settings.error = self.commit(next).err();
                    self.settings.saved = self.settings.error.is_none();
                } else {
                    self.settings.error = Some("应用已改变，请刷新后重新核对。".into());
                    self.rescan();
                }
            }
            Some(SettingEvent::Save) => match self.commit(self.settings.draft.clone()) {
                Ok(()) => {
                    self.settings.saved = true;
                    self.settings.error = None;
                    ui.set_appearance(appearance(&self.prefs));
                }
                Err(e) => {
                    self.settings.error = Some(e);
                    self.settings.saved = false;
                }
            },
            Some(SettingEvent::Guide) => {
                self.guide = Guide::new(&self.prefs);
                ui.open_window(
                    guide_window(),
                    window("flowGo · 首次引导", 720, 494, &self.prefs)
                        .decorations(false)
                        .resizable(false)
                        .transparent(true),
                );
            }
            Some(SettingEvent::Detail(level)) => self.log.detail(level),
            Some(SettingEvent::ReadOnly(locked)) if !self.damaged => {
                self.read_only = locked;
                self.settings.draft = self.prefs.clone();
                self.settings.feedback = None;
                self.settings.error = None;
                self.log.detail(None);
            }
            Some(SettingEvent::ReadOnly(_)) => (),
            Some(SettingEvent::Export(path)) => {
                self.settings.feedback = None;
                match flowgo_storage::export_settings(&self.prefs, &path) {
                    Ok(()) => {
                        self.settings.error = None;
                        self.settings.feedback = Some("已导出本地配置快照".into());
                    }
                    Err(e) => {
                        self.settings.error = Some(self.failure(
                            Module::Settings,
                            Stage::Commit,
                            Code::SaveFailed,
                            &e,
                            if e.kind() == io::ErrorKind::AlreadyExists {
                                "文件已存在，请换一个文件名"
                            } else {
                                "导出失败，请检查文件名和权限"
                            },
                        ))
                    }
                }
            }
            Some(SettingEvent::Restore) => {
                self.settings.feedback = None;
                match self
                    .store
                    .restore_candidate(&self.prefs)
                    .map_err(|_| "没有可用的上一版配置".to_owned())
                    .and_then(|candidate| self.commit(candidate))
                {
                    Ok(()) => {
                        self.settings.error = None;
                        self.settings.feedback = Some("已恢复上一版，原配置已保留".into());
                    }
                    Err(e) => self.settings.error = Some(e),
                }
            }
            Some(SettingEvent::ClearLogs) => {
                if !self.log.clear() {
                    self.settings.error = Some("日志队列繁忙，请稍后重试".into());
                }
            }
            Some(SettingEvent::OpenLogs) => {
                if windows::shell_open(self.root.join("logs").as_os_str()).is_err() {
                    self.settings.error = Some("无法打开日志目录".into());
                }
            }
            Some(SettingEvent::Quit) => ui.quit(),
            None => (),
        }
    }
}
impl App for Desktop {
    fn update(&mut self, app: &mut AppControl<'_>) {
        if self.port.is_none() {
            self.attach(app);
        }
        while let Some(msg) = self.inbox.as_ref().and_then(|rx| rx.try_recv().ok()) {
            match msg {
                Message::Batch(ticket, batch) if ticket.current() => self.publish(batch),
                Message::Event(event) => self.event(app, event),
                Message::Hotkey if !self.paused => self.event(app, DesktopEvent::Toggle),
                Message::Hide => {
                    self.hide(false);
                    app.hide_window(Window::MAIN);
                }
                _ => (),
            }
        }
    }
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.set_appearance(appearance(&self.prefs));
        if ui.window() == Window::MAIN {
            self.launcher(ui);
        } else if ui.window() == settings_window() {
            self.settings(ui);
        } else if ui.window() == guide_window()
            && let Some(next) = self.guide.show(ui, self.key.is_some())
        {
            match self.commit(next) {
                Ok(()) => {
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
        self.scan.cancel();
        self.key = None;
        self.tray = None;
        let _ = std::fs::remove_file(self.root.join("desktop.endpoint"));
    }
}

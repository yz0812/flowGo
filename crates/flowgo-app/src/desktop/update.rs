//! Offline checks run on a worker. An installer can start only after a
//! separate confirmation and a second verification of the exact manifest.
use super::*;
use flowgo_storage::update::{self, Checked};
use flowgo_ui::settings::{OnlineUpdate, UpdateAction};
use std::time::{Duration, SystemTime};
mod attempt;
pub(super) mod release;

const SILENT_TICK_INTERVAL: Duration = Duration::from_secs(60);
const SILENT_STARTUP_GRACE: Duration = Duration::from_secs(120);
const SILENT_IDLE_THRESHOLD: Duration = Duration::from_secs(10 * 60);
const SILENT_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
const SILENT_RETRY_INTERVAL: Duration = Duration::from_secs(60 * 60);

pub(super) enum SilentPrepared {
    Installer {
        version: String,
        folder: tempfile::TempDir,
        path: PathBuf,
        stamp: [u8; 32],
    },
    Portable {
        version: String,
        stage: tempfile::TempDir,
    },
}

pub(super) enum SilentOutcome {
    UpToDate,
    Available(release::Offer),
    Prepared(SilentPrepared),
    Skipped(String),
    Failed,
}

pub(super) struct Session {
    jobs: Generation,
    manual_busy: bool,
    offer: Option<release::Offer>,
    available: Option<release::Offer>,
    notified_version: Option<String>,
    backup: Option<PathBuf>,
    reviewed: Option<(PathBuf, [u8; 32])>,
    silent_ticker: Generation,
    silent_ticker_active: bool,
    silent_worker: Generation,
    silent_busy: bool,
    started_at: Instant,
    next_silent_check: Option<Instant>,
    failed_version: Option<String>,
    failed_until: Option<Instant>,
    staged: Option<SilentPrepared>,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            jobs: Generation::default(),
            manual_busy: false,
            offer: None,
            available: None,
            notified_version: None,
            backup: None,
            reviewed: None,
            silent_ticker: Generation::default(),
            silent_ticker_active: false,
            silent_worker: Generation::default(),
            silent_busy: false,
            started_at: Instant::now(),
            next_silent_check: None,
            failed_version: None,
            failed_until: None,
            staged: None,
        }
    }
}

impl Session {
    pub(super) fn cancel_silent(&mut self) {
        self.silent_ticker.cancel();
        self.silent_ticker_active = false;
        self.silent_worker.cancel();
        self.silent_busy = false;
        self.staged = None;
    }

    fn cancel_silent_work(&mut self) {
        self.silent_worker.cancel();
        self.silent_busy = false;
        self.staged = None;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.jobs.cancel();
        self.silent_ticker.cancel();
        self.silent_worker.cancel();
    }
}

pub(super) struct Answer {
    path: PathBuf,
    expected: Option<[u8; 32]>,
    installed: bool,
    checked: io::Result<Checked>,
}

pub(super) fn current() -> [u32; 3] {
    [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
    ]
    .map(|s| s.parse().expect("numeric build version"))
}

fn installed_desktop() -> bool {
    let (Some(local), Ok(exe)) = (
        windows::known_folder(windows::KnownFolder::LocalAppData),
        std::env::current_exe(),
    ) else {
        return false;
    };
    flowgo_storage::deployment::matches_installation(local.as_ref(), &exe, current())
}

fn confirmed(
    expected: Option<[u8; 32]>,
    stamp: [u8; 32],
    report: &flowgo_core::update::Verification,
) -> bool {
    expected == Some(stamp) && report.accepted()
}

fn spawn_installer(path: &Path, args: &[&str], cwd: &Path) -> io::Result<()> {
    if windows::is_elevated() {
        windows::spawn_unelevated(path, args, cwd)
    } else {
        std::process::Command::new(path)
            .args(args)
            .current_dir(cwd)
            .spawn()
            .map(|_| ())
    }
}

impl Desktop {
    fn background_check_supported(&self) -> bool {
        !self.read_only && self.prefs.onboarded
    }

    fn silent_update_supported(&self) -> bool {
        self.prefs.auto_silent_update
            && self.background_check_supported()
            && (self.settings.portable || update::PUBLISHER.is_some())
    }

    fn notify_update_available(&self, version: &str) {
        let Some(tray) = &self.tray else {
            return;
        };
        let body = if self.silent_update_supported() {
            format!("v{version} {}", tr("已发布，系统空闲时将自动更新，点击立即查看。"))
        } else {
            format!("v{version} {}", tr("已发布，点击查看并更新。"))
        };
        tray.show_balloon(tr("发现 flowGo 新版本"), &body);
    }

    fn app_idle_for_silent_update(&self, app: &AppControl<'_>) -> bool {
        !self.active
            && app.windows().iter().all(|w| *w == Window::MAIN)
            && self.settings.draft == self.prefs
            && !self.settings.has_update()
            && !self.updates.manual_busy
            && !self.workspaces.busy()
    }

    fn system_idle_for_silent_update(&self) -> bool {
        windows::idle_duration().is_some_and(|d| d >= SILENT_IDLE_THRESHOLD)
    }

    /// Reports the outcome of a silent installation across the restart it caused.
    pub(super) fn resume_silent_update(&mut self) {
        if self.read_only {
            return;
        }
        match attempt::resume(&self.root, current(), SystemTime::now()) {
            Some(attempt::Resume::Succeeded(version)) => {
                if let Some(tray) = &self.tray {
                    let body = format!("{} v{version}", tr("已更新至"));
                    tray.show_balloon(tr("flowGo 已自动更新"), &body);
                }
            }
            Some(attempt::Resume::Failed(version, left)) => {
                self.log.writer().record(Event::failure(
                    Module::Settings,
                    Stage::Finish,
                    Code::SaveFailed,
                    None,
                ));
                if let Some(tray) = &self.tray {
                    let body = format!("v{version} {}", tr("未能自动安装，点击前往设置手动更新。"));
                    tray.show_balloon(tr("flowGo 自动更新未完成"), &body);
                }
                self.updates.failed_version = Some(version);
                self.updates.failed_until = Some(Instant::now() + left);
            }
            None => {}
        }
    }

    pub(super) fn sync_silent_updater(&mut self) {
        if !self.background_check_supported() {
            self.updates.cancel_silent();
            return;
        }
        if self.updates.silent_ticker_active {
            return;
        }
        let Some(port) = self.port.clone() else {
            return;
        };
        let ticket = self.updates.silent_ticker.begin();
        if thread::Builder::new()
            .name("flowgo-silent-update-tick".into())
            .spawn(move || {
                while ticket.current() {
                    thread::sleep(SILENT_TICK_INTERVAL);
                    if !ticket.current() || !port.send_checked(Message::SilentUpdateTick) {
                        break;
                    }
                }
            })
            .is_ok()
        {
            self.updates.silent_ticker_active = true;
        }
    }

    pub(super) fn set_auto_silent_update(&mut self, enabled: bool) {
        if self.read_only {
            self.settings.error = Some(tr("当前处于只读安全模式，未更改配置。").into());
            self.settings.saved = false;
            return;
        }
        let mut next = self.prefs.clone();
        next.auto_silent_update = enabled;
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
                return;
            }
            self.prefs.auto_silent_update = enabled;
            self.mcp_version = self.mcp_version.wrapping_add(1);
        }
        self.settings.draft.auto_silent_update = enabled;
        self.settings.error = None;
        self.settings.saved = true;
        self.updates.next_silent_check = None;
        self.updates.failed_version = None;
        self.updates.failed_until = None;
        attempt::clear(&self.root);
        self.sync_silent_updater();
    }

    fn start_silent_prepare(&mut self, offer: release::Offer) {
        let Some(port) = self.port.clone() else {
            return;
        };
        let portable = self.settings.portable;
        let updates_dir = self.root.join("updates");
        let ticket = self.updates.silent_worker.begin();
        self.updates.silent_busy = true;
        if thread::Builder::new()
            .name("flowgo-silent-update".into())
            .spawn(move || {
                let outcome = (|| -> SilentOutcome {
                    if !portable && (update::PUBLISHER.is_none() || !installed_desktop()) {
                        return SilentOutcome::Skipped(offer.version);
                    }
                    let version = offer.version.clone();
                    match release::prepare_in(&offer, &updates_dir, &ticket) {
                        Ok(release::ResultPage::Installer(_, _, false)) => {
                            SilentOutcome::Skipped(version)
                        }
                        Ok(release::ResultPage::Installer(folder, path, true)) if !portable => {
                            let Ok(verified) = update::check(
                                &path,
                                current(),
                                update::release_channel(),
                                update::PUBLISHER,
                                || ticket.current(),
                            ) else {
                                return SilentOutcome::Failed;
                            };
                            if !verified.report().accepted() {
                                return SilentOutcome::Skipped(version);
                            }
                            let stamp = verified.stamp();
                            drop(verified);
                            SilentOutcome::Prepared(SilentPrepared::Installer {
                                version,
                                folder,
                                path,
                                stamp,
                            })
                        }
                        Ok(release::ResultPage::Portable(stage)) if portable => {
                            SilentOutcome::Prepared(SilentPrepared::Portable { version, stage })
                        }
                        _ => SilentOutcome::Failed,
                    }
                })();
                if ticket.current() {
                    port.send(Message::SilentUpdate(ticket, Box::new(outcome)));
                }
            })
            .is_err()
        {
            self.updates.silent_busy = false;
            self.updates.next_silent_check = Some(Instant::now() + SILENT_RETRY_INTERVAL);
        }
    }

    pub(super) fn tick_silent_update(&mut self, app: &mut AppControl<'_>) {
        if !self.background_check_supported() {
            self.sync_silent_updater();
            return;
        }
        let can_install_now = self.silent_update_supported()
            && self.app_idle_for_silent_update(app)
            && self.system_idle_for_silent_update();
        if self.updates.staged.is_some() {
            if can_install_now {
                self.apply_staged_silent_update(app);
            }
            return;
        }
        if self.updates.silent_busy || self.updates.backup.is_some() || self.updates.manual_busy {
            return;
        }
        let now_instant = Instant::now();
        if self
            .updates
            .failed_until
            .is_some_and(|until| now_instant >= until)
        {
            self.updates.failed_until = None;
            self.updates.failed_version = None;
        }
        if can_install_now
            && let Some(offer) = self.updates.available.clone()
            && offer.portable == self.settings.portable
            && self.updates.failed_version.as_deref() != Some(offer.version.as_str())
        {
            self.start_silent_prepare(offer);
            return;
        }
        if now_instant.duration_since(self.updates.started_at) < SILENT_STARTUP_GRACE {
            return;
        }
        if self
            .updates
            .next_silent_check
            .is_some_and(|next| now_instant < next)
        {
            return;
        }
        let Some(port) = self.port.clone() else {
            return;
        };
        let portable = self.settings.portable;
        let ticket = self.updates.silent_worker.begin();
        self.updates.silent_busy = true;
        if thread::Builder::new()
            .name("flowgo-silent-update".into())
            .spawn(move || {
                let outcome = match release::check(portable, &ticket) {
                    Ok(release::ResultPage::Current(_)) => SilentOutcome::UpToDate,
                    Ok(release::ResultPage::Available(offer)) => SilentOutcome::Available(offer),
                    _ => SilentOutcome::Failed,
                };
                if ticket.current() {
                    port.send(Message::SilentUpdate(ticket, Box::new(outcome)));
                }
            })
            .is_err()
        {
            self.updates.silent_busy = false;
            self.updates.next_silent_check = Some(now_instant + SILENT_RETRY_INTERVAL);
        }
    }

    pub(super) fn silent_update_answer(
        &mut self,
        outcome: SilentOutcome,
        app: &mut AppControl<'_>,
    ) {
        self.updates.silent_busy = false;
        let now_instant = Instant::now();
        match outcome {
            SilentOutcome::UpToDate => {
                self.updates.available = None;
                self.updates.next_silent_check = Some(now_instant + SILENT_CHECK_INTERVAL);
            }
            SilentOutcome::Available(offer) => {
                let version = offer.version.clone();
                self.updates.available = Some(offer.clone());
                self.updates.next_silent_check = Some(now_instant + SILENT_CHECK_INTERVAL);
                if !self.updates.manual_busy
                    && !self.settings.has_update()
                    && self.updates.backup.is_none()
                {
                    self.updates.offer = Some(offer.clone());
                    self.settings
                        .set_online_update(OnlineUpdate::Available(version.clone()));
                }
                if self.updates.notified_version.as_deref() != Some(version.as_str()) {
                    self.updates.notified_version = Some(version.clone());
                    self.notify_update_available(&version);
                }
                if self.silent_update_supported()
                    && self.app_idle_for_silent_update(app)
                    && self.system_idle_for_silent_update()
                    && self.updates.failed_version.as_deref() != Some(version.as_str())
                {
                    self.start_silent_prepare(offer);
                }
            }
            SilentOutcome::Skipped(version) => {
                self.updates.failed_version = Some(version);
                self.updates.next_silent_check = Some(now_instant + SILENT_CHECK_INTERVAL);
            }
            SilentOutcome::Failed => {
                self.updates.next_silent_check = Some(now_instant + SILENT_RETRY_INTERVAL);
            }
            SilentOutcome::Prepared(staged) => {
                self.updates.staged = Some(staged);
                if self.silent_update_supported()
                    && self.app_idle_for_silent_update(app)
                    && self.system_idle_for_silent_update()
                {
                    self.apply_staged_silent_update(app);
                }
            }
        }
    }

    fn apply_staged_silent_update(&mut self, app: &mut AppControl<'_>) {
        let Some(staged) = self.updates.staged.take() else {
            return;
        };
        let now_instant = Instant::now();
        match staged {
            SilentPrepared::Installer {
                version,
                folder,
                path,
                stamp,
            } => {
                if self.settings.portable || !installed_desktop() {
                    self.updates.failed_version = Some(version);
                    self.updates.next_silent_check = Some(now_instant + SILENT_CHECK_INTERVAL);
                    return;
                }
                let Ok(verified) = update::check(
                    &path,
                    current(),
                    update::release_channel(),
                    update::PUBLISHER,
                    || true,
                ) else {
                    self.updates.failed_version = Some(version);
                    self.updates.next_silent_check = Some(now_instant + SILENT_RETRY_INTERVAL);
                    return;
                };
                if !confirmed(Some(stamp), verified.stamp(), verified.report()) {
                    self.updates.failed_version = Some(version);
                    self.updates.next_silent_check = Some(now_instant + SILENT_RETRY_INTERVAL);
                    return;
                }
                let keep_dir = folder.keep();
                // An attempt that cannot be remembered could repeat forever.
                let started = attempt::begin(&self.root, &version, SystemTime::now())
                    .and_then(|()| spawn_installer(&path, &["/S", "/FROMFLOWGO"], &self.root));
                drop(verified);
                match started {
                    Ok(_) => {
                        app.quit();
                    }
                    Err(e) => {
                        attempt::clear(&self.root);
                        let _ = std::fs::remove_dir_all(&keep_dir);
                        self.log.writer().record(Event::failure(
                            Module::Settings,
                            Stage::Execute,
                            Code::LaunchFailed,
                            e.raw_os_error(),
                        ));
                        self.updates.failed_version = Some(version);
                        self.updates.next_silent_check = Some(now_instant + SILENT_RETRY_INTERVAL);
                    }
                }
            }
            SilentPrepared::Portable { version, stage } => {
                if !self.settings.portable {
                    return;
                }
                match release::replace(stage) {
                    Ok(backup) => {
                        let Some(dir) = backup.parent() else {
                            self.updates.backup = Some(backup);
                            self.updates.failed_version = Some(version);
                            self.updates.next_silent_check =
                                Some(now_instant + SILENT_RETRY_INTERVAL);
                            return;
                        };
                        let exe = dir.join("flowgo-portable.exe");
                        match std::process::Command::new(&exe)
                            .arg("--relaunch-background")
                            .current_dir(dir)
                            .spawn()
                        {
                            Ok(_) => {
                                app.quit();
                            }
                            Err(e) => {
                                self.log.writer().record(Event::failure(
                                    Module::Settings,
                                    Stage::Execute,
                                    Code::LaunchFailed,
                                    e.raw_os_error(),
                                ));
                                self.updates.backup = Some(backup);
                                self.updates.failed_version = Some(version);
                                self.updates.next_silent_check =
                                    Some(now_instant + SILENT_RETRY_INTERVAL);
                            }
                        }
                    }
                    Err(e) => {
                        self.log.writer().record(Event::failure(
                            Module::Settings,
                            Stage::Execute,
                            Code::SaveFailed,
                            e.raw_os_error(),
                        ));
                        self.updates.failed_version = Some(version);
                        self.updates.next_silent_check = Some(now_instant + SILENT_RETRY_INTERVAL);
                    }
                }
            }
        }
    }

    fn update_allowed(&self) -> bool {
        self.settings.reviewing_update()
            && !self.read_only
            && !self.settings.portable
            && self.settings.draft == self.prefs
    }

    pub(super) fn leave_update(&mut self) {
        self.updates.jobs.cancel();
        self.updates.manual_busy = false;
        self.updates.reviewed = None;
        if let Some(path) = self.updates.backup.clone() {
            self.updates.offer = None;
            self.settings.set_online_update(OnlineUpdate::Replaced(path));
        } else if let Some(offer) = self.updates.available.clone() {
            let version = offer.version.clone();
            self.updates.offer = Some(offer);
            self.settings
                .set_online_update(OnlineUpdate::Available(version));
        } else {
            self.updates.offer = None;
            self.settings.set_online_update(OnlineUpdate::Idle);
        }
        self.settings.close_update();
    }

    pub(super) fn request_update(&mut self, action: UpdateAction) {
        if let UpdateAction::SetAutoSilentUpdate(enabled) = action {
            self.set_auto_silent_update(enabled);
            return;
        }
        if self.read_only || !self.settings.version_open() || action == UpdateAction::Cancel {
            self.leave_update();
            return;
        }
        self.updates.cancel_silent_work();
        self.leave_display();
        let (path, expected) = match action {
            UpdateAction::Check => return self.start_release(None),
            UpdateAction::Download => {
                if let Some(offer) = self.updates.offer.take() {
                    self.start_release(Some(offer));
                }
                return;
            }
            UpdateAction::Select(path) => (path, None),
            UpdateAction::Install if self.update_allowed() => {
                let Some((path, stamp)) = self.updates.reviewed.take() else {
                    return;
                };
                (path, Some(stamp))
            }
            _ => {
                self.leave_update();
                return;
            }
        };
        let Some(port) = self.port.clone() else {
            return;
        };
        self.leave_update();
        if self.settings.draft != self.prefs {
            self.settings
                .check_update(path, Some(Err("请先返回并保存当前设置，再选择更新包。")));
            return;
        }
        let ticket = self.updates.jobs.begin();
        self.settings.check_update(path.clone(), None);
        let file = path.clone();
        if thread::Builder::new()
            .name("update-verification".into())
            .spawn(move || {
                let checked = update::check(
                    &file,
                    current(),
                    update::release_channel(),
                    update::PUBLISHER,
                    || ticket.current(),
                );
                let installed = ticket.current()
                    && checked.as_ref().is_ok_and(|v| v.report().accepted())
                    && installed_desktop();
                port.send(Message::Update(
                    ticket,
                    Box::new(Answer {
                        path: file,
                        expected,
                        installed,
                        checked,
                    }),
                ));
            })
            .is_err()
        {
            self.settings
                .check_update(path, Some(Err("无法启动校验，请稍后重试。")));
        }
    }

    fn start_release(&mut self, offer: Option<release::Offer>) {
        self.updates.cancel_silent_work();
        self.leave_update();
        let portable = self.settings.portable;
        if self.updates.backup.is_some() || offer.as_ref().is_some_and(|r| r.portable != portable) {
            return;
        }
        let downloading = offer.is_some();
        if downloading && self.settings.draft != self.prefs {
            self.settings
                .set_online_update(OnlineUpdate::Failed("请先保存当前设置再更新。"));
            return;
        }
        let Some(port) = self.port.clone() else {
            return;
        };
        self.settings.set_online_update(if downloading {
            OnlineUpdate::Downloading
        } else {
            OnlineUpdate::Checking
        });
        let ticket = self.updates.jobs.begin();
        self.updates.manual_busy = true;
        if thread::Builder::new()
            .name("github-release".into())
            .spawn(move || {
                let result = match offer {
                    Some(item) => release::prepare(&item, &ticket),
                    None => release::check(portable, &ticket),
                };
                if ticket.current() {
                    port.send(Message::Release(ticket, result));
                }
            })
            .is_err()
        {
            self.updates.manual_busy = false;
            self.settings
                .set_online_update(OnlineUpdate::Failed("无法启动校验，请稍后重试。"));
        }
    }

    pub(super) fn release_answer(&mut self, result: io::Result<release::ResultPage>) {
        use release::ResultPage;
        self.updates.manual_busy = false;
        if self.read_only
            || !self.settings.version_open()
            || self.settings.reviewing_display()
            || self.settings.reviewing_update()
        {
            self.leave_update();
            return;
        }
        let state = match result {
            Ok(ResultPage::Current(version)) => {
                self.updates.available = None;
                OnlineUpdate::Latest(version)
            }
            Ok(ResultPage::Available(offer)) => {
                let version = offer.version.clone();
                self.updates.available = Some(offer.clone());
                self.updates.offer = Some(offer);
                OnlineUpdate::Available(version)
            }
            Ok(_) if self.settings.draft != self.prefs => {
                OnlineUpdate::Failed("请先保存当前设置再更新。")
            }
            Ok(ResultPage::Installer(folder, path, has_manifest)) if !self.settings.portable => {
                let folder = folder.keep();
                if has_manifest && update::PUBLISHER.is_some() {
                    self.request_update(UpdateAction::Select(path));
                    return;
                }
                let _ = windows::shell_open(folder.as_os_str());
                OnlineUpdate::Downloaded(path)
            }
            Ok(ResultPage::Portable(stage)) if self.settings.portable => {
                match release::replace(stage) {
                    Ok(backup) => {
                        self.updates.backup = Some(backup.clone());
                        OnlineUpdate::Replaced(backup)
                    }
                    Err(_) => {
                        OnlineUpdate::Failed("无法替换便携版，请检查程序目录权限和备份文件。")
                    }
                }
            }
            _ if self.settings.checking_release() => {
                OnlineUpdate::Failed("无法查询 GitHub 版本或缺少匹配的更新包，请稍后重试。")
            }
            _ => OnlineUpdate::Failed("下载或校验失败，请检查网络和目录权限后重试。"),
        };
        self.settings.set_online_update(state);
    }

    pub(super) fn update_answer(&mut self, answer: Answer, app: &mut AppControl<'_>) {
        if self.read_only || !self.settings.reviewing_update() {
            self.leave_update();
            return;
        }
        let Answer {
            path,
            expected,
            installed,
            checked,
        } = answer;
        let result = match checked {
            Ok(verified)
                if verified.report().accepted() && !self.settings.portable && !installed =>
            {
                Err("当前程序不在安装目录、版本不符或文件有改动，无法升级。")
            }
            Ok(_) if self.settings.draft != self.prefs => {
                Err("当前设置已变化，请返回保存后重新选择。")
            }
            Ok(verified) if expected.is_none() => {
                if verified.report().accepted() && self.update_allowed() {
                    self.updates.reviewed = Some((path.clone(), verified.stamp()));
                }
                Ok(verified.report().clone())
            }
            Ok(verified)
                if self.update_allowed()
                    && installed
                    && confirmed(expected, verified.stamp(), verified.report()) =>
            {
                // ScopedFile keeps the same verified image open without write
                // or delete sharing until Windows creates the process.
                let started = spawn_installer(&path, &["/FROMFLOWGO"], &self.root);
                drop(verified);
                if let Err(e) = &started {
                    self.log.writer().record(Event::failure(
                        Module::Settings,
                        Stage::Execute,
                        Code::LaunchFailed,
                        e.raw_os_error(),
                    ));
                } else {
                    self.leave_update();
                    app.quit();
                    return;
                }
                Err("无法打开已验证的安装向导，当前程序仍在运行。")
            }
            Ok(_) => Err("确认后安装文件或清单发生变化，请重新选择。"),
            Err(e) => Err(match e.kind() {
                io::ErrorKind::NotFound => {
                    "找不到安装包或签名清单，请重新下载安装包。未运行任何文件。"
                }
                io::ErrorKind::FileTooLarge => "安装文件为空或超过 40 MB，已停止校验。",
                io::ErrorKind::PermissionDenied => {
                    "请使用本机固定盘上的普通文件，不能选择链接或映射目录。"
                }
                _ => "安装文件或离线清单无效，已停止校验。",
            }),
        };
        if result.as_ref().is_ok_and(|r| !r.accepted()) {
            self.log.writer().record(Event::failure(
                Module::Settings,
                Stage::Authorize,
                Code::AccessDenied,
                None,
            ));
        }
        self.settings.check_update(path, Some(result));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_binds_the_exact_manifest_and_all_three_checks() {
        let mut report = flowgo_core::update::Verification {
            version: [1, 2, 3],
            size: 1,
            trusted: true,
            intact: true,
            compatible: true,
            notes: None,
        };
        let checked = [1; 32];
        assert!(!confirmed(None, checked, &report));
        assert!(!confirmed(Some([2; 32]), checked, &report));
        for bits in 0..8 {
            report.trusted = bits & 1 != 0;
            report.intact = bits & 2 != 0;
            report.compatible = bits & 4 != 0;
            assert_eq!(confirmed(Some(checked), checked, &report), bits == 7);
        }
    }

    #[test]
    fn switching_or_locking_cancels_a_pending_handoff() -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        std::fs::create_dir(&root)?;
        {
            let store = Store::new(&root);
            let log = Log::open(root.join("logs"));
            let mut app =
                Desktop::new(root.clone(), log, store, Preferences::default(), None, None);
            assert!(!app.update_allowed());
            let path = root.join("test.exe");
            app.settings.check_update(path.clone(), None);
            assert!(app.update_allowed());
            app.settings.portable = true;
            assert!(!app.update_allowed());
            app.settings.portable = false;
            app.settings.draft.private = !app.prefs.private;
            assert!(!app.update_allowed());
            app.settings.draft = app.prefs.clone();
            app.settings.page = 0;
            assert!(!app.update_allowed());
            app.settings.check_update(path.clone(), None);
            app.updates.reviewed = Some((path.clone(), [0; 32]));
            let ticket = app.updates.jobs.begin();
            app.read_only = true;
            assert!(!app.update_allowed());
            app.request_update(UpdateAction::Install);
            assert!(
                !ticket.current() && app.updates.reviewed.is_none() && !app.settings.has_update()
            );
            app.read_only = false;
            app.settings.check_update(path, None);
            let ticket = app.updates.jobs.begin();
            app.request_update(UpdateAction::Cancel);
            assert!(!ticket.current() && !app.settings.has_update());
        }
        std::fs::remove_dir_all(root)
    }

    #[test]
    fn silent_update_toggle_persists_only_itself_and_respects_read_only() -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        std::fs::create_dir(&root)?;
        {
            let store = Store::new(&root);
            let log = Log::open(root.join("logs"));
            let mut app =
                Desktop::new(root.clone(), log, store, Preferences::default(), None, None);
            app.prefs.onboarded = true;
            app.settings.draft.onboarded = true;
            app.settings.portable = true;
            app.settings.page = 10;
            app.settings.draft.private = !app.prefs.private;
            app.request_update(UpdateAction::SetAutoSilentUpdate(true));
            assert!(app.prefs.auto_silent_update);
            assert!(app.settings.draft.auto_silent_update);
            assert_ne!(app.settings.draft.private, app.prefs.private);
            let saved = app.store.load()?;
            assert!(saved.auto_silent_update);
            assert_eq!(saved.private, app.prefs.private);

            app.read_only = true;
            app.request_update(UpdateAction::SetAutoSilentUpdate(false));
            assert!(app.prefs.auto_silent_update);
            assert!(app.store.load()?.auto_silent_update);
            assert!(app.settings.error.is_some());

            app.read_only = false;
            app.request_update(UpdateAction::SetAutoSilentUpdate(false));
            assert!(!app.prefs.auto_silent_update);
            assert!(!app.settings.draft.auto_silent_update);
            assert!(!app.store.load()?.auto_silent_update);
        }
        std::fs::remove_dir_all(root)
    }

    #[test]
    fn silent_update_support_gates_match_edition_and_mode() -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        std::fs::create_dir(&root)?;
        {
            let store = Store::new(&root);
            let log = Log::open(root.join("logs"));
            let mut app =
                Desktop::new(root.clone(), log, store, Preferences::default(), None, None);
            assert!(!app.silent_update_supported());

            app.prefs.auto_silent_update = true;
            assert!(!app.silent_update_supported());

            app.prefs.onboarded = true;
            app.settings.portable = true;
            assert!(app.silent_update_supported());

            app.read_only = true;
            assert!(!app.silent_update_supported());

            app.read_only = false;
            app.settings.portable = false;
            assert_eq!(
                app.silent_update_supported(),
                update::PUBLISHER.is_some()
            );
        }
        std::fs::remove_dir_all(root)
    }

    #[test]
    fn background_available_offer_persists_across_leave_and_deduplicates_notification()
    -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        std::fs::create_dir(&root)?;
        {
            let store = Store::new(&root);
            let log = Log::open(root.join("logs"));
            let mut app =
                Desktop::new(root.clone(), log, store, Preferences::default(), None, None);
            app.prefs.onboarded = true;
            assert!(app.background_check_supported());
            let offer = release::Offer::sample("9.9.9", false);
            app.updates.available = Some(offer.clone());
            app.updates.offer = Some(offer.clone());
            app.updates.notified_version = Some("9.9.9".into());
            app.settings
                .set_online_update(OnlineUpdate::Available("9.9.9".into()));
            assert!(app.settings.has_available_update());
            app.leave_update();
            assert!(app.settings.has_available_update());
            assert_eq!(
                app.updates.offer.as_ref().map(|o| o.version.as_str()),
                Some("9.9.9")
            );
            assert_eq!(app.updates.notified_version.as_deref(), Some("9.9.9"));
            app.read_only = true;
            assert!(!app.background_check_supported());
        }
        std::fs::remove_dir_all(root)
    }

    #[test]
    fn manual_update_action_cancels_silent_work_without_polluting_manual_state() -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        std::fs::create_dir(&root)?;
        {
            let store = Store::new(&root);
            let log = Log::open(root.join("logs"));
            let mut app =
                Desktop::new(root.clone(), log, store, Preferences::default(), None, None);
            app.prefs.onboarded = true;
            app.settings.draft.onboarded = true;
            app.settings.portable = true;
            app.settings.page = 10;
            app.settings
                .set_online_update(OnlineUpdate::Latest("0.3.7".into()));
            let silent_ticket = app.updates.silent_worker.begin();
            app.updates.silent_busy = true;
            let staged_dir = tempfile::tempdir_in(&root)?;
            app.updates.staged = Some(SilentPrepared::Portable {
                version: "9.9.9".into(),
                stage: staged_dir,
            });
            app.request_update(UpdateAction::SetAutoSilentUpdate(true));
            assert!(silent_ticket.current());
            assert!(app.updates.silent_busy);
            assert!(app.updates.staged.is_some());

            app.request_update(UpdateAction::Check);
            assert!(!silent_ticket.current());
            assert!(!app.updates.silent_busy);
            assert!(app.updates.staged.is_none());
            assert!(!app.updates.manual_busy);
        }
        std::fs::remove_dir_all(root)
    }
}

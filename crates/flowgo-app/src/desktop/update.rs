//! Offline checks run on a worker. An installer can start only after a
//! separate confirmation and a second verification of the exact manifest.
use super::*;
use flowgo_storage::update::{self, Checked};
use flowgo_ui::settings::UpdateAction;

/// A private, pinned staging directory. Dropping an unconsumed result cleans only
/// the files created for this attempt, including cancellation and stale replies.
pub(in crate::desktop) struct Staged {
    pub path: PathBuf,
    pub stamp: [u8; 32],
    directory: Option<PathBuf>,
    pub(crate) identity: String,
    root_pin: Option<windows::PinnedDirectory>,
    pin: Option<windows::PinnedDirectory>,
}
impl Staged {
    pub fn create(root: &Path) -> io::Result<Self> {
        let identity = windows::directory_identity(root)?;
        let root_pin = windows::PinnedDirectory::open(root, &identity)?;
        let directory = root.join(format!("update-{}", Operation::begin().id()));
        std::fs::create_dir(&directory)?;
        let identity = windows::directory_identity(&directory)?;
        let pin = windows::PinnedDirectory::open(&directory, &identity)?;
        Ok(Self {
            path: directory.join("flowgo.exe"),
            stamp: [0; 32],
            directory: Some(directory),
            identity,

            root_pin: Some(root_pin),
            pin: Some(pin),
        })
    }
    pub fn handed_off(&mut self) {
        self.directory = None;
        self.pin = None;
        self.root_pin = None;
    }
    pub fn cleanup(&mut self) {
        self.drop_staged_files();
    }
    fn drop_staged_files(&mut self) {
        if let Some(directory) = self.directory.take() {
            let still_owned = windows::directory_identity(&directory)
                .is_ok_and(|identity| identity == self.identity);
            if still_owned {
                for name in ["flowgo.exe", "flowgo.exe.json", "flowgo.exe.sig"] {
                    let _ = std::fs::remove_file(directory.join(name));
                }
            }
            self.pin = None;
            self.root_pin = None;
            if still_owned {
                let _ = std::fs::remove_dir(directory);
            }
        }
    }
}
impl Drop for Staged {
    fn drop(&mut self) {
        self.drop_staged_files();
    }
}

#[derive(Default)]
pub(super) struct Session {
    jobs: Generation,
    reviewed: Option<(PathBuf, [u8; 32])>,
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

impl Desktop {
    fn update_allowed(&self) -> bool {
        self.settings.reviewing_update()
            && !self.read_only
            && !self.settings.portable
            && self.settings.draft == self.prefs
    }

    pub(super) fn leave_update(&mut self) {
        self.updates.jobs.cancel();
        self.updates.reviewed = None;
        self.settings.close_update();
    }

    pub(super) fn auto_update_idle_tick(&mut self, app: &mut AppControl<'_>) {
        if !self.studio.automatic_update_ready()
            || self.settings.portable
            || self.read_only
            || self.active
            || self.scanning
            || self.rescanning.is_some()
            || self.indexed.busy
            || self.settings.has_update()
            || self.settings.reviewing_display()
            || self.settings.draft != self.prefs
            || app.windows().contains(&settings_window())
            || app.windows().contains(&studio::window())
            || app.windows().contains(&file_window())
            || app.windows().contains(&guide_window())
            || !self.studio.idle_for_update()
        {
            return;
        }
        let Some(mut staged) = self.studio.take_auto_update() else {
            return;
        };
        if !installed_desktop() {
            self.studio.auto_install_failed();
            return;
        }
        let Some(port) = self.port.clone() else {
            self.studio.auto_install_failed();
            return;
        };
        let ticket = self.updates.jobs.begin();
        let root = self.root.clone();
        self.studio.auto_install_started();
        if thread::Builder::new()
            .name("flowgo-auto-update-verify".into())
            .spawn(move || {
                let checked = update::check(
                    &staged.path,
                    current(),
                    update::release_channel(),
                    update::PUBLISHER,
                    || ticket.current(),
                );
                let success = checked
                    .as_ref()
                    .is_ok_and(|v| v.report().accepted() && v.stamp() == staged.stamp);
                if success && ticket.current() {
                    let started = std::process::Command::new(&staged.path)
                        .arg("/S")
                        .arg("/FROMFLOWGO")
                        .arg("/AUTOUPDATE")
                        .current_dir(root)
                        .spawn()
                        .is_ok();
                    if started {
                        staged.handed_off();
                        port.send(Message::AutoUpdateStarted(ticket));
                    } else {
                        staged.cleanup();
                        port.send(Message::AutoUpdateFailed(ticket));
                    }
                } else {
                    staged.cleanup();
                    port.send(Message::AutoUpdateFailed(ticket));
                }
            })
            .is_err()
        {
            self.studio.auto_install_failed();
        }
    }

    pub(super) fn request_update(&mut self, action: UpdateAction) {
        if self.read_only || !self.settings.version_open() || action == UpdateAction::Cancel {
            self.leave_update();
            return;
        }
        self.leave_display();
        let (path, expected) = match action {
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
                let started = std::process::Command::new(&path)
                    .arg("/FROMFLOWGO")
                    .current_dir(&self.root)
                    .spawn();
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
                    "缺少安装文件或同目录的 .exe.json 清单，未运行任何文件。"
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
}

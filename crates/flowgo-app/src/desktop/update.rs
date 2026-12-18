//! Offline checks run on a worker. An installer can start only after a
//! separate confirmation and a second verification of the exact manifest.
use super::*;
use flowgo_storage::update::{self, Checked};
use flowgo_ui::settings::{OnlineUpdate, UpdateAction};
pub(super) mod release;

#[derive(Default)]
pub(super) struct Session {
    jobs: Generation,
    offer: Option<release::Offer>,
    backup: Option<PathBuf>,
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
        self.updates.offer = None;
        self.settings.set_online_update(
            self.updates
                .backup
                .clone()
                .map_or(OnlineUpdate::Idle, OnlineUpdate::Replaced),
        );
        self.settings.close_update();
    }

    pub(super) fn request_update(&mut self, action: UpdateAction) {
        if self.read_only || !self.settings.version_open() || action == UpdateAction::Cancel {
            self.leave_update();
            return;
        }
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
            self.settings
                .set_online_update(OnlineUpdate::Failed("无法启动校验，请稍后重试。"));
        }
    }

    pub(super) fn release_answer(&mut self, result: io::Result<release::ResultPage>) {
        use release::ResultPage;
        if self.read_only
            || !self.settings.version_open()
            || self.settings.reviewing_display()
            || self.settings.reviewing_update()
        {
            self.leave_update();
            return;
        }
        let state = match result {
            Ok(ResultPage::Current(version)) => OnlineUpdate::Latest(version),
            Ok(ResultPage::Available(offer)) => {
                let version = offer.version.clone();
                self.updates.offer = Some(offer);
                OnlineUpdate::Available(version)
            }
            Ok(_) if self.settings.draft != self.prefs => {
                OnlineUpdate::Failed("请先保存当前设置再更新。")
            }
            Ok(ResultPage::Installer(folder, path, signed)) if !self.settings.portable => {
                let folder = folder.keep();
                if signed && update::PUBLISHER.is_some() {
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

use super::*;
use flowgo_core::recovery::Mode;
use flowgo_storage::recovery::Recovery;
use flowgo_ui::language::tr;
use flowgo_ui::settings::RecoveryChoice;

#[derive(Default)]
pub(super) struct Repair {
    mode: Mode,
    warning: Option<String>,
    review: Option<Recovery>,
    resume_index: bool,
}

impl Desktop {
    pub(super) fn startup_mode(&mut self, start: crate::Protection) {
        self.repair.mode = start.mode;
        self.repair.warning = start
            .load_operation
            .as_deref()
            .map(flowgo_ui::language::settings_load_failure);
        self.settings.error = self.repair.warning.clone();
        self.open_recovery();
    }
    pub(super) fn sync_index_lock(&mut self, locked: bool) {
        if locked {
            self.repair.resume_index =
                self.prefs.files.enabled && self.index.is_some() && !self.index_paused;
            if self.repair.resume_index {
                self.configure_index(true);
            }
        } else if std::mem::take(&mut self.repair.resume_index) {
            self.configure_index(false);
        }
    }
    pub(super) fn open_recovery(&mut self) {
        self.settings.feedback = None;
        let mode = self.repair.mode;
        self.repair.review = None;
        if mode == Mode::Normal && self.read_only {
            return;
        }
        if matches!(mode, Mode::Corrupt | Mode::Normal) {
            match self.store.recovery(mode) {
                Ok(session) => {
                    let rows = session.summaries();
                    self.repair.review = Some(session);
                    self.settings
                        .show_recovery(mode, rows, self.repair.warning.clone());
                }
                Err(_) => {
                    self.settings.show_recovery(
                        if mode == Mode::Normal {
                            Mode::Normal
                        } else {
                            Mode::Unavailable
                        },
                        vec![],
                        Some(tr("文件已改变或恢复目录不可访问，未进行写入。").into()),
                    );
                }
            }
        } else {
            self.settings
                .show_recovery(mode, vec![], self.repair.warning.clone());
        }
    }
    pub(super) fn apply_recovery(&mut self, choice: RecoveryChoice) -> Result<(), String> {
        if self.settings.recovery_choice() != Some(choice) {
            return Err(tr("请重新打开恢复点。").into());
        }
        let review = self
            .repair
            .review
            .as_ref()
            .ok_or(tr("没有可用的恢复预览。"))?;
        match (self.repair.mode, choice) {
            (Mode::Normal, RecoveryChoice::Point(i)) if !self.read_only => {
                let prefs = self
                    .store
                    .restore_point(review, i, &self.prefs)
                    .map_err(|_| tr("配置或恢复点已变化，请返回并重新预览。"))?;
                self.commit(prefs)?;
                self.settings.close_recovery();
                self.settings.error = None;
                self.settings.feedback = Some(tr("已应用恢复点，原有设置已保留。").into());
            }
            (Mode::Corrupt, choice) if self.damaged && self.read_only => {
                let selected = match choice {
                    RecoveryChoice::Point(i) => Some(i),
                    RecoveryChoice::Basic => None,
                };
                self.store
                    .repair(review, selected)
                    .map_err(|_| tr("无法安全替换配置，请检查可用空间、文件状态并重新预览。"))?;
                self.repair.mode = Mode::Recovered;
                self.repair.warning = None;
                self.settings.error = None;
                self.settings.show_recovery(Mode::Recovered, vec![], None);
            }
            _ => return Err(tr("当前会话不允许恢复此配置。").into()),
        }
        self.repair.review = None;
        Ok(())
    }
    pub(super) fn release_recovery(&mut self) {
        if !self.settings.recovery_open() {
            self.repair.review = None;
            self.settings.close_recovery();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn refreshes_index_drives_and_respects_saved_opt_out() -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        fs::create_dir_all(&root)?;
        let store = Store::new(&root);
        let log = Log::open(root.join("logs"));
        let load = |safe| crate::load_preferences(&root, &store, &log, safe).0;
        assert!(!load(true).files.enabled);
        let mut prefs = load(false);
        assert!(prefs.files.enabled && prefs.files.use_journal && prefs.files.valid());
        let drive = root.ancestors().last().unwrap();
        assert!(prefs.files.roots.iter().any(|r| r.path == drive));
        assert!(prefs.files.roots.iter().all(|r| {
            r.path.parent().is_none()
                && r.alias
                    == char::from(r.drive().unwrap())
                        .to_ascii_lowercase()
                        .to_string()
        }));
        let drives = prefs.files.roots.clone();
        prefs.files.roots.clear();
        store.save(&prefs)?;
        assert_eq!(load(false).files.roots, drives);

        let folder = root.join("legacy");
        fs::create_dir_all(&folder)?;
        let old =
            flowgo_files::authorize(&folder, "legacy", &prefs.files, &folder.join("private"))?;
        prefs.files.roots.push(old);
        prefs.files.excluded.push(folder.join("excluded"));
        prefs.files.use_journal = false;
        store.save(&prefs)?;
        let migrated = load(false).files;
        assert_eq!(migrated.roots, drives);
        assert_eq!(migrated.excluded, prefs.files.excluded);
        assert!(migrated.valid() && !migrated.use_journal);
        prefs.files.excluded.clear();
        prefs.files.enabled = false;
        prefs.files.roots.clear();
        store.save(&prefs)?;
        assert_eq!(load(false).files, prefs.files);
        drop(log);
        fs::remove_dir_all(root)
    }

    #[test]
    fn safe_start_never_unlocks_writes_or_reuses_an_expired_preview() -> io::Result<()> {
        let root = std::env::temp_dir().join(Operation::begin().id());
        fs::create_dir_all(root.join("config"))?;
        let path = root.join("config/settings.json");
        let original = "{incomplete";
        fs::write(&path, original)?;
        for manual in [true, false] {
            let store = Store::new(&root);
            let log = Log::open(root.join("logs"));
            let (p, protection) = crate::load_preferences(&root, &store, &log, manual);
            assert_eq!(p, Preferences::safe_start());
            let mut app = Desktop::new(root.clone(), log, store, p, None, protection);
            assert!(app.settings.protected_start());
            assert!(app.index.is_none() && app.server.is_none() && app.applications.is_empty());
            assert!(app.catalog.get("notepad").is_some());
            assert!(app.commit(Preferences::default()).is_err());
            assert!(app.apply_recovery(RecoveryChoice::Basic).is_err());
            assert_eq!(
                app.settings.preview_recovery(RecoveryChoice::Basic),
                !manual
            );
            app.settings.close_recovery();
            app.release_recovery();
            assert!(app.repair.review.is_none());
            assert!(app.apply_recovery(RecoveryChoice::Basic).is_err());
            assert_eq!(fs::read_to_string(&path)?, original);
            if !manual {
                app.open_recovery();
                assert!(app.settings.preview_recovery(RecoveryChoice::Basic));
                assert!(app.apply_recovery(RecoveryChoice::Point(0)).is_err());
                app.apply_recovery(RecoveryChoice::Basic).unwrap();
                assert!(app.damaged && app.read_only);
                assert_eq!(app.repair.mode, Mode::Recovered);
                assert_eq!(app.store.load()?, Preferences::safe_start());
                assert!(app.commit(Preferences::default()).is_err());
                assert!(!app.settings.preview_recovery(RecoveryChoice::Basic));
            }
        }
        fs::remove_dir_all(root)
    }
}

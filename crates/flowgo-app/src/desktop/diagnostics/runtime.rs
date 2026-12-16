//! In-memory timing and on-demand measurements for the local overview.
use super::*;
use flowgo_ui::language::{self, tr};
use flowgo_ui::settings::RuntimeSnapshot;
use std::{os::windows::fs::MetadataExt, path::Path, time::Duration};

#[derive(Default)]
pub(in crate::desktop) struct Runtime {
    prev: Option<(Instant, Duration)>,
    last: Option<Instant>,
    wake_started: Option<Instant>,
    wake: Option<Duration>,
    query: Option<(Duration, usize)>,
}

fn bytes(path: &Path) -> Option<u64> {
    match std::fs::symlink_metadata(path) {
        Ok(info) if info.is_file() && info.file_attributes() & 0x400 == 0 => Some(info.len()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(0),
        _ => None,
    }
}

fn percent(used: Duration, elapsed: Duration, cores: usize) -> Option<f64> {
    if elapsed.is_zero() || cores == 0 {
        return None;
    }
    Some((100. * used.as_secs_f64() / elapsed.as_secs_f64() / cores as f64).min(100.))
}

impl Runtime {
    pub(in crate::desktop) fn begin_wake(&mut self, private: bool) {
        self.wake_started = (!private).then(Instant::now);
    }
    pub(in crate::desktop) fn end_wake(&mut self) {
        if let Some(start) = self.wake_started.take() {
            self.wake = Some(start.elapsed());
        }
    }
    pub(in crate::desktop) fn search(&mut self, duration: Duration, count: usize) {
        self.query = Some((duration, count));
    }
    pub(in crate::desktop) fn reset(&mut self) {
        *self = Self::default();
    }
    pub(in crate::desktop) fn stop_sampling(&mut self) {
        self.prev = None;
        self.last = None;
    }
    fn sample(&mut self, root: &Path) -> RuntimeSnapshot {
        let at = Instant::now();
        let cpu = windows::process_cpu_time().ok();
        let load = self.prev.and_then(|(last, was)| {
            percent(
                cpu?.checked_sub(was)?,
                at.saturating_duration_since(last),
                thread::available_parallelism().ok()?.get(),
            )
        });
        self.prev = cpu.map(|n| (at, n));
        self.last = Some(at);
        let storage = windows::directory_identity(root).ok();
        RuntimeSnapshot {
            memory: windows::process_memory().ok(),
            cpu: load,
            wake: self.wake,
            query: self.query,
            app_cache: storage
                .as_ref()
                .and_then(|_| bytes(&root.join("applications-v1.cache"))),
            index_cache: storage
                .as_ref()
                .and_then(|_| flowgo_files::cache_bytes(root)),
        }
    }
}

impl Desktop {
    pub(in crate::desktop) fn sample_status(&mut self, ui: &mut Ui<'_>) {
        if !self.settings.overview_visible() {
            self.runtime.stop_sampling();
            return;
        }
        let interval = Duration::from_secs(1);
        if self.runtime.last.is_none_or(|v| v.elapsed() >= interval) {
            self.settings
                .update_runtime(self.runtime.sample(&self.root));
        }
        ui.request_repaint_after(
            interval.saturating_sub(self.runtime.last.map_or(Duration::ZERO, |v| v.elapsed())),
        );
    }

    pub(in crate::desktop) fn rebuild_volume(&mut self, drive: u8) -> Result<String, String> {
        if self.read_only || self.index_paused || !self.prefs.files.enabled {
            return Err(tr("索引未运行或当前为只读模式。").into());
        }
        let mut scope = self.prefs.files.clone();
        scope.history &= !self.prefs.private;
        self.index
            .as_ref()
            .ok_or(tr("未连接文件索引。"))?
            .rebuild_volume(&scope, drive)
            .map_err(|e| {
                self.failure(
                    Module::Index,
                    Stage::Scan,
                    Code::IndexFallback,
                    &e,
                    tr("当前授权或索引状态已变更"),
                )
            })?;
        Ok(language::volume_requested(char::from(drive)))
    }
    pub(in crate::desktop) fn purge_caches(&mut self) -> Result<String, String> {
        if self.read_only || self.scanning || self.rescanning.is_some() {
            return Err(tr("只读或刷新来源期间无法清理。").into());
        }
        windows::directory_identity(&self.root).map_err(|_| tr("本机数据目录不可用。"))?;
        self.studio.reset();
        self.file_ops.clear_text();
        flowgo_files::text::cache::purge(&self.root).map_err(|_| {
            if flowgo_ui::language::english() {
                "Could not remove the local text cache."
            } else {
                "本机正文索引未能清除。"
            }
        })?;
        self.app_cache
            .clear_derived(&self.root, &self.applications, &self.prefs)
            .map_err(|e| {
                self.failure(
                    Module::Settings,
                    Stage::Commit,
                    Code::SaveFailed,
                    &e,
                    tr("无法清理应用缓存"),
                )
            })?;
        let _ = std::fs::remove_file(self.root.join("app-meta-v1.cache"));
        self.reset_previews();
        self.rescan();
        if self.prefs.files.enabled && !self.prefs.files.roots.is_empty() {
            let mut scope = self.prefs.files.clone();
            scope.history &= !self.prefs.private;
            self.index
                .as_ref()
                .ok_or(tr("已刷新应用缓存，文件索引尚未连接。"))?
                .clear_cache(scope, self.index_paused)
                .map_err(|e| {
                    self.failure(
                        Module::Index,
                        Stage::Commit,
                        Code::SaveFailed,
                        &e,
                        tr("已刷新应用缓存，索引清理请求失败"),
                    )
                })?;
        }
        self.runtime.stop_sampling();
        Ok(tr("已清理应用临时数据，启用的索引会在后台更新。").into())
    }
}

#[test]
fn process_percentage_is_normalized_and_requires_a_sample_pair() {
    assert_eq!(
        percent(Duration::from_secs(1), Duration::from_secs(2), 2),
        Some(25.)
    );
    assert_eq!(percent(Duration::ZERO, Duration::ZERO, 2), None);
    assert_eq!(
        percent(Duration::from_secs(5), Duration::from_secs(1), 2),
        Some(100.)
    );
}

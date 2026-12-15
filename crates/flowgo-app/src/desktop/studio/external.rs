//! A separate, names-only index. Never stores file contents or issues
//! an implicit network request. No rows are passed to local actions or MCP.
use super::*;
mod offline;
use flowgo_core::index::{IndexSettings, covered};
use flowgo_files::text::sensitive;
use std::{
    os::windows::fs::MetadataExt,
    path::{Component, Prefix},
    time::SystemTime,
};
// Only a change hint crosses threads. Never forward individual names or
// interpret notifications as a complete delta (some shares coalesce them).
struct Listener {
    cancel: Generation,
    changes: Receiver<()>,
    ready: bool,
    refresh: Option<Instant>,
    earliest: Instant,
}
impl Drop for Listener {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
impl Listener {
    fn open(root: PathBuf, identity: String) -> R<Self> {
        // A disconnected share can block an OS call beyond cancellation.
        // Keep the number of such calls bounded, including rapid re-grants.
        use std::sync::atomic::{AtomicUsize, Ordering};
        static LIVE: AtomicUsize = AtomicUsize::new(0);
        struct Permit;
        impl Drop for Permit {
            fn drop(&mut self) {
                LIVE.fetch_sub(1, Ordering::AcqRel);
            }
        }
        LIVE.try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < 2).then_some(n + 1)
        })
        .map_err(|_| {
            l(
                "上次监听尚未退出，请稍后重试。",
                "Previous watches are still closing. Try again shortly.",
            )
            .to_owned()
        })?;
        let permit = Permit;
        let cancel = Generation::default();
        let t = cancel.begin();
        let (tx, changes) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("flowgo-share-notify".into())
            .spawn(move || {
                let _permit = permit;
                let valid = || check_identity(&root, &t).is_ok_and(|id| id == identity);
                if !valid() || !t.current() {
                    return;
                }
                let Ok(mut signal) = windows::ChangeSignal::watch_names(&root) else {
                    return;
                };
                if !valid() || !t.current() {
                    return;
                }
                // Reconcile once after subscribing to close the pre-watch gap.
                let _ = tx.try_send(());
                let mut checked = Instant::now();
                while t.current() {
                    let Ok(changed) = signal.changed(Duration::from_millis(250)) else {
                        return;
                    };
                    if checked.elapsed() >= Duration::from_secs(60) {
                        if !valid() {
                            return;
                        }
                        checked = Instant::now();
                    }
                    if changed && t.current() {
                        if let Err(mpsc::TrySendError::Disconnected(_)) = tx.try_send(()) {
                            return;
                        }
                        thread::sleep(Duration::from_millis(200));
                    }
                }
            })
            .map_err(ioerr)?;
        Ok(Self {
            cancel,
            changes,
            ready: false,
            refresh: None,
            earliest: Instant::now(),
        })
    }
    fn poll(&mut self) -> R<bool> {
        let now = Instant::now();
        match self.changes.try_recv() {
            Ok(()) => {
                self.ready = true;
                self.refresh
                    .get_or_insert((now + Duration::from_secs(1)).max(self.earliest));
            }
            Err(mpsc::TryRecvError::Empty) => (),
            Err(mpsc::TryRecvError::Disconnected) => {
                return Err(l(
                    "共享不支持通知、连接中断或目录身份已变化。已停止监听并清除快照，请重新授权。",
                    "Watch unavailable or folder changed. Snapshot cleared. Authorize again.",
                )
                .into());
            }
        }
        Ok(self.refresh.is_some_and(|due| now >= due))
    }
    fn refreshed(&mut self) {
        self.earliest = Instant::now() + Duration::from_secs(10);
        if self.refresh.is_some() {
            self.refresh = Some(self.earliest);
        }
    }
}

struct Folder {
    version: Option<(SystemTime, SystemTime)>,
    names: Vec<(String, String, bool)>,
}
pub(super) struct Snapshot {
    id: String,
    dirs: BTreeMap<PathBuf, Arc<Folder>>,
    scanned: usize,
    skipped: usize,
    reused: usize,
    at: chrono::DateTime<chrono::Local>,
}
#[derive(Default)]
pub(super) struct Share {
    root: Option<PathBuf>,
    offline: bool,
    saved: Vec<PathBuf>,
    unreadable: usize,
    confirm_delete: Option<PathBuf>,
    data: Option<Arc<Snapshot>>,
    result: String,
    auto: bool,
    listener: Option<Listener>,
    reconciling: bool,
    due: Option<Instant>,
}
impl Share {
    pub(super) fn pause(&mut self) {
        self.auto = false;
        self.listener = None;
        self.reconciling = false;
        self.due = None;
    }
    pub(super) fn refresh_list(&mut self, profile: &Path) -> R<()> {
        (self.saved, self.unreadable) = offline::list(profile)?;
        self.confirm_delete = None;
        Ok(())
    }
    pub(super) fn load_offline(&mut self, root: PathBuf, s: Snapshot, needle: &str) {
        self.pause();
        self.root = Some(root);
        self.accept(s, needle);
        self.offline = true;
        self.due = None;
    }
    pub(super) fn accept(&mut self, s: Snapshot, needle: &str) {
        self.offline = false;
        if self.reconciling
            && let Some(w) = &mut self.listener
        {
            w.refreshed();
        }
        self.reconciling = false;
        self.data = Some(Arc::new(s));
        self.due = Some(Instant::now() + Duration::from_secs(60));
        self.filter(needle)
    }
    fn filter(&mut self, needle: &str) {
        self.result.clear();
        let Some(snapshot) = &self.data else { return };
        let needle = needle.to_lowercase();
        let mut total = 0;
        for (dir, f) in &snapshot.dirs {
            for (name, lower, _) in &f.names {
                if lower.contains(&needle) {
                    if total < 500 && self.result.len() < 128 * 1024 {
                        self.result
                            .push_str(&format!("{}\n", dir.join(name).display()))
                    }
                    total += 1
                }
            }
        }
        self.result.insert_str(
            0,
            &format!(
                "{} {total} · {}\n",
                l("匹配", "Matches"),
                l("最多显示 500 条", "Up to 500 shown")
            ),
        );
    }
}
fn check_identity(root: &Path, t: &Ticket) -> R<String> {
    for parent in root.ancestors().filter(|p| p.parent().is_some()) {
        if !t.current()
            || std::fs::symlink_metadata(parent)
                .map_err(ioerr)?
                .file_attributes()
                & 0x400
                != 0
        {
            return Err(bad());
        }
    }
    if !t.current() {
        return Err(bad());
    }
    windows::external_directory_identity(root).map_err(ioerr)
}

fn validate_root(root: &Path, scope: &IndexSettings, private: &Path) -> R<()> {
    if !root.is_absolute()
        || root.parent().is_none()
        || sensitive(root)
        || scope.excludes(root)
        || covered(root, private)
        || !matches!(root.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::UNC(_,_)|Prefix::Disk(_)))
        || root.components().any(|p| matches!(p, Component::ParentDir))
        || root.to_str().is_none_or(|s| {
            s.split(['\\', '/'])
                .any(|c| matches!(c, "." | "..") || c.ends_with([' ', '.']))
        })
    {
        return Err(bad());
    }
    Ok(())
}
fn scan(
    root: &Path,
    scope: &IndexSettings,
    private: &Path,
    prior: Option<&Snapshot>,
    full: bool,
    t: &Ticket,
) -> R<Answer> {
    validate_root(root, scope, private)?;
    let id = check_identity(root, t)?;
    if prior.is_some_and(|s| s.id != id) {
        return Err(l(
            "卷或共享已更换，请撤权后重新授权。",
            "Source replaced. Revoke and authorize again.",
        )
        .into());
    }
    let mut s = Snapshot {
        id,
        dirs: BTreeMap::new(),
        scanned: 0,
        skipped: 0,
        reused: 0,
        at: chrono::Local::now(),
    };
    let mut stack = vec![(root.to_path_buf(), 0)];
    let start = Instant::now();
    let mut bytes = 0;
    let mut visited = 0;
    let limit = || start.elapsed() > Duration::from_secs(25);
    'dirs: while let Some((dir, depth)) = stack.pop() {
        if !t.current() {
            return Err(bad());
        }
        if limit() || visited >= 100000 || bytes > 24 << 20 {
            s.skipped += 1 + stack.len();
            break;
        }
        let Ok(m) = std::fs::symlink_metadata(&dir) else {
            s.skipped += 1;
            continue;
        };
        if !m.is_dir() || m.file_attributes() & 0x400 != 0 {
            s.skipped += 1;
            continue;
        }
        let version = m.modified().ok().zip(m.created().ok());
        let mut reused = false;
        let folder = if !full
            && version.is_some()
            && let Some(f) = prior
                .and_then(|v| v.dirs.get(&dir))
                .filter(|f| f.version == version)
        {
            reused = true;
            s.reused += 1;
            visited += f.names.len();
            f.clone()
        } else {
            let Ok(rows) = std::fs::read_dir(&dir) else {
                if depth == 0 {
                    return Err(bad());
                }
                s.skipped += 1;
                continue;
            };
            let mut folder = Folder {
                version,
                names: vec![],
            };
            for row in rows {
                if !t.current() {
                    return Err(bad());
                }
                if visited >= 100000 || limit() || bytes > 24 << 20 {
                    s.skipped += 1;
                    folder.version = None;
                    break;
                }
                visited += 1;
                let Ok(e) = row else {
                    s.skipped += 1;
                    folder.version = None;
                    continue;
                };
                let p = e.path();
                if scope.excludes(&p) || covered(&p, private) || sensitive(&p) {
                    continue;
                }
                let Ok(meta) = e.metadata() else {
                    s.skipped += 1;
                    folder.version = None;
                    continue;
                };
                if meta.file_attributes() & 0x400 != 0 {
                    continue;
                }
                let Ok(name) = e.file_name().into_string() else {
                    s.skipped += 1;
                    continue;
                };
                let lower = name.to_lowercase();
                bytes += name.len() + lower.len() + 64;
                folder.names.push((name, lower, meta.is_dir()));
            }
            Arc::new(folder)
        };
        for (name, lower, child) in &folder.names {
            if *child {
                if depth < 12 {
                    stack.push((dir.join(name), depth + 1))
                } else {
                    s.skipped += 1
                }
            }
            if s.scanned >= 100000 {
                s.skipped += 1;
                break 'dirs;
            }
            if reused {
                bytes += name.len() + lower.len() + 64;
            }
            s.scanned += 1;
        }
        s.dirs.insert(dir, folder);
    }
    if !t.current() || s.dirs.is_empty() || check_identity(root, t)? != s.id {
        return Err(bad());
    }
    s.at = chrono::Local::now();
    Ok(Answer::External(s))
}
impl Studio {
    pub(super) fn external(&mut self, d: &Desktop, ui: &mut Ui<'_>) -> R<()> {
        ui.text(l("移动卷与 NAS · 名称索引", "Removable & NAS · name index"))
            .font_semibold();
        hint(
            ui,
            l(
                "仅连接主动授权的子目录，最多 12 层、10 万项、25 秒。增量刷新按目录时间复用名称，时间不可靠时请完整刷新。系统 I/O 可能延迟退出。",
                "Explicit subfolders only. 12 levels, 100,000 entries, 25 s. Use a full refresh if timestamps are unreliable. OS I/O may take longer.",
            ),
        );
        if field(
            ui,
            l("目录或 UNC 共享", "Folder or UNC share"),
            &mut self.value,
        ) {
            self.task.stop();
            self.share = Share::default()
        }
        let s = &mut self.share;
        if field(ui, l("名称包含", "Name contains"), &mut self.input) {
            s.filter(&self.input)
        }
        let mut full = false;
        let mut start = false;
        if self.task.pending.is_none() && button(ui, "列出本机离线快照", "List offline snapshots")
        {
            s.refresh_list(&d.root)?;
            if s.saved.is_empty() {
                self.notice = l("尚无离线快照。", "No offline snapshots.").into();
            }
        }
        if s.unreadable > 0 {
            hint(
                ui,
                &format!(
                    "{} · {}",
                    l("无法读取的快照", "Unreadable snapshots"),
                    s.unreadable
                ),
            );
        }
        if let Some(path) = s.confirm_delete.clone() {
            hint(ui, &path.display().to_string());
            if button(ui, "取消删除", "Cancel removal") {
                s.confirm_delete = None;
            } else if button(ui, "确认删除本机快照", "Confirm local snapshot removal") {
                self.task.stop();
                offline::remove(&d.root, &path)?;
                if s.root.as_ref() == Some(&path) {
                    *s = Share::default();
                }
                s.refresh_list(&d.root)?;
            }
            return Ok(());
        }
        let mut delete = None;
        for path in &s.saved {
            hint(ui, &path.display().to_string());
            if self.task.pending.is_none()
                && ui
                    .button(format!(
                        "{} · {}",
                        l("离线查看", "Open offline"),
                        path.display()
                    ))
                    .outline()
                    .clicked()
            {
                let root = path.clone();
                let profile = d.root.clone();
                let settings = d.prefs.files.clone();
                s.pause();
                self.task
                    .start(move |t| offline::open(&profile, &root, &settings, &t))?;
                return Ok(());
            }
            if ui
                .button(format!(
                    "{} · {}",
                    l("删除快照", "Delete snapshot"),
                    path.display()
                ))
                .outline()
                .clicked()
            {
                delete = Some(path.clone());
            }
        }
        if delete.is_some() {
            s.confirm_delete = delete;
            return Ok(());
        }
        if s.root.is_none() {
            if button(ui, "授权本页检索", "Allow for this page") {
                s.root = Some(PathBuf::from(&self.value));
                start = true;
                full = true;
            }
        } else {
            if button(ui, "撤销并清除", "Revoke and clear") {
                self.task.stop();
                let prior = s.root.take().ok_or_else(bad)?;
                *s = Share::default();
                offline::remove(&d.root, &prior)?;
                return Ok(());
            }
            if let Some(v) = &s.data {
                hint(
                    ui,
                    &format!(
                        "{} · {} {} · {} {} · {} {}",
                        v.at.format("%Y-%m-%d %H:%M:%S"),
                        v.scanned,
                        l("项", "items"),
                        v.reused,
                        l("目录复用", "folders reused"),
                        v.skipped,
                        l("未覆盖", "skipped")
                    ),
                );
                if s.offline {
                    hint(
                        ui,
                        l(
                            "离线快照，名称可能过期。只供复制，重新连接会核对目录身份。",
                            "Offline names may be stale. Copy only. Reconnecting checks folder identity.",
                        ),
                    );
                    area(ui, l("离线匹配", "Offline matches"), &mut s.result);
                    if button(ui, "复制离线结果", "Copy offline matches") {
                        ui.copy_text(s.result.clone())
                    }
                    if self.task.pending.is_none()
                        && button(ui, "重新授权并完整刷新", "Reconnect and rescan")
                    {
                        let path = s.root.clone().ok_or_else(bad)?;
                        let prior = s.data.clone();
                        let settings = d.prefs.files.clone();
                        let private = flowgo_core::portable::data_boundary(&d.root).to_owned();
                        self.task.start(move |t| {
                            scan(&path, &settings, &private, prior.as_deref(), true, &t)
                        })?;
                        self.task.kind = JobKind::External;
                    }
                    return Ok(());
                }
                hint(
                    ui,
                    l(
                        "可将当前名称加密保存在本机，刷新后需再次保存。撤销会一并删除。",
                        "Save encrypted names locally. Save again after refreshing. Revoking deletes the copy.",
                    ),
                );
                if self.task.pending.is_none()
                    && button(ui, "保存或更新离线快照", "Save or update offline snapshot")
                {
                    let profile = d.root.clone();
                    let path = s.root.clone().ok_or_else(bad)?;
                    let snapshot = v.clone();
                    self.task
                        .start(move |t| offline::save(&profile, &path, &snapshot, &t))?;
                }
                if ui
                    .checkbox(
                        &mut s.auto,
                        l(
                            "本页聚焦期间每分钟增量刷新",
                            "Refresh every minute while focused",
                        ),
                    )
                    .changed()
                {
                    s.due = Some(Instant::now() + Duration::from_secs(60));
                }
                if s.auto {
                    ui.request_repaint_after(Duration::from_secs(2));
                    start = ui.window_focused() && s.due.is_some_and(|v| Instant::now() >= v);
                }
                let mut watching = s.listener.is_some();
                if ui
                    .checkbox(
                        &mut watching,
                        l(
                            "本页持续监听名称变化（含失焦期间）",
                            "Watch for changes while on this page, including in background",
                        ),
                    )
                    .changed()
                {
                    if watching {
                        s.listener = Some(Listener::open(
                            s.root.clone().ok_or_else(bad)?,
                            v.id.clone(),
                        )?);
                    } else {
                        s.listener = None;
                        if s.reconciling && self.task.kind == JobKind::External {
                            self.task.stop();
                        }
                        s.reconciling = false;
                    }
                }
                if let Some(listener) = &mut s.listener {
                    ui.request_repaint_after(Duration::from_millis(500));
                    let due = match listener.poll() {
                        Ok(due) => due,
                        Err(message) => {
                            if self.task.kind == JobKind::External {
                                self.task.stop();
                            }
                            *s = Share::default();
                            return Err(message);
                        }
                    };
                    if self.task.kind != JobKind::External && s.reconciling {
                        // Another action interrupted the scan. Keep its change hint.
                        listener.refresh = Some(Instant::now() + Duration::from_secs(1));
                        s.reconciling = false;
                    }
                    if due {
                        start = true;
                        full = true;
                    }
                    hint(
                        ui,
                        if !listener.ready {
                            l("正在连接通知服务…", "Subscribing to change notifications…")
                        } else if listener.refresh.is_some() || s.reconciling {
                            l(
                                "检测到变化或刚开始监听，等待完整刷新。",
                                "Initial scan or change pending a full refresh.",
                            )
                        } else {
                            l(
                                "正在监听。合并变化后完整刷新，刷新间隔至少 10 秒。",
                                "Listening. Changes trigger a full refresh at least 10 seconds apart.",
                            )
                        },
                    );
                }
                area(
                    ui,
                    l("名称快照 · 仅供复制", "Name snapshot · copy only"),
                    &mut s.result,
                );
                if button(ui, "复制名称结果", "Copy matches") {
                    ui.copy_text(s.result.clone())
                }
            }
            if self.task.pending.is_none() {
                start |= button(ui, "增量刷新", "Refresh changes");
                full |= button(ui, "完整刷新", "Full refresh");
                start |= full;
            }
        }
        if start && self.task.pending.is_none() {
            let path = s.root.clone().ok_or_else(bad)?;
            let prior = s.data.clone();
            let settings = d.prefs.files.clone();
            let private = flowgo_core::portable::data_boundary(&d.root).to_owned();
            s.due = Some(Instant::now() + Duration::from_secs(60));
            self.task
                .start(move |t| scan(&path, &settings, &private, prior.as_deref(), full, &t))?;
            self.task.kind = JobKind::External;
            if full && let Some(listener) = &mut s.listener {
                listener.refresh = None;
                s.reconciling = true;
            }
        }
        Ok(())
    }
}

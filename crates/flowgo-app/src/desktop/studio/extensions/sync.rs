//! Session-authorized display sync. Only immutable display records enter
//! the outbox. Paths, live grants, task inputs and executable actions never do.
use super::*;
use std::time::Instant;

mod queue;
mod review;
use queue::Writer;
pub(in crate::desktop::studio) use review::Review;

const MAX_BYTES: usize = 65536;
const MAX_PENDING: usize = 32;

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn valid_key(s: &str) -> bool {
    let hash = s.strip_prefix("sync-").unwrap_or(s);
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn label(slot: &str) -> &str {
    if slot.is_empty() {
        l("当前显示设置", "Active appearance")
    } else {
        slot
    }
}
fn valid_slot(s: &str) -> bool {
    s.is_empty()
        || (name_ok(s)
            && s.chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | ' ')))
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Set { profile: Profile },
    Delete {},
}
impl Change {
    fn profile(&self) -> Option<&Profile> {
        match self {
            Self::Set { profile } => Some(profile),
            Self::Delete {} => None,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Version {
    api: u8,
    slot: String,
    parent: Option<String>,
    change: Change,
}
impl Version {
    fn validate(&self) -> R<()> {
        if self.api != 2
            || !valid_slot(&self.slot)
            || self.parent.as_deref().is_some_and(|s| !valid_key(s))
        {
            return Err(bad());
        }
        match &self.change {
            Change::Set { profile } => profile.validate(),
            Change::Delete {} if !self.slot.is_empty() => Ok(()),
            _ => Err(bad()),
        }
    }
    fn head(&self, key: String) -> R<Head> {
        Ok(Head {
            key,
            value: digest(&serde_json::to_vec(&self.change).map_err(|_| bad())?),
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Head {
    key: String,
    value: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    folder: String,
    slot: String,
    // Keep exact bytes across restarts, including serialization upgrades.
    payload: String,
    attempts: u8,
}
impl Pending {
    fn key(&self) -> String {
        format!("sync-{}", digest(self.payload.as_bytes()))
    }
    fn record(&self) -> R<Version> {
        if self.payload.len() > MAX_BYTES {
            return Err(bad());
        }
        let version: Version = serde_json::from_str(&self.payload).map_err(|_| bad())?;
        if self.slot != version.slot {
            return Err(bad());
        }
        version.validate()?;
        Ok(version)
    }
    fn head(&self) -> R<Head> {
        self.record()?.head(self.key())
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(in crate::desktop::studio) struct SyncLog {
    pending: Vec<Pending>,
    heads: BTreeMap<String, BTreeMap<String, Head>>,
}
impl SyncLog {
    fn head(&self, id: &str, slot: &str) -> Option<&Head> {
        self.heads.get(id)?.get(slot)
    }
    fn next(&self, id: &str) -> Option<&Pending> {
        self.pending.iter().find(|v| v.folder == id)
    }
    fn waiting(&self, id: &str, slot: &str) -> bool {
        self.pending
            .iter()
            .any(|v| v.folder == id && v.slot == slot)
    }
    fn enqueue(&mut self, id: &str, slot: String, change: Change) -> R<()> {
        let last = self
            .pending
            .iter()
            .rev()
            .find(|v| v.folder == id && v.slot == slot)
            .map(Pending::head)
            .transpose()?
            .or_else(|| self.head(id, &slot).cloned());
        let value = digest(&serde_json::to_vec(&change).map_err(|_| bad())?);
        if last.as_ref().is_some_and(|h| h.value == value) {
            return Err(l(
                "同一内容已排队或已同步。",
                "Already queued or synchronized.",
            )
            .into());
        }
        if self.pending.len() >= MAX_PENDING {
            return Err(l(
                "待发队列已满，请先处理或清除待发版本。",
                "Outbox full. Finish or clear pending versions.",
            )
            .into());
        }
        let version = Version {
            api: 2,
            slot: slot.clone(),
            parent: last.map(|h| h.key),
            change,
        };
        version.validate()?;
        let payload = serde_json::to_string_pretty(&version).map_err(|_| bad())?;
        if payload.len() > MAX_BYTES {
            return Err(bad());
        }
        self.pending.push(Pending {
            folder: id.to_owned(),
            slot,
            payload,
            attempts: 0,
        });
        Ok(())
    }
}

#[derive(Clone)]
struct Folder {
    path: PathBuf,
    id: String,
}
impl Folder {
    fn pin(&self) -> io::Result<windows::PinnedDirectory> {
        windows::PinnedDirectory::open(&self.path, &self.id)
    }
    fn file(&self, key: &str) -> PathBuf {
        self.path.join(format!("flowgo-{key}.json"))
    }
    fn bytes(&self, key: &str) -> io::Result<Vec<u8>> {
        if !valid_key(key) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut data = Vec::new();
        windows::ScopedFile::open(&self.path, &self.id, &self.file(key))?
            .take((MAX_BYTES + 1) as u64)
            .read_to_end(&mut data)?;
        if data.len() > MAX_BYTES || digest(&data) != key.strip_prefix("sync-").unwrap_or(key) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(data)
    }
    fn read(&self, key: &str) -> R<Version> {
        let bytes = self.bytes(key).map_err(|_| {
            l(
                "版本内容、摘要或目录身份不符，未应用。",
                "Invalid version, digest or folder identity. Nothing applied.",
            )
            .to_string()
        })?;
        let version: Version = if key.starts_with("sync-") {
            serde_json::from_slice(&bytes).map_err(|_| bad())?
        } else {
            let profile: Profile = serde_json::from_slice(&bytes).map_err(|_| bad())?;
            Version {
                api: 2,
                slot: String::new(),
                parent: None,
                change: Change::Set { profile },
            }
        };
        version.validate()?;
        Ok(version)
    }
    fn list(&self, t: &Ticket) -> R<Listing> {
        let _pin = self.pin().map_err(ioerr)?;
        let mut paths = vec![];
        let mut partial = false;
        for (i, entry) in std::fs::read_dir(&self.path).map_err(ioerr)?.enumerate() {
            if !t.current() {
                return Err(bad());
            }
            if i == 2000 {
                partial = true;
                break;
            }
            let Ok(entry) = entry else {
                partial = true;
                continue;
            };
            let name = entry.file_name();
            let Some(key) = name
                .to_str()
                .and_then(|s| s.strip_prefix("flowgo-"))
                .and_then(|s| s.strip_suffix(".json"))
                .filter(|s| valid_key(s))
            else {
                continue;
            };
            let time = entry.metadata().ok().and_then(|m| m.modified().ok());
            paths.push((time, key.to_string()));
        }
        paths.sort_unstable_by(|a, b| b.cmp(a));
        partial |= paths.len() > 64;
        let mut rows = vec![];
        for (_, key) in paths.into_iter().take(64) {
            if !t.current() {
                return Err(bad());
            }
            let text = if let Ok(v) = self.read(&key) {
                let kind = if v.change.profile().is_none() {
                    l("删除标记", "Deletion marker")
                } else {
                    l("方案", "Profile")
                };
                format!("{kind} · {} · {}", label(&v.slot), short(&key))
            } else {
                partial = true;
                format!("{} · {}", l("无法核验", "Cannot verify"), short(&key))
            };
            rows.push((key, text));
        }
        Ok(Listing { rows, partial })
    }
}
fn short(key: &str) -> &str {
    let hash = key.strip_prefix("sync-").unwrap_or(key);
    hash.get(..12).unwrap_or(hash)
}

#[derive(Default)]
pub(in crate::desktop::studio) struct Listing {
    rows: Vec<(String, String)>,
    partial: bool,
}

pub(in crate::desktop::studio) struct SyncSession {
    folder: Folder,
    writer: Option<Writer>,
    paused: bool,
    retry: Option<Instant>,
    status: String,
    listing: Option<Listing>,
    review: Option<Box<Review>>,
    slot: String,
    deletion: Option<String>,
    discard: bool,
    discard_slot: Option<String>,
    inspect: Option<String>,
}
impl SyncSession {
    pub(in crate::desktop::studio) fn clear_review(&mut self) {
        self.listing = None;
        self.review = None;
        self.deletion = None;
        self.discard = false;
        self.discard_slot = None;
        self.inspect = None;
        self.slot.clear();
    }
    fn stop(&mut self) {
        self.writer = None;
        self.paused = true;
        self.retry = None;
    }
}

impl Studio {
    pub(in crate::desktop::studio) fn sync_status(&mut self, ui: &mut Ui<'_>) {
        if self.page == Page::Themes {
            return;
        }
        if let Some(session) = &mut self.sync
            && self.data.sync_log.next(&session.folder.id).is_some()
        {
            if session.paused {
                ui.text(l("同步已暂停", "Sync paused")).muted();
            } else if button(ui, "暂停同步", "Pause sync") {
                session.stop();
                session.status.clear();
            }
        }
    }

    pub(super) fn sync_panel(&mut self, d: &mut Desktop, ui: &mut Ui<'_>) -> R<()> {
        ui.text(l("显示方案同步", "Display profile sync"))
            .font_semibold();
        hint(
            ui,
            l(
                "仅写入主动选择的显示设置和方案名。同步目录中的 JSON 可直接读取。请使用自己的同步盘子目录。",
                "Only selected display settings and profile names are shared as readable JSON. Choose your own sync subfolder.",
            ),
        );
        if self.sync.is_none() {
            let count = self.data.sync_log.pending.len();
            if count > 0 {
                hint(
                    ui,
                    &format!(
                        "{} {count} · {}",
                        l("本机待发", "Local outbox"),
                        l(
                            "请重新授权原目录并手动继续。",
                            "Reauthorize the original folder and resume manually."
                        )
                    ),
                );
                if self.clear_sync_confirm {
                    if button(
                        ui,
                        "确认丢弃全部目录的待发版本",
                        "Discard pending versions for all folders",
                    ) {
                        self.save(d, |data| data.sync_log.pending.clear())?;
                        self.clear_sync_confirm = false;
                    }
                    if button(ui, "保留待发版本", "Keep outbox") {
                        self.clear_sync_confirm = false;
                    }
                } else if button(ui, "清空全部待发…", "Clear entire outbox…") {
                    self.clear_sync_confirm = true;
                }
            }
            if button(ui, "授权本次同步目录", "Allow sync folder for this session") {
                let path = PathBuf::from(&self.path);
                let id = windows::directory_identity(&path).map_err(ioerr)?;
                let folder = Folder { path, id };
                folder.pin().map_err(ioerr)?;
                let paused = self.data.sync_log.next(&folder.id).is_some();
                self.clear_sync_confirm = false;
                self.sync = Some(SyncSession {
                    folder,
                    paused,
                    writer: None,
                    retry: None,
                    status: String::new(),
                    slot: String::new(),
                    deletion: None,
                    discard: false,
                    discard_slot: None,
                    inspect: None,
                    listing: None,
                    review: None,
                });
            }
            return Ok(());
        }
        let mut session = self.sync.take().ok_or_else(bad)?;
        hint(ui, &session.folder.path.display().to_string());
        hint(
            ui,
            l(
                "撤销授权会丢弃本目录的待发版本和合并基线。需要下次继续时，请选择保留待发。",
                "Revoking clears this folder’s queue and merge history. End sync with the outbox retained to resume later.",
            ),
        );
        let revoke = button(ui, "撤销同步授权", "Revoke sync");
        if revoke || button(ui, "结束会话并保留待发", "End sync and retain outbox") {
            session.stop();
            if self.task.kind == JobKind::SyncRead {
                self.task.stop();
            }
            if revoke {
                let id = session.folder.id;
                self.save_silent(d, |data| {
                    data.sync_log.pending.retain(|v| v.folder != id);
                    data.sync_log.heads.remove(&id);
                    data.sync_bases.remove(&id);
                })
                .map_err(|_| {
                    l(
                        "已停止同步，但本机队列清理失败。重新授权前不会重试。",
                        "Sync stopped. Local cleanup failed. No retry before reauthorization.",
                    )
                    .to_owned()
                })?;
                self.notice=l("已撤权并清除本目录待发版本和基线。已写出的版本仍保留。","Access revoked. Pending items and baselines cleared. Published files retained.").into();
            }
            return Ok(());
        }
        let result = session.panel(self, d, ui);
        if !session.paused
            && session.writer.is_none()
            && session.retry.is_none()
            && self.data.sync_log.next(&session.folder.id).is_some()
        {
            ui.request_repaint();
        }
        self.sync = Some(session);
        result
    }
}
impl SyncSession {
    pub(in crate::desktop::studio) fn listed(&mut self, list: Listing) {
        self.listing = Some(list);
    }
    pub(in crate::desktop::studio) fn reviewed(&mut self, review: Box<Review>) {
        self.review = Some(review);
    }
    fn enqueue(&mut self, s: &mut Studio, d: &Desktop, change: Change) -> R<()> {
        let slot = self.slot.clone();
        let mut log = s.data.sync_log.clone();
        log.enqueue(&self.folder.id, slot.clone(), change)?;
        s.save_silent(d, |data| data.sync_log = log)?;
        self.review = None;
        self.deletion = None;
        self.discard = false;
        self.discard_slot = None;
        self.status = format!("{} · {}", l("已加入待发队列", "Queued"), label(&slot));
        Ok(())
    }
    fn panel(&mut self, s: &mut Studio, d: &mut Desktop, ui: &mut Ui<'_>) -> R<()> {
        let id = self.folder.id.clone();
        hint(
            ui,
            l(
                "切页后继续同步。关闭窗口或进入隐私模式会暂停同步，已完成的写入无法撤回。",
                "Sync continues across pages. Closing the window or entering private mode pauses sync. Completed writes remain.",
            ),
        );
        let count = s
            .data
            .sync_log
            .pending
            .iter()
            .filter(|p| p.folder == id)
            .count();
        let state = if self.paused {
            l("已暂停", "Paused")
        } else if self.writer.is_some() {
            l("正在同步", "Writing")
        } else if self.retry.is_some() {
            l("等待重试", "Retry pending")
        } else {
            l("就绪", "Ready")
        };
        ui.text(format!(
            "{state} · {} {count} · {} {} / {}",
            l("本目录待发", "Pending here"),
            l("全部待发", "All pending"),
            s.data.sync_log.pending.len(),
            MAX_PENDING
        ))
        .font_semibold();
        if !self.status.is_empty() {
            hint(ui, &self.status);
        }
        if let Some(at) = self.retry {
            hint(
                ui,
                &format!(
                    "{} {} s",
                    l("下次重试", "Retry in"),
                    at.saturating_duration_since(Instant::now()).as_secs() + 1
                ),
            );
        }
        if self.paused || self.retry.is_some() {
            if button(ui, "继续队列 / 立即重试", "Resume queue / retry now") {
                self.folder.pin().map_err(ioerr)?;
                if count > 0 {
                    s.save_silent(d, |data| {
                        if let Some(first) =
                            data.sync_log.pending.iter_mut().find(|p| p.folder == id)
                        {
                            first.attempts = 0;
                        }
                    })?;
                }
                self.paused = false;
                self.retry = None;
                self.status.clear();
                self.discard = false;
                self.discard_slot = None;
            }
        } else if button(ui, "暂停同步队列", "Pause sync queue") {
            self.stop();
            self.status.clear();
        }
        let mut slots = std::collections::BTreeSet::new();
        for pending in s.data.sync_log.pending.iter().filter(|p| p.folder == id) {
            let record = pending.record()?;
            let action = if record.change.profile().is_some() {
                l("发布", "Publish")
            } else {
                l("删除标记", "Deletion marker")
            };
            hint(
                ui,
                &format!(
                    "{} · {} · {} · {} {}",
                    label(&pending.slot),
                    action,
                    short(&pending.key()),
                    l("失败次数", "Failures"),
                    pending.attempts
                ),
            );
            let key = pending.key();
            if self.inspect.as_ref() == Some(&key) {
                ui.text(&pending.payload).w_fill().text_size(12);
                if button(ui, "收起内容", "Hide payload") {
                    self.inspect = None;
                }
            } else if button(ui, "核对待发内容", "Review pending content") {
                self.inspect = Some(key);
            }
            if self.paused
                && count > 1
                && slots.insert(&pending.slot)
                && button(
                    ui,
                    "移除此方案的待发项…",
                    "Remove pending versions of this profile…",
                )
            {
                self.discard_slot = Some(pending.slot.clone());
                self.discard = false;
            }
        }
        if count > 0 && self.paused {
            if let Some(slot) = self.discard_slot.clone() {
                hint(
                    ui,
                    &format!(
                        "{} · {}",
                        label(&slot),
                        l(
                            "包括依赖它的所有待发版本，已发布的文件不会删除。",
                            "Includes all its dependent pending versions. Published files stay intact."
                        )
                    ),
                );
                if button(
                    ui,
                    "确认移除该方案待发项",
                    "Confirm removing these pending versions",
                ) {
                    s.save(d, |data| {
                        data.sync_log
                            .pending
                            .retain(|p| p.folder != id || p.slot != slot)
                    })?;
                    self.inspect = None;
                    self.discard_slot = None;
                    self.status.clear();
                } else if button(ui, "保留这些版本", "Keep these versions") {
                    self.discard_slot = None;
                }
            } else if self.discard {
                if button(
                    ui,
                    "确认清除本目录的待发版本",
                    "Confirm clearing pending versions here",
                ) {
                    s.save(d, |data| data.sync_log.pending.retain(|p| p.folder != id))?;
                    self.discard = false;
                    self.status.clear();
                }
                if button(ui, "取消清除", "Keep queue") {
                    self.discard = false;
                }
            } else if button(ui, "清除本目录待发…", "Clear pending here…") {
                self.discard = true;
            }
        }
        if field(
            ui,
            l("命名方案 · 可空", "Saved name (optional)"),
            &mut self.slot,
        ) {
            self.deletion = None;
        }
        hint(
            ui,
            l(
                "留空发布当前显示设置。填写已保存方案的完整名称，可在其他设备上合并同名方案。仅支持文字、数字、空格、短横线和下划线。",
                "Leave blank for the active appearance. Enter a saved name to sync that profile. Letters, digits, spaces, hyphens and underscores only.",
            ),
        );
        let profile = if self.slot.is_empty() {
            Some(Profile::snapshot(&d.prefs))
        } else {
            s.data.profiles.get(&self.slot).cloned()
        };
        if !valid_slot(&self.slot) {
            hint(
                ui,
                l(
                    "此名称不能用于同步，请另存为有效的方案名。",
                    "Save the profile under a supported name to sync it.",
                ),
            );
        } else if let Some(profile) = profile {
            if button(ui, "写入独立版本", "Publish separate version") {
                self.enqueue(s, d, Change::Set { profile })?;
            }
        } else {
            hint(
                ui,
                l(
                    "本机没有这个名称的方案。",
                    "No saved profile with this name.",
                ),
            );
        }
        if !self.slot.is_empty()
            && valid_slot(&self.slot)
            && s.data.sync_log.head(&id, &self.slot).is_some()
        {
            if self.deletion.as_ref() == Some(&self.slot) {
                hint(
                    ui,
                    l(
                        "仅发布删除标记。各设备需单独确认移到备份，历史版本不会被删除。",
                        "Publishes a deletion marker only. Each device must approve moving the profile to backup. History remains.",
                    ),
                );
                if button(ui, "确认将删除标记排队", "Queue deletion marker") {
                    self.enqueue(s, d, Change::Delete {})?;
                }
                if button(ui, "取消标记", "Cancel marker") {
                    self.deletion = None;
                }
            } else if button(
                ui,
                "发布命名方案删除标记…",
                "Mark named profile for deletion…",
            ) {
                self.deletion = Some(self.slot.clone());
            }
        }
        if button(ui, "列出远端版本", "List synced versions") {
            self.listing = None;
            self.review = None;
            let folder = self.folder.clone();
            s.task
                .start(move |t| Ok(Answer::SyncList(folder.list(&t)?)))?;
            s.task.kind = JobKind::SyncRead;
        }
        if let Some(list) = &self.listing {
            if list.partial {
                hint(
                    ui,
                    l(
                        "部分结果。最多检查 2000 项并列出最近修改的 64 份版本。",
                        "Partial results. Up to 2,000 entries and the 64 most recently modified versions.",
                    ),
                );
            }
            if list.rows.is_empty() {
                hint(ui, l("目录中没有找到版本。", "No versions found."));
            }
            for (key, text) in &list.rows {
                if ui.button(text).outline().clicked() {
                    self.review = None;
                    let key = key.clone();
                    let folder = self.folder.clone();
                    let heads = s.data.sync_log.heads.get(&id).cloned().unwrap_or_default();
                    let legacy = s.data.sync_bases.get(&id).cloned();
                    let profiles = s.data.profiles.clone();
                    let active = Profile::snapshot(&d.prefs);
                    s.task.start(move |t| {
                        Ok(Answer::SyncReview(Box::new(
                            folder.prepare(key, active, profiles, heads, legacy, &t)?,
                        )))
                    })?;
                    s.task.kind = JobKind::SyncRead;
                }
            }
        }
        self.review_ui(s, d, ui)
    }
}

use super::*;
use flowgo_core::clipboard::{Clipboard, Content, History, Read, Status as ClipStatus};
use flowgo_platform::windows::clipboard as native;
use flowgo_ui::language::tr;
use flowgo_ui::launcher::ClipAction;
use std::sync::Arc;
mod worker;
pub(super) use worker::Answer;
use worker::Job;

#[derive(Default)]
pub(super) struct Clips {
    generation: Generation,
    pub(super) focus: Generation,
    tx: Option<SyncSender<Job>>,
    revision: u32,
    suggestion_revision: u32,
    pub(super) paste: Option<windows::tasks::PasteTarget>,
    history: Arc<History>,
    loading: bool,
    listening: bool,
    failure: Option<&'static str>,
}
impl Drop for Clips {
    fn drop(&mut self) {
        self.generation.cancel();
        self.focus.cancel();
    }
}
impl Clips {
    pub(super) fn status(&self, suggestion: bool) -> ClipStatus {
        ClipStatus {
            count: self.history.rows().len(),
            image_bytes: self.history.image_bytes(),
            listening: self.listening,
            error: self.failure.map(tr),
            suggestion,
        }
    }
    pub(super) fn results(&self, term: &str, p: &Preferences, read_only: bool) -> Results {
        let warning = if p.private {
            Some("隐私模式下已暂停剪贴板历史")
        } else if read_only {
            Some("只读模式下已暂停剪贴板历史")
        } else if !p.clipboard.history {
            Some("请在设置的功能模块中启用剪贴板历史")
        } else {
            None
        };
        let source = if warning.is_some() {
            tr("剪贴板历史")
        } else if self.loading {
            tr("正在打开本机历史…")
        } else if self.listening {
            tr("本机历史 · 7 天内")
        } else {
            tr("本机历史 · 已暂停监听")
        };
        Results {
            source: Some(source),
            warning: warning.or(self.failure).map(tr).map(str::to_owned),
            items: if warning.is_none() {
                flowgo_ui::launcher::clip_targets(&self.history, term, now())
            } else {
                vec![]
            },
            ..Default::default()
        }
    }
    fn send(&mut self, job: Job) -> Result<(), String> {
        if !self.tx.as_ref().is_some_and(|tx| tx.try_send(job).is_ok()) {
            self.failure = Some("剪贴板任务繁忙或已停止，请重试。");
            return Err(tr("剪贴板任务繁忙或已停止，请重试。").into());
        }
        Ok(())
    }
}

impl Desktop {
    fn clip_allowed(&self, read: Read) -> bool {
        self.prefs.onboarded
            && self
                .prefs
                .clipboard
                .permits(read, self.prefs.private, self.read_only)
    }
    fn start_clips(&mut self) -> Result<(), String> {
        if self.clips.tx.is_some() {
            return Ok(());
        }
        let Some(port) = self.port.clone() else {
            return Err(tr("剪贴板服务未就绪。").into());
        };
        let (tx, rx) = mpsc::sync_channel(16);
        let ticket = self.clips.generation.begin();
        let root = self.root.clone();
        let config = self.prefs.clipboard.clone();
        thread::Builder::new()
            .name("flowgo-clipboard".into())
            .spawn(move || worker::run(root, config, ticket, port, rx))
            .map_err(|_| tr("无法启动剪贴板模块。"))?;
        self.clips.tx = Some(tx);
        Ok(())
    }
    pub(super) fn sync_clips(&mut self) {
        self.clips = Default::default();
        if self.prefs.private
            || self.read_only
            || !self.prefs.onboarded
            || !self.prefs.clipboard.suggestions
            || !self.prefs.modules.tools
        {
            self.launcher.revoke_clip_suggestion();
        } else {
            self.launcher.clear_clip_suggestion();
        }
        let stopped = self
            .tray
            .as_mut()
            .is_none_or(|tray| tray.listen_for_clipboard(false).is_ok());
        if !stopped {
            self.clips.failure = Some("系统未确认停止通知，已拒绝后续读取。");
        }
        if self.prefs.private
            || self.read_only
            || !self.prefs.clipboard.history
            || !self.prefs.onboarded
        {
            if matches!(
                route(&self.launcher.effective_query(), &self.prefs),
                Route::Clipboard(_)
            ) {
                self.launcher.prefill(String::new());
            }
            return;
        }
        if self.start_clips().is_err() {
            self.clips.failure = Some("无法启动剪贴板模块。");
            return;
        }
        self.clips.loading = true;
        if self.clip_allowed(Read::Change) {
            if self
                .tray
                .as_mut()
                .is_some_and(|tray| tray.listen_for_clipboard(true).is_ok())
            {
                self.clips.listening = true;
                // Do not ingest a pre-consent value or replay events queued before resume.
                self.clips.revision = native::sequence();
            } else {
                self.clips.failure = Some("未能注册系统剪贴板通知，已暂停采集。");
            }
        }
    }
    pub(super) fn clip_changed(&mut self) {
        if !self.clips.listening || !self.clip_allowed(Read::Change) {
            return;
        }
        let rev = native::sequence();
        if rev == 0 || self.clips.revision == rev {
            return;
        }
        self.clips.revision = rev;
        self.clips.focus.cancel();
        self.launcher.clear_clip_suggestion();
        let _ = self.clips.send(Job::Capture(rev));
    }
    pub(super) fn suggest_clip(&mut self) {
        self.clips.focus.cancel();
        self.launcher.clear_clip_suggestion();
        if !self.launcher.effective_query().is_empty()
            || !self.clip_allowed(Read::Current)
            || !self.prefs.modules.tools
            || self.prefs.home == flowgo_core::Home::Minimal
        {
            return;
        }
        if self.start_clips().is_ok() {
            let focus = self.clips.focus.begin();
            let _ = self.clips.send(Job::Current(native::sequence(), focus));
        }
    }
    pub(super) fn receive_clip(&mut self, answer: Answer) {
        match answer {
            Answer::Suggestion(focus, revision, text) => {
                if focus.current()
                    && self.active
                    && self.clip_allowed(Read::Current)
                    && self.prefs.modules.tools
                    && self.launcher.effective_query().is_empty()
                    && native::sequence() == revision
                {
                    self.clips.suggestion_revision = revision;
                    self.launcher.set_clip_suggestion(text);
                }
                return;
            }
            Answer::History(rows, error) => {
                if !self.prefs.clipboard.history && !self.prefs.clipboard.suggestions {
                    self.clips.tx = None;
                }
                self.clips.history = rows;
                self.clips.loading = false;
                if self.clips.listening || error.is_some() {
                    self.clips.failure = error;
                }
            }
            Answer::Failed => {
                self.clips.loading = false;
                self.clips.listening = false;
                self.clips.tx = None;
                self.clips.failure = Some("本机剪贴板历史不可用，已停止监听。");
                if let Some(tray) = self.tray.as_mut() {
                    let _ = tray.listen_for_clipboard(false);
                }
            }
        }
        if self.active
            && matches!(
                route(&self.launcher.effective_query(), &self.prefs),
                Route::Clipboard(_)
            )
        {
            self.refresh(true);
        }
    }
}

impl Desktop {
    pub(super) fn clip_intent(
        &mut self,
        ui: &mut Ui<'_>,
        action: ClipAction,
    ) -> Result<(), String> {
        match action {
            ClipAction::UseSuggestion => {
                if !self.clip_allowed(Read::Current)
                    || !self.active
                    || !self.launcher.has_clip_suggestion()
                    || !self.prefs.modules.tools
                    || self.clips.suggestion_revision != native::sequence()
                {
                    self.launcher.clear_clip_suggestion();
                    return Err(tr("剪贴板已更新或建议不可用，请重新唤醒。").into());
                }
                self.launcher.open_clip_suggestion();
                Ok(())
            }
            ClipAction::Settings | ClipAction::Clear => {
                self.settings.open_clipboard(action == ClipAction::Clear);
                if let Some(port) = &self.port {
                    port.send(Message::Event(DesktopEvent::Settings));
                }
                Ok(())
            }
            ClipAction::Pause => {
                if self.prefs.private || self.read_only || !self.prefs.clipboard.history {
                    return Err(tr("剪贴板历史已停用。").into());
                }
                let mut next = self.prefs.clone();
                next.clipboard.paused = !next.clipboard.paused;
                self.commit(next)
            }
            ClipAction::Delete(i) | ClipAction::Paste(i) => {
                let hit = self
                    .launcher
                    .results
                    .items
                    .get(i)
                    .cloned()
                    .ok_or(tr("剪贴板记录已更新。"))?;
                self.clip_entry(
                    ui,
                    &hit,
                    if matches!(action, ClipAction::Paste(_)) {
                        OperationKind::Paste
                    } else {
                        OperationKind::Delete
                    },
                )
            }
        }
    }
    pub(super) fn clip_entry(
        &mut self,
        ui: &mut Ui<'_>,
        target: &Target,
        op: OperationKind,
    ) -> Result<(), String> {
        let stale = tr("记录已过期或不可用，请重新选择。");
        if !self.active
            || self.prefs.private
            || self.read_only
            || !self.prefs.clipboard.history
            || !matches!(
                route(&self.launcher.effective_query(), &self.prefs),
                Route::Clipboard(_)
            )
            || !target.destination.is_clip()
            || !self.launcher.results.items.contains(target)
        {
            return Err(stale.into());
        }
        let id = target.id.strip_prefix("temporary:clip:").ok_or(stale)?;
        let entry = self.clips.history.get(id, now()).ok_or(stale)?;
        self.launcher.close_menu();
        match op {
            OperationKind::Delete => return self.clips.send(Job::Remove(id.to_owned())),
            OperationKind::Act(Action::Favorite) => {
                return self.clips.send(Job::Favorite(id.to_owned()));
            }
            OperationKind::Act(Action::Open | Action::Copy) => {
                let tray = self.tray.as_ref().ok_or(tr("剪贴板服务不可用。"))?;
                match &entry.data {
                    Content::Text(s) => tray.copy_text(s),
                    Content::Bitmap {
                        width,
                        height,
                        pixels,
                    } => tray.copy_bitmap(*width, *height, pixels),
                    Content::Files(paths) => {
                        for path in paths {
                            if !windows::fixed_path(path)
                                || path
                                    .parent()
                                    .is_none_or(|p| windows::directory_identity(p).is_err())
                                || std::fs::symlink_metadata(path).is_err()
                            {
                                return Err(tr("文件引用已失效，请从原位置重新复制。").into());
                            }
                        }
                        tray.copy_files(paths)
                    }
                }
                .map_err(|_| tr("无法写入剪贴板，请稍后重试。"))?;
            }
            OperationKind::Paste => {
                let lost = tr("原编辑框已变化或不支持回填，请手动复制。");
                let paste = self.clips.paste.ok_or(lost)?;
                let text = entry.data.text().ok_or(tr("图片不支持纯文本回填。"))?;
                paste
                    .insert(handle(ui).ok_or(lost)?, &text, |p| {
                        self.prefs.clipboard.accepts_owner(p)
                    })
                    .map_err(|_| lost)?;
                self.clips.paste = None;
            }
            _ => return Err(tr("剪贴板记录不支持该操作。").into()),
        }
        self.finish_open(ui, target, false);
        Ok(())
    }
    pub(super) fn edit_clips(
        &mut self,
        event: flowgo_ui::settings::ClipboardEvent,
    ) -> Result<(), String> {
        use flowgo_ui::settings::ClipboardEvent;
        match event {
            ClipboardEvent::Forget => {
                self.clips.focus.cancel();
                self.launcher.clear_clip_suggestion();
                Ok(())
            }
            _ if self.read_only => Err(tr("只读模式下无法修改剪贴板记录。").into()),
            ClipboardEvent::Clear => {
                if self.prefs.private {
                    return Err(tr("请退出隐私模式后再清空历史。").into());
                }
                self.start_clips()?;
                self.clips.send(Job::Clear)
            }
            ClipboardEvent::Exclude(path) => {
                if !windows::fixed_path(&path)
                    || !path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                    || path
                        .parent()
                        .is_none_or(|parent| windows::directory_identity(parent).is_err())
                    || windows::file_identity(&path).is_err()
                {
                    return Err(tr("请选择可核验的本机程序。").into());
                }
                let mut next = self.prefs.clone();
                next.clipboard.excluded.push(path);
                if !next.clipboard.valid() {
                    return Err(tr("程序已排除或超过 64 个排除项。").into());
                }
                self.commit(next)
            }
        }
    }
}

pub(super) enum OperationKind {
    Act(Action),
    Paste,
    Delete,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn suspended_and_inactive_views_never_receive_content() {
        let mut items = History::default();
        items.record(Content::Text("> echo fixture".into()), now());
        let mut clips = Clips::default();
        Arc::make_mut(&mut clips.history).clone_from(&items);
        let mut prefs = Preferences::default();
        assert!(clips.results("", &prefs, false).items.is_empty());
        prefs.clipboard.history = true;
        prefs.clipboard.paused = true;
        assert!(clips.results("", &prefs, true).items.is_empty());
        let result = clips.results("echo", &prefs, false);
        assert_eq!(
            result.items[0].destination,
            Destination::Clip { favorite: false }
        );
        assert!(!result.items[0].persistent());
        prefs.private = true;
        assert!(clips.results("echo", &prefs, false).items.is_empty());
        let ticket = clips.generation.begin();
        let pending = clips.focus.begin();
        drop(clips);
        assert!(!ticket.current() && !pending.current());
    }
}

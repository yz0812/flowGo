//! Ephemeral, bounded per-profile catalogs. Grants are the only durable data.
use super::*;
use flowgo_core::bookmarks::{Bookmarks, Grant, State};
use flowgo_providers::bookmarks::{self, Snapshot};
use flowgo_ui::language::tr;
use flowgo_ui::settings::BookmarkEvent;
use std::sync::Arc;

struct Source {
    catalog: Arc<Catalog>,
    snapshot: Snapshot,
}
pub(super) struct Loaded(Vec<(usize, Result<Source, State>)>);

#[derive(Default)]
pub(super) struct Cache {
    generation: Generation,
    pub(super) states: Vec<State>,
    sources: Vec<Option<Source>>,
}

impl Drop for Cache {
    fn drop(&mut self) {
        self.generation.cancel();
    }
}

impl Cache {
    pub(super) fn catalogs(&self) -> Vec<Arc<Catalog>> {
        self.sources
            .iter()
            .flatten()
            .map(|s| s.catalog.clone())
            .collect()
    }

    pub(super) fn status(&self) -> Option<&'static str> {
        if self.states.contains(&State::Loading) {
            Some(tr("正在读取已授权书签…"))
        } else if self.states.iter().any(|s| !matches!(s, State::Ready(_))) {
            Some(tr("部分书签不可用，请在功能模块中核对"))
        } else {
            None
        }
    }

    fn resolve(&self, grants: &[Grant], item: &Target) -> Option<&str> {
        self.sources.iter().zip(grants).find_map(|(source, grant)| {
            let source = source.as_ref()?;
            if source.catalog.get(&item.id) != Some(item) {
                return None;
            }
            source.snapshot.resolve(grant, &item.id)
        })
    }
}

fn load(grants: Vec<(usize, Grant)>, ticket: &Ticket) -> Loaded {
    let mut batch = Vec::new();
    for (index, grant) in grants {
        if !ticket.current() {
            break;
        }
        let result = bookmarks::load(&grant, ticket).map(|(snapshot, targets)| {
            let catalog = Catalog::new(targets.into_iter().take_while(|_| ticket.current()));
            Source {
                catalog: Arc::new(catalog),
                snapshot,
            }
        });
        batch.push((index, result));
    }
    Loaded(batch)
}

impl Desktop {
    pub(super) fn bookmarks_active(&self) -> bool {
        self.prefs
            .bookmarks
            .active(self.prefs.private, self.read_only)
    }

    pub(super) fn sync_bookmarks(&mut self, refresh: Option<usize>) {
        self.mcp.publish_titles(true, vec![]);
        if refresh.is_none() || !self.bookmarks_active() {
            self.bookmarks = Cache::default();
        }
        let Some(port) = self.port.clone().filter(|_| self.bookmarks_active()) else {
            return;
        };
        let all = &self.prefs.bookmarks.sources;
        let cache = &mut self.bookmarks;
        cache.sources.resize_with(all.len(), || None);
        cache.states.resize(all.len(), State::Loading);
        let mut grants = vec![];
        for (i, grant) in all.iter().enumerate() {
            if refresh.is_none_or(|v| v == i) || cache.states[i] == State::Loading {
                cache.sources[i] = None;
                cache.states[i] = State::Loading;
                grants.push((i, grant.clone()));
            }
        }
        let ticket = cache.generation.begin();
        if thread::Builder::new()
            .name("flowgo-bookmarks".into())
            .spawn(move || {
                let result = load(grants, &ticket);
                if ticket.current() && port.tx.send(Message::Bookmarks(ticket, result)).is_ok() {
                    port.wake.wake();
                }
            })
            .is_err()
        {
            for state in &mut cache.states {
                if *state == State::Loading {
                    *state = State::Unavailable
                }
            }
        }
    }

    pub(super) fn receive_bookmarks(&mut self, loaded: Loaded) {
        if !self.bookmarks_active() {
            return;
        }
        for (index, source) in loaded.0 {
            self.bookmarks.states[index] = match &source {
                Ok(s) => State::Ready(s.catalog.len()),
                Err(e) => *e,
            };
            self.bookmarks.sources[index] = source.ok();
        }
        self.mcp.publish_titles(
            true,
            self.bookmarks
                .sources
                .iter()
                .flatten()
                .flat_map(|s| s.catalog.targets())
                .take(20000)
                .map(|t| t.title.chars().take(200).collect())
                .collect(),
        );
        if self.active {
            self.update_bookmark_results();
        }
    }

    pub(super) fn change_bookmarks(&mut self, event: BookmarkEvent) -> Result<(), String> {
        if self.read_only {
            return Err(tr("只读状态下不能更改授权。").into());
        }
        let mut next = self.prefs.clone();
        let stale = tr("来源已变化，请重新选择。");
        let config = &mut next.bookmarks;
        match event {
            BookmarkEvent::Enable(enabled) => config.enabled = enabled,
            BookmarkEvent::Revoke(grant) => {
                let index = config
                    .sources
                    .iter()
                    .position(|g| *g == grant)
                    .ok_or(stale)?;
                config.sources.remove(index);
            }
            BookmarkEvent::Refresh(grant) if self.bookmarks_active() => {
                let index = config
                    .sources
                    .iter()
                    .position(|g| *g == grant)
                    .ok_or(stale)?;
                if self.bookmarks.states.contains(&State::Loading) {
                    return Err(tr("请等待当前书签读取完成。").into());
                }
                self.sync_bookmarks(Some(index));
                self.refresh(true);
                return Ok(());
            }
            BookmarkEvent::Authorize(browser, profile, path) if config.enabled && !next.private => {
                if config.sources.len() >= Bookmarks::LIMIT {
                    return Err(tr("最多授权 8 个书签来源。").into());
                }
                config
                    .sources
                    .push(bookmarks::authorize(browser, &profile, path).map_err(tr)?);
                if !config.valid() {
                    return Err(tr("该目录已授权，或同一浏览器的配置名重复。").into());
                }
            }
            _ => return Err(tr("当前已暂停读取书签。").into()),
        }
        self.commit(next)
    }

    pub(super) fn prepare_bookmark_action(
        &self,
        item: &Target,
        action: Action,
    ) -> Result<flowgo_actions::Prepared, String> {
        if !self.active
            || !self.bookmarks_active()
            || !matches!(action, Action::Open | Action::Copy)
            || !self.launcher.results.items.contains(item)
        {
            return Err(tr("该书签或操作已不可用。").into());
        }
        let url = self
            .bookmarks
            .resolve(&self.prefs.bookmarks.sources, item)
            .ok_or(tr("书签文件已变化或不可读，请刷新来源后重新选择。"))?;
        let mut resolved = item.clone();
        resolved.destination = Destination::Website(url.into());
        flowgo_actions::prepare(&resolved, action, &[])
            .map_err(|_| tr("无法处理书签，请检查默认浏览器。").into())
    }

    #[cfg(test)]
    pub(super) fn bookmark_action(&self, item: &Target, action: Action) -> Result<Outcome, String> {
        match self.prepare_bookmark_action(item, action)? {
            flowgo_actions::Prepared::Immediate(out) => Ok(out),
            flowgo_actions::Prepared::Launch(pending) => {
                pending
                    .execute()
                    .map_err(|_| tr("无法处理书签，请检查默认浏览器。"))?;
                Ok(Outcome::Opened)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::bookmarks::Browser;
    use std::fs;

    #[test]
    fn only_explicit_current_grants_resolve_and_removal_cancels_inflight_results() -> io::Result<()>
    {
        let root = std::env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&root)?;
        let path = root.join("Bookmarks");
        let data = r#"{"roots":{"other":{"type":"folder","children":[{"type":"url","name":"示例","url":"https://sample.invalid/?private=1"}]}}}"#;
        fs::write(&path, data)?;
        let mut desktop = Desktop::new(
            root.clone(),
            Log::open(root.join("logs")),
            Store::new(&root),
            Preferences::default(),
            None,
            None,
        );
        let grant = BookmarkEvent::Authorize(Browser::Edge, "工作账号".into(), path.clone());
        assert!(desktop.change_bookmarks(grant.clone()).is_err());
        desktop
            .change_bookmarks(BookmarkEvent::Enable(true))
            .unwrap();
        assert!(!desktop.bookmarks_active());
        desktop.change_bookmarks(grant.clone()).unwrap();
        assert!(desktop.change_bookmarks(grant).is_err());
        let owner = desktop.prefs.bookmarks.sources[0].clone();
        let ticket = desktop.bookmarks.generation.begin();
        let result = load(vec![(0, owner.clone())], &ticket);
        desktop.bookmarks.sources.push(None);
        desktop.bookmarks.states.push(State::Loading);
        desktop.receive_bookmarks(result);
        let hit = Catalog::matching_bookmarks(
            desktop.bookmarks.catalogs().iter().map(Arc::as_ref),
            "示例",
            desktop.prefs.search.match_mode,
            1,
            || true,
        )
        .remove(0);
        desktop.active = true;
        assert!(desktop.bookmark_action(&hit, Action::Copy).is_err());
        desktop.launcher.results.items.push(hit.clone());
        assert_eq!(
            desktop.bookmark_action(&hit, Action::Copy).unwrap(),
            Outcome::Copy("https://sample.invalid/?private=1".into())
        );
        assert!(desktop.bookmark_action(&hit, Action::Favorite).is_err());
        fs::write(&path, data.replace("private=1", "private=2"))?;
        assert!(desktop.bookmark_action(&hit, Action::Copy).is_err());
        desktop
            .change_bookmarks(BookmarkEvent::Revoke(owner))
            .unwrap();
        assert!(!ticket.current());
        assert!(desktop.bookmarks.catalogs().is_empty() && desktop.bookmarks.states.is_empty());
        assert!(desktop.bookmark_action(&hit, Action::Copy).is_err());
        assert!(
            desktop.prefs.history.is_empty() && desktop.store.load()?.bookmarks.sources.is_empty()
        );
        assert_eq!(
            fs::read_to_string(path)?,
            data.replace("private=1", "private=2")
        );
        drop(desktop);
        fs::remove_dir_all(root)
    }
}

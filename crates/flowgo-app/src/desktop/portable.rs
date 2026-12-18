//! Portable apps are a derived, in-memory view. The regular app cache and folder
//! watchers never receive index paths. A scope change invalidates pending results.
use super::*;
use flowgo_core::{Discovery, applications::SourceKind, index::IndexSettings};
use flowgo_files::{Entry, Phase, query::Hit};
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::time::Duration;

const PORTABLE_REFRESH_COOLDOWN: Duration = Duration::from_secs(30 * 60);

#[derive(Default)]
pub(super) struct Indexed {
    pub(super) generation: Generation,
    current: Found,
    entries: HashMap<PathBuf, (Entry, Application)>,
    pub(super) busy: bool,
    last_refresh: Option<Instant>,
    logged_problem: bool,
}

#[derive(Default)]
pub(super) struct Found {
    apps: Vec<Application>,
    reports: Vec<SourceReport>,
    entries: HashMap<PathBuf, (Entry, Application)>,
}

fn enabled(p: &Preferences) -> bool {
    p.onboarded && p.indexed_apps && p.discovery != Discovery::Basic && p.files.enabled
}

#[cfg_attr(not(test), allow(dead_code))]
fn collect(files: &FileView, scope: &IndexSettings, ticket: &Ticket) -> Option<Found> {
    collect_with_cache(files, scope, ticket, &HashMap::new())
}

fn collect_with_cache(
    files: &FileView,
    scope: &IndexSettings,
    ticket: &Ticket,
    cached: &HashMap<PathBuf, (Entry, Application)>,
) -> Option<Found> {
    let mut found = Found::default();
    let mut by_id = HashMap::<String, usize>::new();
    if !scope.enabled {
        return Some(found);
    }
    for c in &files.coverage {
        if !ticket.current() {
            return None;
        }
        if !scope.roots.contains(&c.root) {
            continue;
        }
        let mut report = SourceReport {
            kind: SourceKind::Indexed,
            root: c.root.path.clone(),
            refreshed: now(),
            ..Default::default()
        };
        if !c.visible() || c.phase == Phase::Paused {
            report.errors = usize::from(matches!(c.phase, Phase::Offline | Phase::Failed));
            if report.errors > 0 {
                found.reports.push(report);
            }
            continue;
        }
        let root_ok = flowgo_platform::windows::directory_identity(&c.root.path)
            .ok()
            .as_deref()
            == Some(c.root.identity.as_str());
        if !root_ok {
            report.errors += 1;
            found.reports.push(report);
            continue;
        }
        let start = Instant::now();
        let mut checked = 0;
        let mut cancelled = false;
        let _ = c.entries.for_each_extension("exe", |rel, entry| {
            if !ticket.current() {
                cancelled = true;
                return ControlFlow::Break(());
            }
            if !rel
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)))
            {
                return ControlFlow::Continue(());
            }
            let path = c.root.path.join(rel);
            if scope.excludes(&path) {
                return ControlFlow::Continue(());
            }
            if checked >= 4096 {
                report.limited = true;
                return ControlFlow::Break(());
            }
            checked += 1;
            let hit = Hit {
                path,
                root: c.root.identity.clone(),
                entry,
            };
            let app = if let Some((old_entry, cached_app)) = cached.get(&hit.path)
                && *old_entry == entry
            {
                cached_app.clone()
            } else {
                if files.verify_hit(&hit).is_err() {
                    report.errors += 1;
                    return ControlFlow::Continue(());
                }
                let Some(app) = flowgo_providers::indexed_program(&c.root.path, &hit.path) else {
                    return ControlFlow::Continue(());
                };
                if files.verify_hit(&hit).is_err() || flowgo_providers::verify(&app.target).is_err() {
                    report.errors += 1;
                    return ControlFlow::Continue(());
                }
                app
            };
            found.entries.insert(hit.path, (entry, app.clone()));
            report.entries += 1;
            if let Some(&i) = by_id.get(&app.target.id) {
                found.apps[i].sources.extend(app.sources);
            } else {
                by_id.insert(app.target.id.clone(), found.apps.len());
                found.apps.push(app);
            }
            ControlFlow::Continue(())
        });
        if cancelled {
            return None;
        }
        report.elapsed = Some(start.elapsed());
        found.reports.push(report);
    }
    ticket.current().then_some(found)
}

impl Indexed {
    fn replace(&mut self, mut next: Found) {
        let known: HashMap<_, _> = self
            .current
            .apps
            .iter()
            .flat_map(|app| {
                app.sources
                    .iter()
                    .map(move |src| (&src.path, (&app.target.id, app.changed)))
            })
            .collect();
        let seen: HashMap<_, _> = self
            .current
            .apps
            .iter()
            .map(|a| (&a.target.id, a.metadata.first_seen))
            .collect();
        for app in &mut next.apps {
            if let Some(stamp) = seen.get(&app.target.id) {
                app.metadata.first_seen = *stamp;
            }
            app.changed = app.sources.iter().any(|s| {
                known
                    .get(&s.path)
                    .is_some_and(|(old, changed)| *changed || **old != app.target.id)
            });
        }
        self.entries = std::mem::take(&mut next.entries);
        self.current = next;
        self.busy = false;
    }

    fn detach(apps: &mut Vec<Application>, reports: &mut Vec<SourceReport>) {
        reports.retain(|r| r.kind != SourceKind::Indexed);
        apps.retain_mut(|app| {
            app.sources.retain(|s| s.kind != SourceKind::Indexed);
            !app.sources.is_empty()
        });
    }

    pub(super) fn attach(&self, apps: &mut Vec<Application>, reports: &mut Vec<SourceReport>) {
        if self.busy {
            return;
        }
        reports.extend_from_slice(&self.current.reports);
        if self.current.apps.is_empty() {
            return;
        }
        let by_id: HashMap<_, _> = apps
            .iter()
            .enumerate()
            .map(|(i, a)| (a.target.id.clone(), i))
            .collect();
        for app in &self.current.apps {
            if let Some(&i) = by_id.get(&app.target.id) {
                apps[i].sources.extend_from_slice(&app.sources);
            } else {
                apps.push(app.clone());
            }
        }
    }
}

impl Desktop {
    fn rebuild_indexed_catalog(&mut self) {
        if self.active && self.has_mixed_query() {
            // Apply discoveries to the next query without restarting active workers.
            self.rebuild_catalog(now());
        } else {
            self.rebuild();
        }
    }

    pub(super) fn refresh_indexed_apps_if_due(&mut self) {
        if self.indexed.busy {
            return;
        }
        if self
            .indexed
            .last_refresh
            .is_some_and(|t| t.elapsed() < PORTABLE_REFRESH_COOLDOWN)
        {
            return;
        }
        self.refresh_indexed_apps(false);
    }

    pub(super) fn refresh_indexed_apps(&mut self, reset: bool) {
        let ticket = self.indexed.generation.begin();
        let active = !self.read_only && !self.index_paused && enabled(&self.prefs);
        if reset || !active {
            self.indexed.current = Found::default();
            self.indexed.entries.clear();
            self.indexed.logged_problem = false;
        }
        self.indexed.busy = false;
        if (reset || !active) && self.reports.iter().any(|r| r.kind == SourceKind::Indexed) {
            Indexed::detach(&mut self.applications, &mut self.reports);
            if reset {
                self.rebuild();
            } else {
                self.rebuild_indexed_catalog();
            }
        }
        if !active || self.files.coverage.is_empty() {
            return;
        }
        let Some(port) = self.port.clone() else {
            return;
        };
        let files = self.files.clone();
        let scope = self.prefs.files.clone();
        let cached = if reset {
            HashMap::new()
        } else {
            self.indexed.entries.clone()
        };
        self.indexed.busy = true;
        self.indexed.last_refresh = Some(Instant::now());
        let result = thread::Builder::new()
            .name("flowgo-portable".into())
            .spawn(move || {
                if let Some(found) = collect_with_cache(&files, &scope, &ticket, &cached)
                    && ticket.current()
                    && port.tx.send(Message::Indexed(ticket, found)).is_ok()
                {
                    port.wake.wake();
                }
            });
        if let Err(e) = result {
            self.indexed.busy = false;
            self.source_start_failure("无法读取已授权索引", &e);
        }
    }

    pub(super) fn publish_indexed(&mut self, found: Found) {
        if !enabled(&self.prefs) || self.index_paused || self.read_only {
            return;
        }
        let has_problem = found.reports.iter().any(|r| r.errors != 0 || r.limited);
        if has_problem && !self.indexed.logged_problem {
            self.log.writer().record(Event::failure(
                Module::Provider,
                Stage::Scan,
                Code::SourceUnavailable,
                None,
            ));
        }
        self.indexed.logged_problem = has_problem;
        self.indexed.replace(found);
        Indexed::detach(&mut self.applications, &mut self.reports);
        self.indexed
            .attach(&mut self.applications, &mut self.reports);
        self.rebuild_indexed_catalog();
    }

    pub(super) fn check_app_source(&self, item: &Target) -> Result<(), String> {
        if !item.id.starts_with("app:") {
            return Ok(());
        }
        let app = self
            .applications
            .iter()
            .find(|a| a.target.id == item.id && a.target.destination == item.destination)
            .ok_or(tr("应用已移除，请刷新后重试。"))?;
        if app.sources.iter().any(|s| s.kind != SourceKind::Indexed) {
            return Ok(());
        }
        if enabled(&self.prefs)
            && !self.read_only
            && !self.index_paused
            && !self.prefs.files.excludes(&app.program)
            && self.files.coverage.iter().any(|c| {
                if !self.prefs.files.roots.contains(&c.root)
                    || !c.visible()
                    || c.phase == Phase::Paused
                {
                    return false;
                }
                let Ok(rel) = app.program.strip_prefix(&c.root.path) else {
                    return false;
                };
                c.entries.get(rel).is_some_and(|entry| {
                    self.files
                        .verify_hit(&Hit {
                            root: c.root.identity.clone(),
                            path: app.program.clone(),
                            entry,
                        })
                        .is_ok()
                })
            })
        {
            return Ok(());
        }
        Err(tr("此应用的索引授权或文件已变化，请刷新后重新核对。").into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_files::{Coverage, authorize, scan};
    use std::{fs, sync::Arc};

    #[test]
    fn only_visible_authorized_hits_survive_and_revocation_is_immediate() -> io::Result<()> {
        let base = std::env::temp_dir().join(Operation::begin().id());
        let root = base.join("apps");
        let private = base.join("private");
        let dir = root.join("Example");
        fs::create_dir_all(&dir)?;
        fs::create_dir(&private)?;
        let exe = dir.join("Example.exe");
        let extra = dir.join("other.exe");
        let link = root.join("outside.lnk");
        fs::write(&exe, b"portable")?;
        fs::write(&link, b"never resolve")?;
        let mut p = Preferences {
            onboarded: true,
            discovery: Discovery::Smart,
            shortcuts: false,
            source_options: Default::default(),
            ..Default::default()
        };
        let grant = authorize(&root, "apps", &p.files, &private)?;
        p.files.roots.push(grant.clone());
        p.files.enabled = true;
        assert!(!enabled(&p));
        p.indexed_apps = true;
        assert!(enabled(&p));
        let mut view = FileView::default();
        view.coverage.push(Coverage {
            root: grant.clone(),
            phase: Phase::Ready,
            verified: false,
            watching: false,
            visited: 3,
            updated: now(),
            entries: Arc::new(scan(&root)?),
        });
        // A later file cannot be discovered until the index itself publishes it.
        fs::write(&extra, b"not in snapshot")?;
        let job = Generation::default();
        let token = job.begin();
        let gather = |v: &FileView, p: &Preferences| collect(v, &p.files, &token).unwrap();
        assert!(gather(&view, &p).apps.is_empty());
        view.coverage[0].verified = true;
        p.files.excluded.push(dir.clone());
        assert!(gather(&view, &p).apps.is_empty());
        p.files.excluded.clear();
        let found = gather(&view, &p);
        assert_eq!(found.apps.len(), 1);
        assert_eq!(found.apps[0].state(&p), AppState::Included);
        let target = found.apps[0].target.clone();
        let mut desktop = Desktop::new(
            private.clone(),
            Log::open(private.join("logs")),
            Store::new(&private),
            p.clone(),
            None,
            None,
        );
        desktop.files = view.clone();
        desktop.publish_indexed(found);
        desktop.check_app_source(&target).unwrap();
        let mut regular = flowgo_providers::inspect_program(&exe)?;
        regular.sources[0].kind = SourceKind::Folder;
        regular.sources[0].root = dir.clone();
        let mut entries = vec![regular];
        let mut reports = vec![];
        desktop.indexed.attach(&mut entries, &mut reports);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].sources.len(), 2);
        Indexed::detach(&mut entries, &mut reports);
        assert_eq!(entries[0].sources.len(), 1);
        assert_eq!(entries[0].sources[0].kind, SourceKind::Folder);
        let old = dir.join("old.tmp");
        fs::rename(&exe, &old)?;
        fs::write(&exe, b"another file")?;
        assert!(desktop.check_app_source(&target).is_err());
        assert!(gather(&view, &p).apps.is_empty());
        view.coverage[0].entries = Arc::new(scan(&root)?);
        desktop.files = view.clone();
        desktop.publish_indexed(gather(&view, &p));
        let changed = desktop
            .applications
            .iter()
            .find(|a| a.program == exe)
            .unwrap();
        assert!(changed.changed && changed.state(&p) == AppState::Included);
        let in_flight = desktop.indexed.generation.begin();
        p.files.revoke(&grant.identity);
        desktop.commit(p.clone()).unwrap();
        assert!(!in_flight.current());
        assert!(desktop.applications.is_empty());
        assert!(desktop.check_app_source(&target).is_err());
        assert!(gather(&view, &p).apps.is_empty());
        job.cancel();
        assert!(collect(&view, &p.files, &token).is_none());
        assert!(!private.join("applications-v1.cache").exists());
        drop(desktop);
        for file in [old, exe, extra, link, private.join("config/settings.json")] {
            fs::remove_file(file)?;
        }
        for folder in [
            dir,
            root,
            private.join("config"),
            private.join("logs"),
            private,
            base,
        ] {
            if folder.exists() {
                fs::remove_dir(folder)?;
            }
        }
        Ok(())
    }
}

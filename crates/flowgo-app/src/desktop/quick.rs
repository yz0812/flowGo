//! A binding save is the only operation that can grant automatic execution.
use super::{Desktop, Preferences, Target};
use flowgo_core::{
    applications::{Application, Scope, SourceKind},
    quick::Grant,
};
use flowgo_ui::language::tr;

const CHANGED: &str = "极速执行目标或授权已变化，请重新核对绑定。";

fn source_allowed(app: &Application, p: &Preferences) -> bool {
    app.sources.iter().any(|source| match source.kind {
        SourceKind::Folder => {
            p.folders.contains(&source.root)
                && Scope {
                    root: source.root.clone(),
                    kind: source.kind,
                    rule: p.folder_rule(&source.root),
                }
                .retains(source)
                && p.folder_rule(&source.root).enabled
        }
        SourceKind::Manual => p.manual_apps.get(&app.target.id) == Some(&source.path),
        SourceKind::Indexed => {
            p.indexed_apps
                && p.files.enabled
                && !p.files.excludes(&app.program)
                && p.files
                    .roots
                    .iter()
                    .any(|r| app.program.starts_with(&r.path))
        }
        SourceKind::Registered => p.source_options.registered,
        SourceKind::Running => p.source_options.running,
        SourceKind::ProgramFiles => p.source_options.program_files,
        SourceKind::UserPrograms => p.source_options.user_programs,
        SourceKind::Shortcuts => p.shortcuts,
        SourceKind::Pinned => p.source_options.pinned,
        _ => false,
    })
}

impl Desktop {
    pub(super) fn quick_launch(
        &mut self,
        ui: &mut super::Ui<'_>,
        request: &flowgo_ui::launcher::QuickRequest,
    ) -> Result<(), String> {
        let Some(window) = super::handle(ui) else {
            return Ok(());
        };
        if !self.active
            || !ui.window_focused()
            || !self.launcher.quick_current(&self.prefs, request)
        {
            return Ok(());
        }
        let item = self.verify_grant(&self.prefs, &request.name, &request.grant)?;
        super::windows::require_unelevated().map_err(|_| tr("请在普通权限下使用极速执行。"))?;
        match self.dispatch_program(
            &item,
            super::Action::Open,
            vec![],
            false,
            super::task_windows::Input::Quick(window),
        )? {
            super::task_windows::DispatchOutcome::Picker => (),
            super::task_windows::DispatchOutcome::Activated => {
                self.finish_open(ui, &item, true);
            }
            super::task_windows::DispatchOutcome::Launch(prepared) => {
                self.finish_open(ui, &item, true);
                self.run_prepared_program(prepared)?;
            }
        }
        Ok(())
    }

    fn current_grant(&self, p: &Preferences, name: &str, grant: &Grant) -> bool {
        p.grant_valid(name, grant)
            && p.quick_target(name, &self.applications).as_ref() == Ok(&grant.target)
            && self
                .applications
                .iter()
                .any(|app| app.target.id == grant.target.program_id && source_allowed(app, p))
    }

    pub(super) fn verify_grant(
        &self,
        p: &Preferences,
        name: &str,
        grant: &Grant,
    ) -> Result<Target, String> {
        if self.read_only || !self.current_grant(p, name, grant) {
            return Err(tr(CHANGED).into());
        }
        let item = self
            .catalog
            .get(&grant.target.id)
            .filter(|t| grant.target.matches(t))
            .ok_or(tr(CHANGED))?;
        let app = self
            .applications
            .iter()
            .find(|app| app.target.id == grant.target.program_id)
            .ok_or(tr(CHANGED))?;
        self.check_app_source(&app.target)?;
        flowgo_providers::verify(&app.target).map_err(|_| tr(CHANGED))?;
        Ok(item.clone())
    }

    pub(super) fn prepare_grants(
        &self,
        next: &mut Preferences,
        binding: bool,
    ) -> Result<(), String> {
        next.prune_quick();
        let previous = &self.prefs.parameter_aliases;
        let mut params = std::mem::take(&mut next.parameter_aliases);
        params.retain(|name, id| binding || previous.get(name) == Some(id));
        if binding {
            for (name, id) in &params {
                if previous.get(name) == Some(id) {
                    continue;
                }
                const STALE: &str = "空格传参目标已变化，请重新核对绑定。";
                if next
                    .parameter_target(name, &self.applications)
                    .map_err(tr)?
                    != id
                {
                    return Err(tr(STALE).into());
                }
                let program = self
                    .catalog
                    .get(id)
                    .filter(|t| t.configurable)
                    .ok_or(tr(STALE))?;
                self.check_app_source(program)?;
                if let Some(profile) = next.launch_profiles.get(id) {
                    let app = self.profile_app(profile)?;
                    flowgo_actions::verify_profile(app, next, profile)
                        .map_err(|(hint, _)| tr(hint))?;
                } else {
                    flowgo_providers::verify(program).map_err(|_| tr(STALE))?;
                }
            }
        }
        next.parameter_aliases = params;
        if next.quick_aliases.is_empty() {
            return Ok(());
        }
        let old = &self.prefs;
        let changed_sources = !old.same_folder_scan(next)
            || old.source_options != next.source_options
            || old.shortcuts != next.shortcuts
            || old.manual_apps != next.manual_apps
            || old.indexed_apps != next.indexed_apps
            || old.files != next.files
            || old.discovery != next.discovery
            || old.display_rules != next.display_rules
            || old.approved_apps != next.approved_apps;
        let mut grants = std::mem::take(&mut next.quick_aliases);
        if binding {
            for (name, grant) in &grants {
                if old.quick_aliases.get(name) != Some(grant) {
                    self.verify_grant(next, name, grant)?;
                }
            }
        }
        grants.retain(|name, grant| {
            (binding || old.quick_aliases.get(name) == Some(grant))
                && old.primary_sources.get(&grant.target.program_id)
                    == next.primary_sources.get(&grant.target.program_id)
                && (!changed_sources || self.current_grant(next, name, grant))
        });
        next.quick_aliases = grants;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{Log, Store};
    use flowgo_core::{launch::new_id, quick::Trigger};
    use std::{fs, io};

    #[test]
    fn grants_only_come_from_a_live_binding_and_never_follow_replacement() -> io::Result<()> {
        let root = std::env::temp_dir().join(new_id().replace(':', "-"));
        fs::create_dir(&root)?;
        let path = root.join("SynthTerm.exe");
        fs::write(&path, b"fixture")?;
        let app = flowgo_providers::inspect_program(&path)?;
        let id = app.target.id.clone();
        let mut p = Preferences::default();
        p.manual_apps.insert(id.clone(), path.clone());
        p.approved_apps.insert(id.clone());
        p.aliases.insert("vm".into(), vec![id.clone()]);
        let mut desk = Desktop::new(
            root.clone(),
            Log::open(root.join("logs")),
            Store::new(&root),
            p,
            None,
            None,
        );
        desk.applications.push(app);
        desk.rebuild();
        let mut consent = desk.prefs.clone();
        consent.parameter_aliases.insert("vm".into(), id.clone());
        desk.commit(consent.clone()).unwrap();
        assert!(desk.prefs.parameter_aliases.is_empty());
        desk.commit_settings(consent.clone(), true).unwrap();
        assert_eq!(desk.store.load()?.parameter_aliases["vm"], id);
        let mut next = desk.prefs.clone();
        next.parameter_aliases.clear();
        desk.commit(next.clone()).unwrap();
        let grant = Grant {
            target: next.quick_target("vm", &desk.applications).unwrap(),
            trigger: Trigger::Immediate,
        };
        next.quick_aliases.insert("vm".into(), grant.clone());
        desk.commit(next.clone()).unwrap();
        assert!(desk.prefs.quick_aliases.is_empty());
        desk.commit_settings(next.clone(), true).unwrap();
        assert_eq!(desk.store.load()?.quick_aliases["vm"], grant);
        let mut revoked = next.clone();
        revoked.manual_apps.clear();
        desk.prepare_grants(&mut revoked, false).unwrap();
        assert!(revoked.quick_aliases.is_empty());
        let mut conflict = next.clone();
        conflict.aliases.insert("vms".into(), vec![id]);
        desk.commit(conflict).unwrap();
        assert!(desk.prefs.quick_aliases.is_empty());
        fs::rename(&path, root.join("old.exe"))?;
        fs::write(&path, b"replacement")?;
        assert!(desk.commit_settings(next, true).is_err());
        assert!(desk.commit_settings(consent, true).is_err());
        assert!(desk.store.load()?.quick_aliases.is_empty());
        assert!(desk.prefs.history.is_empty());
        drop(desk);
        fs::remove_dir_all(root)
    }
}

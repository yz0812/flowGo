//! Edits are isolated from the autosaved preferences until a single explicit commit.
use crate::language::{self, tr};
mod environment;
mod view;

use super::{Application, Manager, Preferences, bind_aliases};
use crate::settings::{
    LaunchTab, Settings,
    bindings::{Bindings, Origin},
};
use flowgo_actions::{arguments, display_arguments};
use flowgo_core::launch::{LaunchProfile, ProcessEnvironment, new_id};
use std::path::PathBuf;

#[derive(Clone, PartialEq)]
struct Draft {
    id: Option<String>,
    profile: LaunchProfile,
    aliases: String,
    favorite: bool,
    args: String,
    variable: &'static str,
    cwd: String,
    prepend: String,
    append: String,
}

fn path_text(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.to_string_lossy())
        .collect::<Vec<_>>()
        .join(";")
}
fn paths(text: &str) -> Vec<PathBuf> {
    text.split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

impl Draft {
    fn new(app: &Application, p: &Preferences) -> Self {
        let profile = LaunchProfile {
            dynamic: false,
            application: app.target.id.clone(),
            program_id: app.program_id.clone().unwrap_or_default(),
            name: String::new(),
            arguments: vec![],
            working_dir: None,
            environment: ProcessEnvironment::default(),
            independent: true,
            policy: Default::default(),
        };
        // A configured launch runs the verified EXE. Seed the explicit fields from the shortcut.
        let args = p
            .arguments
            .get(&app.target.id)
            .map_or_else(|| app.arguments.clone(), |v| display_arguments(v));
        Self {
            id: None,
            profile,
            aliases: String::new(),
            favorite: false,
            args,
            variable: "app_dir",
            cwd: app.working_dir.to_string_lossy().into_owned(),
            prepend: String::new(),
            append: String::new(),
        }
    }
    fn edit(id: &str, v: &LaunchProfile, p: &Preferences, copy: bool) -> Self {
        let mut profile = v.clone();
        if copy {
            profile.environment.credentials.clear();
            profile.name = language::copy_profile(
                &profile
                    .name
                    .chars()
                    .take(if language::english() { 59 } else { 61 })
                    .collect::<String>(),
            );
        }
        Self {
            id: (!copy).then(|| id.into()),
            aliases: if copy {
                String::new()
            } else {
                p.aliases_for(id).collect::<Vec<_>>().join(", ")
            },
            favorite: !copy && p.favorite(id),
            args: display_arguments(&v.arguments),
            variable: if v.arguments.iter().any(|v| v.contains("{clipboard}")) {
                "clipboard"
            } else {
                "app_dir"
            },
            cwd: v
                .working_dir
                .as_ref()
                .map(|x| x.to_string_lossy().into_owned())
                .unwrap_or_default(),
            prepend: path_text(&v.environment.prepend),
            append: path_text(&v.environment.append),
            profile,
        }
    }
    fn insert_variable(&mut self) {
        if !self.args.is_empty() && !self.args.ends_with(char::is_whitespace) {
            self.args.push(' ');
        }
        self.args.push('{');
        self.args.push_str(self.variable);
        self.args.push('}');
    }
    fn value(&self) -> Result<LaunchProfile, String> {
        let mut v = self.profile.clone();
        v.name = v.name.trim().to_owned();
        v.arguments = arguments(&self.args).map_err(|_| tr("请检查启动参数的长度和双引号。"))?;
        let dir = self.cwd.trim();
        v.working_dir = (!dir.is_empty()).then(|| dir.into());
        v.environment.prepend = paths(&self.prepend);
        v.environment.append = paths(&self.append);
        v.validate().map_err(tr)?;
        Ok(v)
    }
    fn apply(&self, p: &Preferences) -> Result<(Preferences, String), String> {
        self.apply_as(p, self.id.clone().unwrap_or_else(new_id))
    }
    fn apply_as(&self, p: &Preferences, id: String) -> Result<(Preferences, String), String> {
        let v = self.value()?;
        v.effective(p).map_err(tr)?;
        if let Some(id) = &self.id
            && !p.launch_profiles.get(id).is_some_and(|old| {
                old.application == v.application && old.program_id == v.program_id
            })
        {
            return Err(tr("原配置已变化，请重新选择。").into());
        }
        if p.profiles_for(&v.application)
            .any(|(key, x)| key != id && x.name.to_lowercase() == v.name.to_lowercase())
        {
            return Err(tr("同一应用已有此配置名称，请换一个名称。").into());
        }
        let mut next = p.clone();
        bind_aliases(&mut next, &id, &self.aliases)?;
        if self.favorite != next.favorite(&id) {
            next.toggle_favorite(&id);
        }
        next.launch_profiles.insert(id.clone(), v);
        Ok((next, id))
    }
}

pub(in crate::settings) struct Profiles {
    draft: Draft,
    tab: LaunchTab,
    group_editor: Option<environment::Editor>,
    delete: Option<String>,
    note: Option<String>,
    error: Option<String>,
}

impl Profiles {
    pub(super) fn new(app: &Application, p: &Preferences, selected: Option<&str>) -> Self {
        let found = selected
            .and_then(|id| {
                p.launch_profiles
                    .get(id)
                    .filter(|v| v.matches(app))
                    .map(|v| (id, v))
            })
            .or_else(|| {
                p.profiles_for(&app.target.id)
                    .filter(|(_, v)| v.matches(app))
                    .min_by_key(|(id, v)| (!p.favorite(id), &v.name))
            });
        let draft = found.map_or_else(
            || Draft::new(app, p),
            |(id, v)| Draft::edit(id, v, p, false),
        );
        Self {
            draft,
            tab: LaunchTab::Basic,
            group_editor: None,
            delete: None,
            note: None,
            error: None,
        }
    }
    fn replace(&mut self, draft: Draft) {
        self.draft = draft;
        self.tab = LaunchTab::Basic;
        self.group_editor = None;
        self.delete = None;
        self.note = None;
        self.error = None;
    }
    pub(in crate::settings) fn section(&self) -> &'static str {
        if self.group_editor.is_some() {
            return tr("管理环境组");
        }
        match self.tab {
            LaunchTab::Basic => tr("启动配置"),
            LaunchTab::Environment => tr("进程环境"),
            LaunchTab::Policy => tr("窗口与权限"),
        }
    }
}

impl Settings {
    pub fn open_launch_profiles(
        &mut self,
        app: &Application,
        selected: Option<&str>,
        args: Option<String>,
        tab: LaunchTab,
    ) {
        self.reset_app_editor();
        self.page = 5;
        self.filter.clear();
        self.error = None;
        self.saved = false;
        self.manager.select(app, &self.draft);
        let mut page = Profiles::new(app, &self.draft, selected);
        if let Some(text) = args {
            let mut draft = selected
                .and_then(|id| {
                    self.draft
                        .launch_profiles
                        .get(id)
                        .filter(|v| v.matches(app))
                        .map(|v| Draft::edit(id, v, &self.draft, true))
                })
                .unwrap_or_else(|| Draft::new(app, &self.draft));
            draft.args = text;
            draft.profile.dynamic = false;
            page.replace(draft);
        }
        page.tab = tab;
        self.manager.profiles = Some(page);
    }

    fn launch_page(&self) -> Result<&Profiles, String> {
        self.manager
            .profiles
            .as_ref()
            .ok_or_else(|| tr("请先选择应用。").into())
    }
    pub fn launch_draft(&self) -> Result<LaunchProfile, String> {
        self.launch_page()?.draft.value()
    }
    pub fn launch_candidate(&self, p: &Preferences) -> Result<(Preferences, String), String> {
        let draft = &self.launch_page()?.draft;
        if let Some(page) = &self.manager.bindings
            && let Some(id) = page.profile_id()
        {
            if draft.id.as_ref().is_some_and(|old| old != id) {
                return Err(tr("启动配置已变化，请重新选择。").into());
            }
            draft.apply_as(&page.merge(p)?, id.into())
        } else {
            draft.apply(p)
        }
    }
    pub(in crate::settings) fn stage_launch_conflicts(&mut self) -> bool {
        let Some(page) = &self.manager.profiles else {
            return false;
        };
        let draft = &page.draft;
        let Ok(v) = draft.value() else {
            return false;
        };
        let id = draft.id.clone().unwrap_or_else(new_id);
        let label = Some((v.name, language::profile_arguments(v.arguments.len())));
        self.manager.bindings =
            Bindings::conflicts(&self.draft, &draft.aliases, &id, Origin::Profile, label);
        self.manager.bindings.is_some()
    }
    pub fn delete_candidate(&self, p: &Preferences) -> Result<(Preferences, String), String> {
        let page = self.launch_page()?;
        let id = page.delete.as_ref().ok_or(tr("请确认要删除的配置。"))?;
        let mut next = p.clone();
        if !p
            .launch_profiles
            .get(id)
            .is_some_and(|v| v.application == page.draft.profile.application)
            || !next.remove_profile(id)
        {
            return Err(tr("配置已变化，请重新选择。").into());
        }
        Ok((next, id.clone()))
    }
    pub fn finish_launch(&mut self, result: Result<Option<String>, String>, apps: &[Application]) {
        if let Some(binding) = &mut self.manager.bindings {
            if let Err(e) = &result {
                binding.error = Some(e.clone());
                return;
            }
            self.manager.bindings = None;
        }
        let Some(page) = &mut self.manager.profiles else {
            return;
        };
        page.error = None;
        page.note = None;
        match result {
            Err(e) => page.error = Some(e),
            Ok(None) => page.note = Some(tr("已请求测试启动，草稿未保存。").into()),
            Ok(Some(id)) => {
                page.delete = None;
                if let Some(v) = self.draft.launch_profiles.get(&id) {
                    page.draft = Draft::edit(&id, v, &self.draft, false);
                    page.note = Some(tr("启动配置已保存。").into());
                } else {
                    if page.draft.id.as_ref() == Some(&id) {
                        let Some(app) = apps.iter().find(|a| page.draft.profile.matches(a)) else {
                            self.manager.profiles = None;
                            return;
                        };
                        *page = Profiles::new(app, &self.draft, None);
                    }
                    page.note = Some(tr("已删除配置及其别名、收藏和历史。").into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::launch::Variable;
    pub(super) fn sample() -> (Preferences, String) {
        let mut p = Preferences::default();
        let id = new_id();
        p.launch_profiles.insert(
            id.clone(),
            LaunchProfile {
                dynamic: false,
                application: "app:a".into(),
                program_id: "app:exe".into(),
                name: "工作区".into(),
                arguments: vec!["".into(), "a b".into(), "项目甲\\".into()],
                working_dir: Some(r"C:\甲".into()),
                environment: ProcessEnvironment {
                    prepend: vec![r"C:\bin".into()],
                    ..Default::default()
                },
                independent: false,
                policy: Default::default(),
            },
        );
        p.aliases.insert("term".into(), vec![id.clone()]);
        p.toggle_favorite(&id);
        (p, id)
    }
    #[test]
    fn dynamic_is_explicit_and_insertion_changes_only_the_draft() {
        let (mut p, id) = sample();
        let v = p.launch_profiles.get_mut(&id).unwrap();
        v.arguments = vec!["{not_a_variable}".into()];
        let mut edit = Draft::edit(&id, &p.launch_profiles[&id], &p, false);
        assert_eq!(edit.value().unwrap().arguments, ["{not_a_variable}"]);
        edit.profile.dynamic = true;
        assert!(edit.value().is_err());
        edit.args = "--name".into();
        edit.insert_variable();
        let profile = edit.value().unwrap();
        assert!(profile.dynamic);
        assert_eq!(profile.arguments, ["--name", "{app_dir}"]);
        assert!(!p.launch_profiles[&id].dynamic);
    }
    #[test]
    fn copying_keeps_shared_group_but_requires_an_explicit_credential_binding() {
        use flowgo_core::launch::{CredentialRef, EnvironmentGroup};
        let (mut p, id) = sample();
        let key = EnvironmentGroup::new_id();
        p.save_group(
            key.clone(),
            EnvironmentGroup {
                name: "示例".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let v = p.launch_profiles.get_mut(&id).unwrap();
        v.environment.group = Some(key.clone());
        v.environment.credentials.push(CredentialRef {
            name: "DEMO".into(),
            reference: "fixture".into(),
        });
        let copy = Draft::edit(&id, &p.launch_profiles[&id], &p, true);
        assert!(copy.profile.environment.credentials.is_empty());
        let (next, _) = copy.apply(&p).unwrap();
        assert_eq!(next.group_usage(&key), 2);
        assert_eq!(next.launch_profiles[&id].environment.credentials.len(), 1);
        assert!(next.valid_profiles());
    }
    #[test]
    fn policy_validation_preserves_the_original_draft_and_copy() {
        use flowgo_core::launch::{WindowMode, WindowState};
        let (p, id) = sample();
        let mut d = Draft::edit(&id, &p.launch_profiles[&id], &p, false);
        d.profile.policy.administrator = true;
        assert!(d.apply(&p).is_err());
        assert!(!p.launch_profiles[&id].policy.administrator);
        d.profile.policy.administrator = false;
        d.profile.policy.mode = WindowMode::Choose;
        d.profile.policy.state = WindowState::Maximized;
        let (next, _) = d.apply(&p).unwrap();
        let copy = Draft::edit(&id, &next.launch_profiles[&id], &next, true);
        assert_eq!(copy.value().unwrap().policy, d.profile.policy);
        d.profile.policy.mode = WindowMode::Only;
        assert!(d.value().is_err());
    }
    #[test]
    fn editing_is_atomic_and_copy_has_no_shared_bindings() {
        let (p, id) = sample();
        let v = &p.launch_profiles[&id];
        let mut d = Draft::edit(&id, v, &p, false);
        assert_eq!(d.value().unwrap(), *v);
        assert_eq!(d.apply(&p).unwrap(), (p.clone(), id.clone()));
        d.args = "\"".into();
        assert!(d.apply(&p).is_err());
        let mut copy = Draft::edit(&id, v, &p, true);
        assert!(!copy.favorite && copy.aliases.is_empty());
        copy.aliases = "TERM".into();
        assert!(copy.apply(&p).is_err());
        copy.aliases = "copy，副本".into();
        let (mut next, new) = copy.apply(&p).unwrap();
        assert_ne!(new, id);
        assert_eq!(next.launch_profiles[&new].arguments, v.arguments);
        assert_eq!(next.aliases["term"], std::slice::from_ref(&id));
        assert_eq!(next.aliases["副本"], [new]);
        assert!(next.valid_profiles() && next.remove_profile(&id));
        assert!(Draft::edit(&id, v, &p, false).apply(&next).is_err());
    }
    #[test]
    fn conflicting_copy_can_cancel_or_commit_the_whole_profile_and_alias() {
        let (p, id) = sample();
        let mut settings = Settings::for_prefs(&p);
        let mut draft = Draft::edit(&id, &p.launch_profiles[&id], &p, true);
        draft.aliases = "term,copy".into();
        settings.manager.profiles = Some(Profiles {
            draft,
            tab: LaunchTab::Basic,
            group_editor: None,
            delete: None,
            note: None,
            error: None,
        });
        settings.page = 5;
        assert!(settings.stage_launch_conflicts());
        assert!(settings.leave_subpage());
        assert_eq!(settings.draft, p);
        assert!(settings.manager.profiles.is_some() && settings.manager.bindings.is_none());
        assert!(settings.stage_launch_conflicts());
        let (candidate, key) = settings.launch_candidate(&p).unwrap();
        assert_ne!(id, key);
        assert!(candidate.valid_profiles());
        assert_eq!(candidate.aliases["term"], [id, key.clone()]);
        assert_eq!(candidate.aliases["copy"], [key]);
        assert_eq!(candidate.alias_default("term"), None);
        settings.finish_launch(Err("写入失败".into()), &[]);
        assert!(settings.manager.bindings.is_some());
        assert_eq!(settings.draft, p);
    }

    #[test]
    fn drafts_keep_empty_values_separate_from_removals() {
        let (p, id) = sample();
        let mut d = Draft::edit(&id, &p.launch_profiles[&id], &p, false);
        d.append = r"C:\甲; D:\乙;".into();
        d.profile.environment.variables = vec![
            Variable {
                name: "A".into(),
                value: None,
            },
            Variable {
                name: "B".into(),
                value: Some(String::new()),
            },
        ];
        let out = d.value().unwrap().environment;
        assert_eq!(out.append.len(), 2);
        assert_eq!(out.variables[1].value.as_deref(), Some(""));
        assert!(out.variables[0].value.is_none());
        d.profile.environment.variables[1].name = "a".into();
        assert!(d.value().is_err());
        assert!(p.launch_profiles[&id].environment.variables.is_empty());
    }
}

//! Group edits commit independently. The launch draft stays in memory until its own save.
use crate::language::tr;
mod form;
mod view;

use super::{Preferences, Profiles, Settings, path_text, paths};
use flowgo_core::launch::EnvironmentGroup;

type Saved = (String, EnvironmentGroup);

#[derive(Default)]
pub(super) struct Editor {
    original: Option<Saved>,
    draft: EnvironmentGroup,
    prepend: String,
    append: String,
    delete: Option<Saved>,
    error: Option<String>,
}

impl Editor {
    fn edit(id: &str, group: &EnvironmentGroup) -> Self {
        Self {
            original: Some((id.to_owned(), group.clone())),
            draft: group.clone(),
            prepend: path_text(&group.environment.prepend),
            append: path_text(&group.environment.append),
            ..Default::default()
        }
    }
    fn selected(&self) -> Option<&str> {
        self.original.as_ref().map(|(id, _)| id.as_str())
    }
    fn candidate(&self, p: &Preferences, delete: bool) -> Result<(Preferences, String), String> {
        let saved = if delete {
            Some(self.delete.as_ref().ok_or(tr("请先确认删除环境组。"))?)
        } else {
            if self.delete.is_some() {
                return Err(tr("请先取消删除。").into());
            }
            self.original.as_ref()
        };
        if let Some((id, old)) = saved
            && p.environment_groups.get(id) != Some(old)
        {
            return Err(tr("环境组已变化，请重新选择。").into());
        }
        let mut next = p.clone();
        let id = saved.map_or_else(EnvironmentGroup::new_id, |(id, _)| id.clone());
        if delete {
            next.delete_group(&id).map_err(tr)?;
        } else {
            let mut group = self.draft.clone();
            group.name = group.name.trim().to_owned();
            group.environment.prepend = paths(&self.prepend);
            group.environment.append = paths(&self.append);
            next.save_group(id.clone(), group).map_err(tr)?;
        }
        Ok((next, id))
    }
}

impl Profiles {
    fn manage_groups(&mut self, p: &Preferences) {
        self.delete = None;
        self.note = None;
        self.error = None;
        self.group_editor = Some(
            self.draft
                .profile
                .environment
                .group
                .as_ref()
                .and_then(|id| p.environment_groups.get(id).map(|g| Editor::edit(id, g)))
                .unwrap_or_default(),
        );
    }
    pub(in crate::settings) fn leave_group(&mut self) -> bool {
        let Some(editor) = &mut self.group_editor else {
            return false;
        };
        if editor.delete.take().is_some() {
            editor.error = None;
        } else {
            self.group_editor = None;
        }
        true
    }
}

impl Settings {
    pub fn group_candidate(
        &self,
        p: &Preferences,
        delete: bool,
    ) -> Result<(Preferences, String), String> {
        self.launch_page()?
            .group_editor
            .as_ref()
            .ok_or(tr("请先打开环境组。"))?
            .candidate(p, delete)
    }

    pub fn finish_group(&mut self, result: Result<String, String>, delete: bool) {
        let Some(page) = &mut self.manager.profiles else {
            return;
        };
        let Some(editor) = &mut page.group_editor else {
            return;
        };
        let id = match result {
            Ok(id) => id,
            Err(e) => {
                editor.error = Some(e);
                return;
            }
        };
        let group = &mut page.draft.profile.environment.group;
        if delete {
            if group.as_ref() == Some(&id) {
                *group = None;
            }
            if editor.selected() == Some(&id) {
                *editor = Editor::default();
            } else {
                editor.delete = None;
                editor.error = None;
            }
        } else {
            if editor.original.is_none() {
                *group = Some(id);
            }
            page.group_editor = None;
            page.note = Some(tr("环境组已保存，当前启动配置仍是草稿。").into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Draft, LaunchTab, tests::sample};
    use super::*;
    #[test]
    fn saving_and_deleting_groups_preserve_the_parent_draft() {
        let (p, id) = sample();
        let mut settings = Settings::for_prefs(&p);
        settings.page = 5;
        let mut page = Profiles {
            draft: Draft::edit(&id, &p.launch_profiles[&id], &p, false),
            tab: LaunchTab::Environment,
            note: None,
            error: None,
            delete: None,
            group_editor: None,
        };
        page.draft.args = "unsaved".into();
        page.manage_groups(&p);
        let editor = page.group_editor.as_mut().unwrap();
        editor.draft.name = "  共享  ".into();
        editor.prepend = r"C:\bin".into();
        settings.manager.profiles = Some(page);
        let (next, key) = settings.group_candidate(&p, false).unwrap();
        assert_eq!(next.launch_profiles, p.launch_profiles);
        assert_eq!(next.environment_groups[&key].name, "共享");
        settings.finish_group(Err("写入失败".into()), false);
        assert!(settings.launch_page().unwrap().group_editor.is_some());
        assert!(settings.launch_draft().unwrap().environment.group.is_none());
        settings.draft = next.clone();
        settings.finish_group(Ok(key.clone()), false);
        let v = settings.launch_draft().unwrap();
        assert_eq!(v.arguments, ["unsaved"]);
        assert_eq!(v.environment.group.as_ref(), Some(&key));
        let (bound, _) = settings.launch_candidate(&next).unwrap();
        let page = settings.manager.profiles.as_mut().unwrap();
        page.manage_groups(&next);
        let group = page.group_editor.as_mut().unwrap();
        group.delete = group.original.clone();
        assert!(settings.group_candidate(&bound, true).is_err());
        assert!(settings.leave_subpage());
        assert!(settings.group_candidate(&next, true).is_err());
        let mut changed = next.clone();
        changed.environment_groups.get_mut(&key).unwrap().name = "已变化".into();
        assert!(settings.group_candidate(&changed, false).is_err());
        let group = settings
            .manager
            .profiles
            .as_mut()
            .unwrap()
            .group_editor
            .as_mut()
            .unwrap();
        group.delete = group.original.clone();
        assert!(settings.group_candidate(&changed, true).is_err());
        let (deleted, key) = settings.group_candidate(&next, true).unwrap();
        settings.draft = deleted;
        settings.finish_group(Ok(key), true);
        assert!(settings.leave_subpage());
        let v = settings.launch_draft().unwrap();
        assert!(v.environment.group.is_none());
        assert_eq!(v.arguments, ["unsaved"]);
        assert_eq!(settings.draft, p);
    }
}

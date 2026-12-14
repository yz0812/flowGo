//! One transaction for ordering, merging or replacing exact alias targets.
use crate::language::tr;
mod quick;
mod view;
use super::{SettingEvent, Settings, Status, manager};
use flowgo_core::{Preferences, applications::Application};
use std::collections::BTreeSet;

#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) enum Origin {
    Settings,
    Application,
    Profile,
}

struct Decision {
    name: String,
    original: Vec<String>,
    original_default: Option<String>,
    targets: Vec<String>,
    added: Option<String>,
    mode: usize,
    behavior: usize,
    quick: Option<quick::Options>,
}

impl Decision {
    fn new(p: &Preferences, name: &str, candidate: Option<&str>) -> Option<Self> {
        let original = p.aliases.get(name)?.clone();
        let original_default = p.alias_defaults.get(name).cloned();
        let added = candidate
            .filter(|id| !original.iter().any(|v| v == id))
            .map(str::to_owned);
        let mut targets = original.clone();
        targets.extend(added.iter().cloned());
        let behavior = usize::from(added.is_none() && original_default.is_some());
        Some(Self {
            name: name.into(),
            original,
            original_default,
            targets,
            added,
            mode: 0,
            behavior,
            quick: (candidate.is_none() && p.aliases[name].len() == 1).then(|| {
                quick::Options::new(p.quick_aliases.get(name), p.parameter_aliases.get(name))
            }),
        })
    }
    fn selected(&self) -> &[String] {
        if self.mode == 1
            && let Some(id) = &self.added
        {
            std::slice::from_ref(id)
        } else {
            &self.targets
        }
    }
    fn write(&self, p: &mut Preferences) -> Result<(), String> {
        if p.aliases.get(&self.name) != Some(&self.original)
            || p.alias_defaults.get(&self.name) != self.original_default.as_ref()
        {
            return Err(tr("别名绑定已变化，请取消后重新核对。").into());
        }
        if !manager::valid_alias(&self.name) {
            return Err(tr("别名与保留前缀冲突或格式无效。").into());
        }
        let targets = self.selected();
        if targets.is_empty() || targets.iter().collect::<BTreeSet<_>>().len() != targets.len() {
            return Err(tr("请至少保留一个目标，并移除重复项。").into());
        }
        if targets != self.original {
            p.quick_aliases.remove(&self.name);
            p.parameter_aliases.remove(&self.name);
        }
        p.aliases.insert(self.name.clone(), targets.to_vec());
        p.alias_defaults.remove(&self.name);
        if targets.len() > 1 && self.behavior == 1 {
            p.alias_defaults
                .insert(self.name.clone(), targets[0].clone());
        }
        Ok(())
    }
}

pub(super) struct Bindings {
    origin: Origin,
    decisions: Vec<Decision>,
    index: usize,
    label: Option<(String, String)>,
    pub(super) error: Option<String>,
}

impl Bindings {
    fn single(p: &Preferences, name: &str, candidate: Option<&str>) -> Option<Self> {
        Some(Self {
            origin: Origin::Settings,
            decisions: vec![Decision::new(p, name, candidate)?],
            index: 0,
            label: None,
            error: None,
        })
    }
    pub(super) fn conflicts(
        p: &Preferences,
        raw: &str,
        id: &str,
        origin: Origin,
        label: Option<(String, String)>,
    ) -> Option<Self> {
        let names = raw
            .split([',', '，'])
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect::<BTreeSet<_>>();
        if names.iter().any(|name| !manager::valid_alias(name)) {
            return None;
        }
        let decisions = names
            .iter()
            .filter_map(|s| Decision::new(p, s, Some(id)))
            .filter(|v| v.added.is_some())
            .collect::<Vec<_>>();
        (!decisions.is_empty()).then_some(Self {
            origin,
            decisions,
            index: 0,
            label,
            error: None,
        })
    }
    pub(super) fn section(&self) -> &'static str {
        match &self.decisions[self.index].quick {
            Some(options) if options.parameters => tr("空格传参"),
            Some(_) => tr("极速执行"),
            None => tr("冲突处理 · 目标顺序"),
        }
    }
    pub(super) fn profile_id(&self) -> Option<&str> {
        if self.origin != Origin::Profile {
            return None;
        }
        self.decisions.first()?.added.as_deref()
    }
    pub(super) fn merge(&self, p: &Preferences) -> Result<Preferences, String> {
        let mut next = p.clone();
        for d in &self.decisions {
            d.write(&mut next)?;
        }
        Ok(next)
    }
}

impl Settings {
    pub fn open_alias_bindings(&mut self, name: &str, candidate: Option<&str>) {
        self.page = 3;
        self.sources.alias_tab();
        self.manager.bindings = Bindings::single(&self.draft, name, candidate);
        self.error = None;
    }

    pub fn binding_candidate(
        &self,
        p: &Preferences,
        apps: &[Application],
        programs: &[(String, String)],
    ) -> Result<Preferences, String> {
        let page = self.manager.bindings.as_ref().ok_or(tr("请选择别名。"))?;
        let mut next = page.merge(p)?;
        let decision = &page.decisions[0];
        if let Some(options) = &decision.quick {
            options.apply(&decision.name, &mut next, apps)?;
        }
        let added = decision.added.as_deref();
        if let Some(id) = added
            && !programs.iter().any(|(key, _)| key == id)
        {
            return Err(tr("新增目标已不可用，请重新选择。").into());
        }
        if page.origin == Origin::Application {
            self.manager
                .apply_binding(&mut next, apps, added.ok_or(tr("请选择应用。"))?)?;
        }
        Ok(next)
    }
    pub fn finish_bindings(&mut self, result: Result<(), String>) {
        let Some(page) = &mut self.manager.bindings else {
            return;
        };
        if let Err(e) = result {
            page.error = Some(e);
            return;
        }
        self.manager.bindings = None;
        self.alias.clear();
        self.error = None;
        self.saved = true;
    }

    pub(super) fn bindings_page(
        &mut self,
        ui: &mut cpui::Ui<'_>,
        s: &Status<'_>,
    ) -> Option<SettingEvent> {
        let page = self.manager.bindings.as_mut()?;
        match page.show(ui, s, &self.draft) {
            Some(false) => {
                self.manager.bindings = None;
                None
            }
            Some(true) if page.index + 1 < page.decisions.len() => {
                page.index += 1;
                None
            }
            Some(true) if page.origin == Origin::Profile => Some(SettingEvent::SaveLaunch),
            Some(true) => Some(SettingEvent::SaveBindings),
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merge_and_replace_use_the_current_targets_or_abort_atomically() {
        let mut p = Preferences::default();
        for name in ["term", "console"] {
            p.aliases
                .insert(name.into(), vec!["first".into(), "second".into()]);
        }
        let mut editor =
            Bindings::conflicts(&p, "term,CONSOLE，term", "new", Origin::Application, None)
                .unwrap();
        assert_eq!(editor.decisions.len(), 2);
        let merged = editor.merge(&p).unwrap();
        assert_eq!(merged.aliases["term"], ["first", "second", "new"]);
        assert_eq!(merged.alias_default("term"), None);
        assert_eq!(p.aliases["term"].len(), 2);
        editor.decisions[0].mode = 1;
        let d = &mut editor.decisions[1];
        d.targets.swap(0, 2);
        d.behavior = 1;
        let mut resolved = editor.merge(&p).unwrap();
        assert_eq!(resolved.aliases["console"], ["new"]);
        assert_eq!(resolved.alias_default("term"), Some("new"));
        resolved.aliases.get_mut("term").unwrap().remove(0);
        resolved.prune_alias_defaults();
        assert!(resolved.alias_defaults.is_empty() && resolved.alias_default("term").is_none());
        p.aliases.remove("term");
        assert!(editor.merge(&p).is_err());
        assert_eq!(p.aliases["console"], ["first", "second"]);
        assert!(Bindings::conflicts(&p, "app,console", "new", Origin::Application, None).is_none());
    }
}

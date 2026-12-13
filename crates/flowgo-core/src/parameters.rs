//! A space selects a provider only for explicitly enabled, unique bindings.
//! Keep the suffix verbatim until the user invokes the selected action.
use crate::{
    Destination, Preferences, applications::Application, launch::WindowMode, quick::valid_alias,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParameterInput<'a> {
    pub alias: &'a str,
    pub text: &'a str,
    /// None denotes the built-in GitHub search provider.
    pub target: Option<&'a str>,
}
impl<'a> ParameterInput<'a> {
    pub fn arguments(&self) -> Option<&'a str> {
        self.target?;
        Some(self.text.strip_prefix("-- ").unwrap_or(self.text))
    }
}

impl Preferences {
    fn parameter_binding(&self, name: &str, id: &str) -> bool {
        if !valid_alias(name)
            || name.contains("--")
            || name != name.to_lowercase()
            || !self
                .aliases
                .get(name)
                .is_some_and(|ids| matches!(ids.as_slice(),[one] if one==id))
        {
            return false;
        }
        if let Some(v) = self.launch_profiles.get(id) {
            !v.policy.administrator
                && v.policy.mode != WindowMode::Only
                && !self.hidden_apps.contains(&v.application)
        } else {
            id.starts_with("app:") && !self.hidden_apps.contains(id)
        }
    }

    pub fn parameter_target(&self, name: &str, apps: &[Application]) -> Result<&str, &'static str> {
        let Some([id]) = self.aliases.get(name).map(Vec::as_slice) else {
            return Err("空格传参需要唯一的别名目标。");
        };
        let profile = self.launch_profiles.get(id);
        let owner = profile.map_or(id, |v| &v.application);
        let Some(app) = apps.iter().find(|a| a.target.id == *owner) else {
            return Err("请先核对本机程序。");
        };
        let matches = profile.map_or_else(
            || app.program_id.as_ref() == Some(id)
                && matches!(&app.target.destination, Destination::Program(path) if path == &app.program),
            |v| v.matches(app) && v.effective(self).is_ok(),
        );
        if !self.parameter_binding(name, id)
            || !app.can_configure(self)
            || !app.ordinary_program()
            || app.changed
            || !matches
        {
            return Err("空格传参仅支持可新建进程的普通本机程序或启动配置。");
        }
        Ok(id)
    }

    pub fn parameter_input<'a>(&'a self, input: &'a str) -> Option<ParameterInput<'a>> {
        let (alias, text) = input.trim_start().split_once(' ')?;
        if alias.eq_ignore_ascii_case("gh") && !self.aliases.contains_key("gh") {
            return Some(ParameterInput {
                alias,
                text,
                target: None,
            });
        }
        if self.parameter_aliases.is_empty() {
            return None;
        }
        let (name, id) = self
            .parameter_aliases
            .get_key_value(&alias.to_lowercase())?;
        if !self.parameter_binding(name, id) || self.quick_aliases.contains_key(name) {
            return None;
        }
        Some(ParameterInput {
            alias,
            text,
            target: Some(id),
        })
    }
    pub(crate) fn prune_parameters(&mut self) {
        let mut params = std::mem::take(&mut self.parameter_aliases);
        params.retain(|name, id| {
            if self.quick_aliases.remove(name).is_some() {
                return false;
            }
            self.parameter_binding(name, id)
        });
        self.parameter_aliases = params;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn spaces_are_opt_in_and_never_consume_other_providers() {
        let mut p = Preferences::default();
        p.aliases.insert("vm".into(), vec!["app:a".into()]);
        assert!(p.parameter_input("vm hello").is_none());
        p.parameter_aliases.insert("vm".into(), "app:a".into());
        for normal in [
            "vm",
            "vms hello",
            "app vm hi",
            "@vm demo",
            "f vm hi",
            "\"vm hello\"",
            "?vm a",
        ] {
            assert!(p.parameter_input(normal).is_none());
        }
        let split = p.parameter_input("VM --project \"A B\" -- last").unwrap();
        assert_eq!(split.arguments(), Some("--project \"A B\" -- last"));
        assert_eq!(
            p.parameter_input("vm -- --test").unwrap().arguments(),
            Some("--test")
        );
        assert_eq!(p.parameter_input("vm ").unwrap().text, "");
        assert_eq!(
            p.parameter_input("gh Rust -- cpui").unwrap().text,
            "Rust -- cpui"
        );
        assert_eq!(p.parameter_input("gh rust").unwrap().arguments(), None);
        p.aliases.get_mut("vm").unwrap().push("app:b".into());
        assert!(p.parameter_input("vm hello").is_none());
        p.prune_alias_defaults();
        assert!(p.parameter_aliases.is_empty());
    }
}

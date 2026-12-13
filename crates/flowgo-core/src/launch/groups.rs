//! Shared values are plain local configuration. Credential references belong
//! only to the individual profile whose executable was reviewed.
use super::{LaunchProfile, Preferences, ProcessEnvironment};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialRef {
    pub name: String,
    pub reference: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvironmentGroup {
    pub name: String,
    pub environment: ProcessEnvironment,
}

impl EnvironmentGroup {
    pub fn new_id() -> String {
        uuid::Uuid::new_v4().simple().to_string()
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        if self.name.is_empty()
            || self.name != self.name.trim()
            || self.name.chars().count() > 64
            || self.name.chars().any(char::is_control)
        {
            return Err("请输入不超过 64 个字符的环境组名称。");
        }
        let env = &self.environment;
        if env.group.is_some() || !env.credentials.is_empty() || !env.inherit {
            return Err("环境组只允许普通变量和 PATH 目录。");
        }
        env.validate()
    }
}

impl ProcessEnvironment {
    pub fn is_credential(&self, name: &str) -> bool {
        self.credentials
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case(name))
    }

    pub(super) fn validate_references(
        &self,
        names: &mut BTreeSet<String>,
    ) -> Result<(), &'static str> {
        for credential in &self.credentials {
            let name = &credential.name;
            if name.is_empty()
                || name.len() > 128
                || name.eq_ignore_ascii_case("PATH")
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || name.as_bytes()[0].is_ascii_digit()
            {
                return Err("凭据变量名应由字母、数字和下划线组成，不能以数字开头或用于 PATH。");
            }
            if !names.insert(name.to_uppercase()) {
                return Err("凭据变量名与其他变量重复。");
            }
            let key = &credential.reference;
            if key.is_empty()
                || key.len() > 128
                || matches!(key.as_str(), "." | "..")
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            {
                return Err("只填写 flowGo/ 后的引用名，可使用字母、数字、点、短横线和下划线。");
            }
        }
        Ok(())
    }

    fn merged(&self, group: &EnvironmentGroup) -> Result<Self, &'static str> {
        group.validate()?;
        let base = &group.environment;
        let mut env = self.clone();
        env.group = None;
        let local = self
            .variables
            .iter()
            .map(|v| v.name.to_uppercase())
            .chain(self.credentials.iter().map(|v| v.name.to_uppercase()))
            .collect::<BTreeSet<_>>();
        env.variables.extend(
            base.variables
                .iter()
                .filter(|v| !local.contains(&v.name.to_uppercase()))
                .cloned(),
        );
        // A local PATH replacement or removal replaces the entire group PATH.
        if !local.contains("PATH") {
            env.prepend.extend_from_slice(&base.prepend);
            env.append.splice(..0, base.append.iter().cloned());
        }
        env.validate()?;
        Ok(env)
    }
}

impl LaunchProfile {
    pub fn effective<'a>(&'a self, p: &Preferences) -> Result<Cow<'a, Self>, &'static str> {
        self.validate()?;
        let Some(id) = &self.environment.group else {
            return Ok(Cow::Borrowed(self));
        };
        let group = p
            .environment_groups
            .get(id)
            .ok_or("环境组已移除，请重新选择。")?;
        let mut copy = self.clone();
        copy.environment = self.environment.merged(group)?;
        Ok(Cow::Owned(copy))
    }
}

impl Preferences {
    pub fn group_usage(&self, id: &str) -> usize {
        self.launch_profiles
            .values()
            .filter(|v| v.environment.group.as_deref() == Some(id))
            .count()
    }

    pub(super) fn valid_groups(&self) -> bool {
        let mut names = BTreeSet::new();
        self.environment_groups.iter().all(|(id, v)| {
            id.len() == 32
                && id.bytes().all(|b| b.is_ascii_hexdigit())
                && v.validate().is_ok()
                && names.insert(v.name.to_lowercase())
        })
    }

    pub fn save_group(&mut self, id: String, group: EnvironmentGroup) -> Result<(), &'static str> {
        group.validate()?;
        if self
            .environment_groups
            .iter()
            .any(|(k, v)| *k != id && v.name.to_lowercase() == group.name.to_lowercase())
        {
            return Err("环境组名称已存在。");
        }
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("环境组标识无效。");
        }
        for profile in self
            .launch_profiles
            .values()
            .filter(|v| v.environment.group.as_ref() == Some(&id))
        {
            profile.environment.merged(&group)?;
        }
        self.environment_groups.insert(id, group);
        Ok(())
    }
    pub fn delete_group(&mut self, id: &str) -> Result<(), &'static str> {
        if self.group_usage(id) != 0 {
            return Err("仍有启动配置引用此组，请先解除引用。");
        }
        self.environment_groups.remove(id).ok_or("环境组已移除。")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::Variable;

    #[test]
    fn overrides_and_path_order_are_local_to_the_child() {
        let mut group = EnvironmentGroup {
            name: "示例".into(),
            ..Default::default()
        };
        let env = &mut group.environment;
        env.prepend.push(r"D:\group-first".into());
        env.append.push(r"D:\group-last".into());
        env.variables.push(Variable {
            name: "Theme".into(),
            value: Some("dark".into()),
        });
        env.variables.push(Variable {
            name: "Project".into(),
            value: Some("shared".into()),
        });
        let mut local = ProcessEnvironment {
            group: Some(EnvironmentGroup::new_id()),
            inherit: false,
            prepend: vec![r"C:\first".into()],
            append: vec![r"C:\last".into()],
            variables: vec![Variable {
                name: "theme".into(),
                value: None,
            }],
            ..Default::default()
        };
        let merged = local.merged(&group).unwrap();
        assert!(!merged.inherit && merged.group.is_none());
        assert_eq!(merged.variables.len(), 2);
        assert_eq!(merged.variables[0].value, None);
        assert_eq!(merged.variables[1].value.as_deref(), Some("shared"));
        assert_eq!(merged.prepend[1].to_str(), Some(r"D:\group-first"));
        assert_eq!(merged.append[0].to_str(), Some(r"D:\group-last"));
        local.variables.push(Variable {
            name: "Path".into(),
            value: None,
        });
        let merged = local.merged(&group).unwrap();
        assert_eq!(merged.prepend, local.prepend);
        assert_eq!(merged.append, local.append);
        assert_eq!(
            group.environment.variables[0].value.as_deref(),
            Some("dark")
        );
    }
    #[test]
    fn credential_references_are_scoped_unique_and_never_shared() {
        let mut group = EnvironmentGroup {
            name: "示例".into(),
            ..Default::default()
        };
        let env = &mut group.environment;
        env.credentials.push(CredentialRef {
            name: "DEMO_AUTH".into(),
            reference: "demo-item".into(),
        });
        assert!(env.validate().is_ok());
        for invalid in ["", "../item", "flowGo/item", ".", "secret\n", "a:b"] {
            let mut altered = env.clone();
            altered.credentials[0].reference = invalid.into();
            assert!(altered.validate().is_err());
        }
        env.variables.push(Variable {
            name: "demo_auth".into(),
            value: None,
        });
        assert!(env.validate().is_err());
        env.variables.clear();
        assert!(group.validate().is_err());
        group.environment.credentials.clear();
        group.environment.group = Some(EnvironmentGroup::new_id());
        assert!(group.validate().is_err());
    }
}

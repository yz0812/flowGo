//! Launch profiles refer to identities from live discovery, never to executable paths in settings.
mod groups;
mod policy;
pub use groups::{CredentialRef, EnvironmentGroup};
pub mod template;
use crate::{
    Destination, Preferences, Target,
    applications::{AppState, Application},
};
pub use policy::{LaunchPolicy, WindowDecision, WindowMode, WindowState};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::{Component, Path, PathBuf, Prefix},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Variable {
    pub name: String,
    /// None removes the inherited variable. Some("") sets an empty value.
    pub value: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProcessEnvironment {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub credentials: Vec<CredentialRef>,
    pub inherit: bool,
    pub variables: Vec<Variable>,
    pub prepend: Vec<PathBuf>,
    pub append: Vec<PathBuf>,
}

impl Default for ProcessEnvironment {
    fn default() -> Self {
        Self {
            group: None,
            credentials: vec![],
            inherit: true,
            variables: vec![],
            prepend: vec![],
            append: vec![],
        }
    }
}

fn local_directory(path: &Path) -> bool {
    let mut parts = path.components();
    matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        && parts.next() == Some(Component::RootDir)
        && parts.all(|s| matches!(s, Component::Normal(_)))
        && path
            .to_str()
            .is_some_and(|s| s.len() <= 4096 && !s.chars().any(char::is_control))
}

impl ProcessEnvironment {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.variables.len() + self.credentials.len() > 64 {
            return Err("每个配置最多设置 64 个变量。");
        }
        let mut names = BTreeSet::new();
        for variable in &self.variables {
            let name = &variable.name;
            if name.is_empty()
                || name.len() > 128
                || name.trim() != name
                || name.contains('=')
                || name.chars().any(char::is_control)
            {
                return Err("变量名不能为空，不能包含等号、控制字符或首尾空格。");
            }
            if !names.insert(name.to_uppercase()) {
                return Err("环境变量名重复，不区分大小写。");
            }
            if variable
                .value
                .as_ref()
                .is_some_and(|v| v.len() > 8192 || v.contains(['\r', '\n', '\0']))
            {
                return Err("变量值过长或含换行、空字符。");
            }
        }
        self.validate_references(&mut names)?;
        if self.prepend.len() + self.append.len() > 64
            || self
                .prepend
                .iter()
                .chain(&self.append)
                .any(|d| !local_directory(d) || d.to_string_lossy().contains(';'))
        {
            return Err("PATH 最多追加 64 个本机绝对目录，使用英文分号分隔。");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchProfile {
    pub application: String,
    pub program_id: String,
    pub name: String,
    pub arguments: Vec<String>,
    #[serde(default)]
    pub dynamic: bool,
    pub working_dir: Option<PathBuf>,
    pub environment: ProcessEnvironment,
    pub independent: bool,
    #[serde(default)]
    pub policy: LaunchPolicy,
}

pub fn new_id() -> String {
    format!("launch:{}", uuid::Uuid::new_v4().simple())
}

pub fn is_profile(id: &str) -> bool {
    id.starts_with("launch:")
}

impl LaunchProfile {
    pub fn validate(&self) -> Result<(), &'static str> {
        if [&self.application, &self.program_id].iter().any(|id| {
            !id.starts_with("app:")
                || id.len() <= 4
                || id.len() > 256
                || id.chars().any(char::is_control)
        }) {
            return Err("启动配置没有有效的应用身份。");
        }
        if self.name.trim().is_empty()
            || self.name.chars().count() > 64
            || self.name.chars().any(char::is_control)
        {
            return Err("请填写不超过 64 个字符的配置名称。");
        }
        if self
            .arguments
            .iter()
            .map(|arg| arg.len() + 1)
            .sum::<usize>()
            > 8193
            || self
                .arguments
                .iter()
                .any(|arg| arg.contains(['\r', '\n', '\0']))
        {
            return Err("启动参数过长或包含非法字符。");
        }
        if self
            .working_dir
            .as_deref()
            .is_some_and(|p| !local_directory(p))
        {
            return Err("工作目录必须是本机绝对路径。");
        }
        if self.dynamic {
            self.validate_template()?;
        }
        self.policy.validate(&self.environment)?;
        self.environment.validate()
    }

    pub fn matches(&self, app: &Application) -> bool {
        self.application == app.target.id && app.program_id.as_ref() == Some(&self.program_id)
    }

    pub fn target(&self, id: &str, app: &Application, p: &Preferences) -> Option<Target> {
        if !self.matches(app) || !app.can_configure(p) {
            return None;
        }
        let mut result = app.launch_target(p);
        result.id = id.into();
        result.path_command = false;
        result.keywords.push(' ');
        result.keywords.push_str(&result.title);
        result.profile_owner = Some(std::mem::replace(&mut result.title, self.name.clone()));
        result.destination = Destination::Program(app.program.clone());
        Some(result)
    }
}

impl Application {
    pub fn ordinary_program(&self) -> bool {
        let stem = self
            .program
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        !self.target.path_command
            && !(matches!(
                stem.as_str(),
                "" | "cmd"
                    | "powershell"
                    | "powershell_ise"
                    | "pwsh"
                    | "wscript"
                    | "cscript"
                    | "mshta"
                    | "rundll32"
                    | "regsvr32"
                    | "shutdown"
                    | "logoff"
                    | "runas"
                    | "msiexec"
                    | "diskpart"
                    | "format"
                    | "wsl"
                    | "bash"
                    | "sh"
                    | "wt"
                    | "conhost"
            ) || ["setup", "unins", "update", "安装程序", "卸载"]
                .iter()
                .any(|s| stem.starts_with(s)))
    }

    pub fn can_configure(&self, p: &Preferences) -> bool {
        self.target.id.starts_with("app:")
            && self.program_id.is_some()
            && !self.elevated
            && self.program.is_absolute()
            && self
                .program
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            && matches!(
                self.target.destination,
                Destination::Program(_) | Destination::Link(_)
            )
            && self.state(p) == AppState::Included
    }
}

impl Preferences {
    pub fn profiles_for<'a>(
        &'a self,
        app_id: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a LaunchProfile)> {
        self.launch_profiles
            .iter()
            .filter(move |(_, v)| v.application == app_id)
            .map(|(id, v)| (id.as_str(), v))
    }
    pub fn listed(&self, id: &str) -> bool {
        !is_profile(id) || self.launch_profiles.get(id).is_some_and(|v| v.independent)
    }
    pub fn valid_profiles(&self) -> bool {
        self.valid_groups()
            && self
                .favorites
                .iter()
                .chain(self.aliases.values().flatten())
                .chain(self.history.iter().map(|h| &h.id))
                .all(|id| !is_profile(id) || self.launch_profiles.contains_key(id))
            && !self.arguments.keys().any(|id| is_profile(id))
            && self.launch_profiles.iter().all(|(id, profile)| {
                id.strip_prefix("launch:").is_some_and(|key| {
                    key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit())
                }) && profile.effective(self).is_ok()
            })
    }
    pub fn remove_profile(&mut self, id: &str) -> bool {
        if self.launch_profiles.remove(id).is_none() {
            return false;
        }
        self.favorites.retain(|v| v != id);
        self.collection.labels.remove(id);
        self.history.retain(|v| v.id != id);
        self.aliases.retain(|_, ids| {
            ids.retain(|v| v != id);
            !ids.is_empty()
        });
        self.prune_alias_defaults();
        true
    }
}

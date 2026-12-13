//! Local, per-binding consent. Absence of a grant always means manual activation.
use crate::{Destination, Preferences, Target, applications::Application, launch::LaunchPolicy};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const RESERVED: &[&str] = &[
    "app", "d", "f", "set", "s", "es", "clip", "p", "bm", "tab", "w", "wf", "gh",
];

pub fn valid_alias(alias: &str) -> bool {
    !alias.is_empty()
        && alias.chars().count() <= 32
        && !alias
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
        && !alias.contains([',', '，'])
        && !alias.starts_with(['@', '>', '?', ':', '='])
        && !RESERVED.contains(&alias)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trigger {
    Delay(u16),
    Immediate,
}

impl Trigger {
    pub const DEFAULT_MS: u16 = 400;
    pub const RANGE: std::ops::RangeInclusive<u16> = 100..=10000;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuickTarget {
    pub id: String,
    pub program_id: String,
    pub program: PathBuf,
    pub policy: LaunchPolicy,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub target: QuickTarget,
    pub trigger: Trigger,
}

impl QuickTarget {
    pub fn matches(&self, target: &Target) -> bool {
        target.id == self.id
            && target.configurable
            && !target.path_command
            && matches!(&target.destination, Destination::Program(path) if path == &self.program)
    }

    fn valid(&self, p: &Preferences) -> bool {
        if !self.program_id.starts_with("app:")
            || self.program_id.len() <= 4
            || self.policy.administrator
            || p.hidden_apps.contains(&self.program_id)
            || !self.program.is_absolute()
            || !self
                .program
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("exe"))
            || p.arguments
                .get(&self.program_id)
                .is_some_and(|args| !args.is_empty())
        {
            return false;
        }
        if self.id == self.program_id {
            self.policy == LaunchPolicy::default()
        } else {
            p.launch_profiles.get(&self.id).is_some_and(|v| {
                v.application == self.program_id
                    && v.program_id == self.program_id
                    && !v.has_process_settings()
                    && v.policy == self.policy
                    && v.validate().is_ok()
            })
        }
    }
}

impl Preferences {
    pub fn longer_alias<'a>(&'a self, name: &str) -> Option<&'a str> {
        self.aliases
            .keys()
            .map(String::as_str)
            .chain(RESERVED.iter().copied())
            .find(|s| s.len() > name.len() && s.starts_with(name))
    }

    /// Only plain, direct program entries are eligible. Never dispatch a link, a
    /// shell verb, a PATH command or a profile with a custom process environment.
    pub fn quick_target(
        &self,
        name: &str,
        apps: &[Application],
    ) -> Result<QuickTarget, &'static str> {
        if !valid_alias(name) || name != name.to_lowercase() || name.contains("--") {
            return Err("该别名包含保留前缀或参数标记。");
        }
        let Some([id]) = self.aliases.get(name).map(Vec::as_slice) else {
            return Err("多目标别名需要手动执行。");
        };
        let profile = self.launch_profiles.get(id);
        let owner = profile.map_or(id, |v| &v.application);
        let app = apps
            .iter()
            .find(|a| a.target.id == *owner)
            .ok_or("仅支持已核验的本机应用。")?;
        if !app.can_configure(self)
            || app.changed
            || app.target.path_command
            || app.program_id.as_ref() != Some(owner)
            || !matches!(&app.target.destination, Destination::Program(path) if path == &app.program)
            || !app.arguments.is_empty()
            || !app.working_dir.as_os_str().is_empty()
        {
            return Err("仅支持可用的普通本机程序，快捷方式和命令需手动执行。");
        }
        let stem = app
            .program
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(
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
            .any(|s| stem.starts_with(s))
        {
            return Err("系统命令、脚本宿主和维护工具需手动执行。");
        }
        let target = QuickTarget {
            id: id.clone(),
            program_id: owner.clone(),
            program: app.program.clone(),
            policy: profile.map(|v| v.policy).unwrap_or_default(),
        };
        if !target.valid(self) {
            return Err("带参数、工作目录、环境覆盖或管理员权限的目标需手动执行。");
        }
        Ok(target)
    }

    pub fn grant_valid(&self, name: &str, grant: &Grant) -> bool {
        valid_alias(name)
            && name == name.to_lowercase()
            && !name.contains("--")
            && self
                .aliases
                .get(name)
                .is_some_and(|ids| ids.as_slice() == std::slice::from_ref(&grant.target.id))
            && grant.target.valid(self)
            && match grant.trigger {
                Trigger::Delay(ms) => Trigger::RANGE.contains(&ms),
                Trigger::Immediate => self.longer_alias(name).is_none(),
            }
    }

    pub fn prune_quick(&mut self) {
        let mut grants = std::mem::take(&mut self.quick_aliases);
        grants.retain(|name, grant| self.grant_valid(name, grant));
        self.quick_aliases = grants;
    }
}

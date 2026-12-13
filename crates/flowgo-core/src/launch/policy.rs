//! Decisions are side-effect free. A window is a match only after the caller
//! has checked the program and any required profile association.
use super::{LaunchProfile, ProcessEnvironment};
use serde::{Deserialize, Serialize};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowMode {
    #[default]
    Smart,
    New,
    Recent,
    Choose,
    Only,
}
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowState {
    #[default]
    Default,
    Minimized,
    Maximized,
}
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LaunchPolicy {
    pub mode: WindowMode,
    pub state: WindowState,
    pub administrator: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowDecision {
    Start,
    Pick,
    Activate(usize),
    NoWindow,
}

impl LaunchPolicy {
    pub fn validate(self, env: &ProcessEnvironment) -> Result<(), &'static str> {
        if self.administrator && *env != ProcessEnvironment::default() {
            return Err("管理员启动不能覆盖进程环境，请先恢复默认继承或关闭管理员选项。");
        }
        if self.mode == WindowMode::Only
            && (self.administrator || self.state != WindowState::Default)
        {
            return Err("仅激活不会创建新窗口，请关闭管理员选项并使用应用默认窗口状态。");
        }
        Ok(())
    }
    /// A caller with temporary arguments must either start a process or stop.
    /// Existing windows cannot consume the temporary arguments.
    pub fn needs_process(self, temporary: bool, configured: bool) -> Result<bool, &'static str> {
        if temporary && self.mode == WindowMode::Only {
            return Err("仅激活不能传递临时参数，请移除参数或修改窗口策略。");
        }
        Ok(temporary
            || self.administrator
            || self.mode == WindowMode::New
            || (self.mode == WindowMode::Smart
                && (configured || self.state != WindowState::Default)))
    }
    /// Candidates are ordered by recent activity. Unknown ownership is never
    /// treated as evidence that a window belongs to the requested configuration.
    pub fn decide(self, matches: &[bool], configured: bool) -> WindowDecision {
        use WindowDecision::*;
        if self.mode == WindowMode::New || self.administrator {
            return Start;
        }
        if self.mode == WindowMode::Choose {
            return Pick;
        }
        if matches.is_empty() {
            return if self.mode == WindowMode::Only {
                NoWindow
            } else {
                Start
            };
        }
        if configured {
            return if self.mode == WindowMode::Smart {
                Start
            } else {
                Pick
            };
        }
        let mut known = matches
            .iter()
            .enumerate()
            .filter_map(|(i, &yes)| yes.then_some(i));
        let Some(first) = known.next() else {
            return Pick;
        };
        if self.mode == WindowMode::Recent || known.next().is_none() {
            Activate(first)
        } else {
            Pick
        }
    }
}
impl LaunchProfile {
    pub fn has_process_settings(&self) -> bool {
        self.dynamic
            || !self.arguments.is_empty()
            || self.working_dir.is_some()
            || self.environment != ProcessEnvironment::default()
    }
}

#[cfg(test)]
mod tests {
    use super::{WindowDecision::*, WindowMode::*, *};
    fn policy(mode: WindowMode) -> LaunchPolicy {
        LaunchPolicy {
            mode,
            ..Default::default()
        }
    }
    #[test]
    fn explicit_inputs_are_never_silently_consumed() {
        assert!(policy(Only).needs_process(true, false).is_err());
        for mode in [Smart, New, Recent, Choose] {
            assert!(policy(mode).needs_process(true, false).unwrap());
        }
        assert!(policy(Smart).needs_process(false, true).unwrap());
        assert_eq!(policy(Recent).decide(&[true], true), Pick);
        assert_eq!(policy(Only).decide(&[], false), NoWindow);
        assert_eq!(policy(Only).decide(&[true], true), Pick);
    }
    #[test]
    fn uncertain_and_ambiguous_windows_never_activate_automatically() {
        for mode in [Smart, Only, Recent] {
            assert_eq!(policy(mode).decide(&[false, false], false), Pick);
            assert_eq!(policy(mode).decide(&[false, true], false), Activate(1));
        }
        assert_eq!(policy(Smart).decide(&[true, true], false), Pick);
        assert_eq!(
            policy(Recent).decide(&[false, true, true], false),
            Activate(1)
        );
        assert_eq!(policy(Choose).decide(&[], false), Pick);
        assert_eq!(policy(New).decide(&[true], false), Start);
    }
    #[test]
    fn elevation_never_drops_environment_overrides() {
        let mut p = LaunchPolicy {
            administrator: true,
            ..Default::default()
        };
        assert!(p.validate(&ProcessEnvironment::default()).is_ok());
        assert!(
            p.validate(&ProcessEnvironment {
                inherit: false,
                ..Default::default()
            })
            .is_err()
        );
        p.mode = Only;
        assert!(p.validate(&ProcessEnvironment::default()).is_err());
    }
}

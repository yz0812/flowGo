//! Launch directly from the current discovery result. No command interpreter or global env changes.
use super::{Action, Outcome, invalid, perform};
use flowgo_core::{
    Preferences,
    applications::Application,
    launch::{LaunchProfile, ProcessEnvironment, WindowMode, WindowState},
};
use flowgo_platform::windows::{
    directory_identity, file_identity, set_profile_credential,
    tasks::{ProcessStamp, ShowState, elevate_program, spawn_program},
};
use std::{borrow::Cow, env, ffi::OsString, io, path::PathBuf, process::Command};

type Failure = (&'static str, io::Error);
const CHANGED: &str = "应用或程序身份已变化，请刷新应用管理并核对来源。";
const PATH_ERROR: &str = "PATH 目录不可用，请检查前置和后置目录。";

pub fn verify_profile<'a>(
    app: &Application,
    p: &Preferences,
    profile: &'a LaunchProfile,
) -> Result<Cow<'a, LaunchProfile>, Failure> {
    if !profile.matches(app) || !app.can_configure(p) {
        return Err((CHANGED, invalid()));
    }
    let profile = profile.effective(p).map_err(|hint| (hint, invalid()))?;
    if !profile.environment.credentials.is_empty() && !app.ordinary_program() {
        return Err(("凭据引用仅支持普通权限的本机应用。", invalid()));
    }
    if profile.dynamic && (!app.ordinary_program() || profile.policy.administrator) {
        return Err(("动态参数仅支持普通权限的本机应用。", invalid()));
    }
    flowgo_providers::verify(&app.target).map_err(|e| (CHANGED, e))?;
    let parent = app.program.parent().ok_or_else(|| (CHANGED, invalid()))?;
    directory_identity(parent).map_err(|e| (CHANGED, e))?;
    if file_identity(&app.program).map_err(|e| (CHANGED, e))? != profile.program_id {
        return Err((CHANGED, invalid()));
    }
    Ok(profile)
}

fn joined_path(settings: &ProcessEnvironment, base: Option<OsString>) -> io::Result<OsString> {
    let join = |paths: &[std::path::PathBuf]| env::join_paths(paths).map_err(|_| invalid());
    // Preserve the inherited PATH verbatim, including existing quoting.
    let mut result = OsString::new();
    for block in [
        join(&settings.prepend)?,
        base.unwrap_or_default(),
        join(&settings.append)?,
    ] {
        if !block.is_empty() {
            if !result.is_empty() {
                result.push(";");
            }
            result.push(block);
        }
    }
    Ok(result)
}

fn command(app: &Application, profile: &LaunchProfile) -> Result<Command, Failure> {
    let mut child = Command::new(&app.program);
    child.args(&profile.arguments);
    if let Some(dir) = &profile.working_dir {
        child.current_dir(dir);
    }
    let settings = &profile.environment;
    if !settings.inherit {
        child.env_clear();
    }
    let mut base = if settings.inherit {
        env::var_os("PATH")
    } else {
        None
    };
    for var in &settings.variables {
        if var.name.eq_ignore_ascii_case("PATH") {
            base = var.value.as_ref().map(OsString::from);
        }
        if let Some(v) = &var.value {
            child.env(&var.name, v);
        } else {
            child.env_remove(&var.name);
        }
    }
    if !settings.prepend.is_empty() || !settings.append.is_empty() {
        child.env(
            "PATH",
            joined_path(settings, base).map_err(|e| (PATH_ERROR, e))?,
        );
    }
    Ok(child)
}

/// Use the effective child environment, including removals and PATH composition.
pub fn environment_value(
    app: &Application,
    profile: &LaunchProfile,
    name: &str,
) -> Result<String, &'static str> {
    if profile.environment.group.is_some() {
        return Err("请先应用环境组。");
    }
    if profile.environment.is_credential(name) {
        return Err("凭据变量不能用于启动参数。");
    }
    let upper = name.to_ascii_uppercase();
    if [
        "TOKEN",
        "PASSWORD",
        "PASSWD",
        "SECRET",
        "PRIVATE_KEY",
        "API_KEY",
        "CREDENTIAL",
    ]
    .iter()
    .any(|field| upper.contains(field))
    {
        return Err("敏感环境变量不能用于启动参数。");
    }
    let child = command(app, profile).map_err(|(hint, _)| hint)?;
    let value = match child
        .get_envs()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
    {
        Some((_, v)) => v.and_then(|v| v.to_str()).map(str::to_owned),
        None if profile.environment.inherit => env::var(name).ok(),
        None => None,
    };
    value
        .filter(|s| !s.is_empty())
        .ok_or("环境变量缺失、为空或已从当前配置中移除。")
}

/// Validate the input directories before either switching windows or starting a new process.
pub fn verify_launch<'a>(
    app: &Application,
    p: &Preferences,
    profile: &'a LaunchProfile,
) -> Result<Cow<'a, LaunchProfile>, Failure> {
    let profile = verify_profile(app, p, profile)?;
    if let Some(dir) = &profile.working_dir {
        directory_identity(dir).map_err(|e| ("工作目录不可用，请重新选择本机目录。", e))?;
    }
    for dir in profile
        .environment
        .prepend
        .iter()
        .chain(&profile.environment.append)
    {
        directory_identity(dir).map_err(|e| (PATH_ERROR, e))?;
    }
    Ok(profile)
}

fn apply_credentials(
    child: &mut Command,
    env: &ProcessEnvironment,
    mut set: impl FnMut(&mut Command, &str, &str) -> io::Result<()>,
) -> Result<(), Failure> {
    for credential in &env.credentials {
        set(child, &credential.name, &credential.reference)
            .map_err(|_| ("本机凭据不可用，请核对 Windows 通用凭据引用。", invalid()))?;
    }
    Ok(())
}

fn elevation_failure(error: io::Error) -> Failure {
    let hint = match error.raw_os_error() {
        Some(1223) => "已取消管理员启动，未重试。",
        Some(5) => "系统拒绝管理员启动，请核对程序权限。",
        _ => "管理员启动失败，请核对目标程序和工作目录。",
    };
    (hint, error)
}

enum PreparedProfileKind {
    Elevated {
        program: PathBuf,
        program_id: String,
        arguments: String,
        working_dir: Option<PathBuf>,
        state: ShowState,
    },
    Direct {
        command: Command,
        program_id: String,
        state: ShowState,
    },
}

pub struct PreparedProfile {
    kind: PreparedProfileKind,
}

impl PreparedProfile {
    pub fn execute(self) -> Result<Option<ProcessStamp>, Failure> {
        match self.kind {
            PreparedProfileKind::Elevated {
                program,
                program_id,
                arguments,
                working_dir,
                state,
            } => elevate_program(
                &program,
                &program_id,
                &arguments,
                working_dir.as_deref(),
                state,
            )
            .map_err(elevation_failure),
            PreparedProfileKind::Direct {
                command,
                program_id,
                state,
            } => spawn_program(command, &program_id, state)
                .map_err(|e| ("启动失败，请核对程序权限、参数和进程环境。", e)),
        }
    }
}

fn build_prepared_profile(
    app: &Application,
    profile: &LaunchProfile,
) -> Result<PreparedProfile, Failure> {
    if profile.policy.mode == WindowMode::Only {
        return Err(("仅激活不允许新建进程，请先更改窗口策略。", invalid()));
    }
    let state = match profile.policy.state {
        WindowState::Default => ShowState::Default,
        WindowState::Minimized => ShowState::Minimized,
        WindowState::Maximized => ShowState::Maximized,
    };
    if profile.policy.administrator {
        return Ok(PreparedProfile {
            kind: PreparedProfileKind::Elevated {
                program: app.program.clone(),
                program_id: profile.program_id.clone(),
                arguments: super::display_arguments(&profile.arguments),
                working_dir: profile.working_dir.clone(),
                state,
            },
        });
    }
    let mut child = command(app, profile)?;
    apply_credentials(&mut child, &profile.environment, set_profile_credential)?;
    Ok(PreparedProfile {
        kind: PreparedProfileKind::Direct {
            command: child,
            program_id: profile.program_id.clone(),
            state,
        },
    })
}

/// Validate and prepare a profile launch. The returned handle can execute off the UI thread.
pub fn prepare_profile(
    app: &Application,
    p: &Preferences,
    profile: &LaunchProfile,
) -> Result<PreparedProfile, Failure> {
    if profile.dynamic {
        return Err(("启动前需要先解析动态参数。", invalid()));
    }
    let profile = verify_launch(app, p, profile)?;
    build_prepared_profile(app, &profile)
}

/// Prepare a profile launch when `verify_launch` already succeeded for this application and
/// directories in the same turn (only arguments changed). `execute()` still rechecks the target
/// executable via `Program::check` right before spawning.
pub fn prepare_profile_verified(
    app: &Application,
    p: &Preferences,
    profile: &LaunchProfile,
) -> Result<PreparedProfile, Failure> {
    if profile.dynamic {
        return Err(("启动前需要先解析动态参数。", invalid()));
    }
    if !profile.matches(app) || !app.can_configure(p) {
        return Err((CHANGED, invalid()));
    }
    let profile = profile.effective(p).map_err(|hint| (hint, invalid()))?;
    if !profile.environment.credentials.is_empty() && !app.ordinary_program() {
        return Err(("凭据引用仅支持普通权限的本机应用。", invalid()));
    }
    build_prepared_profile(app, &profile)
}

/// Explicit test launches and the coordinator's Start decision both use the
/// same validation. Neither path writes settings or records history here.
pub fn spawn_profile(
    app: &Application,
    p: &Preferences,
    profile: &LaunchProfile,
) -> Result<Option<ProcessStamp>, Failure> {
    prepare_profile(app, p, profile)?.execute()
}

pub fn perform_profile(
    app: &Application,
    p: &Preferences,
    profile: &LaunchProfile,
    action: Action,
) -> Result<Outcome, Failure> {
    if action == Action::Open {
        spawn_profile(app, p, profile)?;
        return Ok(Outcome::Opened);
    }
    verify_profile(app, p, profile)?;
    // Copy and locate the actual program, including when discovered via a shortcut.
    let mut program = app.target.clone();
    program.id.clone_from(&profile.program_id);
    program.destination = flowgo_core::Destination::Program(app.program.clone());
    perform(&program, action, &[]).map_err(|e| ("操作失败，请检查程序位置。", e))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn path_composes_without_empty_inherited_segments() {
        let mut env = ProcessEnvironment {
            prepend: vec![r"C:\项目 1".into(), r"C:\Tools".into()],
            append: vec![r"D:\Tools".into()],
            ..Default::default()
        };
        assert_eq!(
            joined_path(&env, Some("A;B".into())).unwrap(),
            r"C:\项目 1;C:\Tools;A;B;D:\Tools"
        );
        assert_eq!(
            joined_path(&env, None).unwrap(),
            r"C:\项目 1;C:\Tools;D:\Tools"
        );
        env.prepend.clear();
        assert_eq!(joined_path(&env, Some("".into())).unwrap(), r"D:\Tools");
    }
    #[test]
    fn removal_empty_override_and_explicit_path_are_distinct() -> io::Result<()> {
        use flowgo_core::launch::Variable;
        use std::ffi::OsStr;
        let app = flowgo_providers::inspect_program(&env::current_exe()?)?;
        let root = env::current_dir()?;
        let v = LaunchProfile {
            dynamic: false,
            application: app.target.id.clone(),
            program_id: app.program_id.clone().unwrap(),
            name: "样本".into(),
            arguments: vec![],
            working_dir: None,
            independent: false,
            policy: Default::default(),
            environment: ProcessEnvironment {
                variables: vec![
                    Variable {
                        name: "FLOWGO_REMOVE".into(),
                        value: None,
                    },
                    Variable {
                        name: "FLOWGO_BLANK".into(),
                        value: Some(String::new()),
                    },
                    Variable {
                        name: "Path".into(),
                        value: Some("one;two".into()),
                    },
                ],
                prepend: vec![root.clone()],
                append: vec![root.clone()],
                inherit: true,
                ..Default::default()
            },
        };
        let child = command(&app, &v).unwrap();
        let changes = child
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().to_uppercase(), v))
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(changes["FLOWGO_REMOVE"], None);
        assert_eq!(changes["FLOWGO_BLANK"], Some(OsStr::new("")));
        assert_eq!(
            changes["PATH"],
            Some(OsStr::new(&format!("{0};one;two;{0}", root.display())))
        );
        Ok(())
    }

    #[test]
    fn credential_values_enter_only_the_new_command() {
        use flowgo_core::launch::CredentialRef;
        let env = ProcessEnvironment {
            credentials: vec![CredentialRef {
                name: "DEMO_NAME".into(),
                reference: "sample".into(),
            }],
            ..Default::default()
        };
        let mut cmd = Command::new("fixture");
        let error = apply_credentials(&mut cmd, &env, |_, _, _| {
            Err(io::Error::other("synthetic-marker"))
        })
        .unwrap_err();
        assert!(!format!("{error:?}").contains("synthetic-marker"));
        assert!(cmd.get_envs().next().is_none());
        apply_credentials(&mut cmd, &env, |cmd, name, reference| {
            assert_eq!(reference, "sample");
            cmd.env(name, "synthetic-marker");
            Ok(())
        })
        .unwrap();
        assert_eq!(
            cmd.get_envs().next().unwrap().1.unwrap(),
            "synthetic-marker"
        );
        assert!(cmd.get_args().next().is_none());
    }

    #[test]
    fn invalid_directories_and_replaced_program_fail_before_launch() -> io::Result<()> {
        use std::fs;
        let root = env::temp_dir().join(flowgo_core::launch::new_id().replace(':', "-"));
        fs::create_dir(&root)?;
        let exe = root.join("sample.exe");
        fs::write(&exe, b"fixture")?;
        let app = flowgo_providers::inspect_program(&exe)?;
        let mut p = Preferences::default();
        p.approved_apps.insert(app.target.id.clone());
        let mut profile = LaunchProfile {
            dynamic: false,
            application: app.target.id.clone(),
            program_id: app.program_id.clone().unwrap(),
            name: "样本".into(),
            arguments: vec![],
            working_dir: Some(root.join("absent")),
            environment: Default::default(),
            independent: true,
            policy: Default::default(),
        };
        assert!(verify_profile(&app, &p, &profile).is_ok());
        assert!(verify_launch(&app, &p, &profile).is_err());
        profile.working_dir = Some(root.clone());
        profile.environment.append.push(root.join("absent"));
        assert!(verify_launch(&app, &p, &profile).is_err());
        profile.environment.append.clear();
        assert!(verify_launch(&app, &p, &profile).is_ok());
        let group_id = flowgo_core::launch::EnvironmentGroup::new_id();
        profile.environment.group = Some(group_id.clone());
        assert!(verify_profile(&app, &p, &profile).is_err());
        p.save_group(
            group_id,
            flowgo_core::launch::EnvironmentGroup {
                name: "样例".into(),
                environment: ProcessEnvironment {
                    prepend: vec![root.join("absent")],
                    ..Default::default()
                },
            },
        )
        .unwrap();
        assert!(verify_profile(&app, &p, &profile).is_ok());
        assert!(matches!(
            verify_launch(&app, &p, &profile),
            Err((PATH_ERROR, _))
        ));
        profile.environment.group = None;
        profile
            .environment
            .credentials
            .push(flowgo_core::launch::CredentialRef {
                name: "Demo".into(),
                reference: "fixture".into(),
            });
        profile.arguments = vec!["{env:DEMO}".into()];
        profile.dynamic = true;
        assert!(profile.validate().unwrap_err().contains("凭据"));
        assert!(
            environment_value(&app, &profile, "dEmO")
                .unwrap_err()
                .contains("凭据")
        );
        profile.arguments = vec!["{{env:DEMO}}".into()];
        assert!(profile.validate().is_ok());
        profile.dynamic = false;
        profile.arguments.clear();
        profile.environment.credentials.clear();
        profile.policy.mode = WindowMode::Only;
        assert!(matches!(spawn_profile(&app,&p,&profile),Err((s,_)) if s.starts_with("仅激活")));
        profile.policy.mode = WindowMode::Smart;
        profile.policy.administrator = true;
        profile.environment.inherit = false;
        assert!(matches!(verify_launch(&app,&p,&profile),Err((s,_)) if s.contains("不能覆盖")));
        profile.policy.administrator = false;
        profile.environment.inherit = true;
        assert!(
            elevation_failure(io::Error::from_raw_os_error(1223))
                .0
                .contains("取消")
        );
        assert!(
            elevation_failure(io::Error::from_raw_os_error(5))
                .0
                .contains("拒绝")
        );
        let target = profile
            .target(&flowgo_core::launch::new_id(), &app, &p)
            .unwrap();
        assert!(perform(&target, Action::Copy, &[]).is_err());
        assert!(perform_profile(&app, &p, &profile, Action::Copy).is_ok());
        fs::rename(&exe, root.join("before.exe"))?;
        fs::write(&exe, b"replacement")?;
        assert!(perform_profile(&app, &p, &profile, Action::Favorite).is_err());
        fs::remove_dir_all(root)
    }
}

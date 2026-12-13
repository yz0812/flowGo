//! Launch directly from the current discovery result. No command interpreter or global env changes.
use super::{Action, Outcome, invalid, perform};
use flowgo_core::{
    Preferences,
    applications::Application,
    launch::{LaunchProfile, ProcessEnvironment},
};
use flowgo_platform::windows::{directory_identity, file_identity};
use std::{env, ffi::OsString, io, process::Command};

type Failure = (&'static str, io::Error);
const CHANGED: &str = "应用或程序身份已变化，请刷新应用管理并核对来源。";
const PATH_ERROR: &str = "PATH 目录不可用，请检查前置和后置目录。";

pub fn verify_profile(
    app: &Application,
    p: &Preferences,
    profile: &LaunchProfile,
) -> Result<(), Failure> {
    if !profile.matches(app) || !app.can_configure(p) {
        return Err((CHANGED, invalid()));
    }
    profile.validate().map_err(|hint| (hint, invalid()))?;
    flowgo_providers::verify(&app.target).map_err(|e| (CHANGED, e))?;
    let parent = app.program.parent().ok_or_else(|| (CHANGED, invalid()))?;
    directory_identity(parent).map_err(|e| (CHANGED, e))?;
    if file_identity(&app.program).map_err(|e| (CHANGED, e))? != profile.program_id {
        return Err((CHANGED, invalid()));
    }
    Ok(())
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
        directory_identity(dir).map_err(|e| ("工作目录不可用，请重新选择本机目录。", e))?;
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
        for dir in settings.prepend.iter().chain(&settings.append) {
            directory_identity(dir).map_err(|e| (PATH_ERROR, e))?;
        }
        child.env(
            "PATH",
            joined_path(settings, base).map_err(|e| (PATH_ERROR, e))?,
        );
    }
    Ok(child)
}

pub fn perform_profile(
    app: &Application,
    p: &Preferences,
    profile: &LaunchProfile,
    action: Action,
) -> Result<Outcome, Failure> {
    verify_profile(app, p, profile)?;
    if action == Action::Open {
        let mut child = command(app, profile)?;
        child
            .spawn()
            .map_err(|e| ("启动失败，请核对程序权限、参数和进程环境。", e))?;
        return Ok(Outcome::Opened);
    }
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
        assert!(command(&app, &profile).is_err());
        profile.working_dir = Some(root.clone());
        profile.environment.append.push(root.join("absent"));
        assert!(command(&app, &profile).is_err());
        profile.environment.append.clear();
        assert!(command(&app, &profile).is_ok());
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

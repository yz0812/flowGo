//! Plan actions without UI state. Only the coordinator may execute a resolved plan.
#![forbid(unsafe_code)]

pub mod batch;
mod profile;
pub mod workspace;
use flowgo_core::{Destination, Target};
use flowgo_platform::windows::shell_open;
pub use profile::{
    PreparedProfile, environment_value, perform_profile, prepare_profile, prepare_profile_verified,
    spawn_profile, verify_launch, verify_profile,
};
use std::{ffi::OsString, io, path::PathBuf, process::Command};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    Locate,
    Copy,
    Favorite,
    EditFavorite,
    Arguments,
    Profiles,
    Windows,
    NewWindow,
    Administrator,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Settings,
    Copy(String),
    Opened,
    Favorite,
}

#[derive(Debug, PartialEq, Eq)]
enum Plan {
    Immediate(Outcome),
    Program(PathBuf, Vec<String>),
    Package(String),
    Shell(OsString),
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

/// Editable inverse of arguments(), including empty strings and trailing backslashes.
pub fn display_arguments(args: &[String]) -> String {
    args.iter()
        .map(|arg| {
            if !arg.is_empty() && !arg.contains('"') && !arg.contains(char::is_whitespace) {
                return arg.clone();
            }
            let mut out = String::from("\"");
            let mut slashes = 0;
            for c in arg.chars() {
                if c == '\\' {
                    slashes += 1;
                    continue;
                }
                let count = if c == '"' { 2 * slashes + 1 } else { slashes };
                out.extend(std::iter::repeat_n('\\', count));
                slashes = 0;
                out.push(c);
            }
            out.extend(std::iter::repeat_n('\\', 2 * slashes));
            out.push('"');
            out
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Split quoted Windows paths without stripping their backslashes or interpreting shell syntax.
pub fn arguments(input: &str) -> io::Result<Vec<String>> {
    if input.len() > 8192 || input.contains(['\0', '\r', '\n']) {
        return Err(invalid());
    }
    let mut words = vec![];
    let mut word = String::new();
    let (mut quoted, mut started) = (false, false);
    let mut slashes = 0;
    for c in input.chars() {
        if c == '\\' {
            slashes += 1;
            started = true;
            continue;
        }
        if c == '"' {
            word.extend(std::iter::repeat_n('\\', slashes / 2));
            if slashes % 2 == 0 {
                quoted = !quoted;
            } else {
                word.push('"');
            }
            started = true;
        } else {
            word.extend(std::iter::repeat_n('\\', slashes));
            if !quoted && c.is_whitespace() {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            } else {
                started = true;
                word.push(c);
            }
        }
        slashes = 0;
    }
    if quoted {
        return Err(invalid());
    }
    word.extend(std::iter::repeat_n('\\', slashes));
    if started {
        words.push(word);
    }
    Ok(words)
}

fn plan(target: &Target, action: Action, params: &[String]) -> io::Result<Plan> {
    let d = &target.destination;
    match action {
        Action::Favorite if target.persistent() => return Ok(Plan::Immediate(Outcome::Favorite)),
        Action::Copy => {
            let text = match d {
                Destination::Website(url) | Destination::Copy(url) | Destination::Packaged(url) => {
                    url.clone()
                }
                Destination::Settings | Destination::WindowsSettings => target.title.clone(),
                _ => d
                    .path()
                    .and_then(|p| p.to_str())
                    .ok_or_else(invalid)?
                    .to_owned(),
            };
            return Ok(Plan::Immediate(Outcome::Copy(text)));
        }
        Action::Locate => {
            let parent = d
                .path()
                .and_then(|path| path.parent())
                .filter(|p| p.is_absolute())
                .ok_or_else(invalid)?;
            return Ok(Plan::Shell(parent.into()));
        }
        Action::Open => (),
        _ => return Err(invalid()),
    }
    if !params.is_empty() && !matches!(d, Destination::Program(_)) {
        return Err(invalid());
    }
    Ok(match d {
        Destination::ThisPc => Plan::Shell("shell:MyComputerFolder".into()),
        Destination::RecycleBin => Plan::Shell("shell:RecycleBinFolder".into()),
        Destination::WindowsSettings => Plan::Shell(
            flowgo_providers::windows_settings_uri(&target.id)
                .ok_or_else(invalid)?
                .into(),
        ),
        Destination::Settings => Plan::Immediate(Outcome::Settings),
        Destination::Program(path)
            if path.is_absolute()
                && path
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("exe")) =>
        {
            Plan::Program(path.clone(), params.to_vec())
        }
        Destination::Packaged(id) if flowgo_platform::windows::valid_package_id(id) => {
            Plan::Package(id.clone())
        }
        Destination::Folder(path) | Destination::Document(path) | Destination::Link(path)
            if path.is_absolute() =>
        {
            Plan::Shell(path.into())
        }
        Destination::Website(url) if url.starts_with("https://") || url.starts_with("http://") => {
            Plan::Shell(url.into())
        }
        Destination::Copy(text) => Plan::Immediate(Outcome::Copy(text.clone())),
        _ => return Err(invalid()),
    })
}

pub struct PendingLaunch(Plan);

impl PendingLaunch {
    pub fn execute(self) -> io::Result<()> {
        match self.0 {
            Plan::Immediate(_) => Ok(()),
            Plan::Program(path, args) => {
                Command::new(path).args(args).spawn()?;
                Ok(())
            }
            Plan::Package(id) => flowgo_platform::windows::activate_package(&id),
            Plan::Shell(value) => shell_open(&value),
        }
    }
}

pub enum Prepared {
    Immediate(Outcome),
    Launch(PendingLaunch),
}

pub fn prepare(target: &Target, action: Action, params: &[String]) -> io::Result<Prepared> {
    if flowgo_core::launch::is_profile(&target.id) {
        return Err(invalid());
    }
    let next = plan(target, action, params)?;
    if action != Action::Favorite {
        flowgo_providers::verify(target)?;
    }
    match next {
        Plan::Immediate(result) => Ok(Prepared::Immediate(result)),
        other => Ok(Prepared::Launch(PendingLaunch(other))),
    }
}

pub fn perform(target: &Target, action: Action, params: &[String]) -> io::Result<Outcome> {
    match prepare(target, action, params)? {
        Prepared::Immediate(result) => Ok(result),
        Prepared::Launch(job) => {
            job.execute()?;
            Ok(Outcome::Opened)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::Glyph;

    #[test]
    fn windows_settings_only_open_known_pages_without_arguments() {
        let mut item = flowgo_providers::builtin()
            .into_iter()
            .find(|t| t.id == "ms-settings:dateandtime")
            .unwrap();
        assert_eq!(
            plan(&item, Action::Open, &[]).unwrap(),
            Plan::Shell("ms-settings:dateandtime".into())
        );
        assert!(plan(&item, Action::Open, &["extra".into()]).is_err());
        item.id = "ms-settings:unknown".into();
        assert!(plan(&item, Action::Open, &[]).is_err());
    }

    #[test]
    fn system_actions_cannot_bypass_desktop_confirmation() {
        let mut item = Target::new(
            "system:action:shutdown",
            "关机",
            Glyph::Settings,
            Destination::SystemAction("shutdown"),
            "",
        );
        for action in [
            Action::Open,
            Action::Administrator,
            Action::Locate,
            Action::Copy,
        ] {
            assert!(plan(&item, action, &[]).is_err());
        }
        for (destination, uri) in [
            (Destination::ThisPc, "shell:MyComputerFolder"),
            (Destination::RecycleBin, "shell:RecycleBinFolder"),
        ] {
            item.destination = destination;
            assert_eq!(
                plan(&item, Action::Open, &[]).unwrap(),
                Plan::Shell(uri.into())
            );
            assert!(plan(&item, Action::Open, &["extra".into()]).is_err());
        }
    }

    #[test]
    fn packages_accept_an_identity_only() {
        let name = "Example_abcdefghijklm!Main";
        let mut item = Target::new(
            "fixture",
            "test",
            Glyph::Application,
            Destination::Packaged(name.into()),
            "",
        );
        assert_eq!(
            plan(&item, Action::Open, &[]).unwrap(),
            Plan::Package(name.into())
        );
        assert!(plan(&item, Action::Open, &["--flag".into()]).is_err());
        assert!(plan(&item, Action::Locate, &[]).is_err());
        item.destination = Destination::Packaged("test.exe".into());
        assert!(plan(&item, Action::Open, &[]).is_err());
    }
    #[test]
    fn editing_a_profile_is_lossless() {
        let args = [
            "",
            "--profile=dev",
            "有 空格\\",
            "ab\"cd",
            r#"a\\\"b"#,
            r"C:\demo\",
        ]
        .map(str::to_owned);
        assert_eq!(arguments(&display_arguments(&args)).unwrap(), args);
    }
    #[test]
    fn arguments_preserve_paths_and_are_never_shell_fragments() {
        let args = arguments(r#""C:\项目 甲\test" --flag "x&y" """#).unwrap();
        assert_eq!(args, [r"C:\项目 甲\test", "--flag", "x&y", ""]);
        assert!(arguments("\"unfinished").is_err());
        let item = Target::new(
            "demo",
            "fixture",
            Glyph::Application,
            Destination::Program(r"C:\fixture\demo.exe".into()),
            "",
        );
        assert_eq!(
            plan(&item, Action::Open, &args).unwrap(),
            Plan::Program(r"C:\fixture\demo.exe".into(), args)
        );
    }
    #[test]
    fn unknown_schemes_and_missing_targets_are_not_executed() {
        let mut item = Target::new(
            "fixture",
            "test",
            Glyph::Globe,
            Destination::Website("file://invalid".into()),
            "",
        );
        assert!(plan(&item, Action::Open, &[]).is_err());
        item.destination = Destination::Program(
            std::env::temp_dir()
                .join(flowgo_core::diagnostics::Operation::begin().id())
                .join("absent.exe"),
        );
        assert!(perform(&item, Action::Open, &[]).is_err());
    }

    #[test]
    fn prepare_separates_immediate_outcomes_from_external_launches_and_validates_synchronously() {
        let copy_item = Target::new(
            "copy",
            "复制",
            Glyph::Globe,
            Destination::Copy("hello".into()),
            "",
        );
        assert!(matches!(
            prepare(&copy_item, Action::Open, &[]).unwrap(),
            Prepared::Immediate(Outcome::Copy(ref v)) if v == "hello"
        ));

        let settings_item = Target::new("settings", "设置", Glyph::Settings, Destination::Settings, "");
        assert!(matches!(
            prepare(&settings_item, Action::Open, &[]).unwrap(),
            Prepared::Immediate(Outcome::Settings)
        ));

        let fav_item = Target::new(
            "explorer",
            "资源管理器",
            Glyph::Folder,
            Destination::Program(r"C:\Windows\explorer.exe".into()),
            "",
        );
        assert!(matches!(
            prepare(&fav_item, Action::Favorite, &[]).unwrap(),
            Prepared::Immediate(Outcome::Favorite)
        ));

        let web_item = Target::new(
            "web",
            "示例网页",
            Glyph::Globe,
            Destination::Website("https://example.com".into()),
            "",
        );
        assert!(matches!(
            prepare(&web_item, Action::Open, &[]).unwrap(),
            Prepared::Launch(_)
        ));

        let missing_prog = Target::new(
            "missing",
            "缺失",
            Glyph::Application,
            Destination::Program(
                std::env::temp_dir()
                    .join(flowgo_core::diagnostics::Operation::begin().id())
                    .join("absent.exe"),
            ),
            "",
        );
        assert!(prepare(&missing_prog, Action::Open, &[]).is_err());
    }
}

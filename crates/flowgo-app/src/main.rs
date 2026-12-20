//! The normal and secondary launch paths never evaluate command-line input.
#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod desktop;
use desktop::Desktop;
use flowgo_app::logging::Log;
use flowgo_core::{Preferences, recovery::Mode};
use flowgo_platform::windows::{DesktopEvent, forward};
use flowgo_storage::{Instance, Store};
use flowgo_ui::language::{self, tr};
use std::{
    env, io,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

#[derive(Debug, PartialEq, Eq)]
enum Request {
    Desktop(Option<DesktopEvent>),
    Background,
    Relaunch,
    RelaunchShow,
    RelaunchBackground,
    RelaunchMcp,
    Safe,
}

fn request(mut args: impl Iterator<Item = String>) -> io::Result<Request> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            tr(
                "可用选项为 --show、--settings、--safe-mode、--background、--files [查询] 和 --query <文本>",
            ),
        )
    };
    let event = match args.next().as_deref() {
        None => None,
        Some("--safe-mode") if args.next().is_none() => return Ok(Request::Safe),
        Some("--relaunch-mcp") if args.next().is_none() => return Ok(Request::RelaunchMcp),
        Some("--relaunch-background") if args.next().is_none() => {
            return Ok(Request::RelaunchBackground);
        }
        Some("--relaunch-show") if args.next().is_none() => return Ok(Request::RelaunchShow),
        Some("--relaunch") if args.next().is_none() => return Ok(Request::Relaunch),
        Some("--settings") => Some(DesktopEvent::Settings),
        Some("--show") => Some(DesktopEvent::Show(String::new())),
        Some("--files") => {
            let query = args.next().unwrap_or_default();
            if query.chars().count() > 1024 || query.chars().any(char::is_control) {
                return Err(invalid());
            }
            Some(DesktopEvent::Files(query))
        }
        Some("--query") => {
            let q = args.next().ok_or_else(invalid)?;
            if q.chars().count() > 1024 || q.chars().any(char::is_control) {
                return Err(invalid());
            }
            Some(DesktopEvent::Show(q))
        }
        Some("--background") if args.next().is_none() => return Ok(Request::Background),
        _ => return Err(invalid()),
    };
    if args.next().is_some() {
        return Err(invalid());
    }
    Ok(Request::Desktop(event))
}

fn send(root: &Path, event: &DesktopEvent) -> io::Result<()> {
    for _ in 0..40 {
        if let Ok(info) = std::fs::read_to_string(root.join("desktop.endpoint"))
            && let Some((id, key)) = info.split_once(' ')
            && let Ok(id) = id.parse()
            && forward(id, key, event)
        {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        tr("现有实例暂时无法响应，请从托盘打开"),
    ))
}
fn data_root() -> io::Result<PathBuf> {
    let base = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or(io::ErrorKind::NotFound)?;
    flowgo_storage::portable::private_root(&base, &env::current_exe()?)
}

struct Protection {
    mode: Mode,
    load_operation: Option<String>,
}

fn refresh_index_drives(root: &Path, prefs: &mut Preferences) {
    // UI Automation uses a synthetic, pre-authorized project. Never widen
    // this fixture to the test machine's real volumes.
    #[cfg(feature = "mcp-fixture")]
    if let Some(base) = env::var_os("FLOWGO_FIXTURE").map(PathBuf::from)
        && root == base.join("flowGo")
        && prefs.files.roots.len() == 1
        && prefs.files.roots[0].path == base.join("Project")
    {
        return;
    }
    let files = &mut prefs.files;
    let mut drives = flowgo_files::fixed_drive_index(root).roots;
    // Keep exclusions for temporarily offline drives until they return.
    for old in &files.roots {
        if !drives
            .iter()
            .any(|r| flowgo_core::index::covered(&old.path, &r.path))
            && files
                .excluded
                .iter()
                .any(|p| flowgo_core::index::covered(p, &old.path))
            && !drives
                .iter()
                .any(|r| r.alias.eq_ignore_ascii_case(&old.alias) || r.identity == old.identity)
        {
            drives.push(old.clone());
        }
    }
    files.excluded.retain(|p| {
        drives
            .iter()
            .any(|r| flowgo_core::index::covered(p, &r.path))
    });
    files.roots = drives;
}

fn load_preferences(
    root: &Path,
    store: &Store,
    log: &Log,
    safe: bool,
) -> (Preferences, Option<Protection>) {
    if safe {
        return (
            Preferences::safe_start(),
            Some(Protection {
                mode: Mode::Manual,
                load_operation: None,
            }),
        );
    }
    match store.load_or_else(flowgo_app::new_desktop_preferences) {
        Ok(mut p) => {
            if p.files.enabled {
                refresh_index_drives(root, &mut p);
            }
            (p, None)
        }
        Err(e) => {
            let mode = match e.kind() {
                io::ErrorKind::InvalidData => Mode::Corrupt,
                io::ErrorKind::Unsupported => Mode::Newer,
                _ => Mode::Unavailable,
            };
            let operation = log.settings_load_failure(e.raw_os_error());
            (
                Preferences::safe_start(),
                Some(Protection {
                    mode,
                    load_operation: Some(operation),
                }),
            )
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if let Some(result) = desktop::tabs::native_host() {
        return Ok(result?);
    }
    if env::args_os().len() == 2
        && env::args_os().nth(1).as_deref()
            == Some(std::ffi::OsStr::new(flowgo_files::worker::FLAG))
    {
        std::panic::set_hook(Box::new(|_| {}));
        return Ok(flowgo_files::worker::serve()?);
    }
    flowgo_files::worker::enable();
    if env::args_os().len() == 2
        && env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--mcp-stdio"))
    {
        return Ok(flowgo_mcp::forward_stdio(&data_root()?)?);
    }
    // CLI and second-instance errors precede loading preferences, including safe mode.
    language::set_english(flowgo_platform::windows::english_ui());
    let request = request(env::args().skip(1))?;
    let root = data_root()?;
    let mut instance = Instance::acquire(&root)?;
    if instance.is_none()
        && matches!(
            request,
            Request::Relaunch
                | Request::RelaunchShow
                | Request::RelaunchMcp
                | Request::RelaunchBackground
        )
    {
        for _ in 0..40 {
            thread::sleep(Duration::from_millis(100));
            instance = Instance::acquire(&root)?;
            if instance.is_some() {
                break;
            }
        }
    }
    let Some(_instance) = instance else {
        let event = match request {
            Request::Background | Request::RelaunchBackground => return Ok(()),
            Request::Safe => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    tr("请先从托盘退出正在运行的 flowGo，再使用 --safe-mode 启动。"),
                )
                .into());
            }
            Request::Relaunch | Request::RelaunchMcp => Some(DesktopEvent::Settings),
            Request::RelaunchShow => Some(DesktopEvent::Show(String::new())),
            Request::Desktop(event) => event,
        };
        send(&root, &event.unwrap_or(DesktopEvent::Show(String::new())))?;
        return Ok(());
    };
    let log = Log::open(root.join("logs"));
    let store = Store::new(&root);
    let (prefs, protection) = load_preferences(&root, &store, &log, request == Request::Safe);
    log.configure(prefs.errors, prefs.private);
    let mcp = request == Request::RelaunchMcp && protection.is_none();
    let background = matches!(request, Request::Background | Request::RelaunchBackground);
    let initial = match request {
        Request::Background | Request::RelaunchBackground => None,
        Request::RelaunchShow if protection.is_none() => Some(DesktopEvent::Show(String::new())),
        Request::Desktop(event) if protection.is_none() => event,
        _ => Some(DesktopEvent::Settings),
    };
    let mut app = Desktop::new(root, log, store, prefs, initial, protection);
    app.background = background;
    if mcp {
        app.open_mcp_settings();
    }
    let options = app.options();
    cpui::run(options, app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_line_is_not_an_execution_channel() {
        let parse = |v: Vec<&str>| request(v.into_iter().map(str::to_owned));
        assert_eq!(parse(vec![]).unwrap(), Request::Desktop(None));
        assert_eq!(parse(vec!["--background"]).unwrap(), Request::Background);
        assert!(parse(vec!["--background", "--show"]).is_err());
        assert_eq!(parse(vec!["--safe-mode"]).unwrap(), Request::Safe);
        assert_eq!(
            parse(vec!["--relaunch-show"]).unwrap(),
            Request::RelaunchShow
        );
        assert!(parse(vec!["--relaunch-show", "--show"]).is_err());
        assert_eq!(parse(vec!["--relaunch"]).unwrap(), Request::Relaunch);
        assert_eq!(
            parse(vec!["--relaunch-background"]).unwrap(),
            Request::RelaunchBackground
        );
        assert!(parse(vec!["--relaunch-background", "--show"]).is_err());
        assert_eq!(parse(vec!["--relaunch-mcp"]).unwrap(), Request::RelaunchMcp);
        assert!(parse(vec!["--relaunch-mcp", "--show"]).is_err());
        assert!(parse(vec!["--safe-mode", "--show"]).is_err());
        assert!(parse(vec!["--settings", "--safe-mode"]).is_err());
        assert!(parse(vec!["--run", "demo"]).is_err());
        assert!(parse(vec!["--settings", "--run"]).is_err());
        assert_eq!(
            parse(vec!["--files", "@demo ext:rs"]).unwrap(),
            Request::Desktop(Some(DesktopEvent::Files("@demo ext:rs".into())))
        );
        assert!(parse(vec!["--files", "word", "--run"]).is_err());
        assert_eq!(
            parse(vec!["--query", "> test"]).unwrap(),
            Request::Desktop(Some(DesktopEvent::Show("> test".into())))
        );
    }
}

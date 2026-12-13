//! The normal and secondary launch paths never evaluate command-line input.
#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod desktop;
use desktop::Desktop;
use flowgo_app::logging::Log;
use flowgo_core::{Preferences, diagnostics::*};
use flowgo_platform::windows::{DesktopEvent, forward};
use flowgo_storage::{Instance, Store};
use std::{
    env, io,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

fn request(mut args: impl Iterator<Item = String>) -> io::Result<Option<DesktopEvent>> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "可用选项为 --show、--settings、--background、--files [查询] 和 --query <文本>",
        )
    };
    let event = match args.next().as_deref() {
        None => return Ok(None),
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
        Some("--background") => None,
        _ => return Err(invalid()),
    };
    if args.next().is_some() {
        return Err(invalid());
    }
    Ok(event)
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
        "现有实例暂时无法响应，请从托盘打开",
    ))
}
fn data_root() -> io::Result<PathBuf> {
    let base = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or(io::ErrorKind::NotFound)?;
    Ok(base.join("flowGo"))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if env::args_os().len() == 2
        && env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--mcp-stdio"))
    {
        return Ok(flowgo_mcp::forward_stdio(&data_root()?)?);
    }
    let event = request(env::args().skip(1))?;
    let root = data_root()?;
    let Some(_instance) = Instance::acquire(&root)? else {
        if env::args().nth(1).as_deref() != Some("--background") {
            send(&root, &event.unwrap_or(DesktopEvent::Show(String::new())))?;
        }
        return Ok(());
    };
    let log = Log::open(root.join("logs"));
    let store = Store::new(&root);
    let (prefs, warning) = match store.load() {
        Ok(p) => (p, None),
        Err(e) => {
            let event = Event::failure(
                Module::Settings,
                Stage::Start,
                Code::LoadFailed,
                e.raw_os_error(),
            );
            log.writer().record(event);
            (
                Preferences {
                    onboarded: true,
                    shortcuts: false,
                    source_options: Default::default(),
                    private: true,
                    errors: false,
                    ..Default::default()
                },
                Some(format!(
                    "配置异常，已进入只读模式。LoadFailed · {}",
                    event.operation.id()
                )),
            )
        }
    };
    log.configure(prefs.errors, prefs.private);
    let initial = if warning.is_some() {
        Some(DesktopEvent::Settings)
    } else {
        event
    };
    let app = Desktop::new(root, log, store, prefs, initial, warning);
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
        assert!(parse(vec!["--run", "demo"]).is_err());
        assert!(parse(vec!["--settings", "--run"]).is_err());
        assert_eq!(
            parse(vec!["--files", "@demo ext:rs"]).unwrap(),
            Some(DesktopEvent::Files("@demo ext:rs".into()))
        );
        assert!(parse(vec!["--files", "word", "--run"]).is_err());
        assert_eq!(
            parse(vec!["--query", "> test"]).unwrap(),
            Some(DesktopEvent::Show("> test".into()))
        );
    }
}

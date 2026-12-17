//! On-demand lookup for the launcher's optional window source.
use super::*;
use crate::windows::{
    file_identity,
    pipe::{WindowLogon, same_logon},
};
use std::{os::windows::io::OwnedHandle, path::PathBuf};

pub struct SearchWindow {
    pub window: ProgramWindow,
    pub path: PathBuf,
    pub program_id: String,
}

impl SearchWindow {
    /// An ephemeral ID, independent of the position and title.
    pub fn id(&self) -> String {
        let key = self.window.key;
        format!(
            "temporary:window:{}:{}:{}:{}",
            key.process.pid, key.process.born, key.thread, key.handle
        )
    }
    pub fn activate(&self) -> io::Result<()> {
        let _process = WindowLogon::current()?.check(self.window.key.process.pid)?;
        self.window.activate(&self.path, &self.program_id)
    }
}

struct Owner {
    stamp: ProcessStamp,
    path: PathBuf,
    program_id: String,
    _handle: OwnedHandle,
}

impl Owner {
    fn resolve(
        pid: u32,
        included: Option<&BTreeMap<PathBuf, String>>,
        logon: Option<&WindowLogon>,
        denied: &mut bool,
    ) -> Option<Self> {
        let handle = match logon {
            Some(session) => session.check(pid).inspect_err(|_| *denied = true).ok()?,
            None => same_logon(pid).ok()?,
        };
        let stamp = ProcessStamp::from_handle(handle.as_raw_handle())?;
        let path = image(pid)?;
        if !fixed_path(&path) || !path.extension()?.eq_ignore_ascii_case("exe") {
            return None;
        }
        let program_id = match included {
            Some(allowed) => allowed.get(&path)?.clone(),
            None => {
                directory_identity(path.parent()?).ok()?;
                file_identity(&path)
                    .inspect_err(|e| *denied |= e.kind() == io::ErrorKind::PermissionDenied)
                    .ok()?
            }
        };
        if Program::check(&path, &program_id)
            .inspect_err(|e| *denied |= e.kind() == io::ErrorKind::PermissionDenied)
            .ok()?
            .matching_process(pid)?
            != stamp
        {
            return None;
        }
        Some(Self {
            stamp,
            path,
            program_id,
            _handle: handle,
        })
    }
}

/// Enumerate once, checking the logon and optional executable allowlist before
/// requesting a title. No window thumbnails, command lines or disk caches.
pub fn searchable_windows(
    included: Option<&BTreeMap<PathBuf, String>>,
    current: impl Fn() -> bool,
) -> io::Result<(Vec<SearchWindow>, bool)> {
    let result = enumerate(included, current, None)?;
    Ok((result.hits, result.partial))
}

#[derive(Default)]
pub struct WindowResults {
    pub hits: Vec<SearchWindow>,
    pub partial: bool,
    pub denied: bool,
}

/// The launcher may list and focus linked UAC windows. Management keeps the
/// stricter non-elevated policy in searchable_windows.
pub fn launcher_windows(
    included: Option<&BTreeMap<PathBuf, String>>,
    current: impl Fn() -> bool,
) -> io::Result<WindowResults> {
    enumerate(included, current, Some(&WindowLogon::current()?))
}

fn enumerate(
    included: Option<&BTreeMap<PathBuf, String>>,
    current: impl Fn() -> bool,
    logon: Option<&WindowLogon>,
) -> io::Result<WindowResults> {
    if included.is_some_and(BTreeMap::is_empty) || !current() {
        return Ok(WindowResults::default());
    }
    let mut processes = BTreeMap::new();
    let mut result = WindowResults::default();
    let mut displays = None;
    for (index, (handle, pid, thread)) in handles(None)?.into_iter().enumerate() {
        if !current() || index >= 512 || result.hits.len() >= 256 {
            result.partial = true;
            return Ok(result);
        }
        let Some(app) = processes
            .entry(pid)
            .or_insert_with(|| Owner::resolve(pid, included, logon, &mut result.denied))
        else {
            continue;
        };
        let hwnd = handle.get() as HWND;
        if !current() || !displayed(hwnd) || owner(hwnd) != Some((pid, thread)) {
            continue;
        }
        let Ok(caption) = title(hwnd) else { continue };
        if caption.trim().is_empty() || caption.len() > 4096 || owner(hwnd) != Some((pid, thread)) {
            continue;
        }
        // SAFETY: a borrowed, visible window of a checked process. Reads state only.
        let minimized = unsafe { IsIconic(hwnd) != 0 };
        result.hits.push(SearchWindow {
            window: ProgramWindow {
                key: WindowKey {
                    handle,
                    thread,
                    process: app.stamp,
                },
                title: caption,
                screen: screen(hwnd, displays.get_or_insert_with(monitors)),
                minimized,
            },
            path: app.path.clone(),
            program_id: app.program_id.clone(),
        });
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a visible test window on the interactive desktop"]
    fn finds_live_window() {
        let pid = std::env::var("FLOWGO_TEST_WINDOW_PID")
            .unwrap()
            .parse::<u32>()
            .unwrap();
        let logon = WindowLogon::current().unwrap();
        logon.check(pid).unwrap();
        let report = launcher_windows(None, || true).unwrap();
        assert!(
            report
                .hits
                .iter()
                .any(|hit| hit.window.key.process.pid == pid)
        );
    }

    #[test]
    fn no_enumeration_with_empty_scope_or_cancelled_request() {
        assert!(
            searchable_windows(Some(&BTreeMap::new()), || true)
                .unwrap()
                .0
                .is_empty()
        );
        assert!(searchable_windows(None, || false).unwrap().0.is_empty());
        let own = WindowLogon::current()
            .unwrap()
            .check(std::process::id())
            .unwrap();
        assert_eq!(
            ProcessStamp::from_handle(own.as_raw_handle()).unwrap().pid,
            std::process::id()
        );
        assert!(same_logon(0).is_err());
    }
}

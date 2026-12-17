//! Process listing and termination for the explicit `kill` command only.
//! Never terminates this process, its parent chain is not inspected, and session 0 /
//! well-known system processes are refused.
use std::io;
use windows_sys::Win32::{
    Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess},
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessEntry {
    pub pid: u32,
    pub name: String,
}

const PROTECTED: &[&str] = &[
    "system",
    "registry",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "lsaiso.exe",
    "svchost.exe",
    "fontdrvhost.exe",
    "dwm.exe",
    "memory compression",
    "secure system",
];

pub fn protected(name: &str) -> bool {
    PROTECTED.iter().any(|p| p.eq_ignore_ascii_case(name))
}

fn session(pid: u32) -> Option<u32> {
    let mut id = 0;
    // SAFETY: plain out-parameter.
    (unsafe { ProcessIdToSessionId(pid, &mut id) } != 0).then_some(id)
}

/// Processes of the current interactive session, excluding this process and protected names.
pub fn processes() -> io::Result<Vec<ProcessEntry>> {
    let own = std::process::id();
    let mine = session(own);
    // SAFETY: snapshot handle closed below on every path.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let mut out = vec![];
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: entry.dwSize is initialised as required by the API.
    let mut ok = unsafe { Process32FirstW(snap, &mut entry) } != 0;
    while ok {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
        let pid = entry.th32ProcessID;
        if pid > 4 && pid != own && !protected(&name) && session(pid) == mine {
            out.push(ProcessEntry { pid, name });
        }
        // SAFETY: same snapshot and initialised entry.
        ok = unsafe { Process32NextW(snap, &mut entry) } != 0;
    }
    // SAFETY: valid snapshot handle.
    unsafe { CloseHandle(snap) };
    Ok(out)
}

/// Terminate a process after re-checking that it still has the expected image name.
pub fn terminate(pid: u32, expected: &str) -> io::Result<()> {
    if pid == std::process::id() || protected(expected) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let current = processes()?
        .into_iter()
        .find(|p| p.pid == pid)
        .ok_or(io::ErrorKind::NotFound)?;
    if !current.name.eq_ignore_ascii_case(expected) {
        return Err(io::ErrorKind::NotFound.into());
    }
    // SAFETY: handle closed on both paths; no inheritance.
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        let ok = TerminateProcess(h, 1) != 0;
        let err = io::Error::last_os_error();
        CloseHandle(h);
        if ok { Ok(()) } else { Err(err) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn listing_excludes_self_and_protected_names() {
        let list = processes().unwrap();
        assert!(list.iter().all(|p| p.pid != std::process::id()));
        assert!(list.iter().all(|p| !protected(&p.name)));
        assert!(terminate(std::process::id(), "x.exe").is_err());
        assert!(terminate(1234, "lsass.exe").is_err());
    }
}

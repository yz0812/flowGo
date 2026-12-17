//! Fixed local Windows actions. Search text is never a command or an argument.
use super::shortcut;
use std::{
    ffi::OsString,
    io,
    net::IpAddr,
    os::windows::{ffi::OsStringExt, io::AsRawHandle},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows::{
    Networking::Connectivity::NetworkInformation,
    Win32::{
        Foundation::{E_ABORT, ERROR_CANCELLED},
        Media::Audio::{
            Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole,
            eRender,
        },
        System::Com::{CLSCTX_ALL, CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{COPYENGINE_E_USER_CANCELLED, IShellDispatch, Shell},
    },
    core::{HRESULT, HSTRING},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_SUCCESS, FILETIME, GetLastError, HWND, SetLastError},
    Security::{
        AdjustTokenPrivileges, ImpersonateSelf, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
        SE_SHUTDOWN_NAME, SecurityImpersonation, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES,
    },
    System::{
        Power::{IsPwrHibernateAllowed, SetSuspendState},
        RestartManager::{
            CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RM_UNIQUE_PROCESS, RmEndSession, RmExplorer,
            RmGetList, RmRebootReasonNone, RmRegisterResources, RmRestart, RmShutdown,
            RmShutdownOnlyRegistered, RmStartSession, RmStatusRunning, RmStatusUnknown,
        },
        Shutdown::{
            EWX_LOGOFF, EWX_POWEROFF, EWX_REBOOT, ExitWindowsEx, LockWorkStation,
            SHTDN_REASON_FLAG_PLANNED,
        },
        SystemInformation::{
            ComputerNameDnsHostname, GetComputerNameExW, GetSystemDirectoryW,
            GetSystemWindowsDirectoryW,
        },
        Threading::{
            GetCurrentThread, GetProcessTimes, OpenThreadToken, QueryFullProcessImageNameW,
        },
    },
    UI::{
        Shell::{SHERB_NOCONFIRMATION, SHEmptyRecycleBinW},
        WindowsAndMessaging::{
            GetDesktopWindow, GetShellWindow, GetWindowThreadProcessId, IDYES, MB_DEFBUTTON2,
            MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO, MessageBoxExW, SC_MONITORPOWER,
            SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SYSCOMMAND,
        },
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Power {
    Sleep,
    Hibernate,
    Shutdown,
    Restart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Lock,
    Power(Power),
    Logoff,
    MonitorOff,
    SetMute(bool),
    Desktop,
    EmptyBin,
    RestartExplorer,
    TaskManager,
    Ip,
    Hostname,
}

impl Action {
    fn parse(id: &str) -> io::Result<Self> {
        Ok(match id {
            "lock" => Self::Lock,
            "sleep" => Self::Power(Power::Sleep),
            "hibernate" => Self::Power(Power::Hibernate),
            "shutdown" => Self::Power(Power::Shutdown),
            "restart" => Self::Power(Power::Restart),
            "logoff" => Self::Logoff,
            "monitor-off" => Self::MonitorOff,
            "mute" => Self::SetMute(true),
            "unmute" => Self::SetMute(false),
            "desktop" => Self::Desktop,
            "empty-bin" => Self::EmptyBin,
            "restart-explorer" => Self::RestartExplorer,
            "ip" => Self::Ip,
            "hostname" => Self::Hostname,
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        })
    }

    fn prompt(self, english: bool) -> Option<&'static str> {
        let (zh, en) = match self {
            Self::Lock => ("确定要锁定电脑吗？", "Lock this computer?"),
            Self::Power(Power::Sleep) => (
                "确定要让电脑进入睡眠吗？正在进行的任务可能会中断。",
                "Put this computer to sleep? Running tasks may be interrupted.",
            ),
            Self::Power(Power::Hibernate) => (
                "确定要让电脑进入休眠吗？正在进行的任务可能会中断。",
                "Hibernate this computer? Running tasks may be interrupted.",
            ),
            Self::Power(Power::Shutdown) => (
                "确定要关机吗？请先保存工作，未保存的内容可能会丢失。",
                "Shut down this computer? Save your work first. Unsaved changes may be lost.",
            ),
            Self::Power(Power::Restart) => (
                "确定要重启电脑吗？请先保存工作，未保存的内容可能会丢失。",
                "Restart this computer? Save your work first. Unsaved changes may be lost.",
            ),
            Self::Logoff => (
                "确定要注销当前账户吗？请先保存工作，未保存的内容可能会丢失。",
                "Sign out of this account? Save your work first. Unsaved changes may be lost.",
            ),
            Self::MonitorOff => (
                "确定要关闭显示器吗？移动鼠标或按键可重新点亮屏幕。",
                "Turn off the display? Move the mouse or press a key to wake it.",
            ),
            Self::EmptyBin => (
                "确定要清空所有驱动器的回收站吗？所有项目将被永久删除，无法撤销。",
                "Empty the Recycle Bin on all drives? All items will be permanently deleted. This cannot be undone.",
            ),
            Self::RestartExplorer => (
                "确定要重启 Windows 资源管理器吗？桌面和任务栏会暂时消失，文件操作可能中断。请先等待复制或移动完成。",
                "Restart Windows Explorer? The desktop and taskbar will disappear briefly. Wait for file transfers to finish first.",
            ),
            Self::TaskManager => (
                "无法确认 Windows 资源管理器已安全重启。要打开任务管理器吗？\n\n在“进程”中选择“Windows 资源管理器”，点击“重新启动”。若桌面消失且找不到该进程，请选择“运行新任务”，输入 explorer.exe。",
                "Could not confirm that Windows Explorer restarted safely. Open Task Manager?\n\nIn Processes, select Windows Explorer and choose Restart. If the desktop is missing and Explorer is absent, choose Run new task and enter explorer.exe.",
            ),
            Self::SetMute(_) | Self::Desktop | Self::Ip | Self::Hostname => return None,
        };
        Some(if english { en } else { zh })
    }
}

const CONFIRM_STYLE: u32 = MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND;

/// Modal Yes/No confirmation owned by the launcher window (default No). True only for Yes.
pub fn confirm(owner: isize, prompt: &str, english: bool) -> bool {
    let message = HSTRING::from(prompt);
    let language = if english { 0x0409 } else { 0x0804 };
    // SAFETY: owner is borrowed for the dialog. Both strings outlive the call.
    let reply = unsafe {
        MessageBoxExW(
            owner as HWND,
            message.as_ptr(),
            windows_sys::w!("FlowGo"),
            CONFIRM_STYLE,
            language,
        )
    };
    reply == IDYES
}

/// Call on the launcher's UI thread with the owner HWND (or zero).
/// Only ip and hostname return text for the caller to copy. A declined
/// confirmation yields Interrupted. If an Explorer restart cannot be confirmed,
/// a separate prompt offers to open Task Manager for manual recovery.
pub fn execute(id: &str, owner: isize, english: bool) -> io::Result<Option<String>> {
    let owner = owner as HWND;
    dispatch(
        id,
        english,
        |prompt| {
            let message = HSTRING::from(prompt);
            let language = if english { 0x0409 } else { 0x0804 };
            // SAFETY: owner is borrowed for the dialog. Both strings outlive the call.
            let reply = unsafe {
                MessageBoxExW(
                    owner,
                    message.as_ptr(),
                    windows_sys::w!("FlowGo"),
                    CONFIRM_STYLE,
                    language,
                )
            };
            checked(reply != 0)?;
            Ok(reply)
        },
        |action| perform(action, owner),
    )
}

fn dispatch(
    id: &str,
    english: bool,
    mut ask: impl FnMut(&str) -> io::Result<i32>,
    mut run: impl FnMut(Action) -> io::Result<Option<String>>,
) -> io::Result<Option<String>> {
    let mut confirmed = |action: Action| {
        if let Some(prompt) = action.prompt(english)
            && ask(prompt)? != IDYES
        {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        Ok(())
    };
    let action = Action::parse(id)?;
    confirmed(action)?;
    match run(action) {
        Err(e) if action == Action::RestartExplorer && e.kind() != io::ErrorKind::Interrupted => {
            confirmed(Action::TaskManager)?;
            run(Action::TaskManager)
        }
        outcome => outcome,
    }
}

fn perform(action: Action, owner: HWND) -> io::Result<Option<String>> {
    match action {
        // SAFETY: these calls take no pointers and never force applications to exit.
        Action::Lock => checked(unsafe { LockWorkStation() } != 0)?,
        Action::Logoff => {
            checked(unsafe { ExitWindowsEx(EWX_LOGOFF, SHTDN_REASON_FLAG_PLANNED) } != 0)?
        }
        Action::Power(request) => power(request)?,
        Action::MonitorOff => monitor_off()?,
        Action::SetMute(muted) => set_mute(muted)?,
        Action::Desktop => {
            let _apartment = shortcut::apartment()?;
            // SAFETY: use only the built-in Shell class on the current COM thread.
            unsafe {
                let shell: IShellDispatch =
                    CoCreateInstance(&Shell, None, CLSCTX_ALL).map_err(io::Error::other)?;
                shell.MinimizeAll().map_err(io::Error::other)?;
            }
        }
        Action::EmptyBin => {
            let _apartment = shortcut::apartment()?;
            // SAFETY: confirmation explicitly covered all drives (null root).
            let result = unsafe { SHEmptyRecycleBinW(owner, null(), SHERB_NOCONFIRMATION) };
            recycle_result(HRESULT(result))?;
        }
        Action::RestartExplorer => restart_explorer()?,
        Action::TaskManager => open_task_manager()?,
        Action::Ip => return local_ip().map(Some),
        Action::Hostname => return hostname().map(Some),
    }
    Ok(None)
}

fn checked(ok: bool) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn recycle_result(status: HRESULT) -> io::Result<()> {
    if status == ERROR_CANCELLED.to_hresult()
        || matches!(status, E_ABORT | COPYENGINE_E_USER_CANCELLED)
    {
        return Err(io::ErrorKind::Interrupted.into());
    }
    status.ok().map_err(io::Error::other)
}

fn power(request: Power) -> io::Result<()> {
    // A fresh thread gets its own token. Its lifetime bounds the privilege even
    // on error, without changing the launcher process or the caller's token.
    std::thread::Builder::new()
        .spawn(move || {
            let mut state = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                ..Default::default()
            };
            state.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
            let mut token = null_mut();
            // SAFETY: one fixed local privilege, own thread only, no token inheritance.
            // The token handle is closed immediately after adjusting it.
            unsafe {
                checked(
                    LookupPrivilegeValueW(null(), SE_SHUTDOWN_NAME, &mut state.Privileges[0].Luid)
                        != 0,
                )?;
                checked(ImpersonateSelf(SecurityImpersonation) != 0)?;
                checked(
                    OpenThreadToken(GetCurrentThread(), TOKEN_ADJUST_PRIVILEGES, 0, &mut token)
                        != 0,
                )?;
                let adjusted = AdjustTokenPrivileges(token, 0, &state, 0, null_mut(), null_mut());
                // Success can still report ERROR_NOT_ALL_ASSIGNED.
                let error = GetLastError();
                CloseHandle(token);
                if adjusted == 0 || error != ERROR_SUCCESS {
                    return Err(io::Error::from_raw_os_error(error as i32));
                }

                // Do not force shutdown or disable wake events. Never silently
                // substitute sleep if the user requested hibernation.
                checked(match request {
                    Power::Sleep => SetSuspendState(false, false, false),
                    Power::Hibernate if !IsPwrHibernateAllowed() => {
                        return Err(io::ErrorKind::Unsupported.into());
                    }
                    Power::Hibernate => SetSuspendState(true, false, false),
                    Power::Shutdown => ExitWindowsEx(EWX_POWEROFF, SHTDN_REASON_FLAG_PLANNED) != 0,
                    Power::Restart => ExitWindowsEx(EWX_REBOOT, SHTDN_REASON_FLAG_PLANNED) != 0,
                })
            }
        })?
        .join()
        .map_err(|_| io::ErrorKind::Other)?
}

fn monitor_off() -> io::Result<()> {
    // SAFETY: send only the documented power-off request to the desktop,
    // never broadcast to arbitrary top-level windows. No pointer payload.
    unsafe {
        let desktop = GetDesktopWindow();
        checked(!desktop.is_null())?;
        SetLastError(ERROR_SUCCESS);
        if SendMessageTimeoutW(
            desktop,
            WM_SYSCOMMAND,
            SC_MONITORPOWER as usize,
            2,
            SMTO_ABORTIFHUNG,
            2000,
            null_mut(),
        ) == 0
        {
            let error = GetLastError();
            return Err(if error == ERROR_SUCCESS {
                io::ErrorKind::TimedOut.into()
            } else {
                io::Error::from_raw_os_error(error as i32)
            });
        }
    }
    Ok(())
}

fn set_mute(muted: bool) -> io::Result<()> {
    let _apartment = shortcut::apartment()?;
    // SAFETY: use the default playback endpoint on this apartment. Setting
    // an explicit state makes repeated mute/unmute requests idempotent.
    unsafe {
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER)
                .map_err(io::Error::other)?;
        let device = devices
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(io::Error::other)?;
        let volume: IAudioEndpointVolume = device
            .Activate(CLSCTX_ALL, None)
            .map_err(io::Error::other)?;
        volume.SetMute(muted, null()).map_err(io::Error::other)
    }
}

fn windows_directory(read: impl FnOnce(&mut [u16]) -> u32) -> io::Result<PathBuf> {
    let mut buffer = [0u16; 260];
    let len = read(&mut buffer) as usize;
    checked(len != 0)?;
    if len >= buffer.len() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let directory = PathBuf::from(OsString::from_wide(&buffer[..len]));
    if !directory.is_absolute() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(directory)
}

fn open_task_manager() -> io::Result<()> {
    // SAFETY: Windows writes at most the supplied capacity. No PATH lookup,
    // arguments or command interpreter.
    let directory = windows_directory(|buf| unsafe {
        GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32)
    })?;
    std::process::Command::new(directory.join("Taskmgr.exe")).spawn()?;
    Ok(())
}

fn shell_window() -> io::Result<(HWND, u32)> {
    let mut pid = 0;
    // SAFETY: only query the current desktop's shell window and its owner.
    unsafe {
        let window = GetShellWindow();
        if window.is_null()
            || GetWindowThreadProcessId(window, &mut pid) == 0
            || pid == 0
            || pid == std::process::id()
        {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok((window, pid))
    }
}

fn is_system_explorer(directory: &Path, image: &Path) -> bool {
    directory.is_absolute()
        && image
            .as_os_str()
            .eq_ignore_ascii_case(directory.join("explorer.exe").as_os_str())
}

fn restart_explorer() -> io::Result<()> {
    let shell = shell_window()?;
    // This keeps the same unelevated logon's process handle open through
    // registration and restart. Never search processes by executable name.
    let process = super::pipe::same_logon(shell.1)?;
    let mut name = vec![0u16; 32768];
    let mut len = name.len() as u32;
    let [mut created, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: both queries refer to the same live handle and use independent buffers.
    unsafe {
        checked(
            QueryFullProcessImageNameW(process.as_raw_handle(), 0, name.as_mut_ptr(), &mut len)
                != 0,
        )?;
        checked(
            GetProcessTimes(
                process.as_raw_handle(),
                &mut created,
                &mut exit,
                &mut kernel,
                &mut user,
            ) != 0,
        )?;
    }
    let image = PathBuf::from(OsString::from_wide(&name[..len as usize]));
    // SAFETY: query the shared Windows directory, ignoring environment overrides.
    let windows = windows_directory(|buf| unsafe {
        GetSystemWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32)
    })?;
    if !is_system_explorer(&windows, &image)
        || (created.dwLowDateTime == 0 && created.dwHighDateTime == 0)
        || shell_window()? != shell
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let target = RM_UNIQUE_PROCESS {
        dwProcessId: shell.1,
        ProcessStartTime: created,
    };
    let session = RestartSession::start()?;
    session.register_only(&target)?;
    if shell_window()? != shell {
        return Err(io::ErrorKind::NotFound.into());
    }
    // SAFETY: the checked session stays alive until both calls have returned.
    restart_registered(
        |flags| unsafe { RmShutdown(session.0, flags, None) },
        || unsafe { RmRestart(session.0, 0, None) },
    )
}

fn rm_result(code: u32) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

struct RestartSession(u32);

impl Drop for RestartSession {
    fn drop(&mut self) {
        // SAFETY: each successful RmStartSession has exactly one owner.
        unsafe {
            RmEndSession(self.0);
        }
    }
}

impl RestartSession {
    fn start() -> io::Result<Self> {
        let mut handle = 0;
        let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
        // SAFETY: fresh private session, buffer includes the required terminator.
        rm_result(unsafe { RmStartSession(&mut handle, 0, key.as_mut_ptr()) })?;
        Ok(Self(handle))
    }

    fn register_only(&self, target: &RM_UNIQUE_PROCESS) -> io::Result<()> {
        let mut info = RM_PROCESS_INFO::default();
        let (mut needed, mut count, mut reasons) = (0, 1, 0);
        // SAFETY: register exactly one PID and creation time. No paths, services
        // or wildcard resources. The single-entry buffer rejects a wider list.
        unsafe {
            rm_result(RmRegisterResources(self.0, 0, null(), 1, target, 0, null()))?;
            rm_result(RmGetList(
                self.0,
                &mut needed,
                &mut count,
                &mut info,
                &mut reasons,
            ))?;
        }
        if !restartable_explorer(target, &info, count, needed, reasons) {
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(())
    }
}

fn restartable_explorer(
    target: &RM_UNIQUE_PROCESS,
    info: &RM_PROCESS_INFO,
    count: u32,
    needed: u32,
    reasons: u32,
) -> bool {
    let actual = info.Process;
    count == 1
        && needed <= 1
        && reasons == RmRebootReasonNone as u32
        && actual.dwProcessId == target.dwProcessId
        && actual.ProcessStartTime.dwHighDateTime == target.ProcessStartTime.dwHighDateTime
        && actual.ProcessStartTime.dwLowDateTime == target.ProcessStartTime.dwLowDateTime
        && info.ApplicationType == RmExplorer
        && info.bRestartable != 0
        && [RmStatusUnknown, RmStatusRunning].contains(&(info.AppStatus as i32))
}

fn restart_registered(
    shutdown: impl FnOnce(u32) -> u32,
    restart: impl FnOnce() -> u32,
) -> io::Result<()> {
    // A failed shutdown may still have closed an application. Always attempt
    // restoration before reporting either error. Never use a force flag.
    let stopped = shutdown(RmShutdownOnlyRegistered as u32);
    let restarted = restart();
    rm_result(restarted)?;
    rm_result(stopped)
}

fn hostname() -> io::Result<String> {
    let mut buffer = [0u16; 256];
    let mut len = buffer.len() as u32;
    // SAFETY: len is the buffer capacity on input and the hostname length on success.
    checked(
        unsafe { GetComputerNameExW(ComputerNameDnsHostname, buffer.as_mut_ptr(), &mut len) } != 0,
    )?;
    String::from_utf16(&buffer[..len as usize]).map_err(|_| io::ErrorKind::InvalidData.into())
}

fn local_ip() -> io::Result<String> {
    // Query the local adapter inventory. No DNS resolution or network probe.
    let preferred = NetworkInformation::GetInternetConnectionProfile()
        .and_then(|p| p.NetworkAdapter())
        .and_then(|a| a.NetworkAdapterId())
        .ok();
    let names = NetworkInformation::GetHostNames().map_err(io::Error::other)?;
    let addresses = names.into_iter().filter_map(|name| {
        let adapter = name.IPInformation().ok()?.NetworkAdapter().ok()?;
        let address = name
            .CanonicalName()
            .ok()?
            .to_string()
            .parse::<IpAddr>()
            .ok()?;
        let active = preferred.is_some_and(|id| adapter.NetworkAdapterId().ok() == Some(id));
        Some((address, active))
    });
    choose_ip(addresses)
}

fn choose_ip(addresses: impl Iterator<Item = (IpAddr, bool)>) -> io::Result<String> {
    addresses
        .filter(|(ip, _)| !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast())
        .filter(|(ip, _)| match ip {
            IpAddr::V4(v4) => !v4.is_broadcast() && !v4.is_link_local(),
            IpAddr::V6(v6) => !v6.is_unicast_link_local(),
        })
        .min_by_key(|(ip, active)| (!active, ip.is_ipv6()))
        .map(|(ip, _)| ip.to_string())
        .ok_or(io::ErrorKind::AddrNotAvailable.into())
}

#[cfg(test)]
mod tests {
    // Keep both dialog and execution synthetic, even on the affirmative path.
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDCANCEL, IDNO, IDOK, MB_DEFMASK, MB_TYPEMASK,
    };

    const GUARDED: &[(&str, Action, &str, &str)] = &[
        ("lock", Action::Lock, "锁定电脑", "Lock"),
        ("sleep", Action::Power(Power::Sleep), "睡眠", "sleep"),
        (
            "hibernate",
            Action::Power(Power::Hibernate),
            "休眠",
            "Hibernate",
        ),
        (
            "shutdown",
            Action::Power(Power::Shutdown),
            "关机",
            "Shut down",
        ),
        (
            "restart",
            Action::Power(Power::Restart),
            "重启电脑",
            "Restart",
        ),
        ("logoff", Action::Logoff, "注销", "Sign out"),
        ("monitor-off", Action::MonitorOff, "关闭显示器", "display"),
        (
            "empty-bin",
            Action::EmptyBin,
            "永久删除",
            "permanently deleted",
        ),
        (
            "restart-explorer",
            Action::RestartExplorer,
            "重启 Windows 资源管理器",
            "Restart Windows Explorer",
        ),
    ];

    #[test]
    fn rejects_unknown_and_modified_ids_before_prompt_or_execution() {
        for id in [
            "",
            "LOCK",
            " shutdown",
            "restart ",
            "shutdown /f",
            "ip\n",
            "mute\0",
            "cmd.exe",
            "restart-explorer&dir",
            "taskmgr",
            "restart-explorer 1234",
        ] {
            let error = dispatch(
                id,
                false,
                |_| panic!("prompted for {id}"),
                |_| panic!("ran {id}"),
            )
            .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{id}");
        }
    }

    #[test]
    fn default_is_no_and_only_explicit_yes_can_proceed() {
        assert_eq!(CONFIRM_STYLE & MB_TYPEMASK, MB_YESNO);
        assert_eq!(CONFIRM_STYLE & MB_DEFMASK, MB_DEFBUTTON2);
        for &(id, _, _, _) in GUARDED {
            for response in [IDNO, IDCANCEL, IDOK, 0, -1] {
                let error =
                    dispatch(id, false, |_| Ok(response), |_| panic!("ran {id}")).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::Interrupted, "{id}");
            }
            let error = dispatch(
                id,
                true,
                |_| Err(io::ErrorKind::PermissionDenied.into()),
                |_| panic!("ran {id} after failed dialog"),
            )
            .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{id}");
        }
    }

    #[test]
    fn confirmation_names_the_exact_action_in_both_languages() {
        for &(id, expected, zh, en) in GUARDED {
            for (english, label) in [(false, zh), (true, en)] {
                let mut confirmed = false;
                let result = dispatch(
                    id,
                    english,
                    |prompt| {
                        assert!(prompt.contains(label), "{id}: {prompt}");
                        confirmed = true;
                        Ok(IDYES)
                    },
                    |action| {
                        assert_eq!(action, expected, "{id}");
                        Ok(None)
                    },
                )
                .unwrap();
                assert!(confirmed, "{id}");
                assert_eq!(result, None);
            }
        }
    }

    #[test]
    fn direct_actions_have_distinct_mute_states_and_pass_text_to_caller() {
        for (id, expected, answer) in [
            ("mute", Action::SetMute(true), None),
            ("unmute", Action::SetMute(false), None),
            ("desktop", Action::Desktop, None),
            ("ip", Action::Ip, Some("192.0.2.1")),
            ("hostname", Action::Hostname, Some("example")),
        ] {
            let result = dispatch(
                id,
                false,
                |_| panic!("prompted for {id}"),
                |action| {
                    assert_eq!(action, expected, "{id}");
                    Ok(answer.map(str::to_owned))
                },
            )
            .unwrap();
            assert_eq!(result.as_deref(), answer);
        }
    }

    #[test]
    fn explorer_path_must_match_the_system_copy_exactly() {
        let root = Path::new(r"C:\Windows");
        assert!(is_system_explorer(
            root,
            Path::new(r"c:\WINDOWS\EXPLORER.EXE")
        ));
        for other in [
            r"explorer.exe",
            r"D:\Windows\explorer.exe",
            r"C:\Windows\explorer.exe.bak",
            r"C:\Users\Public\explorer.exe",
            r"C:\Windows\System32\explorer.exe",
            r"C:\Windows\..\Windows\explorer.exe",
            r"C:\Windows\explorer.exe:other",
        ] {
            assert!(!is_system_explorer(root, Path::new(other)), "{other}");
        }
    }

    #[test]
    fn restart_manager_must_report_only_the_exact_restartable_shell_process() {
        use windows_sys::Win32::System::RestartManager::{RmMainWindow, RmStatusRestartMasked};
        let target = RM_UNIQUE_PROCESS {
            dwProcessId: 42,
            ProcessStartTime: FILETIME {
                dwHighDateTime: 1,
                dwLowDateTime: 2,
            },
        };
        let info = RM_PROCESS_INFO {
            Process: target,
            ApplicationType: RmExplorer,
            bRestartable: 1,
            AppStatus: RmStatusRunning as u32,
            ..Default::default()
        };
        let valid = |app: &RM_PROCESS_INFO| restartable_explorer(&target, app, 1, 1, 0);
        assert!(valid(&info));
        for (count, needed, reasons) in [(0, 0, 0), (2, 2, 0), (1, 2, 0), (1, 1, 1)] {
            assert!(!restartable_explorer(
                &target, &info, count, needed, reasons
            ));
        }
        let mut different = info;
        different.Process.dwProcessId += 1;
        assert!(!valid(&different));
        let mut reused = info;
        reused.Process.ProcessStartTime.dwLowDateTime += 1;
        assert!(!valid(&reused));
        let mut reused = info;
        reused.Process.ProcessStartTime.dwHighDateTime += 1;
        assert!(!valid(&reused));
        assert!(!valid(&RM_PROCESS_INFO {
            bRestartable: 0,
            ..info
        }));
        assert!(!valid(&RM_PROCESS_INFO {
            ApplicationType: RmMainWindow,
            ..info
        }));
        assert!(!valid(&RM_PROCESS_INFO {
            AppStatus: RmStatusRestartMasked as u32,
            ..info
        }));
    }

    #[test]
    fn always_attempts_restart_after_non_forced_shutdown_even_on_error() {
        use std::cell::Cell;
        use windows_sys::Win32::System::RestartManager::RmForceShutdown;
        for (stop, start) in [(0, 0), (5, 0), (0, 6), (5, 6)] {
            let phase = Cell::new(0);
            let result = restart_registered(
                |flags| {
                    assert_eq!(flags, RmShutdownOnlyRegistered as u32);
                    assert_eq!(flags & RmForceShutdown as u32, 0);
                    assert_eq!(phase.replace(1), 0);
                    stop
                },
                || {
                    assert_eq!(phase.replace(2), 1);
                    start
                },
            );
            assert_eq!(phase.get(), 2);
            assert_eq!(result.is_ok(), stop == 0 && start == 0);
        }
    }

    #[test]
    fn explorer_fallback_requires_separate_consent_and_never_retries() {
        for (english, consent) in [(false, IDNO), (true, IDYES)] {
            let mut prompts = Vec::new();
            let mut actions = Vec::new();
            let result = dispatch(
                "restart-explorer",
                english,
                |prompt| {
                    prompts.push(prompt.to_owned());
                    Ok(if prompts.len() == 1 { IDYES } else { consent })
                },
                |action| {
                    actions.push(action);
                    match action {
                        Action::RestartExplorer => Err(io::ErrorKind::Unsupported.into()),
                        Action::TaskManager => Ok(None),
                        _ => panic!("unexpected action"),
                    }
                },
            );
            assert_eq!(prompts.len(), 2);
            assert!(prompts[1].contains(if english {
                "Task Manager"
            } else {
                "任务管理器"
            }));
            assert!(prompts[1].contains("explorer.exe"));
            if consent == IDNO {
                assert_eq!(actions, [Action::RestartExplorer]);
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
            } else {
                assert_eq!(actions, [Action::RestartExplorer, Action::TaskManager]);
                assert_eq!(result.unwrap(), None);
            }
        }
    }

    #[test]
    fn recycle_cancellation_is_not_success_or_an_unrelated_error() {
        for hr in [
            ERROR_CANCELLED.to_hresult(),
            E_ABORT,
            COPYENGINE_E_USER_CANCELLED,
        ] {
            assert_eq!(
                recycle_result(hr).unwrap_err().kind(),
                io::ErrorKind::Interrupted
            );
        }
        assert!(recycle_result(HRESULT(0)).is_ok());
        assert_ne!(
            recycle_result(windows::Win32::Foundation::E_FAIL)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
    }

    #[test]
    fn prefers_active_adapter_then_ipv4_and_excludes_unusable_addresses() {
        let choose = |ips: &[(&str, bool)]| {
            choose_ip(ips.iter().map(|(s, active)| (s.parse().unwrap(), *active)))
        };
        let other = ("192.0.2.10", false);
        let v4 = ("192.0.2.20", true);
        let v6 = ("2001:db8::1", true);
        assert_eq!(choose(&[other, v6, v4]).unwrap(), v4.0);
        assert_eq!(choose(&[other, v6]).unwrap(), v6.0);
        assert_eq!(choose(&[other]).unwrap(), other.0);
        let invalid = [
            ("127.0.0.1", true),
            ("::1", true),
            ("0.0.0.0", true),
            ("::", true),
            ("169.254.1.1", true),
            ("fe80::1", true),
            ("224.0.0.1", true),
            ("255.255.255.255", true),
        ];
        assert_eq!(
            choose(&invalid).unwrap_err().kind(),
            io::ErrorKind::AddrNotAvailable
        );
    }
}

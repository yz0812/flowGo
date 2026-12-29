//! Local byte pipes for the desktop's stdio forwarder. Both ends verify their peer.
use std::{
    ffi::OsString,
    fs::File,
    io,
    mem::size_of_val,
    os::windows::{
        ffi::OsStringExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_NO_DATA, ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, HANDLE, INVALID_HANDLE_VALUE,
    },
    Security::{
        DuplicateTokenEx, EqualSid, GetTokenInformation, SecurityImpersonation,
        TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
        TOKEN_LINKED_TOKEN, TOKEN_QUERY, TOKEN_STATISTICS, TOKEN_USER, TokenElevation,
        TokenLinkedToken, TokenPrimary, TokenStatistics, TokenUser,
    },
    Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
        SECURITY_SQOS_PRESENT,
    },
    System::{
        Pipes::*,
        Threading::{
            OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
};

fn denial() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}

/// Compare the images the kernel mapped for both processes. `current_exe` keeps
/// the path used at launch, which differs when a package manager such as Scoop
/// starts the program through its `current` junction.
pub(super) fn own_image(peer: &[u16]) -> bool {
    super::running::image(std::process::id())
        .is_some_and(|own| own.as_os_str() == OsString::from_wide(peer))
}

fn identity(pid: u32) -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    let mut token = null_mut();
    // SAFETY: the process and token are adopted only after successful calls.
    // Buffer capacity and the number of WCHARs passed to the query are identical.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Err(denial());
        }
        let process = OwnedHandle::from_raw_handle(process);
        if QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut len) == 0
            || !own_image(&path[..len as usize])
            || OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &mut token) == 0
        {
            return Err(denial());
        }
        Ok((process, OwnedHandle::from_raw_handle(token)))
    }
}

pub fn is_elevated() -> bool {
    identity(std::process::id())
        .and_then(|(_, token)| token_info(token.as_raw_handle(), &mut [0; 64]))
        .is_ok_and(|info| info.2 != 0)
}

pub fn require_unelevated() -> io::Result<()> {
    let (_process, token) = identity(std::process::id())?;
    if token_info(token.as_raw_handle(), &mut [0; 64])?.2 != 0 {
        return Err(denial());
    }
    Ok(())
}

fn verify(pipe: &File, server: bool, policy: Policy) -> io::Result<()> {
    let mut pid = 0;
    // SAFETY: a connected pipe and a live u32 output are supplied.
    let ok = unsafe {
        if server {
            GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid)
        } else {
            GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid)
        }
    };
    if ok == 0 {
        return Err(denial());
    }
    let (_our_process, ours) = identity(std::process::id())?;
    let (_peer, theirs) = identity(pid)?;
    check_identity(&ours, &theirs, policy)
}

/// Same interactive logon and user, both unelevated.
pub(super) fn same_logon(pid: u32) -> io::Result<OwnedHandle> {
    let (_ours, token) = identity(std::process::id())?;
    let (process, peer) = process_token(pid)?;
    compare_tokens(&token, &peer)?;
    Ok(process)
}

fn process_token(pid: u32) -> io::Result<(OwnedHandle, OwnedHandle)> {
    let mut raw = null_mut();
    // SAFETY: owned handles are adopted only when both queries succeed. Keep
    // the process alive across caller checks to avoid reusing a closed PID.
    let (process, peer) = unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Err(denial());
        }
        let process = OwnedHandle::from_raw_handle(process);
        if OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &mut raw) == 0 {
            return Err(denial());
        }
        (process, OwnedHandle::from_raw_handle(raw))
    };
    Ok((process, peer))
}

/// Only for launcher window discovery and foreground activation. A split UAC
/// token can have a different authentication ID from its linked counterpart.
pub(super) struct WindowLogon {
    token: OwnedHandle,
    linked: Option<Logon>,
}

impl WindowLogon {
    pub(super) fn current() -> io::Result<Self> {
        let (_, token) = process_token(std::process::id())?;
        Self::from_token(token)
    }

    fn from_token(token: OwnedHandle) -> io::Result<Self> {
        token_info(token.as_raw_handle(), &mut [0; 64])?;
        let mut pair = TOKEN_LINKED_TOKEN::default();
        let mut used = 0;
        // SAFETY: the output is a correctly sized structure. On success the
        // caller owns the returned handle. Only query its identity.
        let linked = unsafe {
            (GetTokenInformation(
                token.as_raw_handle(),
                TokenLinkedToken,
                (&raw mut pair).cast(),
                size_of_val(&pair) as u32,
                &mut used,
            ) != 0
                && !pair.LinkedToken.is_null())
            .then(|| OwnedHandle::from_raw_handle(pair.LinkedToken))
        };
        let linked = linked.and_then(|t| token_info(t.as_raw_handle(), &mut [0; 64]).ok());
        Ok(Self { token, linked })
    }

    pub(super) fn check(&self, pid: u32) -> io::Result<OwnedHandle> {
        let (process, peer) = process_token(pid)?;
        check_identity(&self.token, &peer, Policy::Launcher(self.linked))?;
        Ok(process)
    }
}

/// Duplicate the interactive desktop shell's non-elevated token as a primary
/// token belonging to the same user (supporting split UAC linked tokens).
pub(super) fn unelevated_shell_token() -> io::Result<OwnedHandle> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};
    // SAFETY: read-only queries; adopted handles are owned and closed on drop.
    unsafe {
        let hwnd = GetShellWindow();
        if hwnd.is_null() {
            return Err(io::ErrorKind::NotFound.into());
        }
        let mut pid = 0u32;
        if GetWindowThreadProcessId(hwnd, &mut pid) == 0 || pid == 0 {
            return Err(io::ErrorKind::NotFound.into());
        }
        let _verified = WindowLogon::current()?.check(pid)?;
        let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if proc.is_null() {
            return Err(denial());
        }
        let proc = OwnedHandle::from_raw_handle(proc);
        let mut raw = null_mut();
        if OpenProcessToken(proc.as_raw_handle(), TOKEN_DUPLICATE | TOKEN_QUERY, &mut raw) == 0 {
            return Err(denial());
        }
        let raw = OwnedHandle::from_raw_handle(raw);
        if token_info(raw.as_raw_handle(), &mut [0; 64])?.2 != 0 {
            return Err(denial());
        }
        let mut primary = null_mut();
        let access = TOKEN_ASSIGN_PRIMARY
            | TOKEN_DUPLICATE
            | TOKEN_QUERY
            | TOKEN_ADJUST_DEFAULT
            | TOKEN_ADJUST_SESSIONID;
        if DuplicateTokenEx(
            raw.as_raw_handle(),
            access,
            null(),
            SecurityImpersonation,
            TokenPrimary,
            &mut primary,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedHandle::from_raw_handle(primary))
    }
}

fn compare_tokens(ours: &OwnedHandle, theirs: &OwnedHandle) -> io::Result<()> {
    check_identity(ours, theirs, Policy::Standard)
}

fn check_identity(ours: &OwnedHandle, theirs: &OwnedHandle, policy: Policy) -> io::Result<()> {
    let mut a = [0usize; 64];
    let mut b = [0usize; 64];
    let local = token_info(ours.as_raw_handle(), &mut a)?;
    let peer = token_info(theirs.as_raw_handle(), &mut b)?;
    // SAFETY: both aligned arrays contain TOKEN_USER and their SIDs until after comparison.
    let same = unsafe {
        EqualSid(
            (*a.as_ptr().cast::<TOKEN_USER>()).User.Sid,
            (*b.as_ptr().cast::<TOKEN_USER>()).User.Sid,
        )
    };
    if same == 0 || !allowed_logon(local, peer, policy) {
        return Err(denial());
    }
    Ok(())
}

type Logon = (u32, i32, u32);

#[derive(Clone, Copy)]
enum Policy {
    Standard,
    MatchingElevation,
    Launcher(Option<Logon>),
}

fn allowed_logon(local: Logon, peer: Logon, policy: Policy) -> bool {
    match policy {
        Policy::Standard => local == peer && local.2 == 0,
        Policy::MatchingElevation => local == peer,
        Policy::Launcher(linked) => (local.0, local.1) == (peer.0, peer.1) || linked == Some(peer),
    }
}

#[test]
fn pipe_policies_match_logon_and_elevation() {
    use Policy::{Launcher, MatchingElevation, Standard};
    let normal = (1, 0, 0);
    let admin = (2, 0, 1);
    for (a, b) in [(normal, admin), (admin, normal)] {
        assert!(allowed_logon(a, b, Launcher(Some(b))));
        assert!(!allowed_logon(a, b, Standard));
        assert!(!allowed_logon(a, b, MatchingElevation));
        assert!(!allowed_logon(a, b, Launcher(None)));
        assert!(!allowed_logon(a, (3, 0, 0), Launcher(Some(b))));
    }
    assert!(allowed_logon(normal, normal, Standard));
    assert!(allowed_logon(normal, normal, MatchingElevation));
    assert!(allowed_logon(admin, admin, MatchingElevation));
    assert!(!allowed_logon(admin, (1, 0, 1), MatchingElevation));
    assert!(!allowed_logon(normal, (1, 0, 1), MatchingElevation));
    assert!(!allowed_logon(admin, admin, Standard));
    assert!(allowed_logon(admin, admin, Launcher(None)));
    assert!(allowed_logon(normal, (1, 0, 1), Launcher(None)));
}

#[test]
#[ignore = "requires a pair of same-user processes at opposite UAC levels"]
fn verify_live_window_logons_in_both_directions() {
    let session = |key| {
        let pid = std::env::var(key).unwrap().parse::<u32>().unwrap();
        let (_, token) = process_token(pid).unwrap();
        (pid, WindowLogon::from_token(token).unwrap())
    };
    let (admin_pid, admin) = session("FLOWGO_TEST_ADMIN_PID");
    let (normal_pid, normal) = session("FLOWGO_TEST_NORMAL_PID");
    assert_ne!(
        token_info(admin.token.as_raw_handle(), &mut [0; 64])
            .unwrap()
            .2,
        0
    );
    assert_eq!(
        token_info(normal.token.as_raw_handle(), &mut [0; 64])
            .unwrap()
            .2,
        0
    );
    admin.check(normal_pid).unwrap();
    normal.check(admin_pid).unwrap();
    assert!(compare_tokens(&admin.token, &normal.token).is_err());
}

fn token_info(token: HANDLE, user: &mut [usize; 64]) -> io::Result<(u32, i32, u32)> {
    let mut stats = TOKEN_STATISTICS::default();
    let mut elevation = 0u32;
    let mut used = 0;
    // SAFETY: each query writes to a live, aligned buffer of the specified type and size.
    unsafe {
        if GetTokenInformation(
            token,
            TokenUser,
            user.as_mut_ptr().cast(),
            size_of_val(user) as u32,
            &mut used,
        ) == 0
            || GetTokenInformation(
                token,
                TokenStatistics,
                (&raw mut stats).cast(),
                size_of_val(&stats) as u32,
                &mut used,
            ) == 0
            || GetTokenInformation(
                token,
                TokenElevation,
                (&raw mut elevation).cast(),
                size_of_val(&elevation) as u32,
                &mut used,
            ) == 0
        {
            return Err(denial());
        }
    }
    Ok((
        stats.AuthenticationId.LowPart,
        stats.AuthenticationId.HighPart,
        elevation,
    ))
}

fn name(tag: &str) -> io::Result<String> {
    if tag.len() != 32 || !tag.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(format!(r"\\.\pipe\flowGo-{tag}"))
}

/// A nonblocking pipe read with no bytes and an EOF may both be reported as zero.
/// Peek first so that EOF and an idle peer stay distinct.
pub fn local_pipe_ready(pipe: &File) -> io::Result<bool> {
    let mut available = 0;
    // SAFETY: no bytes are copied. The handle and availability output remain live.
    if unsafe {
        PeekNamedPipe(
            pipe.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            &mut available,
            null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(available != 0)
}

pub fn connect_local(tag: &str) -> io::Result<File> {
    connect(tag, Policy::Standard)
}

pub fn connect_mcp(tag: &str) -> io::Result<File> {
    connect(tag, Policy::MatchingElevation)
}

fn connect(tag: &str, policy: Policy) -> io::Result<File> {
    let pipe = File::options()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION | SECURITY_SQOS_PRESENT)
        .open(name(tag)?)?;
    verify(&pipe, false, policy)?;
    // SAFETY: the handle is open for duplex access, only the wait mode is changed.
    if unsafe { SetNamedPipeHandleState(pipe.as_raw_handle(), &PIPE_NOWAIT, null(), null()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pipe)
}

pub struct LocalListener {
    name: Vec<u16>,
    pipe: File,
    policy: Policy,
}
impl LocalListener {
    pub fn bind(tag: &str) -> io::Result<Self> {
        Self::bind_with_policy(tag, Policy::Standard)
    }

    pub fn bind_mcp(tag: &str) -> io::Result<Self> {
        Self::bind_with_policy(tag, Policy::MatchingElevation)
    }

    fn bind_with_policy(tag: &str, policy: Policy) -> io::Result<Self> {
        let name: Vec<_> = name(tag)?.encode_utf16().chain([0]).collect();
        let pipe = Self::instance(&name, true)?;
        Ok(Self { name, pipe, policy })
    }
    fn instance(name: &[u16], first: bool) -> io::Result<File> {
        let mode = PIPE_ACCESS_DUPLEX
            | if first {
                FILE_FLAG_FIRST_PIPE_INSTANCE
            } else {
                0
            };
        // SAFETY: name is NUL terminated. Only a newly created, owned handle is transferred to File.
        unsafe {
            let raw = CreateNamedPipeW(
                name.as_ptr(),
                mode,
                PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
                18,
                65536,
                65536,
                0,
                null(),
            );
            if raw == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            Ok(File::from_raw_handle(raw))
        }
    }
    pub fn accept(&mut self) -> io::Result<Option<File>> {
        // SAFETY: this listener owns a synchronous PIPE_NOWAIT handle.
        if unsafe { ConnectNamedPipe(self.pipe.as_raw_handle(), null_mut()) } != 0 {
            return Ok(None);
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error().map(|n| n as u32) {
            Some(ERROR_PIPE_LISTENING) => Ok(None),
            Some(ERROR_PIPE_CONNECTED | ERROR_NO_DATA) => {
                let active = std::mem::replace(&mut self.pipe, Self::instance(&self.name, false)?);
                if verify(&active, true, self.policy).is_err() {
                    return Ok(None);
                }
                Ok(Some(active))
            }
            _ => Err(e),
        }
    }
}

#[test]
fn only_one_desktop_owns_the_local_name_and_can_release_it() {
    use std::io::{Read, Write};
    let tag = format!("{:032x}", std::process::id());
    let mut listener = LocalListener::bind(&tag).unwrap();
    assert!(LocalListener::bind(&tag).is_err());
    assert!(listener.accept().unwrap().is_none());
    if require_unelevated().is_err() {
        assert!(connect_local(&tag).is_err());
        return;
    }
    let mut relay = connect_local(&tag).unwrap();
    let mut desktop = listener.accept().unwrap().unwrap();
    assert!(!local_pipe_ready(&desktop).unwrap());
    relay.write_all(b"test").unwrap();
    assert!(local_pipe_ready(&desktop).unwrap());
    let mut result = [0u8; 4];
    desktop.read_exact(&mut result).unwrap();
    assert_eq!(result, *b"test");
    drop(desktop);
    assert!(local_pipe_ready(&relay).is_err());
    drop((relay, listener));
    assert!(connect_local(&tag).is_err());
    assert!(LocalListener::bind(&tag).is_ok());
}

#[test]
fn a_copy_started_through_a_junction_is_the_same_program() {
    use std::{env, path::Path, process::Command};
    const PARENT: &str = "FLOWGO_TEST_JUNCTION_PARENT";
    let exe = env::current_exe().unwrap();
    if let Some(parent) = env::var_os(PARENT) {
        let own = super::running::image(std::process::id()).unwrap();
        assert_ne!(own, exe, "expected to be started through the junction");
        identity(std::process::id()).unwrap();
        identity(parent.to_str().unwrap().parse().unwrap()).unwrap();
        return;
    }
    let link = env::temp_dir().join(format!("flowgo-junction-{}", std::process::id()));
    let made = Command::new("cmd")
        .args(["/d", "/c", "mklink", "/J"])
        .args([link.as_path(), exe.parent().unwrap()])
        .output()
        .unwrap();
    assert!(made.status.success());
    let child = Command::new(link.join(Path::new(exe.file_name().unwrap())))
        .args([
            "--exact",
            "windows::pipe::a_copy_started_through_a_junction_is_the_same_program",
        ])
        .env(PARENT, std::process::id().to_string())
        .output();
    // Removes only the junction, never its target.
    std::fs::remove_dir(&link).unwrap();
    let child = child.unwrap();
    let text = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && text.contains("1 passed"),
        "{text}"
    );
    // A different program is still refused.
    let mut other = Command::new("cmd")
        .args(["/d", "/c", "pause"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let refused = identity(other.id()).is_err();
    let _ = other.kill();
    let _ = other.wait();
    assert!(refused);
}

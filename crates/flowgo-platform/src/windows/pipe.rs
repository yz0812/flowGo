//! Local byte pipes for the desktop's stdio forwarder. Both ends verify their peer.
use std::{
    env,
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
        EqualSid, GetTokenInformation, TOKEN_LINKED_TOKEN, TOKEN_QUERY, TOKEN_STATISTICS,
        TOKEN_USER, TokenElevation, TokenLinkedToken, TokenStatistics, TokenUser,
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
            || env::current_exe()? != OsString::from_wide(&path[..len as usize])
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

/// Restart the same executable with this user's filtered UAC token.
pub fn relaunch_standard_mcp() -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::Threading::{
        CreateProcessWithTokenW, PROCESS_INFORMATION, STARTUPINFOW,
    };
    let (_, current) = identity(std::process::id())?;
    let mut pair = TOKEN_LINKED_TOKEN::default();
    // SAFETY: the output buffer is sized for TokenLinkedToken. On success we own the handle.
    let linked = unsafe {
        if GetTokenInformation(
            current.as_raw_handle(),
            TokenLinkedToken,
            (&raw mut pair).cast(),
            size_of_val(&pair) as u32,
            &mut 0,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        OwnedHandle::from_raw_handle(pair.LinkedToken)
    };
    if token_info(linked.as_raw_handle(), &mut [0; 64])?.2 != 0 {
        return Err(denial());
    }
    let path: Vec<u16> = env::current_exe()?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let mut args: Vec<_> = "flowgo.exe --relaunch-mcp\0".encode_utf16().collect();
    let start = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut child = PROCESS_INFORMATION::default();
    // SAFETY: the explicit image path and writable command line are NUL terminated.
    // Both returned handles are ours, the new process continues independently.
    unsafe {
        if CreateProcessWithTokenW(
            linked.as_raw_handle(),
            0,
            path.as_ptr(),
            args.as_mut_ptr(),
            0,
            null(),
            null(),
            &start,
            &mut child,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        drop(OwnedHandle::from_raw_handle(child.hThread));
        drop(OwnedHandle::from_raw_handle(child.hProcess));
    }
    Ok(())
}

pub fn require_unelevated() -> io::Result<()> {
    let (_process, token) = identity(std::process::id())?;
    if token_info(token.as_raw_handle(), &mut [0; 64])?.2 != 0 {
        return Err(denial());
    }
    Ok(())
}

fn verify(pipe: &File, server: bool) -> io::Result<()> {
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
    compare_tokens(&ours, &theirs)
}

/// Same interactive logon and user, both unelevated. A window search does not
/// require the peer to be flowGo, unlike either endpoint of the local pipe.
pub(super) fn same_logon(pid: u32) -> io::Result<OwnedHandle> {
    let (_ours, token) = identity(std::process::id())?;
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
    compare_tokens(&token, &peer)?;
    Ok(process)
}

fn compare_tokens(ours: &OwnedHandle, theirs: &OwnedHandle) -> io::Result<()> {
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
    if same == 0 || local != peer || local.2 != 0 {
        return Err(denial());
    }
    Ok(())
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
    let pipe = File::options()
        .read(true)
        .write(true)
        .security_qos_flags(SECURITY_IDENTIFICATION | SECURITY_SQOS_PRESENT)
        .open(name(tag)?)?;
    verify(&pipe, false)?;
    // SAFETY: the handle is open for duplex access, only the wait mode is changed.
    if unsafe { SetNamedPipeHandleState(pipe.as_raw_handle(), &PIPE_NOWAIT, null(), null()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pipe)
}

pub struct LocalListener {
    name: Vec<u16>,
    pipe: File,
}
impl LocalListener {
    pub fn bind(tag: &str) -> io::Result<Self> {
        let name: Vec<_> = name(tag)?.encode_utf16().chain([0]).collect();
        let pipe = Self::instance(&name, true)?;
        Ok(Self { name, pipe })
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
                if verify(&active, true).is_err() {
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

//! A one-shot, capability-free AppContainer for the three declarative text
//! operations. No command line, program, capabilities or paths from a package.
mod profile;
use super::{WORKER_FLAG, create_job};
use crate::windows::{require_unelevated, shell::wide};
use profile::Profile;
use std::{
    fs::File,
    io::{self, Read, Write},
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_BROKEN_PIPE, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    Security::{
        EqualSid, GetTokenInformation, PSID, SECURITY_CAPABILITIES, TOKEN_APPCONTAINER_INFORMATION,
        TOKEN_GROUPS, TOKEN_QUERY, TokenAppContainerSid, TokenCapabilities, TokenIsAppContainer,
    },
    System::{
        Pipes::{CreatePipe, PIPE_NOWAIT, PeekNamedPipe, SetNamedPipeHandleState},
        Threading::*,
    },
};

fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}
fn require(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

// Query the kernel's token while the initial thread is suspended. The
// worker repeats the container/capability checks before reading any text.
fn verify(process: HANDLE, expected: Option<PSID>) -> io::Result<()> {
    let mut token = null_mut();
    let mut container = 0u32;
    let mut groups = TOKEN_GROUPS::default();
    let mut package = [0usize; 48];
    let mut used = 0;
    // SAFETY: token is adopted on success only. Each buffer is aligned for
    // its information class. The embedded SID is used inside its lifetime.
    unsafe {
        require(OpenProcessToken(process, TOKEN_QUERY, &mut token))?;
        let token = OwnedHandle::from_raw_handle(token);
        let raw = token.as_raw_handle();
        require(GetTokenInformation(
            raw,
            TokenIsAppContainer,
            (&raw mut container).cast(),
            size_of_val(&container) as u32,
            &mut used,
        ))?;
        if container != 1 {
            return Err(denied());
        }
        require(GetTokenInformation(
            raw,
            TokenCapabilities,
            (&raw mut groups).cast(),
            size_of_val(&groups) as u32,
            &mut used,
        ))?;
        if groups.GroupCount != 0 {
            return Err(denied());
        }
        if let Some(sid) = expected {
            require(GetTokenInformation(
                raw,
                TokenAppContainerSid,
                package.as_mut_ptr().cast(),
                size_of_val(&package) as u32,
                &mut used,
            ))?;
            let actual =
                (*package.as_ptr().cast::<TOKEN_APPCONTAINER_INFORMATION>()).TokenAppContainer;
            if actual.is_null() || EqualSid(sid, actual) == 0 {
                return Err(denied());
            }
        }
    }
    Ok(())
}

struct Attributes(Vec<u128>);
impl Attributes {
    fn new() -> io::Result<Self> {
        let mut bytes = 0;
        // SAFETY: size probe, then suitably aligned storage stable until Drop.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 3, 0, &mut bytes);
            if bytes == 0 || bytes > 65536 {
                return Err(denied());
            }
            let mut data = vec![0u128; bytes.div_ceil(16)];
            require(InitializeProcThreadAttributeList(
                data.as_mut_ptr().cast(),
                3,
                0,
                &mut bytes,
            ))?;
            Ok(Self(data))
        }
    }
    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }
}
impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: list successfully initialized and never moved out of the allocation.
        unsafe { DeleteProcThreadAttributeList(self.ptr()) }
    }
}

fn pipe() -> io::Result<(File, File)> {
    let (mut reader, mut writer) = (null_mut(), null_mut());
    // SAFETY: anonymous pipe, both returned handles uniquely owned.
    unsafe {
        require(CreatePipe(&mut reader, &mut writer, null(), 128 << 10))?;
        Ok((File::from_raw_handle(reader), File::from_raw_handle(writer)))
    }
}

struct Process(OwnedHandle);
impl Drop for Process {
    fn drop(&mut self) {
        let p = self.0.as_raw_handle();
        // SAFETY: terminate only the process we created. Close on cancellation,
        // failed token checks or failed pipe transfers as well as normal exit.
        unsafe {
            if WaitForSingleObject(p, 0) != WAIT_OBJECT_0 {
                TerminateProcess(p, 1);
                WaitForSingleObject(p, 2000);
            }
        }
    }
}

fn launch(
    exe: &Path,
    profile: &Profile,
    job: &OwnedHandle,
    stdin: File,
    stdout: File,
) -> io::Result<(Process, OwnedHandle)> {
    let program = wide(exe.as_os_str())?;
    let dir = wide(exe.parent().ok_or_else(denied)?.as_os_str())?;
    let mut command = wide(format!("flowgo-text.exe {WORKER_FLAG}").as_ref())?;
    let root = std::env::var_os("SystemRoot").ok_or_else(denied)?;
    let mut environment: Vec<_> = "SystemRoot="
        .encode_utf16()
        .chain(root.encode_wide())
        .chain([0, 0])
        .collect();
    let stderr = File::options().write(true).open("NUL")?;
    let handles = [
        stdin.as_raw_handle(),
        stdout.as_raw_handle(),
        stderr.as_raw_handle(),
    ];
    let jobs = [job.as_raw_handle()];
    let capabilities = SECURITY_CAPABILITIES {
        AppContainerSid: profile.sid,
        ..Default::default()
    };
    let mut attributes = Attributes::new()?;
    let mut si = STARTUPINFOEXW::default();
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    [
        si.StartupInfo.hStdInput,
        si.StartupInfo.hStdOutput,
        si.StartupInfo.hStdError,
    ] = handles;
    si.lpAttributeList = attributes.ptr();
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: all attribute values, handles and strings live past CreateProcessW.
    // Only the child's three standard handles are marked for inheritance.
    // Assign the job at creation, before the worker can run any code.
    unsafe {
        for (key, ptr, len) in [
            (
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                handles.as_ptr().cast(),
                size_of_val(&handles),
            ),
            (
                PROC_THREAD_ATTRIBUTE_JOB_LIST,
                jobs.as_ptr().cast(),
                size_of_val(&jobs),
            ),
            (
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                (&raw const capabilities).cast(),
                size_of_val(&capabilities),
            ),
        ] {
            require(UpdateProcThreadAttribute(
                si.lpAttributeList,
                0,
                key as usize,
                ptr,
                len,
                null_mut(),
                null(),
            ))?;
        }
        for handle in handles {
            require(SetHandleInformation(
                handle,
                HANDLE_FLAG_INHERIT,
                HANDLE_FLAG_INHERIT,
            ))?;
        }
        require(CreateProcessW(
            program.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT
                | CREATE_SUSPENDED
                | CREATE_NO_WINDOW
                | CREATE_UNICODE_ENVIRONMENT,
            environment.as_mut_ptr().cast(),
            dir.as_ptr(),
            &si.StartupInfo,
            &mut process,
        ))?;
        Ok((
            Process(OwnedHandle::from_raw_handle(process.hProcess)),
            OwnedHandle::from_raw_handle(process.hThread),
        ))
    }
}

pub struct TextSandbox {
    // Drop order matters. The process must exit before profile removal.
    process: Process,
    input: File,
    output: File,
    _job: OwnedHandle,
    _profile: Profile,
}

impl TextSandbox {
    pub fn verify_current() -> io::Result<()> {
        // SAFETY: pseudo-handle borrows the current process, never closed.
        verify(unsafe { GetCurrentProcess() }, None)
    }
    pub fn start(check: &impl Fn() -> io::Result<()>) -> io::Result<Self> {
        require_unelevated()?;
        check()?;
        let profile = Profile::new()?;
        check()?;
        let (exe, locked) = profile.stage(check)?;
        let job = create_job(128 << 20)?;
        let (stdin, input) = pipe()?;
        let (output, stdout) = pipe()?;
        // SAFETY: the parent write end stays open. Never block cancellation
        // on an unresponsive reader, even with a smaller OS pipe buffer.
        unsafe {
            require(SetNamedPipeHandleState(
                input.as_raw_handle(),
                &PIPE_NOWAIT,
                null(),
                null(),
            ))?;
        }
        check()?;
        let (process, thread) = launch(&exe, &profile, &job, stdin, stdout)?;
        verify(process.0.as_raw_handle(), Some(profile.sid))?;
        check()?;
        // SAFETY: the initial suspended thread belongs to the verified child.
        if unsafe { ResumeThread(thread.as_raw_handle()) } != 1 {
            return Err(denied());
        }
        drop(locked);
        Ok(Self {
            process,
            input,
            output,
            _job: job,
            _profile: profile,
        })
    }

    pub fn exchange(
        mut self,
        operation: u8,
        data: &[u8],
        check: impl Fn() -> io::Result<()>,
    ) -> io::Result<String> {
        // Fixed text transforms (1–3) and read-only text previews (10–11).
        if !matches!(operation, 1..=3 | 10 | 11) || data.len() > 65536 {
            return Err(denied());
        }
        let mut request = Vec::with_capacity(data.len() + 5);
        request.push(operation);
        request.extend_from_slice(&(data.len() as u32).to_le_bytes());
        request.extend_from_slice(data);
        let mut pending = request.as_slice();
        let mut response = Vec::new();
        let mut exited = false;
        let mut buffer = [0u8; 16384];
        let p = self.process.0.as_raw_handle();
        loop {
            check()?;
            if !pending.is_empty() {
                match self.input.write(pending) {
                    Ok(n) => pending = &pending[n..],
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                    Err(e) => return Err(e),
                }
            }
            let mut available = 0u32;
            // SAFETY: the output pipe has exactly one reader. Read only
            // already available bytes, without waiting for EOF.
            let r = unsafe {
                PeekNamedPipe(
                    self.output.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    &mut available,
                    null_mut(),
                )
            };
            if r == 0 {
                let e = io::Error::last_os_error();
                if e.raw_os_error() != Some(ERROR_BROKEN_PIPE as i32) {
                    return Err(e);
                }
            }
            if available > 0 {
                let n = buffer.len().min(available as usize);
                self.output.read_exact(&mut buffer[..n])?;
                if response.len() + n > (256 << 10) + 4 {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                response.extend_from_slice(&buffer[..n]);
                continue;
            }
            if exited {
                break;
            }
            // SAFETY: process and exit code storage stay live through the calls.
            unsafe {
                match WaitForSingleObject(p, 10) {
                    WAIT_TIMEOUT => continue,
                    WAIT_OBJECT_0 => {
                        let mut code = 0;
                        require(GetExitCodeProcess(p, &mut code))?;
                        if code != 0 || !pending.is_empty() {
                            return Err(io::ErrorKind::InvalidData.into());
                        }
                        exited = true;
                    }
                    _ => return Err(io::Error::last_os_error()),
                }
            }
        }
        let Some((size, text)) = response.split_first_chunk::<4>() else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        if u32::from_le_bytes(*size) as usize != text.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        String::from_utf8(text.to_vec()).map_err(|_| io::ErrorKind::InvalidData.into())
    }
}

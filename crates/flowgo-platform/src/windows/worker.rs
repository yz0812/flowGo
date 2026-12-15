mod sandbox;
pub use sandbox::TextSandbox;
pub const WORKER_FLAG: &str = "--internal-transform-v1";

use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::Child,
};
use windows_sys::Win32::System::JobObjects::*;

/// Apply limits before the worker receives its request. The last handle closes
/// on normal completion, cancellation or parent exit.
pub fn limit_worker(child: &Child) -> io::Result<OwnedHandle> {
    let job = create_job(384 << 20)?;
    // SAFETY: both handles stay alive until assignment completes.
    if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

fn create_job(limit: usize) -> io::Result<OwnedHandle> {
    // SAFETY: no security attributes or name. The newly-created handle is owned here.
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW returned a non-null owned handle.
    let handle = unsafe { OwnedHandle::from_raw_handle(job) };
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
    info.BasicLimitInformation.ActiveProcessLimit = 1;
    info.ProcessMemoryLimit = limit;
    // SAFETY: the initialized limits structure matches the class.
    unsafe {
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&info) as u32,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(handle)
}

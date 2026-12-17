//! 只带 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 的 Job Object。
//!
//! 没有复用 `flowgo_platform::windows::limit_worker`：它限制 `ActiveProcessLimit = 1`
//! 且单进程提交内存上限 384 MiB，`py.exe` 启动器（会再拉起 python.exe）和需要创建
//! 子进程的插件都会因此失败，Node 在大数据量下也可能撞到内存上限。外部插件只需要
//! 「宿主关闭句柄（包括宿主崩溃退出）时整棵进程树一起结束」这一条保证。
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::Child,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};

/// 创建 Job Object 并把 `child` 放进去。返回的句柄一旦关闭，Job 内所有进程都会被结束。
pub fn kill_on_close(child: &Child) -> io::Result<OwnedHandle> {
    // SAFETY: 不传安全属性和名称；新句柄立即交给 OwnedHandle 管理。
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW 返回了非空且归我们所有的句柄。
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: 结构体类型与信息类别一致，两个句柄在调用期间都有效。
    unsafe {
        if SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&info) as u32,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        if AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(job)
}

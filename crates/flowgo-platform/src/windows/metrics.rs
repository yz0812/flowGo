use std::{io, time::Duration};
use windows_sys::Win32::{
    Foundation::FILETIME,
    System::Threading::{GetCurrentProcess, GetProcessTimes},
};

/// Total kernel and user execution time for this instance only.
pub fn process_cpu_time() -> io::Result<Duration> {
    let mut times = [FILETIME::default(); 4];
    let [creation, exit, kernel, user] = &mut times;
    // SAFETY: pseudo-handle for this process and four distinct writable values.
    if unsafe { GetProcessTimes(GetCurrentProcess(), creation, exit, kernel, user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let ticks = |t: FILETIME| u64::from(t.dwLowDateTime) | (u64::from(t.dwHighDateTime) << 32);
    Ok(Duration::from_nanos(
        ticks(*kernel)
            .saturating_add(ticks(*user))
            .saturating_mul(100),
    ))
}

#[test]
fn current_process_time_never_moves_backwards() -> io::Result<()> {
    let first = process_cpu_time()?;
    assert!(process_cpu_time()? >= first);
    Ok(())
}

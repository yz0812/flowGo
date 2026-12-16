//! One explicit request, with no fallback on cancellation or rejection.
use super::super::{shell::wide, shortcut::apartment};
use super::{ProcessStamp, Program, ShowState, directory_identity};
use std::{io, path::Path, ptr::null};
use windows_sys::{
    Win32::{
        Foundation::CloseHandle,
        UI::Shell::{
            SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
            ShellExecuteExW,
        },
    },
    core::w,
};

pub fn elevate_program(
    program: &Path,
    id: &str,
    parameters: &str,
    cwd: Option<&Path>,
    state: ShowState,
) -> io::Result<Option<ProcessStamp>> {
    let _guard = apartment()?;
    let _file = Program::check(program, id)?;
    if let Some(dir) = cwd {
        directory_identity(dir)?;
    }
    request(program, parameters, cwd, state, |info| {
        // SAFETY: all fields point into buffers held by request for this call.
        // ShellExecuteEx transfers a process handle only on success.
        unsafe {
            if ShellExecuteExW(info) == 0 {
                return Err(io::Error::last_os_error());
            }
            let handle = info.hProcess;
            if handle.is_null() {
                return Ok(None);
            }
            let stamp = ProcessStamp::from_handle(handle);
            CloseHandle(handle);
            Ok(stamp)
        }
    })
}

/// Relaunch the current executable with UAC elevation using an explicit command-line token.
pub fn relaunch_elevated(arguments: &str) -> io::Result<()> {
    let _guard = apartment()?;
    let program = std::env::current_exe()?;
    request(&program, arguments, None, ShowState::Default, |info| {
        // SAFETY: all fields point into buffers held by request for this call.
        unsafe {
            if ShellExecuteExW(info) == 0 {
                return Err(io::Error::last_os_error());
            }
            if !info.hProcess.is_null() {
                CloseHandle(info.hProcess);
            }
            Ok(None)
        }
    })?;
    Ok(())
}

fn request(
    program: &Path,
    parameters: &str,
    cwd: Option<&Path>,
    state: ShowState,
    run: impl FnOnce(&mut SHELLEXECUTEINFOW) -> io::Result<Option<ProcessStamp>>,
) -> io::Result<Option<ProcessStamp>> {
    let file = wide(program.as_os_str())?;
    let args = wide(parameters.as_ref())?;
    let dir = cwd.map(|d| wide(d.as_os_str())).transpose()?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: file.as_ptr(),
        lpParameters: if parameters.is_empty() {
            null()
        } else {
            args.as_ptr()
        },
        lpDirectory: dir.as_ref().map_or(null(), |v| v.as_ptr()),
        nShow: state.flag(),
        ..Default::default()
    };
    run(&mut info)
}

#[test]
fn cancelled_elevation_stops_without_running_a_program() {
    let program = Path::new(r"C:\Demo\program.exe");
    let result = request(
        program,
        r#""project A" """#,
        program.parent(),
        ShowState::Maximized,
        |info| {
            assert!(
                !info.lpFile.is_null()
                    && !info.lpDirectory.is_null()
                    && !info.lpParameters.is_null()
            );
            assert!(info.nShow == ShowState::Maximized.flag());
            Err(io::Error::from_raw_os_error(1223))
        },
    );
    assert_eq!(result.err().unwrap().raw_os_error(), Some(1223));
    assert!(
        request(
            program,
            "bad\0input",
            None,
            ShowState::Default,
            |_| panic!()
        )
        .is_err()
    );
}

//! Windows 原生适配，调用方不能持有 Win32 句柄。
#[cfg(windows)]
pub mod windows;

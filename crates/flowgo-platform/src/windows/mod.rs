//! Windows 桌面和文件系统，所有注册的资源由持有者释放。
mod desktop;
mod directory;
mod pipe;
mod registrations;
mod shell;
mod shortcut;
mod tray;
mod version;
pub use desktop::{Hotkey, WorkArea, place_window, process_memory};
pub use directory::{ChangeSignal, JournalWindow, journal_window};
pub use pipe::{LocalListener, connect_local, local_pipe_ready, require_unelevated};
pub use registrations::{Registrations, registered_programs};
pub use shell::*;
pub use shortcut::{LinkInfo, read_link};
pub use tray::{DesktopEvent, Tray, forward};
pub use version::{VersionInfo, version_info};

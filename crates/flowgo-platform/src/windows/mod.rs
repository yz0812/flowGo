//! Windows 桌面和文件系统，所有注册的资源由持有者释放。
mod desktop;
mod directory;
pub use desktop::{Hotkey, WorkArea, place_window, process_memory};
pub use directory::{ChangeSignal, JournalWindow, journal_window};

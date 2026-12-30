//! Windows 桌面和文件系统，所有注册的资源由持有者释放。
mod appearance;
mod capture;
pub use capture::{Region, file_type_icon, launcher_icon};
mod file_actions;
mod recycle;
pub use recycle::{RecycleOutcome, RecycleTarget};
mod worker;
pub use file_actions::{move_checked, shell_item};
pub use worker::{WORKER_FLAG, limit_worker};
pub mod clipboard;
pub mod network;
pub mod processes;
mod credential;
mod desktop;
mod directory;
mod keyboard;
mod known_folders;
mod metrics;
mod packages;
mod pipe;
mod protect;
mod recognition;
mod registrations;
mod running;
pub use recognition::{PdfOcr, ocr, ocr_pdf_pages};
mod shell;
mod signer;
pub use signer::verified_product;
mod shortcut;
mod startup;
pub mod system_actions;
pub mod tasks;
mod tray;
mod update_signature;
pub use update_signature::verify_manifest_signature;
mod version;
pub use appearance::{
    DesktopWallpaper, SystemColors, VisualSettings, WallpaperKey, desktop_wallpaper_key,
    english_ui, read_desktop_wallpaper, set_system_backdrop,
};
pub use credential::set_profile_credential;
pub use desktop::{
    Hotkey, MonitorInfo, WorkArea, cursor_position, idle_duration, is_foreground_fullscreen,
    monitors, place_window, process_memory, window_bounds,
};
pub use directory::{
    ChangeSignal, JournalBatch, JournalRecord, JournalWindow, VolumeJournal, journal_window,
    open_usn_journal, parse_usn_records, read_usn_journal, usn_reason,
};
pub use keyboard::{KeyboardFrame, keyboard_current, keyboard_frame};
pub use known_folders::{KnownFolder, known_folder};
pub use metrics::process_cpu_time;
pub use packages::{
    activate_package, package_icon, packaged_apps, valid_package_id, verify_package,
};
pub use pipe::{
    LocalListener, connect_local, connect_mcp, is_elevated, local_pipe_ready, require_unelevated,
};
pub use protect::{protect_local, unprotect_local};
pub use registrations::{Registrations, SettingsSupport, registered_programs};
pub use running::running_programs;
pub use shell::*;
pub use shortcut::{LinkInfo, read_link};
pub use startup::{
    current_startup_registered, enable_installed_startup, remove_installed_startup,
    set_elevated_startup, set_startup, set_startup_mode, set_tab_host,
};
pub use tasks::{relaunch_elevated, spawn_unelevated};
pub use tray::{DesktopEvent, Tray, forward};
pub use version::{VersionInfo, version_info};

#![forbid(unsafe_code)]
pub mod logging;

/// The installer may save an explicit startup choice before the first desktop run.
/// Use identical defaults in both cases; drive discovery still belongs to the app.
pub fn new_desktop_preferences() -> flowgo_core::Preferences {
    flowgo_core::Preferences {
        run_as_admin: true,
        files: flowgo_core::index::IndexSettings {
            enabled: true,
            use_journal: true,
            ..Default::default()
        },
        ..Default::default()
    }
}

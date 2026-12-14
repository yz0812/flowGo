//! Portable media can only carry an explicit display projection. No access,
//! shortcut, binding, execution or history fields are deserialized here.
use crate::{Appearance, Home, Preferences};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayProfile {
    pub appearance: Appearance,
    pub home: Home,
    pub hide_on_blur: bool,
}

impl From<&Preferences> for DisplayProfile {
    fn from(p: &Preferences) -> Self {
        Self {
            appearance: p.appearance,
            home: p.home,
            hide_on_blur: p.hide_on_blur,
        }
    }
}

/// Installed and portable instances have separate state but all of their
/// private files must be excluded when a user grants an ancestor directory.
pub fn data_boundary(profile: &std::path::Path) -> &std::path::Path {
    if let Some(container) = profile.parent()
        && container.file_name().is_some_and(|n| n == "portable")
        && let Some(app) = container.parent()
        && app.file_name().is_some_and(|n| n == "flowGo")
    {
        return app;
    }
    profile
}

impl DisplayProfile {
    pub fn apply(self, p: &mut Preferences) {
        p.appearance = self.appearance;
        p.home = self.home;
        p.hide_on_blur = self.hide_on_blur;
    }
}

//! Recovery views contain counts and basic display choices only.
use crate::{Appearance, Home, Language, Preferences, Shortcut};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Normal,
    Corrupt,
    Newer,
    Unavailable,
    Manual,
    Recovered,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    pub saved: u64,
    pub home: Home,
    pub appearance: Appearance,
    pub language: Language,
    pub shortcut: Shortcut,
    pub favorites: usize,
    pub categories: usize,
    pub aliases: usize,
}
impl Summary {
    pub fn new(p: &Preferences, saved: u64) -> Self {
        Self {
            saved,
            home: p.home,
            appearance: p.appearance,
            language: p.language,
            shortcut: p.shortcut,
            favorites: p.favorites.len(),
            categories: p.collection.groups.len(),
            aliases: p.aliases.len(),
        }
    }
}

/// Keep portable display choices and ordinary bindings without granting access
/// to any file scope, startup command, launch profile or history archive.
pub fn projection(p: &Preferences) -> Preferences {
    let allowed = |id: &str| !crate::launch::is_profile(id) && !id.starts_with("temporary:");
    let mut safe = Preferences {
        onboarded: p.onboarded,
        home: p.home,
        appearance: p.appearance,
        language: p.language,
        accent: p.accent,
        hide_on_blur: p.hide_on_blur,
        window_position: p.window_position.clone(),
        shortcut: p.shortcut,
        collection: p.collection.clone(),
        favorites: p.favorites.clone(),
        aliases: p.aliases.clone(),
        alias_defaults: p.alias_defaults.clone(),
        ..Preferences::safe_start()
    };
    safe.favorites.retain(|id| allowed(id));
    safe.collection.labels.retain(|id, _| allowed(id));
    safe.aliases.retain(|_, ids| {
        ids.retain(|id| allowed(id));
        !ids.is_empty()
    });
    safe.prune_alias_defaults();
    safe
}

impl Preferences {
    /// Skip discards the wizard draft. Use the saved presentation even for a
    /// migrated profile whose first-run flag is missing.
    pub fn skip_onboarding(&self) -> Self {
        Self {
            onboarded: true,
            layout: self.layout.clone(),
            private: self.private,
            errors: self.errors,
            shortcuts: self.shortcuts,
            ..projection(self)
        }
    }

    /// Only built-in targets and local tools in a protected startup session.
    pub fn safe_start() -> Self {
        Self {
            onboarded: true,
            shortcuts: false,
            source_options: Default::default(),
            private: true,
            errors: false,
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Accent, Discovery};

    #[test]
    fn skipping_a_clean_install_uses_basic_sources() {
        assert_eq!(
            Preferences::default().skip_onboarding(),
            Preferences {
                onboarded: true,
                source_options: Default::default(),
                ..Default::default()
            }
        );
    }

    #[test]
    fn skipping_preserves_saved_presentation_without_restoring_permissions() {
        let mut saved = Preferences {
            home: Home::Minimal,
            appearance: Appearance::Dark,
            accent: Accent::Indigo,
            language: Language::English,
            favorites: vec!["notepad".into(), "temporary:sample".into()],
            private: true,
            errors: false,
            shortcuts: false,
            autostart: true,
            indexed_apps: true,
            discovery: Discovery::Smart,
            ..Default::default()
        };
        saved.layout.no_history = true;
        saved.aliases.insert("note".into(), saved.favorites.clone());
        saved
            .alias_defaults
            .insert("note".into(), "temporary:sample".into());
        saved.files.enabled = true;
        saved.clipboard.history = true;
        let result = saved.skip_onboarding();
        assert_eq!(
            result,
            Preferences {
                home: saved.home,
                appearance: saved.appearance,
                accent: saved.accent,
                language: saved.language,
                layout: saved.layout,
                private: true,
                errors: false,
                shortcuts: false,
                favorites: vec!["notepad".into()],
                aliases: [("note".into(), vec!["notepad".into()])].into(),
                ..Preferences::default().skip_onboarding()
            }
        );
    }
}

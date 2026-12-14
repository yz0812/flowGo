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

impl Preferences {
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

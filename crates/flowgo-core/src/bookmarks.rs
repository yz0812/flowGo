//! A grant is for a single Bookmarks name in a single local profile directory.
//! Document validation is pure. Opening the path requires a separate live check.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Browser {
    #[default]
    Edge,
    Chrome,
}
impl Browser {
    pub fn name(self) -> &'static str {
        match self {
            Self::Edge => "Edge",
            Self::Chrome => "Chrome",
        }
    }
}

pub fn safe_text(value: &str) -> bool {
    !value.chars().any(|c| c.is_control() || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub browser: Browser,
    pub profile: String,
    pub path: PathBuf,
    pub directory: String,
}
impl Grant {
    pub fn valid(&self) -> bool {
        self.path.is_absolute()
            && self.path.file_name().is_some_and(|v| v == "Bookmarks")
            && self
                .path
                .to_str()
                .is_some_and(|s| safe_text(s) && s.len() <= 4096)
            && self
                .directory
                .strip_prefix("dir:")
                .is_some_and(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            && !self.profile.is_empty()
            && self.profile.trim() == self.profile
            && self.profile.chars().count() <= 32
            && safe_text(&self.profile)
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Bookmarks {
    pub enabled: bool,
    pub sources: Vec<Grant>,
}
impl Bookmarks {
    pub const LIMIT: usize = 8;

    pub fn is_default(&self) -> bool {
        !self.enabled && self.sources.is_empty()
    }
    pub fn active(&self, private: bool, read_only: bool) -> bool {
        self.enabled && !private && !read_only && !self.sources.is_empty() && self.valid()
    }
    pub fn valid(&self) -> bool {
        self.sources.len() <= Self::LIMIT
            && self.sources.iter().enumerate().all(|(i, g)| {
                g.valid()
                    && !self.sources[..i].iter().any(|other| {
                        other.directory == g.directory
                            || other.path == g.path
                            || (other.browser == g.browser
                                && other.profile.to_lowercase() == g.profile.to_lowercase())
                    })
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Loading,
    Ready(usize),
    Unavailable,
    Invalid,
    TooLarge,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grants_are_explicit_local_scopes_with_distinct_profiles() {
        let mut settings = Bookmarks::default();
        assert!(!settings.active(false, false));
        let g = Grant {
            browser: Browser::Edge,
            path: r"C:\Fixture\Profile1\Bookmarks".into(),
            directory: format!("dir:{}", "a".repeat(40)),
            profile: "Work".into(),
        };
        settings.sources.push(g.clone());
        assert!(!settings.active(false, false));
        settings.enabled = true;
        assert!(settings.active(false, false));
        assert!(!settings.active(true, false) && !settings.active(false, true));
        settings.sources.push(g);
        assert!(!settings.valid());
        settings.sources[1].path = r"C:\Fixture\Profile2\Bookmarks".into();
        settings.sources[1].directory = format!("dir:{}", "b".repeat(40));
        settings.sources[1].profile = "work".into();
        assert!(!settings.valid());
        settings.sources[1].browser = Browser::Chrome;
        assert!(settings.valid());
        settings.sources[1].profile.push('\u{202e}');
        assert!(!settings.valid());
        settings.sources[1].profile = "Study".into();
        settings.sources[1].path = r"C:\Fixture\Profile2\History".into();
        assert!(!settings.valid());
    }
}

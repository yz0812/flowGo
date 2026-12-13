//! Independent read permissions. No OS reads, timers, file probing or UI here.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod history;
pub use history::{Content, Entry, History, IMAGE_BUDGET, MAX_AGE, MAX_ITEMS, MAX_TEXT};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Clipboard {
    pub suggestions: bool,
    pub history: bool,
    pub paused: bool,
    pub text: bool,
    pub images: bool,
    pub files: bool,
    pub excluded: Vec<PathBuf>,
}
impl Default for Clipboard {
    fn default() -> Self {
        Self {
            suggestions: false,
            history: false,
            paused: false,
            text: true,
            images: false,
            files: false,
            excluded: vec![],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Read {
    Current,
    Change,
}
fn matches_path(a: &Path, b: &Path) -> bool {
    fn fold(path: &Path) -> String {
        path.to_string_lossy().replace('/', "\\").to_lowercase()
    }
    fold(a) == fold(b)
}

impl Clipboard {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn valid(&self) -> bool {
        self.excluded.len() <= 64
            && self.excluded.iter().enumerate().all(|(i, path)| {
                path.is_absolute()
                    && path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                    && path
                        .to_str()
                        .is_some_and(|s| s.len() <= 4096 && crate::bookmarks::safe_text(s))
                    && !self.excluded[..i]
                        .iter()
                        .any(|prev| matches_path(prev, path))
            })
    }
    pub fn permits(&self, read: Read, private: bool, read_only: bool) -> bool {
        !private
            && !read_only
            && self.valid()
            && match read {
                Read::Current => self.suggestions,
                Read::Change => {
                    self.history && !self.paused && (self.text || self.images || self.files)
                }
            }
    }

    /// Called after OS ownership checks, before requesting any clipboard data.
    pub fn accepts_owner(&self, path: &Path) -> bool {
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            return false;
        };
        let name = name.to_lowercase();
        if !path.is_absolute()
            || name.is_empty()
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return false;
        }
        // Browsers don't provide a reliable private-window flag for the clipboard.
        const SKIP: &[&str] = &[
            "keepass",
            "bitwarden",
            "1password",
            "lastpass",
            "dashlane",
            "enpass",
            "nordpass",
            "protonpass",
            "password",
            "credential",
            "authenticator",
            "vault",
            "winlogon",
            "logonui",
            "consent",
            "mstsc",
            "rdpclip",
            "anydesk",
            "teamviewer",
            "rustdesk",
            "remotecontrol",
            "chrome",
            "msedge",
            "firefox",
            "brave",
            "opera",
            "vivaldi",
            "browser",
            "torbrowser",
            "librewolf",
            "waterfox",
            "chromium",
            "密码",
            "口令",
            "凭据",
        ];
        !SKIP.iter().any(|s| name.contains(s))
            && !self
                .excluded
                .iter()
                .any(|excluded| matches_path(path, excluded))
    }
}

/// Conservative exclusion in addition to owner and platform opt-out checks.
/// Unknown applications and ambiguous clipboard formats are rejected upstream.
pub fn safe_text(text: &str) -> bool {
    safe_input(text, false)
}
fn safe_path(s: &str) -> bool {
    let lower = s.replace('/', "\\").to_lowercase();
    let reserved = [
        ".ssh",
        ".aws",
        ".gnupg",
        ".azure",
        "credentials",
        "login data",
        "cookies",
        "web data",
        "local state",
    ];
    if lower.split('\\').any(|name| {
        reserved.contains(&name)
            || name.starts_with(".env")
            || name.starts_with("id_rsa")
            || name.starts_with("id_ed25519")
    }) || [".pem", ".pfx", ".p12", ".key", ".kdbx", ".kdb"]
        .iter()
        .any(|ext| lower.ends_with(ext))
    {
        return false;
    }
    crate::bookmarks::safe_text(s) && safe_input(s, true)
}
fn safe_input(text: &str, path: bool) -> bool {
    if text.trim().is_empty()
        || text.len() > MAX_TEXT
        || text.chars().any(|c| {
            (c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
    {
        return false;
    }
    let lower = text.to_lowercase();
    const DENY: &[&str] = &[
        "password",
        "passphrase",
        "passwd",
        "pwd=",
        "credential",
        "access_key",
        "apikey",
        "api_key",
        "api-key",
        "api key",
        "authorization",
        "bearer ",
        "private key",
        "secret",
        "token",
        "cookie",
        "set-cookie",
        "sessionid",
        "session=",
        "otp:",
        "otp=",
        "otpauth:",
        "验证码",
        "密码",
        "密钥",
        "安全码",
        "动态码",
        "口令",
        "助记词",
        "恢复码",
        "授权码",
        "银行卡",
    ];
    if DENY.iter().any(|v| lower.contains(v))
        || lower.contains("://") && lower.contains(['?', '#', '@'])
    {
        return false;
    }
    if path {
        return true;
    }
    if lower.trim().len() >= 4
        && lower.trim().len() <= 8
        && lower.trim().bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    for word in text.split_whitespace() {
        let digits = word.bytes().filter(u8::is_ascii_digit).count();
        if digits >= 13
            || word.starts_with("sk-")
            || word.starts_with("ghp_")
            || (word.len() >= 8
                && word.is_ascii()
                && !word.contains("://")
                && ((digits > 0
                    && word.contains(|c: char| c.is_ascii_alphabetic())
                    && (word.contains(|c: char| c.is_ascii_uppercase())
                        || word.contains(['!', '$', '%', '^', '&', '*', '@', '_', '+'])))
                    || word.len() >= 24
                        && word
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || "-_=+./".contains(c))))
        {
            return false;
        }
    }
    true
}

#[derive(Default, Clone, Copy)]
pub struct Status {
    pub count: usize,
    pub image_bytes: usize,
    pub listening: bool,
    pub error: Option<&'static str>,
    pub suggestion: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_implicit_read_and_independent_permissions() {
        let mut c = Clipboard::default();
        for which in [Read::Current, Read::Change] {
            assert!(!c.permits(which, false, false));
        }
        c.suggestions = true;
        assert!(c.permits(Read::Current, false, false) && !c.permits(Read::Change, false, false));
        c.history = true;
        for which in [Read::Current, Read::Change] {
            assert!(!c.permits(which, true, false) && !c.permits(which, false, true));
        }
        assert!(c.permits(Read::Change, false, false));
        c.paused = true;
        assert!(!c.permits(Read::Change, false, false) && c.permits(Read::Current, false, false));
        c.suggestions = false;
        assert!(!c.permits(Read::Current, false, false));
    }
    #[test]
    fn sensitive_or_excluded_owners_and_text_fail_closed() {
        let mut c = Clipboard::default();
        let ok = Path::new(r"C:\Samples\Text.exe");
        assert!(c.accepts_owner(ok));
        c.excluded.push(r"c:/samples/TEXT.exe".into());
        assert!(!c.accepts_owner(ok));
        for path in [
            r"C:\Apps\KeePassMock.exe",
            r"C:\Apps\msedge.exe",
            r"C:\Apps\PasswordTool.exe",
            "unknown",
        ] {
            assert!(!c.accepts_owner(Path::new(path)));
        }
        for text in [
            "",
            "012034",
            "password=demo",
            "验证码 864207",
            "Bearer sample",
            "https://example.invalid/?private=sample",
            "demo\0data",
            "0000000000000000",
            "A1fake!code",
        ] {
            assert!(!safe_text(text));
        }
        for text in [
            "文档评审",
            "A simple sentence.",
            "1700000000",
            "{\"app\":\"sample\"}",
            "https://example.invalid/guide",
        ] {
            assert!(safe_text(text));
        }
    }
}

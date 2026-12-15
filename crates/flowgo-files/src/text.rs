//! Explicit, one-shot local text lookup. No content is written to snapshots.
pub mod cache;
use super::{
    FileView,
    query::{Category, Error, Hit, Page, Request},
};
use flowgo_core::Ticket;
use regex::RegexBuilder;
use std::{
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

pub const ONE_FILE: u64 = 512 * 1024;
pub const READ_LIMIT: u64 = 4 * 1024 * 1024;
pub const OUTPUT_LIMIT: usize = 128 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Content {
    pub filter: Request,
    pub pattern: String,
    pub directory: PathBuf,
}

pub fn explicit(input: &str) -> bool {
    input
        .split_whitespace()
        .any(|s| s.to_ascii_lowercase().starts_with("content:"))
}

impl Content {
    /// Require the final predicate to be a positive, unambiguous content term.
    /// A global expression or an excluded term can never implicitly grant a read.
    pub fn parse(request: &Request, view: &FileView) -> Result<Self, Error> {
        let bad = || {
            Error::Syntax(
                1,
                "请使用 @目录 ext:rs content:\"关键词\"，正文条件放在最后",
            )
        };
        let input = request.input.trim();
        let start = input
            .to_ascii_lowercase()
            .match_indices("content:")
            .find(|(i, _)| *i == 0 || input[..*i].ends_with(char::is_whitespace))
            .map(|(i, _)| i)
            .ok_or_else(bad)?;
        let name = input[..start].trim();
        let term = input[start + 8..].trim();
        let pattern = if let Some(q) = term.strip_prefix('"') {
            q.strip_suffix('"')
                .filter(|s| !s.contains('"'))
                .ok_or_else(bad)?
        } else if term.contains(char::is_whitespace) || term.contains('"') {
            return Err(bad());
        } else {
            term
        };
        if pattern.is_empty()
            || pattern.len() > 1024
            || name.contains(['|', '<', '>'])
            || request.category == Category::Folders
        {
            return Err(bad());
        }
        let alias = name
            .split_whitespace()
            .next()
            .and_then(|s| s.strip_prefix('@'));
        if request.root.is_none() && alias.is_none() {
            return Err(Error::Syntax(1, "请用 @别名 或左侧目录限定正文查找范围"));
        }
        let root = view
            .coverage
            .iter()
            .find(|row| {
                request
                    .root
                    .as_ref()
                    .is_none_or(|id| *id == row.root.identity)
                    && alias.is_none_or(|s| s.to_lowercase() == row.root.alias.to_lowercase())
            })
            .ok_or(Error::UnknownRoot)?;
        if !root.visible() {
            return Err(Error::Unavailable);
        }
        let mut filter = request.clone();
        if filter.category == Category::All {
            filter.category = Category::Files;
        }
        filter.input = name.into();
        filter.root = Some(root.root.identity.clone());
        filter.offset = 0;
        filter.limit = 1000;
        Ok(Self {
            filter,
            pattern: pattern.into(),
            directory: root.root.path.clone(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct Line {
    pub path: PathBuf,
    pub number: usize,
    pub snippet: String,
}
#[derive(Debug, Default, Clone)]
pub struct Report {
    pub lines: Vec<Line>,
    pub files: usize,
    pub cached: usize,
    pub skipped: usize,
    pub bytes: u64,
    pub truncated: bool,
}

pub fn sensitive(path: &Path) -> bool {
    path.components().any(|component| {
        let name = component.as_os_str().to_string_lossy().to_lowercase();
        matches!(
            name.as_str(),
            ".git"
                | ".ssh"
                | ".aws"
                | ".azure"
                | ".gnupg"
                | ".kube"
                | ".netrc"
                | ".npmrc"
                | ".pypirc"
                | ".docker"
                | ".codex"
                | "credentials"
                | "credentials.json"
                | "auth.json"
                | "token.json"
                | "tokens.json"
                | "secrets.json"
                | "id_rsa"
                | "id_ed25519"
                | "id_dsa"
                | "id_ecdsa"
                | "known_hosts"
                | "authorized_keys"
                | "web data"
                | "login data"
                | "cookies"
                | "sam"
                | "security"
                | "ntuser.dat"
        ) || name.starts_with(".env")
            || name.starts_with("id_rsa.")
            || name.contains("private_key")
            || name.ends_with(".env")
            || name.ends_with(".kdbx")
            || name.rsplit_once('.').is_some_and(|(_, ext)| {
                matches!(
                    ext,
                    "pem"
                        | "key"
                        | "pfx"
                        | "p12"
                        | "ppk"
                        | "jks"
                        | "keystore"
                        | "kdb"
                        | "der"
                        | "ovpn"
                )
            })
    })
}

pub fn decode(data: &[u8]) -> io::Result<(String, &'static str)> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let (text, encoding) = if data.starts_with(&[0xff, 0xfe]) || data.starts_with(&[0xfe, 0xff]) {
        if !data.len().is_multiple_of(2) {
            return Err(invalid());
        }
        let little = data[0] == 0xff;
        let units = data[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|bytes| {
                if little {
                    u16::from_le_bytes([bytes[0], bytes[1]])
                } else {
                    u16::from_be_bytes([bytes[0], bytes[1]])
                }
            })
            .collect::<Vec<_>>();
        (
            String::from_utf16(&units).map_err(|_| invalid())?,
            if little { "UTF-16LE" } else { "UTF-16BE" },
        )
    } else {
        let data = data.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(data);
        (
            std::str::from_utf8(data).map_err(|_| invalid())?.to_owned(),
            "UTF-8",
        )
    };
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n' | '\u{c}'))
    {
        return Err(invalid());
    }
    Ok((text, encoding))
}

fn eligible(hit: &Hit, root: &Path) -> bool {
    !hit.entry.directory && !sensitive(&hit.path) &&
    hit.path.strip_prefix(root).is_ok_and(|p|!p.components().any(|c|matches!(c.as_os_str().to_string_lossy().to_ascii_lowercase().as_str(),"target"|"build"|"node_modules"|".git"|"dist"))) &&
    hit.path.extension().and_then(|v|v.to_str()).is_some_and(|ext|
        "txt md rs toml json js ts jsx tsx vue html css go py cpp h c csv ini log xml yaml yml sql java"
            .split_whitespace().any(|t|t.eq_ignore_ascii_case(ext)))
}
impl FileView {
    pub fn find_text(&self, spec: &Content, regex: bool, ticket: &Ticket) -> Result<Report, Error> {
        self.find_text_cached(spec, regex, ticket, None)
    }
    pub fn find_text_cached(
        &self,
        spec: &Content,
        regex: bool,
        ticket: &Ticket,
        local: Option<&Path>,
    ) -> Result<Report, Error> {
        let timer = Instant::now();
        let pattern = if regex {
            spec.pattern.clone()
        } else {
            regex::escape(&spec.pattern)
        };
        let matcher = RegexBuilder::new(&pattern)
            .size_limit(256 * 1024)
            .dfa_size_limit(256 * 1024)
            .nest_limit(32)
            .build()
            .map_err(|_| Error::Syntax(1, "请检查逐行正则表达式"))?;
        let id = spec.filter.root.as_ref().ok_or(Error::UnknownRoot)?;
        if !self
            .coverage
            .iter()
            .any(|c| c.visible() && c.root.identity == *id && c.root.path == spec.directory)
        {
            return Err(Error::Unavailable);
        }
        let mut cache = local
            .and_then(|root| cache::load(root, id).ok())
            .unwrap_or_default();
        let Page { items, total, .. } = self.search(&spec.filter, SystemTime::now(), ticket)?;
        let mut report = Report {
            truncated: items.len() < total,
            ..Default::default()
        };
        let mut output = 0;
        'files: for hit in items {
            if !ticket.current() {
                return Err(Error::Cancelled);
            }
            if timer.elapsed() >= Duration::from_secs(10) {
                report.truncated = true;
                break;
            }
            if !eligible(&hit, &spec.directory) || hit.entry.size > ONE_FILE {
                report.skipped += 1;
                continue;
            }
            let Ok(file) = self.checked_file(&hit) else {
                report.skipped += 1;
                continue;
            };
            let text =
                if let Some(text) = cache.take(&hit, (!regex).then_some(spec.pattern.as_str())) {
                    report.cached += 1;
                    text
                } else {
                    if report.bytes + hit.entry.size > READ_LIMIT {
                        report.truncated = true;
                        report.skipped += 1;
                        continue;
                    }
                    let mut data = vec![];
                    let result = file.take(hit.entry.size).read_to_end(&mut data);
                    report.bytes += data.len() as u64;
                    if result.is_err() || data.len() as u64 != hit.entry.size {
                        report.skipped += 1;
                        continue;
                    }
                    let Ok((text, _)) = decode(&data) else {
                        report.skipped += 1;
                        continue;
                    };
                    text
                };
            report.files += 1;
            for (i, line) in text.lines().enumerate() {
                if !ticket.current() {
                    return Err(Error::Cancelled);
                }
                if timer.elapsed() >= Duration::from_secs(10) {
                    report.truncated = true;
                    break 'files;
                }
                if let Some(found) = matcher.find(line) {
                    let start = line[..found.start()]
                        .char_indices()
                        .rev()
                        .nth(80)
                        .map_or(0, |(idx, _)| idx);
                    let mut snippet = line[start..].chars().take(512).collect::<String>();
                    if snippet.len() < line.len() - start {
                        snippet.push('…');
                    }
                    if start != 0 {
                        snippet.insert(0, '…');
                    }
                    output += snippet.len() + hit.path.as_os_str().len();
                    if output > OUTPUT_LIMIT || report.lines.len() >= 200 {
                        report.truncated = true;
                        break 'files;
                    }
                    report.lines.push(Line {
                        path: hit.path.clone(),
                        number: i + 1,
                        snippet,
                    });
                }
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Coverage, Phase, authorize, scan};
    use flowgo_core::Generation;
    use std::{fs, sync::Arc};

    #[test]
    fn detects_bom_binary_and_private_files() {
        assert_eq!(decode(b"\xff\xfeA\0").unwrap().0, "A");
        assert_eq!(decode(b"\xfe\xff\0B").unwrap().0, "B");
        assert!(decode(b"binary\0body").is_err());
        assert!(decode(&[0xff, 0xfe, 0]).is_err());
        for p in [
            r"A\.env.local",
            r"A\.git\objects\a",
            "id_rsa",
            "service.PFX",
            "key.pem",
        ] {
            assert!(sensitive(Path::new(p)));
        }
    }
    #[test]
    fn positive_scoped_confirmation_with_name_filter_and_cancellation() -> io::Result<()> {
        let dir = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        fs::create_dir(&dir)?;
        let source = dir.join("main.rs");
        let binary = dir.join("binary.rs");
        let skipped = dir.join("large.rs");
        fs::write(&source, "// demo\nfn main() {}\n")?;
        fs::write(&binary, b"fn main\0")?;
        fs::File::create_new(&skipped)?.set_len(ONE_FILE + 1)?;
        let root = authorize(&dir, "demo", &Default::default(), &dir.join("private"))?;
        let mut view = FileView::default();
        view.coverage.push(Coverage {
            root,
            phase: Phase::Ready,
            watching: false,
            verified: true,
            updated: 1,
            visited: 3,
            entries: Arc::new(scan(&dir)?),
        });
        let request = |text: &str| Request {
            input: text.into(),
            ..Default::default()
        };
        for invalid in [
            "content:any",
            "@other content:any",
            "@demo !content:x",
            "@demo content:a | b",
        ] {
            assert!(Content::parse(&request(invalid), &view).is_err());
        }
        let spec = Content::parse(&request(r#"@demo ext:rs content:"fn main""#), &view).unwrap();
        let gen_id = Generation::default();
        let ticket = gen_id.begin();
        let report = view.find_text(&spec, false, &ticket).unwrap();
        assert_eq!(report.lines.len(), 1);
        assert_eq!(report.lines[0].number, 2);
        assert_eq!(report.skipped, 2);
        let spec = Content::parse(&request(r#"@demo ext:rs content:"^fn\s+main""#), &view).unwrap();
        assert_eq!(view.find_text(&spec, true, &ticket).unwrap().lines.len(), 1);
        gen_id.cancel();
        assert_eq!(
            view.find_text(&spec, true, &ticket).unwrap_err(),
            Error::Cancelled
        );
        for path in [source, binary, skipped] {
            fs::remove_file(path)?;
        }
        fs::remove_dir(dir)
    }
}

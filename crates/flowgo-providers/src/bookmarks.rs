//! Read only an explicitly granted Chromium profile's Bookmarks file.
//! Neither URLs nor browser metadata are part of the searchable target.
use flowgo_core::{
    Destination, Glyph, Target, Ticket,
    bookmarks::{Browser, Grant, State, safe_text},
};
use flowgo_platform::windows::{ScopedFile, directory_identity, fixed_path};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, io::Read, path::PathBuf};
use url::Url;

const BYTES: u64 = 4 * 1024 * 1024;
const NODES: usize = 20_000;

pub fn authorize(browser: Browser, profile: &str, path: PathBuf) -> Result<Grant, &'static str> {
    let message = "请选择本机配置目录中的 Bookmarks 文件，不能使用链接或网络路径。";
    if !fixed_path(&path) || path.file_name().is_none_or(|n| n != "Bookmarks") {
        return Err(message);
    }
    let parent = path.parent().ok_or(message)?;
    let directory = directory_identity(parent).map_err(|_| message)?;
    let grant = Grant {
        browser,
        profile: profile.trim().into(),
        path,
        directory,
    };
    if !grant.valid() {
        return Err("请填写 1 至 32 个字符的配置显示名并核对路径。");
    }
    open(&grant).map_err(|_| message)?;
    Ok(grant)
}

fn open(grant: &Grant) -> Result<ScopedFile, State> {
    if !grant.valid() {
        return Err(State::Unavailable);
    }
    let root = grant.path.parent().ok_or(State::Unavailable)?;
    ScopedFile::open(root, &grant.directory, &grant.path).map_err(|_| State::Unavailable)
}

fn read(grant: &Grant, current: impl Fn() -> bool) -> Result<Vec<u8>, State> {
    if !current() {
        return Err(State::Unavailable);
    }
    let mut file = open(grant)?;
    let size = file.metadata().map_err(|_| State::Unavailable)?.len();
    if size > BYTES {
        return Err(State::TooLarge);
    }
    let mut bytes = Vec::with_capacity(size as usize);
    let mut chunk = [0; 16 * 1024];
    while current() {
        let n = file.read(&mut chunk).map_err(|_| State::Unavailable)?;
        if n == 0 {
            return Ok(bytes);
        }
        if bytes.len() + n > BYTES as usize {
            return Err(State::TooLarge);
        }
        bytes.extend_from_slice(&chunk[..n]);
    }
    Err(State::Unavailable)
}

#[derive(Deserialize)]
struct Document {
    roots: Roots,
}
#[derive(Deserialize)]
struct Roots {
    bookmark_bar: Option<Node>,
    other: Option<Node>,
    synced: Option<Node>,
}
#[derive(Deserialize)]
struct Node {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    children: Vec<Node>,
}

fn address(raw: &str) -> Option<Url> {
    if raw.len() > 8192
        || !safe_text(raw)
        || raw.contains(char::is_whitespace)
        || raw.contains(['\\', '"', '<', '>'])
    {
        return None;
    }
    let (scheme, rest) = raw.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    if !url.username().is_empty() || url.password().is_some() || url.host_str()?.len() > 255 {
        return None;
    }
    Some(url)
}

fn title(name: &str, host: &str) -> String {
    let name = name.trim();
    // Browsers can use the full address as the default bookmark name.
    if name.is_empty()
        || !safe_text(name)
        || name.contains("://")
        || name
            .split_once('?')
            .is_some_and(|(_, tail)| tail.contains('='))
    {
        return host.into();
    }
    name.chars().take(256).collect()
}

/// Private addresses never enter the launcher, the settings document, or Debug.
pub struct Snapshot {
    owner: Grant,
    digest: [u8; 32],
    addresses: HashMap<String, String>,
}
impl Snapshot {
    pub fn resolve(&self, grant: &Grant, id: &str) -> Option<&str> {
        if &self.owner != grant {
            return None;
        }
        let url = self.addresses.get(id)?;
        let bytes = read(grant, || true).ok()?;
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        (digest == self.digest).then_some(url)
    }
}

pub fn load(grant: &Grant, ticket: &Ticket) -> Result<(Snapshot, Vec<Target>), State> {
    let bytes = read(grant, || ticket.current())?;
    let doc: Document =
        serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes))
            .map_err(|_| State::Invalid)?;
    let Roots {
        bookmark_bar,
        other,
        synced,
    } = doc.roots;
    let mut stack = [synced, other, bookmark_bar]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    if stack.is_empty() || stack.iter().any(|n| n.kind != "folder") {
        return Err(State::Invalid);
    }
    let mut snapshot = Snapshot {
        owner: grant.clone(),
        digest: Sha256::digest(bytes).into(),
        addresses: HashMap::new(),
    };
    let mut targets = Vec::new();
    let mut remaining = NODES;
    while let Some(node) = stack.pop() {
        if !ticket.current() {
            return Err(State::Unavailable);
        }
        remaining = remaining.checked_sub(1).ok_or(State::TooLarge)?;
        match node.kind.as_str() {
            "folder" => stack.extend(node.children.into_iter().rev()),
            "url" => {
                let Some(url) = address(&node.url) else {
                    continue;
                };
                let host = url.host_str().ok_or(State::Invalid)?;
                let mut hash = Sha256::new();
                for field in [
                    grant.browser.name(),
                    &grant.directory,
                    &grant.profile,
                    url.as_str(),
                ] {
                    hash.update(field.as_bytes());
                    hash.update([0]);
                }
                let id = format!("temporary:bookmark:{:x}", hash.finalize());
                if snapshot.addresses.contains_key(&id) {
                    continue;
                }
                targets.push(Target::new(
                    id.clone(),
                    title(&node.name, host),
                    Glyph::Globe,
                    Destination::Bookmark,
                    format!("{host}  ·  {} · {}", grant.browser.name(), grant.profile),
                ));
                snapshot.addresses.insert(id, url.into());
            }
            _ => {}
        }
    }
    Ok((snapshot, targets))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::{Generation, diagnostics::Operation};
    use std::{env, fs};

    const DATA: &str = r#"{"roots":{
        "bookmark_bar":{"type":"folder","children":[
            {"type":"folder","name":"Ignored","children":[
                {"type":"url","name":"规范","url":"https://sample.invalid/page?private=sample#fragment"},
                {"type":"url","name":"同一地址","url":"https://sample.invalid/page?private=sample#fragment"},
                {"type":"url","name":"https://sample.invalid/?private=hidden","url":"https://sample.invalid/?private=hidden"},
                {"type":"url","name":"跳过","url":"file:///C:/other"}
            ]}]},
        "other":{"type":"folder","children":[{"type":"url","name":"帮助","url":"http://help.invalid/"}]},
        "unknown":{"type":"url","url":"https://ignored.invalid/"}}}"#;

    fn fixture() -> (PathBuf, Grant) {
        let dir = env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&dir).unwrap();
        let file = dir.join("Bookmarks");
        fs::write(&file, DATA).unwrap();
        let grant = authorize(Browser::Edge, "示例", file).unwrap();
        (dir, grant)
    }

    #[test]
    fn profiles_are_distinct_redacted_and_resolve_only_current_addresses() {
        let (dir, g) = fixture();
        let (other_dir, mut other) = fixture();
        other.browser = Browser::Chrome;
        let ticket = Generation::default().begin();
        let (cache, rows) = load(&g, &ticket).unwrap();
        let (_, others) = load(&other, &ticket).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].title, "规范");
        assert_eq!(rows[1].title, "sample.invalid");
        assert!(!rows.iter().any(Target::persistent));
        assert!(!format!("{rows:?}").contains("private"));
        assert_ne!(rows[0].id, others[0].id);
        assert_eq!(
            cache.resolve(&g, &rows[0].id),
            Some("https://sample.invalid/page?private=sample#fragment")
        );
        assert!(cache.resolve(&other, &rows[0].id).is_none());
        let new = dir.join("replacement");
        fs::write(&new, DATA.replace("sample.invalid", "changed.invalid")).unwrap();
        fs::rename(new, &g.path).unwrap();
        assert!(cache.resolve(&g, &rows[0].id).is_none());
        assert_ne!(load(&g, &ticket).unwrap().1[0].id, rows[0].id);
        fs::remove_dir_all(dir).unwrap();
        fs::remove_dir_all(other_dir).unwrap();
    }

    #[test]
    fn reject_ambiguous_addresses_credentials_and_non_web_schemes() {
        for bad in [
            "https:///a",
            "https://",
            "https:\\\\x",
            "http://@example.invalid",
            "https://bad:pass@a",
            "http://a\\@b",
            "http://a:65536/",
            "http://a b",
            "javascript:payload",
            "data:text/plain,demo",
            "file:///c:/",
            "http://a\n",
            "https://a/\u{202e}test",
            "https://a/\"arg",
            "https://a\0z",
        ] {
            assert!(address(bad).is_none(), "{bad:?}");
        }
        assert_eq!(
            address("https://例子.invalid:443/a").unwrap().host_str(),
            Some("xn--fsqu00a.invalid")
        );
    }

    #[test]
    fn canceled_or_untrusted_reads_and_changed_directory_fail_closed() {
        let (dir, g) = fixture();
        let generation = Generation::default();
        let ticket = generation.begin();
        generation.cancel();
        assert!(matches!(load(&g, &ticket), Err(State::Unavailable)));
        let ticket = generation.begin();
        let link = dir.join("another");
        fs::hard_link(&g.path, &link).unwrap();
        assert!(matches!(load(&g, &ticket), Err(State::Unavailable)));
        assert!(authorize(Browser::Edge, "测试", link.clone()).is_err());
        fs::remove_file(&link).unwrap();
        fs::write(&g.path, b"{}").unwrap();
        assert!(matches!(load(&g, &ticket), Err(State::Invalid)));
        fs::File::create(&g.path)
            .unwrap()
            .set_len(BYTES + 1)
            .unwrap();
        assert!(matches!(load(&g, &ticket), Err(State::TooLarge)));
        let moved = dir.with_extension("moved");
        fs::rename(&dir, &moved).unwrap();
        fs::create_dir(&dir).unwrap();
        fs::write(&g.path, DATA).unwrap();
        assert!(matches!(load(&g, &ticket), Err(State::Unavailable)));
        fs::remove_dir_all(dir).unwrap();
        fs::remove_dir_all(moved).unwrap();
    }
}

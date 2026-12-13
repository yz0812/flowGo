use super::*;
use flowgo_core::applications::{Application, Health, Source};
use flowgo_platform::windows::{ChangeSignal, LinkInfo, read_link};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};

#[derive(Default)]
pub struct Batch {
    pub apps: Vec<Application>,
    pub failed: usize,
    pub unavailable: HashSet<PathBuf>,
}

fn ignored(name: &str) -> bool {
    [
        "unins",
        "uninstall",
        "setup",
        "update",
        "helper",
        "crashpad",
        "卸载",
        "安装程序",
    ]
    .iter()
    .any(|x| name.starts_with(x))
}

fn local(path: &Path) -> bool {
    path.is_absolute()
        && !path.to_string_lossy().starts_with(r"\\")
        && !path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
}

fn plain(path: &Path, dir: bool) -> bool {
    local(path)
        && fs::symlink_metadata(path)
            .is_ok_and(|m| m.is_dir() == dir && m.file_attributes() & 0x400 == 0)
}

fn profile(id: &str, link: &LinkInfo) -> String {
    if !link.elevated
        && link.show == 1
        && link.arguments.is_empty()
        && link.working_dir.as_os_str().is_empty()
    {
        return id.to_owned();
    }
    // Keep arguments and working directories out of persistent IDs and usage history.
    let mut hash = Sha256::new();
    hash.update(id);
    hash.update([u8::from(link.elevated)]);
    hash.update(link.show.to_le_bytes());
    hash.update(link.arguments.as_bytes());
    hash.update([0]);
    hash.update(link.working_dir.as_os_str().as_encoded_bytes());
    format!("app:{:x}", hash.finalize())
}

fn candidate(root: &Path, path: &Path, trusted: bool) -> Option<Application> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let title = path.file_stem()?.to_str()?;
    let name = title.to_lowercase();
    if !matches!(ext.as_str(), "exe" | "lnk") || ignored(&name) || !plain(path, false) {
        return None;
    }
    let mut id = file_identity(path).ok()?;
    let mut program_id = Some(id.clone());
    let mut program = path.to_owned();
    let mut arguments = String::new();
    let mut working_dir = PathBuf::new();
    let mut elevated = false;
    let mut health = Health::Available;
    let dest = if ext == "lnk" {
        program_id = None;
        if let Ok(link) = read_link(path) {
            let target = &link.program;
            if !local(target)
                || !target
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("exe"))
            {
                // No URI, shell namespace, command script or network probing.
                return None;
            }
            if ignored(&target.file_stem()?.to_str()?.to_lowercase()) {
                return None;
            }
            if plain(target, false) {
                let identity = file_identity(target).ok()?;
                id = profile(&identity, &link);
                program_id = Some(identity);
                if !link.working_dir.as_os_str().is_empty() && !plain(&link.working_dir, true) {
                    health = Health::Unavailable;
                }
            } else {
                health = Health::Missing;
            }
            program = link.program;
            arguments = link.arguments;
            working_dir = link.working_dir;
            elevated = link.elevated;
        } else {
            program = PathBuf::new();
            health = Health::Unsupported;
        }
        D::Link(path.to_owned())
    } else {
        D::Program(path.to_owned())
    };
    let keywords = match name.as_str() {
        "wechat" | "weixin" | "微信" => "wechat 微信 wx",
        "chrome" | "google chrome" => "谷歌浏览器 chrome",
        _ => "",
    };
    let recommended = trusted
        || path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|p| p.to_string_lossy().to_lowercase() == name);
    Some(Application {
        target: Target::new(id, title, G::Application, dest, keywords),
        program_id,
        program,
        arguments,
        working_dir,
        elevated,
        recommended,
        health,
        changed: false,
        sources: vec![Source {
            kind: Default::default(),
            root: root.into(),
            path: path.into(),
        }],
    })
}

/// A file picker grants access to one local executable only.
pub fn inspect_program(path: &Path) -> io::Result<Application> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    candidate(path, path, true).ok_or(io::ErrorKind::InvalidData.into())
}

pub fn verify(target: &Target) -> io::Result<()> {
    let Some(path) = target.destination.path() else {
        return Ok(());
    };
    if !path.is_absolute() || !path.exists() {
        return Err(io::ErrorKind::NotFound.into());
    }
    if target.id.starts_with("app:")
        && !candidate(path.parent().unwrap_or(path), path, false).is_some_and(|c| {
            c.health == Health::Available
                && c.target.id == target.id
                && c.target.destination == target.destination
        })
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

#[derive(Default)]
struct Snapshot {
    items: Vec<Application>,
    errors: usize,
}

fn enumerate(root: &Path, depth: usize, trusted: bool, ticket: &Ticket) -> Option<Snapshot> {
    let mut result = Snapshot::default();
    let mut dirs = vec![(root.to_owned(), depth)];
    while let Some((dir, remaining)) = dirs.pop() {
        if !ticket.current() {
            return None;
        }
        if !plain(&dir, true) {
            result.errors += 1;
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            result.errors += 1;
            continue;
        };
        for entry in entries {
            if !ticket.current() {
                return None;
            }
            let Ok(entry) = entry else {
                result.errors += 1;
                continue;
            };
            let Ok(meta) = entry.metadata() else {
                result.errors += 1;
                continue;
            };
            if meta.file_attributes() & 0x400 != 0 {
                continue;
            }
            if meta.is_dir() {
                if remaining > 0
                    && !["node_modules", "target", ".git", "__pycache__"]
                        .contains(&entry.file_name().to_string_lossy().to_lowercase().as_str())
                {
                    dirs.push((entry.path(), remaining - 1));
                }
            } else if let Some(item) = candidate(root, &entry.path(), trusted) {
                result.items.push(item);
            }
        }
    }
    result
        .items
        .sort_by(|a, b| a.sources[0].path.cmp(&b.sources[0].path));
    Some(result)
}

fn combine(parts: &BTreeMap<PathBuf, Snapshot>) -> Batch {
    let mut result = Batch::default();
    let mut by_id = HashMap::<String, usize>::new();
    for (root, part) in parts {
        if part.errors > 0 {
            result.failed += part.errors;
            result.unavailable.insert(root.clone());
        }
        for app in &part.items {
            if let Some(&idx) = by_id.get(&app.target.id) {
                let item = &mut result.apps[idx];
                if !item.sources.contains(&app.sources[0]) {
                    item.sources.push(app.sources[0].clone());
                }
                item.recommended |= app.recommended;
                if (item.health != Health::Available && app.health == Health::Available)
                    || (matches!(item.target.destination, D::Link(_))
                        && matches!(app.target.destination, D::Program(_)))
                {
                    item.target = app.target.clone();
                    item.health = app.health;
                    item.program = app.program.clone();
                }
                if item.target.title != app.target.title {
                    item.target.keywords.push(' ');
                    item.target.keywords.push_str(&app.target.title);
                }
            } else {
                by_id.insert(app.target.id.clone(), result.apps.len());
                result.apps.push(app.clone());
            }
        }
    }
    result.apps.sort_by(|a, b| {
        a.target
            .title
            .cmp(&b.target.title)
            .then(a.target.id.cmp(&b.target.id))
    });
    result
}

struct Watch {
    depth: usize,
    trusted: bool,
    signal: Option<ChangeSignal>,
    manual: Option<String>,
}

/// Subscribe before enumeration. Only invalidated roots are replaced, and an
/// interrupted scan cannot publish a partial directory as an uninstall event.
pub fn monitor(p: &Preferences, ticket: &Ticket, mut emit: impl FnMut(Batch) -> bool) {
    let mut watches = BTreeMap::<PathBuf, Watch>::new();
    for (root, depth) in roots(p) {
        let trusted = !p.folders.contains(&root);
        let manual = p
            .manual_apps
            .iter()
            .find(|(_, path)| *path == &root)
            .map(|(id, _)| id.clone());
        let watch = watches.entry(root.clone()).or_insert_with(|| Watch {
            depth,
            trusted,
            signal: (manual.is_none() && plain(&root, true))
                .then(|| ChangeSignal::watch(&root).ok())
                .flatten(),
            manual,
        });
        watch.depth = watch.depth.max(depth);
    }
    let mut parts = BTreeMap::new();
    let mut dirty: HashSet<_> = watches.keys().cloned().collect();
    let mut retry = 0;
    loop {
        for root in dirty.drain() {
            let watch = &watches[&root];
            if let Some(id) = &watch.manual {
                let mut snapshot = Snapshot::default();
                if let Ok(app) = inspect_program(&root)
                    && app.target.id == *id
                {
                    snapshot.items.push(app);
                }
                parts.insert(root, snapshot);
                continue;
            }
            let Some(data) = enumerate(&root, watch.depth, watch.trusted, ticket) else {
                return;
            };
            parts.insert(root, data);
        }
        if !ticket.current() || !emit(combine(&parts)) || watches.is_empty() {
            return;
        }
        while dirty.is_empty() && ticket.current() {
            std::thread::sleep(Duration::from_millis(250));
            retry = (retry + 1) % 120;
            for (root, watch) in &mut watches {
                if let Some(signal) = &mut watch.signal {
                    match signal.changed(Duration::ZERO) {
                        Ok(true) => {
                            dirty.insert(root.clone());
                        }
                        Ok(false) => (),
                        Err(_) => {
                            watch.signal = None;
                            dirty.insert(root.clone());
                        }
                    }
                }
                if watch.signal.is_none() && retry == 0 {
                    if watch.manual.is_none() && plain(root, true) {
                        watch.signal = ChangeSignal::watch(root).ok();
                    }
                    dirty.insert(root.clone());
                }
            }
        }
        if !ticket.current() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profiles_are_not_merged_on_name_alone() {
        let mut link = LinkInfo {
            program: "example.exe".into(),
            arguments: String::new(),
            working_dir: PathBuf::new(),
            show: 1,
            elevated: false,
        };
        assert_eq!(profile("app:123", &link), "app:123");
        link.arguments = "--one".into();
        let one = profile("app:123", &link);
        assert!(!one.contains("--one"));
        link.arguments = "--two".into();
        let two = profile("app:123", &link);
        assert_ne!(one, two);
        link.working_dir = "folder".into();
        let three = profile("app:123", &link);
        assert_ne!(two, three);
        link.elevated = true;
        assert_ne!(three, profile("app:123", &link));
    }

    #[test]
    fn individual_relocation_does_not_scan_siblings_or_follow_replacements() -> io::Result<()> {
        let dir = env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        fs::create_dir(&dir)?;
        let a = dir.join("例子.exe");
        let b = dir.join("另一个.exe");
        fs::write(&a, b"one")?;
        fs::write(&b, b"two")?;
        let app = inspect_program(&a)?;
        let prefs = Preferences {
            shortcuts: false,
            manual_apps: BTreeMap::from([(app.target.id, a.clone())]),
            ..Default::default()
        };
        let generation = flowgo_core::Generation::default();
        let count = || {
            let mut result = None;
            monitor(&prefs, &generation.begin(), |b| {
                result = Some(b.apps.len());
                false
            });
            result
        };
        assert_eq!(count(), Some(1));
        fs::remove_file(&a)?;
        fs::rename(&b, &a)?;
        assert_eq!(count(), Some(0));
        fs::remove_file(a)?;
        fs::remove_dir(dir)
    }

    #[test]
    fn watching_coalesces_same_file_and_reconciles_removed_paths() -> io::Result<()> {
        let dir = env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        fs::create_dir(&dir)?;
        let a = dir.join("test.exe");
        let b = dir.join("also.exe");
        fs::write(&a, b"fixture")?;
        fs::hard_link(&a, &b)?;
        let prefs = Preferences {
            folders: vec![dir.clone()],
            shortcuts: false,
            ..Default::default()
        };
        let generation = flowgo_core::Generation::default();
        let ticket = generation.begin();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker =
            std::thread::spawn(move || monitor(&prefs, &ticket, |batch| tx.send(batch).is_ok()));
        let first = rx.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(first.apps.len(), 1);
        assert_eq!(first.apps[0].sources.len(), 2);
        fs::remove_file(a)?;
        let second = rx.recv_timeout(Duration::from_secs(4)).unwrap();
        assert_eq!(second.apps[0].sources.len(), 1);
        assert_eq!(second.apps[0].target.id, first.apps[0].target.id);
        assert!(verify(&second.apps[0].target).is_ok());
        generation.cancel();
        worker.join().unwrap();
        fs::remove_file(b)?;
        fs::remove_dir(dir)
    }
}

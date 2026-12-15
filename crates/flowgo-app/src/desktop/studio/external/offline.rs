//! A saved name list is not a grant. Opening it uses only the local profile.
use super::*;
use sha2::{Digest, Sha256};
use std::{fs, sync::Mutex};

const MAX: u64 = 32 << 20;
const HEADER: usize = 65536;
static COMMIT: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    root: PathBuf,
    id: String,
    at: i64,
    skipped: usize,
    digest: [u8; 32],
}

fn key(root: &Path) -> String {
    let hash = Sha256::digest(root.to_string_lossy().replace('/', "\\").as_bytes());
    format!("share-v1-{hash:x}.cache")
}

fn read_header(file: &mut impl Read, name: &str) -> R<Header> {
    let mut n = [0; 4];
    file.read_exact(&mut n).map_err(ioerr)?;
    let len = u32::from_le_bytes(n) as usize;
    if len > HEADER {
        return Err(bad());
    }
    let mut buf = vec![0; len];
    file.read_exact(&mut buf).map_err(ioerr)?;
    let plain = windows::unprotect_local(&buf, name.as_bytes()).map_err(ioerr)?;
    let header: Header = serde_json::from_slice(&plain).map_err(|_| bad())?;
    if key(&header.root) != name || !header.id.starts_with("external:dir:") {
        return Err(bad());
    }
    Ok(header)
}

pub(super) fn list(profile: &Path) -> R<(Vec<PathBuf>, usize)> {
    let id = windows::directory_identity(profile).map_err(ioerr)?;
    let mut out = Vec::new();
    let mut skipped = 0;
    for item in fs::read_dir(profile).map_err(ioerr)? {
        let item = item.map_err(ioerr)?;
        let name = item.file_name();
        let Some(name) = name
            .to_str()
            .filter(|n| flowgo_core::index::share_cache_name(n))
        else {
            continue;
        };
        match windows::ScopedFile::open(profile, &id, &item.path())
            .map_err(ioerr)
            .and_then(|mut f| read_header(&mut f, name))
        {
            Ok(header) => out.push(header.root),
            Err(_) => skipped += 1,
        }
    }
    out.sort();
    Ok((out, skipped))
}

pub(super) fn save(profile: &Path, root: &Path, data: &Snapshot, ticket: &Ticket) -> R<Answer> {
    let name = key(root);
    let mut raw = vec![b'['];
    for (dir, folder) in &data.dirs {
        if !ticket.current() {
            return Err(bad());
        }
        let relative = dir.strip_prefix(root).map_err(|_| bad())?;
        for (n, _, is_dir) in &folder.names {
            if raw.len() > 1 {
                raw.push(b',')
            }
            serde_json::to_writer(&mut raw, &(relative.join(n), *is_dir)).map_err(|_| bad())?;
            if raw.len() as u64 > MAX {
                return Err(bad());
            }
        }
    }
    raw.push(b']');
    let body = windows::protect_local(&raw, name.as_bytes()).map_err(ioerr)?;
    let header = Header {
        root: root.into(),
        id: data.id.clone(),
        at: data.at.timestamp(),
        skipped: data.skipped,
        digest: Sha256::digest(&body).into(),
    };
    let meta = windows::protect_local(
        &serde_json::to_vec(&header).map_err(|_| bad())?,
        name.as_bytes(),
    )
    .map_err(ioerr)?;
    if meta.len() > HEADER || body.len() as u64 > MAX || !ticket.current() {
        return Err(bad());
    }
    let _guard = COMMIT.lock().map_err(|_| bad())?;
    let id = windows::directory_identity(profile).map_err(ioerr)?;
    let _pin = windows::PinnedDirectory::open(profile, &id).map_err(ioerr)?;
    let path = profile.join(&name);
    if path.try_exists().map_err(ioerr)? {
        let mut file = windows::ScopedFile::open(profile, &id, &path).map_err(ioerr)?;
        if read_header(&mut file, &name)?.id != data.id {
            return Err(l(
                "目录身份已变化，请先删除旧快照。",
                "Folder identity changed. Remove the old copy first.",
            )
            .into());
        }
    }
    flowgo_storage::atomic_write_with(
        &path,
        |f| {
            f.write_all(&(meta.len() as u32).to_le_bytes())?;
            f.write_all(&meta)?;
            f.write_all(&body)
        },
        || ticket.current(),
    )
    .map_err(ioerr)?;
    Ok(Answer::ShareSaved)
}

pub(super) fn open(
    profile: &Path,
    root: &Path,
    scope: &IndexSettings,
    ticket: &Ticket,
) -> R<Answer> {
    let private = flowgo_core::portable::data_boundary(profile);
    validate_root(root, scope, private)?;
    let name = key(root);
    let id = windows::directory_identity(profile).map_err(ioerr)?;
    let mut file = windows::ScopedFile::open(profile, &id, &profile.join(&name)).map_err(ioerr)?;
    let header = read_header(&mut file, &name)?;
    let mut bytes = Vec::new();
    file.take(MAX + 1).read_to_end(&mut bytes).map_err(ioerr)?;
    if bytes.len() as u64 > MAX
        || <[u8; 32]>::from(Sha256::digest(&bytes)) != header.digest
        || !ticket.current()
    {
        return Err(bad());
    }
    let raw = windows::unprotect_local(&bytes, name.as_bytes()).map_err(ioerr)?;
    let rows: Vec<(PathBuf, bool)> = serde_json::from_slice(&raw).map_err(|_| bad())?;
    if rows.len() > 100000 {
        return Err(bad());
    }
    let mut snapshot = Snapshot {
        id: header.id,
        at: chrono::DateTime::from_timestamp(header.at, 0)
            .ok_or_else(bad)?
            .with_timezone(&chrono::Local),
        dirs: BTreeMap::new(),
        scanned: 0,
        reused: 0,
        skipped: header.skipped,
    };
    let mut dirs = BTreeMap::new();
    for (p, is_dir) in rows {
        if !ticket.current() || p.components().count()>13 ||
            !p.components().all(|c|matches!(c,Component::Normal(v) if v.to_str().is_some_and(|s| !s.contains([':', '\0']) && !s.ends_with([' ','.'])))) {return Err(bad())}
        let absolute = root.join(p);
        if sensitive(&absolute) || scope.excludes(&absolute) || covered(&absolute, private) {
            return Err(bad());
        }
        let dir = absolute.parent().ok_or_else(bad)?.to_owned();
        let n = absolute
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(bad)?;
        let folder = dirs.entry(dir).or_insert_with(|| Folder {
            version: None,
            names: vec![],
        });
        folder.names.push((n.into(), n.to_lowercase(), is_dir));
        snapshot.scanned += 1;
    }
    snapshot.dirs = dirs
        .into_iter()
        .map(|(dir, f)| (dir, Arc::new(f)))
        .collect();
    Ok(Answer::ShareOffline(root.to_owned(), snapshot))
}

pub(super) fn remove(profile: &Path, root: &Path) -> R<()> {
    let _guard = COMMIT.lock().map_err(|_| bad())?;
    let path = profile.join(key(root));
    let id = windows::directory_identity(profile).map_err(ioerr)?;
    let _pin = windows::PinnedDirectory::open(profile, &id).map_err(ioerr)?;
    if !path.try_exists().map_err(ioerr)? {
        return Ok(());
    }
    drop(windows::ScopedFile::open(profile, &id, &path).map_err(ioerr)?);
    fs::remove_file(path).map_err(ioerr)
}

#[test]
fn offline_copy_survives_disconnect_but_never_authorizes_a_replacement() -> R<()> {
    let base = std::env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
    let profile = base.join("profile");
    let source = base.join("share");
    let detached = base.join("detached");
    fs::create_dir_all(&profile).map_err(ioerr)?;
    fs::create_dir(&source).map_err(ioerr)?;
    fs::write(source.join("报价-unique.txt"), b"body").map_err(ioerr)?;
    let generation = Generation::default();
    let t = generation.begin();
    let mut scope = IndexSettings::default();
    let Answer::External(snapshot) = scan(&source, &scope, &profile, None, true, &t)? else {
        panic!()
    };
    save(&profile, &source, &snapshot, &t)?;
    let path = profile.join(key(&source));
    let mut raw = fs::read(&path).map_err(ioerr)?;
    assert!(!raw.windows(10).any(|s| s == b"unique.txt"));
    fs::rename(&source, &detached).map_err(ioerr)?;
    let broken = profile.join(key(&detached));
    fs::write(&broken, b"broken").map_err(ioerr)?;
    assert_eq!(list(&profile)?, (vec![source.clone()], 1));
    fs::remove_file(broken).map_err(ioerr)?;
    let Answer::ShareOffline(_, decoded) = open(&profile, &source, &scope, &t)? else {
        panic!()
    };
    assert_eq!(decoded.scanned, 1);
    let mut share = Share::default();
    share.load_offline(source.clone(), decoded, "报价");
    assert!(share.offline && share.listener.is_none() && share.due.is_none());
    assert!(share.result.contains("报价-unique.txt"));
    fs::create_dir(&source).map_err(ioerr)?;
    assert!(scan(&source, &scope, &profile, share.data.as_deref(), true, &t).is_err());
    scope.excluded.push(source.join("报价-unique.txt"));
    assert!(open(&profile, &source, &scope, &t).is_err());
    scope.excluded.clear();
    *raw.last_mut().unwrap() ^= 1;
    fs::write(path, raw).map_err(ioerr)?;
    assert!(open(&profile, &source, &scope, &t).is_err());
    generation.cancel();
    assert!(save(&profile, &source, &snapshot, &t).is_err());
    remove(&profile, &source)?;
    assert!(list(&profile)?.0.is_empty());
    fs::remove_file(detached.join("报价-unique.txt")).map_err(ioerr)?;
    for dir in [detached, source, profile, base] {
        fs::remove_dir(dir).map_err(ioerr)?;
    }
    Ok(())
}

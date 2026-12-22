use super::*;
use flowgo_core::applications::{
    AppMetadata, Application, Health, Source, SourceKey, SourceReport,
};
use flowgo_platform::windows::{
    ChangeSignal, LinkInfo, directory_identity, fixed_path, read_link, version_info,
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    io::Read,
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct MetaEntry {
    size: u64,
    modified_ns: u128,
    product: String,
    company: String,
    version: String,
}

#[derive(Default)]
struct VersionCache {
    entries: HashMap<PathBuf, MetaEntry>,
    dirty: bool,
}

fn modified_nanos(meta: &fs::Metadata) -> Option<u128> {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
}

fn load_version_cache(path: &Path) -> VersionCache {
    const LIMIT: u64 = 2 * 1024 * 1024;
    let Ok(file) = fs::File::open(path) else {
        return VersionCache::default();
    };
    let mut bytes = Vec::new();
    if file.take(LIMIT + 1).read_to_end(&mut bytes).is_err() || bytes.len() as u64 > LIMIT {
        return VersionCache::default();
    }
    let Ok(entries) = serde_json::from_slice::<HashMap<PathBuf, MetaEntry>>(&bytes) else {
        return VersionCache::default();
    };
    VersionCache {
        entries,
        dirty: false,
    }
}

fn save_version_cache(path: &Path, cache: &mut VersionCache) {
    if !cache.dirty {
        return;
    }
    if cache.entries.len() > 4096 {
        cache.entries.clear();
        cache.dirty = false;
        return;
    }
    let Ok(bytes) = serde_json::to_vec(&cache.entries) else {
        return;
    };
    let tmp = path.with_extension("tmp");
    if fs::write(&tmp, &bytes).is_ok() && fs::rename(&tmp, path).is_ok() {
        cache.dirty = false;
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

type CandidateCache = HashMap<PathBuf, (u64, Option<SystemTime>, Option<Application>)>;

fn candidate_cached(
    path: &Path,
    cache: &mut CandidateCache,
    versions: Option<&mut VersionCache>,
) -> Option<Application> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        let key = (meta.len(), meta.modified().ok());
        if let Some((size, modified, cached)) = cache.get(path)
            && *size == key.0
            && *modified == key.1
            // An updater may replace the executable without touching the .lnk.
            && cached.as_ref().is_none_or(|app| {
                !matches!(app.target.destination, D::Link(_))
                    || (app.health == Health::Available
                        && app.program.parent().is_some_and(|dir| directory_identity(dir).is_ok())
                        && plain(&app.program, false)
                        && file_identity(&app.program).ok().as_ref() == app.program_id.as_ref())
            })
        {
            return cached.clone();
        }
        let built = candidate_with_meta(path, false, true, versions);
        if cache.len() >= 4096 {
            cache.clear();
        }
        cache.insert(path.to_path_buf(), (key.0, key.1, built.clone()));
        return built;
    }
    candidate_with_meta(path, false, true, versions)
}

fn batch_unchanged(prev: &Batch, next: &Batch) -> bool {
    prev.failed == next.failed
        && prev.unavailable == next.unavailable
        && prev.scopes == next.scopes
        && prev.reports.len() == next.reports.len()
        && prev.reports.iter().zip(&next.reports).all(|(a, b)| {
            a.kind == b.kind
                && a.root == b.root
                && a.entries == b.entries
                && a.errors == b.errors
                && a.limited == b.limited
                && a.first_error == b.first_error
        })
        && prev.apps.len() == next.apps.len()
        && prev.apps.iter().zip(&next.apps).all(|(a, b)| {
            a.target == b.target
                && a.program_id == b.program_id
                && a.program == b.program
                && a.health == b.health
                && a.recommended == b.recommended
                && a.sources == b.sources
        })
}

/// Called only for a hit revalidated by the file-index owner. Never walk its
/// parent or resolve a shortcut into a different authorization scope.
pub fn indexed_program(root: &Path, path: &Path) -> Option<Application> {
    let relative = path.strip_prefix(root).ok()?;
    if !relative.extension()?.eq_ignore_ascii_case("exe")
        || relative
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return None;
    }
    let mut app = candidate(path, false, true)?;
    let scope = Scope {
        root: root.to_path_buf(),
        kind: K::Indexed,
        rule: Default::default(),
    };
    classify(&mut app, &scope);
    Some(app)
}
#[derive(Default)]
pub struct Batch {
    pub requested: Option<SourceKey>,
    pub scopes: Vec<Scope>,
    pub reports: Vec<SourceReport>,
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
    fixed_path(path)
}

fn plain(path: &Path, dir: bool) -> bool {
    local(path)
        && fs::symlink_metadata(path)
            .is_ok_and(|m| m.is_dir() == dir && m.file_attributes() & 0x400 == 0)
}

fn missing_program(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
}

/// The program lives outside the watched tree, so its removal, replacement or
/// return raises no change signal for this scope.
fn stale_target(app: &Application) -> bool {
    let link = matches!(app.target.destination, D::Link(_));
    if !link && !matches!(app.sources[0].kind, K::Registered | K::Running) {
        return false;
    }
    match app.health {
        Health::Available => match file_identity(&app.program) {
            // Updaters swap in a new file at the same path.
            Ok(id) => app.program_id.as_ref() != Some(&id),
            // A temporarily unreadable file is not evidence of a change.
            Err(_) => missing_program(&app.program),
        },
        // A scan may have run while an updater was between removing and replacing.
        Health::Missing => {
            link && plain(&app.program, false)
                && app
                    .program
                    .parent()
                    .is_some_and(|dir| directory_identity(dir).is_ok())
        }
        _ => false,
    }
}

fn plain_shortcut_arguments(arguments: &str) -> bool {
    let trimmed = arguments.trim();
    if trimmed.is_empty() {
        return true;
    }
    let Some((flag, value)) = trimmed.split_once('=') else {
        return false;
    };
    (flag.eq_ignore_ascii_case("--scene")
        || flag.eq_ignore_ascii_case("--source-shortcut-location"))
        && !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn plain_shortcut(link: &LinkInfo) -> bool {
    !link.elevated
        && link.show == 1
        && plain_shortcut_arguments(&link.arguments)
        && (link.working_dir.as_os_str().is_empty()
            || link.program.parent() == Some(link.working_dir.as_path()))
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

pub(super) fn candidate(path: &Path, manual: bool, metadata: bool) -> Option<Application> {
    candidate_with_meta(path, manual, metadata, None)
}

fn candidate_with_meta(
    path: &Path,
    manual: bool,
    metadata: bool,
    versions: Option<&mut VersionCache>,
) -> Option<Application> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let title = path.file_stem()?.to_str()?;
    let name = title.to_lowercase();
    if !matches!(ext.as_str(), "exe" | "lnk") || (!manual && ignored(&name)) || !plain(path, false)
    {
        return None;
    }
    let mut id = file_identity(path).ok()?;
    let mut shortcut_program = None;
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
            if plain(target, false)
                && target
                    .parent()
                    .is_some_and(|d| directory_identity(d).is_ok())
            {
                let identity = file_identity(target).ok()?;
                id = profile(&identity, &link);
                if plain_shortcut(&link) {
                    shortcut_program = Some(target.clone());
                }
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
    let info = if metadata && health == Health::Available {
        if let Some(versions) = versions
            && let Ok(meta) = fs::symlink_metadata(&program)
            && let Some(modified_ns) = modified_nanos(&meta)
        {
            let size = meta.len();
            if let Some(cached) = versions
                .entries
                .get(&program)
                .filter(|c| c.size == size && c.modified_ns == modified_ns)
            {
                flowgo_platform::windows::VersionInfo {
                    product: cached.product.clone(),
                    company: cached.company.clone(),
                    version: cached.version.clone(),
                }
            } else {
                let fresh = version_info(&program);
                if versions.entries.len() < 4096 {
                    versions.entries.insert(
                        program.clone(),
                        MetaEntry {
                            size,
                            modified_ns,
                            product: fresh.product.clone(),
                            company: fresh.company.clone(),
                            version: fresh.version.clone(),
                        },
                    );
                    versions.dirty = true;
                }
                fresh
            }
        } else {
            version_info(&program)
        }
    } else {
        Default::default()
    };
    let keywords = format!("{keywords} {} {}", info.product, info.company);
    let mut target = Target::new(id, title, G::Application, dest, keywords);
    target.shortcut_program = shortcut_program;
    Some(Application {
        metadata: AppMetadata {
            product: info.product,
            company: info.company,
            version: info.version,
            reason: "已手动指定并核对文件身份",
            first_seen: flowgo_core::now(),
        },
        target,
        program_id,
        program,
        arguments,
        working_dir,
        elevated,
        recommended: manual,
        health,
        changed: false,
        sources: vec![Source {
            kind: if manual { K::Manual } else { K::Legacy },
            root: path.into(),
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
    directory_identity(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    candidate(path, true, true).ok_or(io::ErrorKind::InvalidData.into())
}

fn package_key(id: &str) -> String {
    format!("appx:{:x}", Sha256::digest(id.as_bytes()))
}

fn packaged(id: String, title: String) -> Application {
    let key = package_key(&id);
    Application {
        target: Target::new(
            &key,
            title,
            G::Application,
            D::Packaged(id.clone()),
            "打包应用 Microsoft Store",
        ),
        program_id: Some(key),
        program: PathBuf::new(),
        arguments: String::new(),
        working_dir: PathBuf::new(),
        elevated: false,
        sources: vec![Source {
            kind: K::Packaged,
            root: K::Packaged.label().into(),
            path: id.into(),
        }],
        health: Health::Available,
        recommended: true,
        changed: false,
        metadata: AppMetadata {
            reason: "来自 Windows 应用目录，使用系统应用标识",
            first_seen: flowgo_core::now(),
            ..Default::default()
        },
    }
}

pub fn verify(target: &Target) -> io::Result<()> {
    if let D::Packaged(id) = &target.destination {
        if target.id != package_key(id) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        return flowgo_platform::windows::verify_package(id);
    }
    let Some(path) = target.destination.path() else {
        return Ok(());
    };
    if target.id.starts_with("app:") {
        directory_identity(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    }
    if !path.is_absolute() || !path.exists() {
        return Err(io::ErrorKind::NotFound.into());
    }
    if target.id.starts_with("app:")
        && !candidate(path, true, false).is_some_and(|c| {
            c.health == Health::Available
                && c.target.id == target.id
                && c.target.destination == target.destination
        })
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

fn normalized(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn classify(app: &mut Application, scope: &Scope) {
    let src = &mut app.sources[0];
    src.root = scope.root.clone();
    src.kind = scope.kind;
    let stem = app
        .program
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let name = normalized(&stem);
    let folder = app
        .program
        .parent()
        .and_then(Path::file_name)
        .map(|s| normalized(&s.to_string_lossy()));
    let product = normalized(&app.metadata.product);
    let (recommended, reason) = if scope.kind == K::Manual {
        (true, "已手动指定并核对文件身份")
    } else if let Some(reason) = src.artifact_reason().filter(|_| scope.rule.smart) {
        (false, reason)
    } else if scope.rule.smart && src.likely_helper(&app.program) {
        (false, "可能是辅助程序、更新工具或构建产物")
    } else if scope.kind == K::Running {
        (true, "来自当前桌面上有可见窗口的程序")
    } else if scope.kind == K::Registered {
        (true, "与本机 App Paths 中登记的程序名称和路径一致")
    } else if matches!(scope.kind, K::Shortcuts | K::Pinned) {
        (true, "来自开始菜单、桌面或任务栏固定项")
    } else if scope.kind == K::Path {
        (true, "位于本机 PATH 目录顶层")
    } else if !scope.rule.smart {
        (true, "符合指定目录规则，已关闭智能识别")
    } else if !name.is_empty() && name == product {
        (true, "产品名与程序文件名一致")
    } else if !name.is_empty() && folder.as_ref() == Some(&name) {
        (true, "所在目录名与程序文件名一致")
    } else {
        (false, "未找到与程序名匹配的产品或目录")
    };
    if scope.kind == K::Path {
        app.target.path_command = true;
        app.target.glyph = G::Terminal;
        app.target.keywords.push_str(" 命令 PATH");
    }
    app.recommended = recommended;
    app.metadata.reason = reason;
}

#[derive(Default)]
struct Snapshot {
    skip_missing_path: bool,
    first_error: Option<io::ErrorKind>,
    elapsed: Duration,
    items: Vec<Application>,
    errors: usize,
    limited: bool,
    refreshed: u64,
}

impl Snapshot {
    fn record_error(&mut self, error: io::ErrorKind) {
        self.errors += 1;
        self.first_error.get_or_insert(error);
    }
}

struct Watch {
    scope: Scope,
    signal: Option<ChangeSignal>,
    snapshot: Snapshot,
}

impl Watch {
    fn subscribe(&mut self) {
        let root = &self.scope.root;
        if self.scope.rule.track
            && !matches!(
                self.scope.kind,
                K::Manual | K::Registered | K::Running | K::Packaged
            )
            && directory_identity(root).is_ok()
        {
            self.signal = ChangeSignal::watch_names_tree(root, self.scope.rule.depth > 0).ok();
        }
    }
}

// Parents sort before descendants. When two scopes overlap, enumerate a directory
// once and project each matching file into all scopes that actually grant it.
fn refresh(
    watches: &mut [Watch],
    dirty: &mut HashSet<usize>,
    p: &Preferences,
    ticket: &Ticket,
    cache: &mut CandidateCache,
    mut versions: Option<&mut VersionCache>,
) -> Option<()> {
    let mut dirs = BTreeMap::<PathBuf, Vec<usize>>::new();
    let mut budgets = vec![0usize; watches.len()];
    let pending: Vec<_> = dirty.drain().collect();
    for &i in &pending {
        if !ticket.current() {
            return None;
        }
        let start = Instant::now();
        let watch = &mut watches[i];
        watch.snapshot = Snapshot::default();
        let root = &watch.scope.root;
        if watch.scope.kind == K::Packaged {
            match flowgo_platform::windows::packaged_apps(|| ticket.current()) {
                Ok(entries) => watch
                    .snapshot
                    .items
                    .extend(entries.into_iter().map(|(id, name)| packaged(id, name))),
                Err(e) => watch.snapshot.record_error(e.kind()),
            }
        } else if matches!(watch.scope.kind, K::Registered | K::Running) {
            let registry = if watch.scope.kind == K::Registered {
                flowgo_platform::windows::registered_programs(|| ticket.current())
            } else {
                match flowgo_platform::windows::running_programs() {
                    Ok(programs) => flowgo_platform::windows::Registrations {
                        programs,
                        ..Default::default()
                    },
                    Err(_) => flowgo_platform::windows::Registrations {
                        errors: 1,
                        ..Default::default()
                    },
                }
            };
            watch.snapshot.errors = registry.errors;
            watch.snapshot.limited = registry.limited;
            for path in registry.programs {
                if !ticket.current() {
                    return None;
                }
                // Stale App Paths entries can outlive the uninstaller.
                if local(&path) && missing_program(&path) {
                    continue;
                }
                if !path.parent().is_some_and(|d| directory_identity(d).is_ok())
                    || !plain(&path, false)
                {
                    watch.snapshot.errors += 1;
                    continue;
                }
                if let Some(mut app) = candidate_cached(&path, cache, versions.as_deref_mut()) {
                    classify(&mut app, &watch.scope);
                    watch.snapshot.items.push(app);
                }
            }
        } else if watch.scope.kind == K::Manual {
            if let Ok(app) = inspect_program(root)
                && p.manual_apps.get(&app.target.id) == Some(root)
            {
                watch.snapshot.items.push(app);
            }
        } else {
            match directory_identity(root) {
                Ok(_) => dirs.entry(root.clone()).or_default().push(i),
                Err(e) if watch.scope.kind == K::Path && e.kind() == io::ErrorKind::NotFound => {
                    // Keep watching the configured scope so a later refresh can discover it.
                    watch.snapshot.skip_missing_path = true;
                }
                Err(e) => watch.snapshot.record_error(e.kind()),
            }
        }
        watch.snapshot.elapsed = start.elapsed();
    }
    while let Some((dir, mut owners)) = dirs.pop_first() {
        if !ticket.current() {
            return None;
        }
        owners.retain(|&i| !watches[i].snapshot.limited);
        if owners.is_empty() {
            continue;
        }
        let start = Instant::now();
        let entries = match directory_identity(&dir).and_then(|_| fs::read_dir(&dir)) {
            Ok(entries) => entries,
            Err(e) => {
                let elapsed = start.elapsed();
                for &i in &owners {
                    let watch = &mut watches[i];
                    watch.snapshot.elapsed += elapsed;
                    if watch.scope.kind == K::Path && e.kind() == io::ErrorKind::NotFound {
                        watch.snapshot.skip_missing_path = true;
                    } else {
                        watch.snapshot.record_error(e.kind());
                    }
                }
                continue;
            }
        };
        let participants = owners.clone();
        for entry in entries {
            if !ticket.current() {
                return None;
            }
            owners.retain(|&i| {
                budgets[i] += 1;
                if budgets[i] > 30_000 {
                    watches[i].snapshot.limited = true;
                    return false;
                }
                true
            });
            if owners.is_empty() {
                break;
            }
            let (entry, meta) = match entry.and_then(|e| e.metadata().map(|m| (e, m))) {
                Ok(pair) => pair,
                Err(e) => {
                    for &i in &owners {
                        watches[i].snapshot.record_error(e.kind());
                    }
                    continue;
                }
            };
            if meta.file_attributes() & 0x400 != 0 {
                continue;
            }
            let path = entry.path();
            if meta.is_dir() {
                if matches!(
                    entry.file_name().to_string_lossy().to_lowercase().as_str(),
                    "node_modules" | "target" | ".git" | "__pycache__" | "windowsapps"
                ) {
                    continue;
                }
                for &i in &owners {
                    let scope = &watches[i].scope;
                    if path
                        .strip_prefix(&scope.root)
                        .is_ok_and(|rel| scope.rule.allows_dir(rel))
                    {
                        dirs.entry(path.clone()).or_default().push(i);
                    }
                }
            } else {
                let mut found = None;
                for &i in &owners {
                    let watch = &mut watches[i];
                    let scope = &watch.scope;
                    if !path
                        .strip_prefix(&scope.root)
                        .is_ok_and(|rel| scope.rule.allows_file(rel))
                    {
                        continue;
                    }
                    let Some(mut app) = found
                        .get_or_insert_with(|| {
                            candidate_cached(&path, cache, versions.as_deref_mut())
                        })
                        .clone()
                    else {
                        break;
                    };
                    classify(&mut app, scope);
                    watch.snapshot.items.push(app);
                }
            }
        }
        let elapsed = start.elapsed();
        for i in participants {
            watches[i].snapshot.elapsed += elapsed;
        }
    }
    for i in pending {
        let start = Instant::now();
        let snapshot = &mut watches[i].snapshot;
        snapshot
            .items
            .sort_by(|a, b| a.sources[0].path.cmp(&b.sources[0].path));
        snapshot.elapsed += start.elapsed();
        snapshot.refreshed = flowgo_core::now();
    }
    Some(())
}

fn combine(watches: &[Watch], p: &Preferences) -> Batch {
    let mut result = Batch::default();
    let mut by_id = HashMap::<String, usize>::new();
    for watch in watches {
        let scope = &watch.scope;
        let part = &watch.snapshot;
        result.scopes.push(scope.clone());
        if part.skip_missing_path {
            result.unavailable.insert(scope.root.clone());
            continue;
        }
        result.reports.push(SourceReport {
            first_error: part.first_error,
            kind: scope.kind,
            root: scope.root.clone(),
            entries: part.items.len(),
            errors: part.errors,
            elapsed: Some(part.elapsed),
            refreshed: part.refreshed,
            limited: part.limited,
        });
        if part.errors > 0 || part.limited {
            result.failed += part.errors + usize::from(part.limited);
            result.unavailable.insert(scope.root.clone());
        }
        for app in &part.items {
            if let Some(&idx) = by_id.get(&app.target.id) {
                let item = &mut result.apps[idx];
                if !item.sources.contains(&app.sources[0]) {
                    item.sources.push(app.sources[0].clone());
                }
                if app.recommended && !item.recommended || scope.kind == K::Manual {
                    item.metadata.reason = app.metadata.reason;
                }
                item.recommended |= app.recommended;
                item.target.path_command |= app.target.path_command;
                let auto = scope.kind != K::Running
                    && ((item.health != Health::Available && app.health == Health::Available)
                        || (app.health == Health::Available
                            && ((matches!(item.target.destination, D::Link(_))
                                && matches!(app.target.destination, D::Program(_)))
                                || (item.target.glyph == G::Terminal
                                    && app.target.glyph != G::Terminal
                                    && matches!(app.target.destination, D::Program(_))))));
                let choice = p.primary_sources.get(&app.target.id);
                let selected =
                    choice.is_some_and(|key| app.sources[0].preference_key().as_ref() == Some(key));
                if selected || (auto && choice.is_none()) {
                    if selected && app.target.title != item.target.title {
                        item.target.keywords.push(' ');
                        item.target.keywords.push_str(&item.target.title);
                        item.target.title.clone_from(&app.target.title);
                    }
                    item.target.destination = app.target.destination.clone();
                    item.target
                        .shortcut_program
                        .clone_from(&app.target.shortcut_program);
                    item.target.glyph = app.target.glyph;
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

/// Subscribe before enumeration. A cancelled sweep cannot publish an incomplete snapshot.
/// Change notifications carry no file names, so any write below a tracked
/// tree (a database or log under Program Files) looks like an app change.
/// Coalesce them: a scope waits in proportion to the cost of its last walk.
const REFRESH_MIN: Duration = Duration::from_secs(2);
const REFRESH_MAX: Duration = Duration::from_secs(60);
const REFRESH_FACTOR: u32 = 20;

fn refresh_gap(elapsed: Duration) -> Duration {
    elapsed
        .saturating_mul(REFRESH_FACTOR)
        .clamp(REFRESH_MIN, REFRESH_MAX)
}

fn scope_refresh_gap(kind: K, elapsed: Duration) -> Duration {
    let min_gap = match kind {
        K::ProgramFiles | K::UserPrograms | K::Path => Duration::from_secs(120),
        _ => REFRESH_MIN,
    };
    refresh_gap(elapsed).max(min_gap)
}

pub fn monitor(p: &Preferences, ticket: &Ticket, emit: impl FnMut(Batch) -> bool) {
    monitor_sources(p, ticket, None, emit);
}

/// Manual refresh uses the current generation's authorized roots and snapshots.
/// A request is a lookup key, never a grant to enumerate a new path.
pub fn monitor_sources(
    p: &Preferences,
    ticket: &Ticket,
    requests: Option<Receiver<SourceKey>>,
    emit: impl FnMut(Batch) -> bool,
) {
    monitor_sources_cached(p, ticket, requests, None, emit);
}

/// Same as `monitor_sources`, optionally reading/persisting executable version
/// metadata to avoid repeated `GetFileVersionInfoW` calls on cold start.
pub fn monitor_sources_cached(
    p: &Preferences,
    ticket: &Ticket,
    requests: Option<Receiver<SourceKey>>,
    meta_cache: Option<PathBuf>,
    mut emit: impl FnMut(Batch) -> bool,
) {
    let mut watches: Vec<_> = roots(p)
        .into_iter()
        .map(|scope| {
            let mut watch = Watch {
                scope,
                signal: None,
                snapshot: Snapshot::default(),
            };
            watch.subscribe();
            watch
        })
        .collect();
    let mut dirty: HashSet<usize> = (0..watches.len()).collect();
    // Scopes changed during their cool-down, refreshed once it expires.
    let mut waiting = HashSet::new();
    let mut next_allowed = vec![Instant::now(); watches.len()];
    let mut retry = 0;
    let mut intervals = 0;
    let mut requested = None;
    let mut cache = CandidateCache::new();
    let mut versions = meta_cache.as_deref().map(load_version_cache);
    let mut last_batch: Option<Batch> = None;
    let needs_watch = watches.iter().any(|w| w.scope.rule.track);
    let poll = Duration::from_secs(1);
    loop {
        let started = Instant::now();
        let refreshed: Vec<_> = dirty.iter().copied().collect();
        if refresh(
            &mut watches,
            &mut dirty,
            p,
            ticket,
            &mut cache,
            versions.as_mut(),
        )
        .is_none()
            || !ticket.current()
        {
            return;
        }
        if let (Some(path), Some(v)) = (meta_cache.as_deref(), versions.as_mut()) {
            save_version_cache(path, v);
        }
        let finished = Instant::now();
        let elapsed = finished - started;
        for i in refreshed {
            waiting.remove(&i);
            next_allowed[i] = finished + scope_refresh_gap(watches[i].scope.kind, elapsed);
        }
        let mut batch = combine(&watches, p);
        batch.requested = requested.take();
        if !ticket.current() {
            return;
        }
        let unchanged = batch.requested.is_none()
            && last_batch
                .as_ref()
                .is_some_and(|prev| batch_unchanged(prev, &batch));
        if !unchanged {
            let emit_ok = emit(batch);
            if !emit_ok {
                return;
            }
            last_batch = Some(combine(&watches, p));
        }
        if watches.is_empty() || (!needs_watch && requests.is_none()) {
            return;
        }
        while dirty.is_empty() && ticket.current() {
            if let Some(rx) = &requests {
                match rx.recv_timeout(poll) {
                    Ok(key) => {
                        if let Some(i) = watches
                            .iter()
                            .position(|w| w.scope.kind == key.0 && w.scope.root == key.1)
                        {
                            dirty.insert(i);
                            requested = Some(key);
                        }
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => (),
                }
            } else {
                std::thread::sleep(poll);
            }
            retry = (retry + 1) % 30;
            if retry == 0 {
                intervals = (intervals + 1) % 10;
            }
            for (i, watch) in watches.iter_mut().enumerate() {
                if !watch.scope.rule.track {
                    continue;
                }
                // Changing an executable outside the watched tree leaves its .lnk unchanged.
                if retry == 0 {
                    for app in watch.snapshot.items.iter().filter(|app| stale_target(app)) {
                        // A replacement can keep the size and timestamp used as the cache key.
                        if let Some(path) = app.target.destination.path() {
                            cache.remove(path);
                        }
                        waiting.insert(i);
                    }
                }
                if let Some(signal) = &mut watch.signal {
                    match signal.changed(Duration::ZERO) {
                        Ok(true) => {
                            waiting.insert(i);
                        }
                        Ok(false) => (),
                        Err(_) => {
                            watch.signal = None;
                            dirty.insert(i);
                        }
                    }
                }
                if watch.signal.is_none()
                    && retry == 0
                    && (!matches!(watch.scope.kind, K::Registered | K::Packaged | K::Running)
                        || intervals == 0)
                {
                    watch.subscribe();
                    dirty.insert(i);
                }
            }
            let now = Instant::now();
            waiting.retain(|&i| {
                let due = now >= next_allowed[i];
                if due {
                    dirty.insert(i);
                }
                !due
            });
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
    fn cached_link_cannot_keep_a_replaced_program_alive() -> io::Result<()> {
        let dir = env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        fs::create_dir(&dir)?;
        let exe = dir.join("Weixin.exe");
        let link = dir.join("微信.lnk");
        fs::write(&exe, b"old")?;
        fs::write(&link, b"unchanged")?;
        let mut app = inspect_program(&exe)?;
        app.target.destination = D::Link(link.clone());
        let meta = fs::metadata(&link)?;
        let mut cache = CandidateCache::from([(
            link.clone(),
            (meta.len(), meta.modified().ok(), Some(app.clone())),
        )]);
        assert_eq!(
            candidate_cached(&link, &mut cache, None).unwrap().target.id,
            app.target.id
        );
        assert!(!stale_target(&app));
        fs::rename(&exe, dir.join("old.exe"))?;
        assert!(stale_target(&app));
        let mut missing = app.clone();
        missing.health = Health::Missing;
        assert!(!stale_target(&missing));
        fs::write(&exe, b"new")?;
        assert!(stale_target(&app));
        assert!(stale_target(&missing));
        // Registered programs are watched by identity too; folder entries have their own signal.
        let mut direct = app.clone();
        direct.target.destination = D::Program(exe.clone());
        assert!(!stale_target(&direct));
        direct.sources[0].kind = K::Registered;
        assert!(stale_target(&direct));
        direct.program_id = file_identity(&exe).ok();
        assert!(!stale_target(&direct));
        let refreshed = candidate_cached(&link, &mut cache, None).unwrap();
        assert_ne!(refreshed.program_id, app.program_id);
        assert_eq!(refreshed.health, Health::Unsupported);
        fs::remove_dir_all(dir)
    }

    #[test]
    fn refresh_gap_scales_with_walk_cost() {
        assert_eq!(refresh_gap(Duration::ZERO), REFRESH_MIN);
        assert_eq!(refresh_gap(Duration::from_millis(50)), REFRESH_MIN);
        assert_eq!(
            refresh_gap(Duration::from_millis(500)),
            Duration::from_secs(10)
        );
        assert_eq!(refresh_gap(Duration::from_secs(30)), REFRESH_MAX);
        assert_eq!(refresh_gap(Duration::MAX), REFRESH_MAX);
    }
    #[test]
    fn missing_path_is_skipped_but_explicit_folder_failure_is_reported() {
        let root = env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        let mut watches = [K::Path, K::Folder].map(|kind| Watch {
            scope: Scope {
                kind,
                root: root.clone(),
                rule: FolderRule::default(),
            },
            signal: None,
            snapshot: Snapshot::default(),
        });
        let prefs = Preferences::default();
        let ticket = flowgo_core::Generation::default().begin();
        let mut cache = CandidateCache::new();
        refresh(
            &mut watches,
            &mut HashSet::from([0, 1]),
            &prefs,
            &ticket,
            &mut cache,
            None,
        )
        .unwrap();
        let batch = combine(&watches, &prefs);
        assert_eq!(batch.failed, 1);
        assert_eq!(batch.reports.len(), 1);
        assert_eq!(batch.reports[0].kind, K::Folder);
        assert_eq!(batch.reports[0].first_error, Some(io::ErrorKind::NotFound));
        fs::create_dir(&root).unwrap();
        refresh(
            &mut watches,
            &mut HashSet::from([0, 1]),
            &prefs,
            &ticket,
            &mut cache,
            None,
        )
        .unwrap();
        fs::remove_dir(&root).unwrap();
        let batch = combine(&watches, &prefs);
        assert_eq!(batch.failed, 0);
        assert_eq!(batch.reports.len(), 2);
    }

    #[test]
    fn smart_discovery_keeps_build_outputs_as_files_until_an_explicit_decision() -> io::Result<()> {
        use flowgo_core::{
            Discovery,
            applications::{AppState, Condition, DisplayRule, Visibility},
        };
        let root = env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        let output = root.join("bin").join("Release");
        fs::create_dir_all(&output)?;
        let exe = output.join("demo.exe");
        fs::write(&exe, b"fixture")?;
        let mut p = Preferences {
            discovery: Discovery::Smart,
            ..Default::default()
        };
        let app = indexed_program(&root, &exe).unwrap();
        let id = &app.target.id;
        assert_eq!(app.state(&p), AppState::FileOnly);
        assert_eq!(inspect_program(&exe)?.state(&p), AppState::Included);
        let mut other = app.clone();
        other.sources.push(Source {
            kind: K::Folder,
            root: output.clone(),
            path: exe.clone(),
        });
        assert_eq!(other.state(&p), AppState::Included);
        p.discovery = Discovery::Review;
        assert_eq!(app.state(&p), AppState::Review);
        p.discovery = Discovery::Smart;
        p.display_rules = vec![DisplayRule {
            name: "显示构建工具".into(),
            condition: Condition::Application(id.clone()),
            action: Visibility::Show,
            enabled: true,
            expires: Some(100),
        }]
        .try_into()
        .unwrap();
        assert_eq!(app.state_at(&p, 99), AppState::Included);
        assert_eq!(app.state_at(&p, 100), AppState::FileOnly);
        p.approved_apps.insert(id.clone());
        assert_eq!(app.state_at(&p, 100), AppState::Included);
        p.hidden_apps.insert(id.clone());
        assert_eq!(app.state_at(&p, 100), AppState::Hidden);
        fs::remove_file(exe)?;
        fs::remove_dir(output)?;
        fs::remove_dir(root.join("bin"))?;
        fs::remove_dir(root)
    }

    #[test]
    fn nested_rules_share_entries_and_respect_limits_and_revocation() -> io::Result<()> {
        use flowgo_core::{Discovery, Generation, applications::AppState};
        let base = env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        let bin = base.join("SynthTerm");
        fs::create_dir_all(&bin)?;
        for name in [
            "SynthTerm.exe",
            "SynthTermHelper.exe",
            "other.exe",
            "setup.exe",
        ] {
            fs::write(bin.join(name), b"fixture")?;
        }
        let absent = base.join("missing");
        let mut prefs = Preferences {
            shortcuts: false,
            source_options: Default::default(),
            discovery: Discovery::Smart,
            folders: vec![base.clone(), bin.clone(), absent.clone()],
            ..Default::default()
        };
        let rule = FolderRule {
            track: false,
            depth: 1,
            exclude: "other.*".into(),
            ..Default::default()
        };
        for dir in &prefs.folders {
            prefs.folder_rules.insert(dir.clone(), rule.clone());
        }
        let run = |prefs: &Preferences| {
            let generation = Generation::default();
            let mut result = None;
            monitor(prefs, &generation.begin(), |batch| {
                assert!(result.is_none());
                result = Some(batch);
                true
            });
            result.unwrap()
        };
        let result = run(&prefs);
        assert_eq!(result.apps.len(), 2);
        assert_eq!(result.apps[0].sources.len(), 2);
        assert_eq!(result.apps[0].state(&prefs), AppState::Included);
        assert_eq!(result.apps[1].program, bin.join("SynthTermHelper.exe"));
        assert_eq!(result.apps[1].state(&prefs), AppState::FileOnly);
        let ordinary = indexed_program(&base, &bin.join("other.exe")).unwrap();
        assert!(!ordinary.recommended);
        assert_eq!(ordinary.state(&prefs), AppState::Included);
        assert!(result.unavailable.contains(&absent));
        assert_eq!(result.reports.len(), 3);
        assert_eq!(result.reports[0].entries, 2);
        assert!(result.reports[1].refreshed > 0);
        prefs.folder_rules.get_mut(&base).unwrap().depth = 0;
        prefs.folder_rules.get_mut(&bin).unwrap().smart = false;
        let flat = run(&prefs);
        assert_eq!(flat.apps[0].sources.len(), 1);
        assert_eq!(flat.apps[1].state(&prefs), AppState::Included);
        prefs.folder_rules.get_mut(&bin).unwrap().enabled = false;
        assert!(run(&prefs).apps.is_empty());
        let manual = inspect_program(&bin.join("setup.exe"))?;
        assert!(manual.recommended && verify(&manual.target).is_ok());
        assert!(!prefs.files.enabled && prefs.files.roots.is_empty());
        for name in [
            "SynthTerm.exe",
            "SynthTermHelper.exe",
            "other.exe",
            "setup.exe",
        ] {
            fs::remove_file(bin.join(name))?;
        }
        fs::remove_dir(bin)?;
        fs::remove_dir(base)
    }

    #[test]
    fn package_identity_is_separate_from_title_and_paths() {
        let mut a = packaged("A_abcdefghijklm!One".into(), "Demo".into());
        let b = packaged("B_abcdefghijklm!One".into(), "Demo".into());
        assert_ne!(a.target.id, b.target.id);
        assert!(a.target.destination.path().is_none());
        assert!(!a.target.id.contains("abcdefghijklm"));
        a.target.destination = b.target.destination;
        assert!(verify(&a.target).is_err());
    }

    #[test]
    fn only_plain_shortcuts_share_search_results_with_the_executable() {
        let mut link = LinkInfo {
            program: r"F:\Apps\Weixin\Weixin.exe".into(),
            working_dir: r"F:\Apps\Weixin".into(),
            arguments: String::new(),
            show: 1,
            elevated: false,
        };
        assert!(plain_shortcut(&link));
        assert_ne!(profile("app:123", &link), "app:123");
        link.working_dir = r"F:\Other".into();
        assert!(!plain_shortcut(&link));
        link.working_dir.clear();
        assert!(plain_shortcut(&link));
        link.elevated = true;
        assert!(!plain_shortcut(&link));
        link.elevated = false;
        link.show = 3;
        assert!(!plain_shortcut(&link));
        link.show = 1;
        link.arguments = "--profile".into();
        assert!(!plain_shortcut(&link));
        for args in [
            "--scene=startmenu",
            "--scene=desktop",
            "--source-shortcut-location=start-menu",
            "--source-shortcut-location=desktop",
        ] {
            link.arguments = args.into();
            assert!(plain_shortcut(&link), "{args}");
            assert_ne!(profile("app:123", &link), "app:123", "{args}");
        }
        for args in [
            "--profile",
            "--mod=uninstall",
            "--scene=",
            "--scene=desktop --profile=work",
            "--profile-directory=\"Default\" --source-shortcut-location=desktop",
        ] {
            link.arguments = args.into();
            assert!(!plain_shortcut(&link), "{args}");
        }
    }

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
            source_options: Default::default(),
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
    fn primary_source_must_still_resolve_to_the_same_identity() -> io::Result<()> {
        let root = env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        fs::create_dir(&root)?;
        let a = root.join("first.exe");
        let b = root.join("second.exe");
        fs::write(&a, b"fixture")?;
        fs::hard_link(&a, &b)?;
        let mut prefs = Preferences {
            folders: vec![root.clone()],
            shortcuts: false,
            source_options: Default::default(),
            ..Default::default()
        };
        let scan = |prefs: &Preferences| {
            let mut result = Batch::default();
            let generation = flowgo_core::Generation::default();
            monitor(prefs, &generation.begin(), |b| {
                result = b;
                false
            });
            result.apps
        };
        let mut app = scan(&prefs).pop().unwrap();
        let id = app.target.id.clone();
        let source = app.sources.iter().find(|s| s.path == b).unwrap().clone();
        assert_eq!(app.program, a);
        assert!(app.accepts_source(&source, &prefs));
        prefs
            .primary_sources
            .insert(id.clone(), source.preference_key().unwrap());
        app = scan(&prefs).pop().unwrap();
        assert_eq!(app.program, b);
        assert_eq!(app.target.title, "second");
        assert_eq!(app.sources.len(), 2);
        assert!(!app.primary_unavailable(&prefs));
        verify(&app.target)?;
        fs::remove_file(&b)?;
        fs::write(&b, b"unrelated replacement")?;
        assert!(verify(&app.target).is_err());
        let entries = scan(&prefs);
        assert_eq!(entries.len(), 2);
        let original = entries.iter().find(|a| a.target.id == id).unwrap();
        assert!(original.primary_unavailable(&prefs));
        assert!(!original.accepts_source(&source, &prefs));
        assert_eq!(
            original.state(&prefs),
            flowgo_core::applications::AppState::Broken
        );
        prefs.primary_sources.clear();
        assert_eq!(
            original.state(&prefs),
            flowgo_core::applications::AppState::Included
        );
        fs::remove_file(&a)?;
        fs::remove_file(&b)?;
        fs::remove_dir(root)
    }

    #[test]
    fn explicit_refresh_uses_only_one_existing_scope_without_tracking() -> io::Result<()> {
        use flowgo_core::Generation;
        use std::sync::mpsc::{channel, sync_channel};
        let root = env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        let a = root.join("one");
        let b = root.join("two");
        fs::create_dir_all(&a)?;
        fs::create_dir_all(&b)?;
        let mut prefs = Preferences {
            folders: vec![a.clone(), b.clone()],
            source_options: Default::default(),
            shortcuts: false,
            ..Default::default()
        };
        for dir in [&a, &b] {
            prefs.folder_rules.insert(
                dir.clone(),
                FolderRule {
                    track: false,
                    ..Default::default()
                },
            );
        }
        let generation = Generation::default();
        let ticket = generation.begin();
        let (requests, inbox) = sync_channel(2);
        let (send, recv) = channel();
        let worker = std::thread::spawn(move || {
            monitor_sources(&prefs, &ticket, Some(inbox), |batch| {
                send.send(batch).is_ok()
            })
        });
        let next = || recv.recv_timeout(Duration::from_secs(4)).unwrap();
        let before = next();
        assert!(before.apps.is_empty());
        let first = a.join("first.exe");
        let second = b.join("second.exe");
        fs::write(&first, b"fixture")?;
        fs::write(&second, b"fixture")?;
        // Unregistered kinds and roots must never trigger fallback enumeration.
        requests.send((K::Path, b.clone())).unwrap();
        requests.send((K::Folder, root.clone())).unwrap();
        requests.send((K::Folder, a.clone())).unwrap();
        let one = next();
        assert_eq!(one.requested, Some((K::Folder, a.clone())));
        assert_eq!(one.apps.len(), 1);
        assert_eq!(one.apps[0].program, first);
        assert_eq!(one.reports[1].refreshed, before.reports[1].refreshed);
        fs::remove_file(&first)?;
        requests.send((K::Folder, b.clone())).unwrap();
        let two = next();
        assert_eq!(two.apps.len(), 2);
        assert_eq!(two.apps[0].target.id, one.apps[0].target.id);
        assert!(verify(&two.apps[0].target).is_err());
        fs::remove_dir(&a)?;
        requests.send((K::Folder, a.clone())).unwrap();
        let offline = next();
        assert!(offline.unavailable.contains(&a));
        assert_eq!(offline.apps.len(), 1);
        assert_eq!(offline.apps[0].program, second);
        generation.cancel();
        drop(requests);
        worker.join().unwrap();
        assert!(recv.try_recv().is_err());
        fs::remove_file(second)?;
        fs::remove_dir(b)?;
        fs::remove_dir(root)
    }

    #[test]
    #[ignore = "waits for the 30 second target check and creates a shortcut via PowerShell"]
    fn watching_link_follows_a_program_replaced_outside_the_tree() -> io::Result<()> {
        let root = env::temp_dir().join(flowgo_core::diagnostics::Operation::begin().id());
        let (links, bin) = (root.join("links"), root.join("bin"));
        fs::create_dir_all(&links)?;
        fs::create_dir(&bin)?;
        let exe = bin.join("Browser.exe");
        let link = links.join("Browser.lnk");
        fs::write(&exe, b"old")?;
        let made = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command"])
            .arg("$s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:T_LINK);$s.TargetPath=$env:T_EXE;$s.Save()")
            .env("T_LINK", &link)
            .env("T_EXE", &exe)
            .status()?;
        assert!(made.success());
        let prefs = Preferences {
            folders: vec![links.clone()],
            shortcuts: false,
            source_options: Default::default(),
            ..Default::default()
        };
        let generation = flowgo_core::Generation::default();
        let ticket = generation.begin();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker =
            std::thread::spawn(move || monitor(&prefs, &ticket, |batch| tx.send(batch).is_ok()));
        let first = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(verify(&first.apps[0].target).is_ok());
        let new = bin.join("new_Browser.exe");
        fs::write(&new, b"new")?;
        fs::rename(&exe, bin.join("old_Browser.exe"))?;
        fs::rename(&new, &exe)?;
        assert!(verify(&first.apps[0].target).is_err());
        let second = rx.recv_timeout(Duration::from_secs(70)).unwrap();
        assert_ne!(second.apps[0].program_id, first.apps[0].program_id);
        assert_eq!(second.apps[0].program_id, file_identity(&exe).ok());
        assert!(verify(&second.apps[0].target).is_ok());
        generation.cancel();
        worker.join().unwrap();
        fs::remove_dir_all(root)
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
            source_options: Default::default(),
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
        fs::remove_file(b)?;
        let last = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(last.apps.is_empty());
        generation.cancel();
        worker.join().unwrap();
        fs::remove_dir(dir)
    }
}

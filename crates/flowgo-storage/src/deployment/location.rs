//! A custom location is bound to both its parent and the published directory.
//! Never treat a missing drive or damaged record as permission to install elsewhere.
use super::*;
use flowgo_platform::windows::fixed_path;

const MARKER: &str = "install-location.json";

pub(super) fn default_dir(local: &Path) -> PathBuf {
    local.join("Programs").join("flowGo")
}

pub(super) fn same_path(a: &Path, b: &Path) -> bool {
    a.components().count() == b.components().count() && under(a, b)
}

fn under(path: &Path, root: &Path) -> bool {
    let mut parts = path.components();
    root.components().all(|part| {
        parts
            .next()
            .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(part.as_os_str()))
    })
}

fn check_path(local: &Path, target: &Path, allowed: Option<&Path>) -> io::Result<()> {
    let default = default_dir(local);
    let data = local.join("flowGo");
    if (allowed.is_some_and(|scope| scope != target) && target != default)
        || !fixed_path(target)
        || !target
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("flowGo"))
        || target.to_str().is_none_or(|s| {
            s.chars().any(char::is_control) || s.split(['/', '\\']).any(|part| part == ".")
        })
        || under(target, &data)
        || under(&data, target)
        || (under(target, &default) && !same_path(target, &default))
    {
        return Err(invalid());
    }
    Ok(())
}

// Pin each directory before creating its child. PinnedDirectory also verifies the
// final path (no aliases) and holds all its ancestors. Drive roots cannot be moved.
pub(super) fn pin_parent(target: &Path, create: bool) -> io::Result<Option<PinnedDirectory>> {
    let parent = target.parent().ok_or_else(invalid)?;
    let mut pin = None;
    for dir in parent.ancestors().collect::<Vec<_>>().into_iter().rev() {
        if dir.parent().is_none() {
            directory_identity(dir)?;
            continue;
        }
        if !exists(dir)? {
            if !create {
                break;
            }
            fs::create_dir(dir)?;
        }
        pin = Some(PinnedDirectory::open(dir, &directory_identity(dir)?)?);
    }
    Ok(pin)
}

// Resolve the spelling of the existing prefix, not the selected leaf. Win32 accepts
// D:\tools for D:\Tools, while scoped file handles require the actual on-disk name.
// Validate every existing component before canonicalizing; never resolve junctions.
fn initial_path(local: &Path, target: &Path, allowed: Option<&Path>) -> io::Result<PathBuf> {
    directory_identity(local)?;
    check_path(local, target, allowed)?;
    let default = default_dir(local);
    let target = if same_path(target, &default) {
        default
    } else {
        target.components().collect::<PathBuf>()
    };
    let mut ancestor = target.parent().ok_or_else(invalid)?;
    loop {
        match directory_identity(ancestor) {
            Ok(_) => break,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                ancestor = ancestor.parent().ok_or_else(invalid)?;
            }
            Err(e) => return Err(e),
        }
    }
    let canonical = fs::canonicalize(ancestor)?;
    let name = canonical.to_str().ok_or_else(invalid)?;
    let actual = Path::new(name.strip_prefix(r"\\?\").unwrap_or(name));
    if !same_path(actual, ancestor) {
        return Err(invalid());
    }
    let normalized = actual.join(target.strip_prefix(ancestor).map_err(|_| invalid())?);
    check_path(local, &normalized, allowed)?;
    let _pin = pin_parent(&normalized, false)?;
    if exists(&normalized)? {
        only_names(&normalized, &[])?;
    }
    Ok(normalized)
}

/// Preflight for an initial install only. Does not create any directories or files.
pub fn validate_install_dir(local: &Path, target: &Path) -> io::Result<()> {
    initial_path(local, target, None).map(drop)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Location {
    pub(super) path: PathBuf,
    parent: String,
    directory: String,
}

impl Location {
    pub(super) fn staged(target: &Path, stage: &Path) -> io::Result<Self> {
        Ok(Self {
            path: target.to_owned(),
            parent: directory_identity(target.parent().ok_or_else(invalid)?)?,
            directory: directory_identity(stage)?,
        })
    }

    pub(super) fn check(&self, local: &Path, allowed: Option<&Path>) -> io::Result<()> {
        check_path(local, &self.path, allowed)?;
        if same_path(&self.path, &default_dir(local))
            || directory_identity(self.path.parent().ok_or_else(invalid)?)? != self.parent
        {
            return Err(invalid());
        }
        Ok(())
    }

    pub(super) fn matches(&self, target: &Path) -> bool {
        target == self.path && self.owns(target)
    }

    pub(super) fn owns(&self, dir: &Path) -> bool {
        directory_identity(dir).is_ok_and(|id| id == self.directory)
    }

    pub(super) fn load(state: &Path) -> io::Result<Option<Self>> {
        let marker = state.join(MARKER);
        if !exists(&marker)? {
            return Ok(None);
        }
        serde_json::from_slice(&read(&marker)?)
            .map(Some)
            .map_err(|_| invalid())
    }

    pub(super) fn save(&self, state: &Path) -> io::Result<()> {
        atomic_write(&state.join(MARKER), &serde_json::to_vec(self)?)
    }

    pub(super) fn clear(state: &Path) -> io::Result<()> {
        remove(&state.join(MARKER))
    }
}

pub(super) fn resolve(local: &Path, state: &Path, allowed: Option<&Path>) -> io::Result<PathBuf> {
    let active = Location::load(state)?;
    let pending = switch::pending_location(state)?;
    for record in active.iter().chain(&pending) {
        record.check(local, allowed)?;
    }
    if let (Some(old), Some(new)) = (&active, &pending)
        && old.path != new.path
    {
        return Err(invalid());
    }
    if let Some(record) = active.or(pending) {
        if !exists(&state.join("pending.json"))?
            && !exists(&state.join("removal.json"))?
            && !record.matches(&record.path)
        {
            return Err(invalid());
        }
        Ok(record.path)
    } else {
        Ok(default_dir(local))
    }
}

impl Deployment {
    fn local(&self) -> &Path {
        self.state.parent().unwrap().parent().unwrap()
    }

    pub(super) fn custom(&self) -> bool {
        self.live != default_dir(self.local())
    }

    pub fn install_at(&mut self, target: &Path, payload: Bundle) -> io::Result<()> {
        self.reconcile()?;
        if self.current()?.is_some() || Location::load(&self.state)?.is_some() {
            return Err(invalid());
        }
        let target = initial_path(self.local(), target, self.allowed_custom.as_deref())?;
        self.parent_pin = pin_parent(&target, true)?;
        self.live = target;
        self.install(None, payload)
    }
}

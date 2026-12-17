//! Offline, current-user installation. The writer uses the desktop's lock and
//! the same local-file checks as configuration recovery. Only recognized
//! program files move. Indexed directories are never traversed.
use super::*;
use flowgo_platform::windows::{PinnedDirectory, ScopedFile, directory_identity};

mod bundle;
mod location;
mod switch;
mod uninstall;
pub use bundle::{Bundle, Release};
use bundle::{digest, installed};
pub use location::validate_install_dir;
use location::{Location, same_path};
pub use uninstall::Cleanup;
#[cfg(test)]
mod tests;

fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Read only, while the desktop owns the instance lock. A developer build,
/// a portable copy or a partial installation cannot initiate an upgrade.
pub fn matches_installation(local: &Path, program: &Path, version: [u32; 3]) -> bool {
    let state = local.join("flowGo/maintenance");
    let live = match Location::load(&state) {
        Ok(Some(record)) if record.check(local, None).is_ok() && record.matches(&record.path) => {
            record.path
        }
        Ok(None) => location::default_dir(local),
        _ => return false,
    };
    same_path(program, &live.join("flowgo.exe"))
        && installed(&live).is_ok_and(|r| r.is_some_and(|r| r.version == version))
}

// A shortcut is optional and not part of the program directory transaction.
// Neither install nor uninstall overwrites an existing or user-edited link.
impl Deployment {
    pub fn add_shortcut(&self, folder: &Path, source: &Path) -> io::Result<()> {
        self.add_link(folder, source, "menu.sha256")
    }
    pub fn add_desktop_shortcut(&self, folder: &Path, source: &Path) -> io::Result<()> {
        self.add_link(folder, source, "desktop.sha256")
    }
    fn check_link(&self, path: &Path) -> io::Result<()> {
        let link = flowgo_platform::windows::read_link(path)?;
        if !same_path(&link.program, &self.live.join("flowgo.exe"))
            || link.elevated
            || !matches!(link.arguments.as_str(), "" | "--show")
        {
            return Err(invalid());
        }
        Ok(())
    }
    fn add_link(&self, folder: &Path, source: &Path, marker: &str) -> io::Result<()> {
        if self.current()?.is_none() {
            return Err(invalid());
        }
        let bytes = read(source)?;
        self.check_link(source)?;
        if read(source)? != bytes {
            return Err(invalid());
        }
        let _pin = PinnedDirectory::open(folder, &directory_identity(folder)?)?;
        let path = folder.join("flowGo.lnk");
        write_new(&path, &bytes)?;
        atomic_write(&self.state.join(marker), digest(&bytes).as_bytes())
    }

    pub fn remove_shortcut(&self, folder: &Path) -> io::Result<()> {
        self.remove_link(folder, "menu.sha256")
    }
    pub fn remove_desktop_shortcut(&self, folder: &Path) -> io::Result<()> {
        self.remove_link(folder, "desktop.sha256")
    }
    fn remove_link(&self, folder: &Path, name: &str) -> io::Result<()> {
        let marker = self.state.join(name);
        if !exists(&marker)? {
            return Ok(());
        }
        let _pin = PinnedDirectory::open(folder, &directory_identity(folder)?)?;
        let path = folder.join("flowGo.lnk");
        if exists(&path)? && digest(&read(&path)?).as_bytes() == read(&marker)? {
            self.check_link(&path)?;
            remove(&path)?;
        }
        remove(&marker)
    }
}
fn ensure(dir: &Path) -> io::Result<()> {
    if !exists(dir)? {
        fs::create_dir(dir)?;
    }
    directory_identity(dir)?;
    Ok(())
}
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = File::create_new(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}
fn remove(path: &Path) -> io::Result<()> {
    if exists(path)? {
        let parent = path.parent().ok_or_else(invalid)?;
        drop(ScopedFile::open(
            parent,
            &directory_identity(parent)?,
            path,
        )?);
        fs::remove_file(path)?;
    }
    Ok(())
}

fn only_names(dir: &Path, names: &[&str]) -> io::Result<()> {
    directory_identity(dir)?;
    for entry in fs::read_dir(dir)? {
        if !entry?
            .file_name()
            .to_str()
            .is_some_and(|s| names.contains(&s))
        {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    program: Release,
    preferences: String,
}

impl Snapshot {
    fn save(&self, dir: &Path, bytes: &[u8]) -> io::Result<()> {
        fs::create_dir(dir)?;
        directory_identity(dir)?;
        write_new(&dir.join("presentation.json"), bytes)?;
        write_new(&dir.join("snapshot.json"), &serde_json::to_vec(self)?)
    }

    fn header(dir: &Path) -> io::Result<Self> {
        only_names(dir, &["program", "snapshot.json", "presentation.json"])?;
        serde_json::from_slice(&read(&dir.join("snapshot.json"))?).map_err(|_| invalid())
    }

    fn load(dir: &Path) -> io::Result<(Self, Bundle, Preferences)> {
        let info = Self::header(dir)?;
        let bytes = read(&dir.join("presentation.json"))?;
        let bundle = Bundle::read(&dir.join("program"))?;
        if digest(&bytes) != info.preferences || bundle.release != info.program {
            return Err(invalid());
        }
        let safe = recovery::projection(&parse(&bytes)?.preferences);
        Ok((info, bundle, safe))
    }

    fn discard(&self, dir: &Path) -> io::Result<()> {
        if !exists(dir)? {
            return Ok(());
        }
        only_names(dir, &["program", "snapshot.json", "presentation.json"])?;
        let manifest = dir.join("snapshot.json");
        let settings = dir.join("presentation.json");
        if (exists(&manifest)? && Self::header(dir)? != *self)
            || (exists(&settings)? && digest(&read(&settings)?) != self.preferences)
        {
            return Err(invalid());
        }
        bundle::discard(&dir.join("program"), &self.program)?;
        remove(&settings)?;
        remove(&manifest)?;
        fs::remove_dir(dir)
    }
}

/// A short-lived exclusive session. Acquire it again after the user's preview
/// and compare the displayed release before applying an operation.
pub struct Deployment {
    _lock: Instance,
    _state_pin: PinnedDirectory,
    parent_pin: Option<PinnedDirectory>,
    allowed_custom: Option<PathBuf>,
    store: Store,
    live: PathBuf,
    state: PathBuf,
}

impl Deployment {
    pub fn open(local: &Path) -> io::Result<Self> {
        Self::open_inner(local, None)
    }

    /// An installer fixture may address only its default and its designated test path.
    pub fn open_scoped(local: &Path, allowed_custom: &Path) -> io::Result<Self> {
        Self::open_inner(local, Some(allowed_custom))
    }

    fn open_inner(local: &Path, allowed: Option<&Path>) -> io::Result<Self> {
        directory_identity(local)?;
        let data = local.join("flowGo");
        let state = data.join("maintenance");
        if allowed.is_some() && exists(&state)? {
            // In fixture mode reject redirected journals even before creating a lock file.
            location::resolve(local, &state, allowed)?;
        }
        ensure(&data)?;
        let lock = Instance::acquire(&data)?.ok_or(io::ErrorKind::WouldBlock)?;
        ensure(&state)?;
        let state_pin = PinnedDirectory::open(&state, &directory_identity(&state)?)?;
        let live = location::resolve(local, &state, allowed)?;
        let mut this = Self {
            _lock: lock,
            _state_pin: state_pin,
            parent_pin: location::pin_parent(&live, true)?,
            allowed_custom: allowed.map(Path::to_owned),
            store: Store::new(&data),
            live,
            state,
        };
        if exists(&this.state.join("pending.json"))? && exists(&this.state.join("removal.json"))? {
            return Err(invalid());
        }
        this.reconcile()?;
        this.finish_removal()?;
        if this.custom() && Location::load(&this.state)?.is_none() {
            // Interrupted initial install or completed uninstall: forget the old choice.
            this.live = location::default_dir(local);
            this.parent_pin = location::pin_parent(&this.live, true)?;
        }
        Ok(this)
    }

    pub fn install_dir(&self) -> &Path {
        &self.live
    }

    pub fn current(&self) -> io::Result<Option<Release>> {
        if self.custom() {
            match Location::load(&self.state)? {
                Some(record) if record.matches(&self.live) => (),
                None if installed(&self.live)?.is_none() => return Ok(None),
                _ => return Err(invalid()),
            }
        }
        installed(&self.live)
    }
    pub fn previous(&self) -> io::Result<Option<Release>> {
        Ok(self.backup()?.map(|s| s.program))
    }

    fn backup(&self) -> io::Result<Option<Snapshot>> {
        let dir = self.state.join("previous");
        if !exists(&dir)? {
            return Ok(None);
        }
        Ok(Some(Snapshot::load(&dir)?.0))
    }

    pub fn install(&mut self, expected: Option<&Release>, payload: Bundle) -> io::Result<()> {
        self.reconcile()?;
        if self.current()?.as_ref() != expected
            || expected.is_some_and(|r| r.version > payload.release.version)
        {
            return Err(invalid());
        }
        // Identical releases would make recovery unable to distinguish the two trees.
        if expected == Some(payload.release()) {
            return Ok(());
        }
        self.switch(expected.cloned(), payload, None)
    }

    pub fn rollback(&mut self, expected: &Release, target: &Release) -> io::Result<()> {
        self.reconcile()?;
        if self.current()?.as_ref() != Some(expected) || target.version >= expected.version {
            return Err(invalid());
        }
        let (snapshot, bundle, presentation) = Snapshot::load(&self.state.join("previous"))?;
        if bundle.release != *target {
            return Err(invalid());
        }
        self.switch(
            Some(expected.clone()),
            bundle,
            Some((snapshot, presentation)),
        )
    }
}

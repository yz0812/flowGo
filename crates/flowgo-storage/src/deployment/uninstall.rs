//! Only confirmed local data is eligible for removal. A retry can finish
//! disposing of program files but can never resume a user-data deletion.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cleanup {
    #[default]
    Keep,
    Cache,
    /// This includes snapshots that contain personal paths and file history.
    Data,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Removal {
    program: Release,
    directory: String,
    previous: Option<Snapshot>,
    #[serde(default)]
    custom: bool,
}

fn generated_id(name: &str, prefix: &str, suffix: &str) -> bool {
    name.strip_prefix(prefix)
        .and_then(|s| s.strip_suffix(suffix))
        .is_some_and(|s| {
            s.len() == 32
                && s.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
}

fn log_name(name: &str) -> bool {
    name.strip_prefix("flowgo-")
        .and_then(|s| s.strip_suffix(".jsonl"))
        .and_then(|s| s.split_once('-'))
        .and_then(|(d, p)| Some((d.parse::<u64>().ok()?, p.parse::<u32>().ok()?)))
        .is_some_and(|(d, p)| name == format!("flowgo-{d}-{p}.jsonl"))
}

fn data_files(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for name in [
        "app-meta-v1.cache",
        "applications-v1.cache",
        "file-index-v1.cache",
        "settings-position-v1.cache",
        "mcp-v1.dat",
        "browser-trust-v1.bin",
        "file-view-v1.json",
        "tool-window-v1.json",
        "update-attempt-v1.json",
        "studio-v1.dat",
        "studio-v1.dat.bak",
        "desktop.endpoint",
    ] {
        let path = root.join(name);
        if exists(&path)? {
            files.push(path);
        }
    }
    for item in fs::read_dir(root)? {
        let item = item?;
        if item
            .file_name()
            .to_str()
            .is_some_and(flowgo_core::index::share_cache_name)
        {
            files.push(item.path());
        }
    }
    for dir in [
        "backups",
        "clipboard-v1",
        "file-index-v2",
        "quarantine",
        "logs",
        "config",
    ] {
        let path = root.join(dir);
        if !exists(&path)? {
            continue;
        }
        directory_identity(&path)?;
        for item in fs::read_dir(&path)? {
            let item = item?;
            let name = item.file_name();
            let Some(name) = name.to_str() else { continue };
            let managed = match dir {
                "config" => matches!(name, "settings.json" | "settings.previous"),
                "backups" => recovery::managed_name(name),
                "clipboard-v1" => generated_id(name, "", ".clip"),
                "file-index-v2" => name.ends_with(".seg") || name.ends_with(".tmp"),
                "quarantine" => generated_id(name, "settings-broken-", ".bin"),
                "logs" => log_name(name),
                _ => false,
            };
            if managed {
                files.push(item.path());
            }
        }
    }
    // Refuse the whole selection if a single object is a link or reparse point.
    let id = directory_identity(root)?;
    for file in &files {
        drop(ScopedFile::open(root, &id, file)?);
    }
    Ok(files)
}

impl Deployment {
    fn removal_dir(&self, id: &str) -> PathBuf {
        if self.custom() {
            // The file ID is a digest input, never a path component from a journal.
            self.live.with_file_name(format!(
                ".flowgo-uninstall-{}",
                &digest(id.as_bytes())[..32]
            ))
        } else {
            self.state.join("uninstalling")
        }
    }

    pub fn uninstall(
        &mut self,
        expected: &Release,
        cleanup: Cleanup,
        clear_cache: impl FnOnce(&Path, &Preferences) -> io::Result<()>,
        clear_startup: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        self.reconcile()?;
        self.finish_removal()?;
        if self.current()?.as_ref() != Some(expected) {
            return Err(invalid());
        }
        let removal = Removal {
            program: expected.clone(),
            directory: directory_identity(&self.live)?,
            previous: self.backup()?,
            custom: self.custom(),
        };
        let root = self.state.parent().ok_or_else(invalid)?;
        let target = self.removal_dir(&removal.directory);
        if exists(&target)? {
            return Err(invalid());
        }
        let prefs = match self.store.load() {
            Ok(p) => Some(p),
            // Keep an unreadable document intact. Its contents cannot establish
            // ownership of a login item. Newer formats may add unknown files.
            Err(_) if cleanup == Cleanup::Keep => None,
            Err(e) if cleanup == Cleanup::Data && e.kind() == io::ErrorKind::InvalidData => None,
            Err(e) => return Err(e),
        };
        let files = match cleanup {
            Cleanup::Keep => vec![],
            Cleanup::Cache => {
                clear_cache(root, prefs.as_ref().ok_or_else(invalid)?)?;
                vec![]
            }
            Cleanup::Data => data_files(root)?,
        };
        // Do this only after validating the selection, before removing any
        // program or configuration. Crash recovery must never repeat it.
        if let Some(mut prefs) = prefs.filter(|p| p.autostart || p.run_as_admin) {
            if prefs.autostart {
                clear_startup(&self.live.join("flowgo.exe"))?;
            }
            if cleanup != Cleanup::Data {
                prefs.autostart = false;
                prefs.run_as_admin = false;
                self.store.save(&prefs)?;
            }
        }
        for path in files {
            remove(&path)?;
        }
        if self.current()?.as_ref() != Some(expected)
            || directory_identity(&self.live)? != removal.directory
            || self.backup()? != removal.previous
        {
            return Err(invalid());
        }
        atomic_write(
            &self.state.join("removal.json"),
            &serde_json::to_vec(&removal)?,
        )?;
        let result = fs::rename(&self.live, target);
        self.finish_removal()?;
        result
    }

    pub(super) fn finish_removal(&self) -> io::Result<()> {
        let marker = self.state.join("removal.json");
        if !exists(&marker)? {
            return Ok(());
        }
        let plan: Removal = serde_json::from_slice(&read(&marker)?).map_err(|_| invalid())?;
        if plan.custom != self.custom() {
            // A crash after clearing the custom location must not replay against the default.
            if plan.custom && Location::load(&self.state)?.is_none() {
                return remove(&marker);
            }
            return Err(invalid());
        }
        let target = self.removal_dir(&plan.directory);
        let previous = self.state.join("previous");
        if exists(&target)? {
            if exists(&self.live)?
                || directory_identity(&target)? != plan.directory
                || self.custom() && !Location::load(&self.state)?.is_some_and(|r| r.owns(&target))
            {
                return Err(invalid());
            }
            if let Some(old) = plan.previous {
                old.discard(&previous)?;
            } else if exists(&previous)? {
                return Err(invalid());
            }
            bundle::discard(&target, &plan.program)?;
        } else if exists(&self.live)? {
            if self.current()?.as_ref() != Some(&plan.program)
                || directory_identity(&self.live)? != plan.directory
            {
                return Err(invalid());
            }
        } else if exists(&previous)? {
            return Err(invalid());
        }
        if self.custom() && !exists(&self.live)? {
            Location::clear(&self.state)?;
        }
        remove(&marker)
    }
}

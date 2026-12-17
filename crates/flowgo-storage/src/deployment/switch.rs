//! Persist the intended swap before removing the old program from view. Recovery
//! only consumes the matching work directory and verified files from that swap.
use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Restore {
    before: String,
    after: String,
}

fn fingerprint(p: &Preferences) -> io::Result<String> {
    Ok(digest(&serde_json::to_vec(p)?))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Switch {
    id: String,
    directory: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    destination: Option<Location>,
    original: Option<Snapshot>,
    previous: Option<Snapshot>,
    target: Release,
    restore: Option<Restore>,
}

pub(super) fn pending_location(state: &Path) -> io::Result<Option<Location>> {
    let marker = state.join("pending.json");
    if !exists(&marker)? {
        return Ok(None);
    }
    let plan: Switch = serde_json::from_slice(&read(&marker)?).map_err(|_| invalid())?;
    Ok(plan.destination)
}

impl Deployment {
    // Keep journals, presentation data and previous versions under LocalAppData.
    // Only the two directories being renamed need to live on the program volume.
    pub(super) fn swap_paths(&self, work: &Path) -> (PathBuf, PathBuf) {
        if self.custom() {
            let id = work.file_name().unwrap().to_string_lossy();
            (
                self.live.with_file_name(format!(".flowgo-{id}-staged")),
                self.live.with_file_name(format!(".flowgo-{id}-old")),
            )
        } else {
            (work.join("staged"), work.join("before/program"))
        }
    }

    pub(super) fn switch(
        &self,
        original: Option<Release>,
        payload: Bundle,
        restore: Option<(Snapshot, Preferences)>,
    ) -> io::Result<()> {
        let result = (|| {
            let work = self.prepare(original, &payload, restore)?;
            let (stage, old) = self.swap_paths(&work);
            if exists(&work.join("before"))? {
                fs::rename(&self.live, old)?;
            } else if exists(&self.live)? {
                // Only an empty, non-reparse destination may be consumed on first install.
                only_names(&self.live, &[])?;
                fs::remove_dir(&self.live)?;
            }
            fs::rename(stage, &self.live)
        })();
        self.reconcile()?;
        result
    }

    pub(super) fn prepare(
        &self,
        original: Option<Release>,
        payload: &Bundle,
        restore: Option<(Snapshot, Preferences)>,
    ) -> io::Result<PathBuf> {
        let prefs = self.store.load()?;
        let previous = self.backup()?;
        if original.is_none() && previous.is_some() {
            return Err(invalid());
        }
        let restore = if let Some((source, appearance)) = restore {
            if previous.as_ref() != Some(&source) || source.program != payload.release {
                return Err(invalid());
            }
            let merged = self.store.merge_presentation(appearance, &prefs)?;
            Some(Restore {
                before: fingerprint(&prefs)?,
                after: fingerprint(&merged)?,
            })
        } else {
            None
        };
        let bytes = recovery::encode(&prefs)?;
        if original.is_some() && exists(&self.store.path)? {
            self.store.checkpoint(&prefs)?;
        }
        let id = Uuid::new_v4().simple().to_string();
        let work = self.state.join(&id);
        fs::create_dir(&work)?;
        let (stage, old_program) = self.swap_paths(&work);
        if exists(&old_program)? {
            return Err(invalid());
        }
        fs::create_dir(&stage)?;
        let plan = Switch {
            id,
            directory: directory_identity(&work)?,
            destination: self
                .custom()
                .then(|| Location::staged(&self.live, &stage))
                .transpose()?,
            original: original.map(|program| Snapshot {
                program,
                preferences: digest(&bytes),
            }),
            previous,
            target: payload.release.clone(),
            restore,
        };
        let record = work.join("record.json");
        let before = work.join("before");
        let result = (|| {
            let encoded = serde_json::to_vec(&plan)?;
            write_new(&record, &encoded)?;
            if let Some(old) = &plan.original {
                old.save(&before, &bytes)?;
                if self.custom() {
                    // A verified copy, not a cross-volume rename. The actual old directory
                    // stays on its own volume until the swap has durably committed.
                    let source = Bundle::read(&self.live)?;
                    if source.release != old.program {
                        return Err(invalid());
                    }
                    source.stage(&before.join("program"))?;
                }
            }
            payload.populate(&stage)?;
            if self.current()? != plan.original.as_ref().map(|s| s.program.clone())
                || self.store.load()? != prefs
                || self.backup()? != plan.previous
                || read(&record)? != encoded
                || directory_identity(&work)? != plan.directory
            {
                return Err(invalid());
            }
            atomic_write(&self.state.join("pending.json"), &encoded)
        })();
        if let Err(e) = result {
            // Nothing has moved. Leave any unexpected content for inspection.
            if plan.destination.as_ref().is_none_or(|d| d.owns(&stage)) {
                let _ = bundle::discard(&stage, &plan.target);
            }
            if let Some(old) = &plan.original {
                let _ = old.discard(&before);
            }
            let _ = remove(&record);
            let _ = fs::remove_dir(&work);
            return Err(e);
        }
        Ok(work)
    }

    // Only apply a rollback's settings after the program was published. On a
    // retry, distinguish the two expected states from a subsequent user edit.
    fn restore_settings(&self, plan: &Switch) -> io::Result<()> {
        let Some(change) = &plan.restore else {
            return Ok(());
        };
        let live = self.store.load()?;
        let current = fingerprint(&live)?;
        if current == change.after {
            return Ok(());
        }
        if current != change.before {
            return Err(invalid());
        }
        let (snapshot, _, safe) = Snapshot::load(&self.state.join("previous"))?;
        if plan.previous.as_ref() != Some(&snapshot) || snapshot.program != plan.target {
            return Err(invalid());
        }
        let merged = self.store.merge_presentation(safe, &live)?;
        if fingerprint(&merged)? != change.after {
            return Err(invalid());
        }
        self.store.save(&merged)
    }

    pub(super) fn reconcile(&self) -> io::Result<()> {
        let marker = self.state.join("pending.json");
        if !exists(&marker)? {
            return Ok(());
        }
        let encoded = read(&marker)?;
        let plan: Switch = serde_json::from_slice(&encoded).map_err(|_| invalid())?;
        if plan.id.len() != 32
            || self.custom() != plan.destination.is_some()
            || plan
                .destination
                .as_ref()
                .is_some_and(|d| d.path != self.live)
            || !plan
                .id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || !plan.target.valid()
            || plan
                .original
                .as_ref()
                .is_some_and(|s| s.program == plan.target)
            || (plan.original.is_none() && (plan.previous.is_some() || plan.restore.is_some()))
        {
            return Err(invalid());
        }
        let work = self.state.join(&plan.id);
        let record = work.join("record.json");
        if directory_identity(&work)? != plan.directory || read(&record)? != encoded {
            return Err(invalid());
        }
        only_names(&work, &["record.json", "before", "staged", "retired"])?;
        let before = work.join("before");
        let (staged, old_program) = self.swap_paths(&work);
        let previous = self.state.join("previous");
        let retired = work.join("retired");
        let live = installed(&self.live)?;
        if let Some(destination) = &plan.destination {
            if exists(&staged)? && !destination.owns(&staged)
                || live.as_ref() == Some(&plan.target) && !destination.matches(&self.live)
            {
                return Err(invalid());
            }
            if exists(&old_program)? {
                let original = Location::load(&self.state)?.ok_or_else(invalid)?;
                if plan.original.is_none()
                    || original.path != self.live
                    || !original.owns(&old_program)
                {
                    return Err(invalid());
                }
            }
        }
        if live.as_ref() == Some(&plan.target) {
            if exists(&staged)? {
                return Err(invalid());
            }
            if let Some(prior) = &plan.original {
                if prior.program.version == plan.target.version {
                    // A rebuild of the same version must not displace the rollback point.
                    if self.backup()? != plan.previous || exists(&retired)? {
                        return Err(invalid());
                    }
                    prior.discard(&before)?;
                } else if exists(&before)? {
                    if Snapshot::load(&before)?.0 != *prior {
                        return Err(invalid());
                    }
                    if exists(&retired)? {
                        if exists(&previous)?
                            || plan.previous.as_ref() != Some(&Snapshot::load(&retired)?.0)
                        {
                            return Err(invalid());
                        }
                    } else {
                        if self.backup()? != plan.previous {
                            return Err(invalid());
                        }
                        if let Err(e) = self.restore_settings(&plan) {
                            // Store::save only replaces the file on success.
                            // Undo the publication before restoring the old tree.
                            fs::rename(&self.live, &staged)?;
                            fs::rename(&old_program, &self.live)?;
                            self.reconcile()?;
                            return Err(e);
                        }
                        if plan.previous.is_some() {
                            fs::rename(&previous, &retired)?;
                        }
                    }
                    fs::rename(&before, &previous)?;
                } else if self.backup()?.as_ref() != Some(prior) {
                    return Err(invalid());
                }
            } else if exists(&before)? || exists(&previous)? {
                return Err(invalid());
            }
            if let Some(prior) = &plan.previous {
                prior.discard(&retired)?;
            } else if exists(&retired)? {
                return Err(invalid());
            }
            if let Some(destination) = &plan.destination {
                if let Some(old) = &plan.original {
                    bundle::discard(&old_program, &old.program)?;
                }
                destination.save(&self.state)?;
            }
        } else {
            if exists(&retired)? {
                return Err(invalid());
            }
            if let Some(old) = &plan.original {
                if live.is_none() {
                    if Snapshot::load(&before)?.0 != *old
                        || self.custom() && Bundle::read(&old_program)?.release != old.program
                    {
                        return Err(invalid());
                    }
                    fs::rename(&old_program, &self.live)?;
                } else if live.as_ref() != Some(&old.program) || exists(&old_program)? {
                    return Err(invalid());
                }
                old.discard(&before)?;
            } else if live.is_some() || exists(&before)? {
                return Err(invalid());
            }
            bundle::discard(&staged, &plan.target)?;
        }
        remove(&marker)?;
        remove(&record)?;
        fs::remove_dir(work)
    }
}

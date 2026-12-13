//! An explicit, non-persistent measurement of the displayed program directory.
//! Never resolve a stored directory path or follow links into another tree.
use super::discovery::candidate;
use flowgo_core::{
    Ticket,
    applications::{Application, DirectoryUsage, Health},
};
use flowgo_platform::windows::directory_identity;
use std::{fs, io, os::windows::fs::MetadataExt, path::Path};

fn check(ticket: &Ticket) -> io::Result<()> {
    if ticket.current() {
        Ok(())
    } else {
        Err(io::ErrorKind::Interrupted.into())
    }
}

fn confirm(app: &Application, root: &Path) -> io::Result<String> {
    let identity = directory_identity(root)?;
    let path = app
        .target
        .destination
        .path()
        .ok_or(io::ErrorKind::InvalidInput)?;
    directory_identity(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let current = candidate(path, true, false).ok_or(io::ErrorKind::NotFound)?;
    if current.health != Health::Available
        || !app.same_program(&current)
        || current.target.id != app.target.id
        || current.target.destination != app.target.destination
        || current.program != app.program
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(identity)
}

/// Counts logical lengths per directory entry, including names hard-linked to the same file.
/// The result contains no names, paths or content and is discarded if the app moved.
pub fn measure_application(app: &Application, ticket: &Ticket) -> io::Result<DirectoryUsage> {
    check(ticket)?;
    let root = app.usage_root().ok_or(io::ErrorKind::InvalidInput)?;
    let original = confirm(app, root)?;
    let mut totals = DirectoryUsage::default();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        check(ticket)?;
        let entries = match directory_identity(&dir).and_then(|_| fs::read_dir(&dir)) {
            Ok(entries) => entries,
            Err(e) if dir == root => return Err(e),
            Err(_) => {
                totals.errors += 1;
                continue;
            }
        };
        totals.directories += u64::from(dir != root);
        for child in entries {
            check(ticket)?;
            let Ok((entry, m)) = child.and_then(|e| e.metadata().map(|m| (e, m))) else {
                totals.errors += 1;
                continue;
            };
            if m.file_attributes() & 0x400 != 0 {
                totals.skipped += 1;
            } else if m.is_dir() {
                dirs.push(entry.path());
            } else if m.is_file() {
                totals.files += 1;
                totals.bytes = totals
                    .bytes
                    .checked_add(m.len())
                    .ok_or(io::ErrorKind::InvalidData)?;
            } else {
                totals.skipped += 1;
            }
        }
    }
    check(ticket)?;
    if confirm(app, root)? != original {
        return Err(io::ErrorKind::InvalidData.into());
    }
    check(ticket)?;
    Ok(totals)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::{Generation, diagnostics::Operation};
    #[test]
    fn explicit_measurement_checks_live_binding_and_counts_only_the_program_tree() -> io::Result<()>
    {
        let scope = std::env::temp_dir().join(Operation::begin().id());
        let root = scope.join("app");
        let sub = root.join("data");
        fs::create_dir_all(&sub)?;
        let path = root.join("demo.exe");
        fs::write(&path, b"app")?;
        fs::write(sub.join("data"), b"12345")?;
        fs::hard_link(sub.join("data"), root.join("same"))?;
        fs::write(scope.join("outside"), b"should never enter totals")?;
        let mut app = super::super::inspect_program(&path)?;
        let generation = Generation::default();
        let old = generation.begin();
        let active = generation.begin();
        assert_eq!(
            measure_application(&app, &old).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(
            measure_application(&app, &active)?,
            DirectoryUsage {
                files: 3,
                directories: 1,
                bytes: 13,
                ..Default::default()
            }
        );
        app.health = Health::Missing;
        assert!(measure_application(&app, &active).is_err());
        app.health = Health::Available;
        fs::rename(&path, scope.join("moved"))?;
        fs::write(&path, b"other")?;
        assert!(measure_application(&app, &active).is_err());
        app.program = r"C:\demo.exe".into();
        assert!(app.usage_root().is_none());
        for p in [
            path,
            sub.join("data"),
            root.join("same"),
            scope.join("outside"),
            scope.join("moved"),
        ] {
            fs::remove_file(p)?;
        }
        for dir in [sub, root, scope] {
            fs::remove_dir(dir)?;
        }
        Ok(())
    }
}

//! Private NSIS entry point. No path, command or file name comes from arguments.
#![forbid(unsafe_code)]
#![windows_subsystem = "windows"]

use flowgo_platform::windows::{ScopedFile, directory_identity, require_unelevated};
use flowgo_storage::deployment::{Bundle, Cleanup, Deployment, Release};
use std::{
    env,
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

const FIXTURE: bool = cfg!(feature = "installer-fixture");

fn invalid() -> io::Error {
    io::ErrorKind::InvalidInput.into()
}

struct Folders {
    local: PathBuf,
    menu: Option<PathBuf>,
}

#[cfg(not(feature = "installer-fixture"))]
fn folders() -> io::Result<Folders> {
    use flowgo_platform::windows::{KnownFolder, known_folder};
    let local = known_folder(KnownFolder::LocalAppData)
        .ok_or_else(invalid)?
        .into();
    Ok(Folders {
        local,
        menu: known_folder(KnownFolder::Programs).map(PathBuf::from),
    })
}

// A fixture build has no code path to the user's actual installation.
#[cfg(feature = "installer-fixture")]
fn folders() -> io::Result<Folders> {
    let dir = PathBuf::from(option_env!("FLOWGO_TEST_PACKAGE").ok_or_else(invalid)?);
    let name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(invalid)?;
    let id = name.strip_prefix("deploy-").ok_or_else(invalid)?;
    if id.len() != 32
        || !id.bytes().all(|b| b.is_ascii_hexdigit())
        || dir
            .parent()
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            != Some("target")
        || checked_bytes(&dir, "fixture.id")? != id.as_bytes()
    {
        return Err(invalid());
    }
    Ok(Folders {
        local: dir.join("Local"),
        menu: Some(dir.join("TestMenu")),
    })
}

fn checked_bytes(dir: &Path, name: &str) -> io::Result<Vec<u8>> {
    let file = ScopedFile::open(dir, &directory_identity(dir)?, &dir.join(name))?;
    let mut data = vec![];
    file.take(4097).read_to_end(&mut data)?;
    if data.len() > 4096 {
        return Err(invalid());
    }
    Ok(data)
}

fn version(raw: &str) -> io::Result<[u32; 3]> {
    let mut parts = raw.split('.');
    let mut version = [0; 3];
    for n in &mut version {
        let part = parts.next().ok_or_else(invalid)?;
        *n = part.parse::<u32>().map_err(|_| invalid())?;
        if part != n.to_string() {
            return Err(invalid());
        }
    }
    if parts.next().is_some() || (!FIXTURE && raw != env!("CARGO_PKG_VERSION")) {
        return Err(invalid());
    }
    Ok(version)
}

#[cfg(feature = "installer-fixture")]
fn publisher() -> Option<[u8; 384]> {
    let digits = option_env!("FLOWGO_TEST_PUBLISHER")?;
    if digits.len() != 768 || !digits.is_ascii() {
        return None;
    }
    let mut key = [0u8; 384];
    for (byte, pair) in key.iter_mut().zip(digits.as_bytes().as_chunks::<2>().0) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(key)
}

#[cfg(not(feature = "installer-fixture"))]
fn publisher() -> Option<[u8; 384]> {
    flowgo_storage::update::PUBLISHER.copied()
}

#[cfg(not(feature = "installer-fixture"))]
fn clear_startup(program: &Path) -> io::Result<()> {
    flowgo_platform::windows::remove_installed_startup(program)
}

// Fixture builds have no path to the real startup registration.
#[cfg(feature = "installer-fixture")]
fn clear_startup(program: &Path) -> io::Result<()> {
    let local = folders()?.local;
    if program != local.join("Programs/flowGo/flowgo.exe") {
        return Err(invalid());
    }
    let sample = "TestStartup";
    let expected = format!("\"{}\" --background", program.display());
    match checked_bytes(&local, sample) {
        Ok(bytes) if bytes == expected.as_bytes() => std::fs::remove_file(local.join(sample)),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn run() -> io::Result<u8> {
    require_unelevated()?;
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [operation, label, package] = args.as_slice() else {
        return Err(invalid());
    };
    let op = operation.to_str().ok_or_else(invalid)?;
    // Check the build pairing before resolving any real user folder.
    let op = match (FIXTURE, op.strip_prefix("fixture-")) {
        (true, Some(op)) => op,
        (false, None) => op,
        _ => return Err(invalid()),
    };
    let version = version(label.to_str().ok_or_else(invalid)?)?;
    let folders = folders()?;
    let executable = env::current_exe()?;
    let source = executable.parent().ok_or_else(invalid)?;
    directory_identity(source)?;
    // The first preview can be cancelled without creating any app directories.
    let fresh = op == "preview"
        && !folders.local.join("flowGo").try_exists()?
        && !folders.local.join("Programs/flowGo").try_exists()?;
    let mut session = if fresh {
        None
    } else {
        Some(Deployment::open(&folders.local)?)
    };
    let (current, previous) = if let Some(deployment) = &session {
        (deployment.current()?, deployment.previous()?)
    } else {
        (None, None)
    };
    let state = serde_json::to_vec(&(&current, &previous))?;
    if op == "preview" {
        let show = |r: &Option<Release>| r.as_ref().map(Release::label).unwrap_or_default();
        let rollback =
            matches!((&current,&previous),(Some(live),Some(old)) if old.version < live.version);
        let ini = format!(
            "[versions]\r\ncurrent={}\r\nprevious={}\r\nrollback={}\r\n",
            show(&current),
            show(&previous),
            u8::from(rollback)
        );
        File::create_new(source.join("summary.ini"))?.write_all(ini.as_bytes())?;
        File::create_new(source.join("preview.json"))?.write_all(&state)?;
        return Ok(0);
    }
    let deployment = session.as_mut().ok_or_else(invalid)?;
    if checked_bytes(source, "preview.json")? != state {
        return Err(invalid());
    }
    match op {
        "install" | "install-menu" => {
            if current.as_ref().is_some_and(|r| r.version >= version) {
                return Ok(17);
            }
            let program = option_env!("FLOWGO_PACKAGE_PROGRAM").ok_or_else(invalid)?;
            let notices = option_env!("FLOWGO_PACKAGE_NOTICES").ok_or_else(invalid)?;
            let verified = if let Some(prior) = &current {
                use flowgo_storage::update::{self, Channel};
                let channel = if FIXTURE {
                    Channel::Preview
                } else {
                    update::release_channel()
                };
                let Ok(review) = update::check(
                    Path::new(package),
                    prior.version,
                    channel,
                    publisher().as_ref(),
                    || true,
                ) else {
                    return Ok(15);
                };
                if !review.matches_payload(version, program, notices) {
                    return Ok(15);
                }
                Some(review)
            } else {
                None
            };
            let bundle = Bundle::from_installer(source, version, program, notices)?;
            deployment.install(current.as_ref(), bundle)?;
            drop(verified);
            if op == "install-menu"
                && current.is_none()
                && !folders.menu.is_some_and(|menu| {
                    deployment
                        .add_shortcut(&menu, &source.join("flowGo.lnk"))
                        .is_ok()
                })
            {
                return Ok(16);
            }
        }
        "rollback" => {
            if !FIXTURE {
                return Ok(15);
            }
            let live = current
                .filter(|r| r.version == version)
                .ok_or_else(invalid)?;
            deployment.rollback(&live, &previous.ok_or_else(invalid)?)?;
        }
        "keep" | "cache" | "data" => {
            let cleanup = match op {
                "keep" => Cleanup::Keep,
                "cache" => Cleanup::Cache,
                _ => Cleanup::Data,
            };
            let live = current
                .filter(|r| r.version == version)
                .ok_or_else(invalid)?;
            deployment.uninstall(
                &live,
                cleanup,
                flowgo_files::clear_offline_cache,
                clear_startup,
            )?;
            if !folders
                .menu
                .is_some_and(|menu| deployment.remove_shortcut(&menu).is_ok())
            {
                return Ok(16);
            }
        }
        _ => return Err(invalid()),
    }
    Ok(0)
}

fn main() -> ExitCode {
    run()
        .unwrap_or_else(|e| match e.kind() {
            io::ErrorKind::WouldBlock => 10,
            io::ErrorKind::InvalidData
            | io::ErrorKind::InvalidInput
            | io::ErrorKind::AlreadyExists => 11,
            io::ErrorKind::Unsupported => 12,
            io::ErrorKind::PermissionDenied => 13,
            _ => 14,
        })
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions_are_canonical_and_production_builds_are_pinned() {
        assert!(version(env!("CARGO_PKG_VERSION")).is_ok());
        for invalid in [
            "",
            "1.2",
            "0.1.00",
            "0.-1.0",
            "0.+1.0",
            "1.1.1.1",
            "0.1.0-beta",
            "4294967296.1.1",
        ] {
            assert!(version(invalid).is_err());
        }
        assert_eq!(version("66.77.88").is_ok(), FIXTURE);
    }
}

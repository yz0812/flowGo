//! Private NSIS entry point. No path, command or file name comes from arguments.
#![forbid(unsafe_code)]
#![windows_subsystem = "windows"]

use flowgo_platform::windows::{ScopedFile, directory_identity, require_unelevated};
use flowgo_storage::Store;
use flowgo_storage::deployment::{Bundle, Cleanup, Deployment, Release, validate_install_dir};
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
    desktop: Option<PathBuf>,
}

impl Folders {
    fn default_dir(&self) -> PathBuf {
        self.local.join("Programs").join("flowGo")
    }

    #[cfg(feature = "installer-fixture")]
    fn custom_dir(&self) -> PathBuf {
        self.local
            .with_file_name("Custom Path")
            .join("中文目录")
            .join("flowGo")
    }

    fn destination(&self, source: &Path) -> io::Result<PathBuf> {
        let bytes = checked_bytes(source, "destination.txt")?;
        let bytes = bytes.strip_prefix(&[0xff, 0xfe]).ok_or_else(invalid)?;
        let (pairs, tail) = bytes.as_chunks::<2>();
        if !tail.is_empty() || pairs.is_empty() || pairs.len() > 200 {
            return Err(invalid());
        }
        let path = char::decode_utf16(pairs.iter().copied().map(u16::from_le_bytes))
            .collect::<Result<String, _>>()
            .map_err(|_| invalid())?;
        if path.chars().any(char::is_control) {
            return Err(invalid());
        }
        let target = PathBuf::from(path);
        #[cfg(feature = "installer-fixture")]
        if target != self.default_dir() && target != self.custom_dir() {
            return Err(invalid());
        }
        validate_install_dir(&self.local, &target)?;
        Ok(target)
    }

    fn open(&self) -> io::Result<Deployment> {
        #[cfg(feature = "installer-fixture")]
        return Deployment::open_scoped(&self.local, &self.custom_dir());
        #[cfg(not(feature = "installer-fixture"))]
        Deployment::open(&self.local)
    }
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
        desktop: known_folder(KnownFolder::Desktop).map(PathBuf::from),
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
        desktop: Some(dir.join("TestDesktop")),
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
    let dirs = folders()?;
    if program != dirs.default_dir().join("flowgo.exe")
        && program != dirs.custom_dir().join("flowgo.exe")
    {
        return Err(invalid());
    }
    let local = dirs.local;
    let sample = "TestStartup";
    let expected = format!("\"{}\" --background", program.display());
    match checked_bytes(&local, sample) {
        Ok(bytes) if bytes == expected.as_bytes() => std::fs::remove_file(local.join(sample)),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn save_startup(folders: &Folders, deployment: &Deployment, choices: &Choices) -> io::Result<()> {
    let store = Store::new(&folders.local.join("flowGo"));
    let mut prefs = store.load_or_else(flowgo_app::new_desktop_preferences)?;
    if !choices.startup && (prefs.onboarded || prefs.run_as_admin == choices.admin) {
        return Ok(());
    }
    if !prefs.onboarded {
        prefs.run_as_admin = choices.admin;
    }
    if !choices.startup {
        return store.save(&prefs);
    }
    let program = deployment.install_dir().join("flowgo.exe");
    #[cfg(not(feature = "installer-fixture"))]
    flowgo_platform::windows::enable_installed_startup(&program)?;
    #[cfg(feature = "installer-fixture")]
    File::create_new(folders.local.join("TestStartup"))?
        .write_all(format!("\"{}\" --background", program.display()).as_bytes())?;
    prefs.autostart = true;
    if let Err(err) = store.save(&prefs) {
        clear_startup(&program)?;
        return Err(err);
    }
    Ok(())
}

/// The four independent checkboxes are passed as bits, never as paths or commands.
struct Choices {
    menu: bool,
    desktop: bool,
    startup: bool,
    admin: bool,
}

impl Choices {
    fn parse(op: &str) -> io::Result<Self> {
        let flags = op.strip_prefix("install-").ok_or_else(invalid)?;
        let [menu, desktop, startup, admin] = flags.as_bytes() else {
            return Err(invalid());
        };
        if !flags.bytes().all(|b| matches!(b, b'0' | b'1')) {
            return Err(invalid());
        }
        Ok(Self {
            menu: *menu == b'1',
            desktop: *desktop == b'1',
            startup: *startup == b'1',
            admin: *admin == b'1',
        })
    }

    fn apply(&self, dirs: &Folders, deployment: &Deployment, source: &Path) -> u8 {
        let link = source.join("flowGo.lnk");
        let menu_ok = !self.menu
            || dirs
                .menu
                .as_ref()
                .is_some_and(|dir| deployment.add_shortcut(dir, &link).is_ok());
        let desktop_ok = !self.desktop
            || dirs
                .desktop
                .as_ref()
                .is_some_and(|dir| deployment.add_desktop_shortcut(dir, &link).is_ok());
        let startup_ok = save_startup(dirs, deployment, self).is_ok();
        match (menu_ok && desktop_ok, startup_ok) {
            (true, true) => 0,
            (false, true) => 16,
            (true, false) => 20,
            (false, false) => 21,
        }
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
    if op == "validate" {
        return Ok(if folders.destination(source).is_ok() {
            0
        } else {
            19
        });
    }
    // The first preview can be cancelled without creating any app directories.
    let fresh = op == "preview"
        && !folders.local.join("flowGo").try_exists()?
        && !folders.default_dir().try_exists()?;
    let mut session = if fresh { None } else { Some(folders.open()?) };
    let (current, previous) = if let Some(deployment) = &session {
        (deployment.current()?, deployment.previous()?)
    } else {
        (None, None)
    };
    let directory = session
        .as_ref()
        .map_or_else(|| folders.default_dir(), |d| d.install_dir().to_owned());
    let state = serde_json::to_vec(&(&current, &previous, &directory))?;
    if op == "preview" {
        let show = |r: &Option<Release>| r.as_ref().map(Release::label).unwrap_or_default();
        let rollback =
            matches!((&current,&previous),(Some(live),Some(old)) if old.version < live.version);
        let ini = format!(
            "\u{feff}[versions]\r\ncurrent={}\r\nprevious={}\r\nrollback={}\r\ndirectory={}\r\n",
            show(&current),
            show(&previous),
            u8::from(rollback),
            directory.display()
        );
        let ini: Vec<u8> = ini.encode_utf16().flat_map(u16::to_le_bytes).collect();
        File::create_new(source.join("summary.ini"))?.write_all(&ini)?;
        File::create_new(source.join("preview.json"))?.write_all(&state)?;
        return Ok(0);
    }
    let deployment = session.as_mut().ok_or_else(invalid)?;
    if checked_bytes(source, "preview.json")? != state {
        return Err(invalid());
    }
    match op {
        op if op == "overwrite" || op == "install" || op.starts_with("install-") => {
            if current.as_ref().is_some_and(|r| r.version > version) {
                return Ok(17);
            }
            let initial = if current.is_none() {
                let choices = Choices::parse(op)?;
                let Ok(target) = folders.destination(source) else {
                    return Ok(19);
                };
                Some((target, choices))
            } else if matches!(op, "install" | "overwrite") {
                None
            } else {
                return Err(invalid());
            };
            let program = option_env!("FLOWGO_PACKAGE_PROGRAM").ok_or_else(invalid)?;
            let notices = option_env!("FLOWGO_PACKAGE_NOTICES").ok_or_else(invalid)?;
            let key = publisher();
            let verified = if op == "overwrite" {
                // Local manual installs still verify the pinned payload below.
                if current.is_none() || (!FIXTURE && key.is_some()) {
                    return Ok(15);
                }
                None
            } else if current.is_some() || key.is_some() {
                use flowgo_storage::update::{self, Channel};
                let channel = if FIXTURE {
                    Channel::Preview
                } else {
                    update::release_channel()
                };
                let Ok(review) = update::check_install(
                    Path::new(package),
                    current.as_ref().map_or([0; 3], |prior| prior.version),
                    channel,
                    key.as_ref(),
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
            if let Some((target, choices)) = initial {
                deployment.install_at(&target, bundle)?;
                return Ok(choices.apply(&folders, deployment, source));
            }
            deployment.install(current.as_ref(), bundle)?;
            drop(verified);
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
            let menu_ok = folders
                .menu
                .is_some_and(|menu| deployment.remove_shortcut(&menu).is_ok());
            let desktop_ok = folders
                .desktop
                .is_some_and(|dir| deployment.remove_desktop_shortcut(&dir).is_ok());
            if !menu_ok || !desktop_ok {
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
    fn setup_choices_are_independent_and_strictly_bounded() {
        for bits in 0..16 {
            let flags = format!("{bits:04b}");
            let choice = Choices::parse(&format!("install-{flags}")).unwrap();
            assert_eq!(choice.menu, flags.starts_with('1'));
            assert_eq!(choice.desktop, flags.as_bytes()[1] == b'1');
            assert_eq!(choice.startup, flags.as_bytes()[2] == b'1');
            assert_eq!(choice.admin, flags.ends_with('1'));
        }
        for op in [
            "install",
            "install-menu",
            "install-10",
            "install-101",
            "install-10110",
            "install-101x",
            "install-10x",
        ] {
            assert!(Choices::parse(op).is_err());
        }
    }

    #[test]
    fn admin_choice_only_updates_pending_onboarding() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let folders = Folders {
            local: root.path().join("Local"),
            menu: None,
            desktop: None,
        };
        std::fs::create_dir(&folders.local)?;
        let deployment = folders.open()?;
        let store = Store::new(&folders.local.join("flowGo"));
        let load = || store.load_or_else(flowgo_app::new_desktop_preferences);
        let defaults = load()?;
        assert!(defaults.run_as_admin);
        assert!(!defaults.skip_onboarding().run_as_admin);
        let off = Choices::parse("install-1100")?;
        let on = Choices::parse("install-1101")?;
        save_startup(&folders, &deployment, &off)?;
        let mut prefs = load()?;
        assert!(!prefs.run_as_admin && !prefs.autostart);
        save_startup(&folders, &deployment, &on)?;
        assert!(load()?.run_as_admin);
        prefs.onboarded = true;
        store.save(&prefs)?;
        save_startup(&folders, &deployment, &on)?;
        assert!(!load()?.run_as_admin);
        Ok(())
    }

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

//! GitHub supplies the release version and asset digests, never executable paths or arguments.
use super::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
};
use tempfile::TempDir;

const LATEST: &str = "https://api.github.com/repos/yz0812/flowGo/releases/latest";
const DOWNLOAD: &str = "https://github.com/yz0812/flowGo/releases/download";
const MAX: u64 = 40_000_000;
const PROGRAM: &str = "flowgo-portable.exe";
const FILES: [&str; 5] = [
    "THIRD-PARTY.txt",
    "PORTABLE.md",
    "OFL-Inter.txt",
    "OFL-NotoSansSC.txt",
    PROGRAM,
];

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    prerelease: bool,
    draft: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize, Clone)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Offer {
    pub(super) version: String,
    pub(super) portable: bool,
    files: Vec<Asset>,
}

#[cfg(test)]
impl Offer {
    pub(super) fn sample(version: &str, portable: bool) -> Self {
        Self {
            version: version.into(),
            portable,
            files: Vec::new(),
        }
    }
}

pub(crate) enum ResultPage {
    Current(String),
    Available(Offer),
    Installer(TempDir, PathBuf, bool),
    Portable(TempDir),
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn parse(bytes: &[u8], installed: [u32; 3], portable: bool) -> io::Result<ResultPage> {
    let release: Release = serde_json::from_slice(bytes)?;
    let version = release.tag_name.strip_prefix('v').ok_or_else(invalid)?;
    let mut parts = version.split('.');
    let mut number = [0u32; 3];
    for n in &mut number {
        *n = parts
            .next()
            .ok_or_else(invalid)?
            .parse()
            .map_err(|_| invalid())?;
    }
    let [a, b, c] = number;
    if release.draft || release.prerelease || version != format!("{a}.{b}.{c}") {
        return Err(invalid());
    }
    if number <= installed {
        return Ok(ResultPage::Current(version.to_owned()));
    }
    let suffix = if portable {
        "portable.zip"
    } else {
        "setup.exe"
    };
    let name = format!("flowGo-{version}-windows-x64-{suffix}");
    let asset = |name: &str, limit: u64| {
        let mut matches = release.assets.iter().filter(|a| a.name == name);
        let file = matches.next().ok_or_else(invalid)?;
        let hash = file
            .digest
            .as_deref()
            .and_then(|s| s.strip_prefix("sha256:"))
            .ok_or_else(invalid)?;
        if matches.next().is_some()
            || !(1..=limit).contains(&file.size)
            || hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(invalid());
        }
        Ok(file.clone())
    };
    let mut files = vec![asset(&name, MAX)?];
    if !portable
        && release
            .assets
            .iter()
            .any(|a| a.name == format!("{name}.json") || a.name == format!("{name}.sig"))
    {
        files.push(asset(&format!("{name}.json"), 8192)?);
        files.push(asset(&format!("{name}.sig"), 384)?);
    }
    Ok(ResultPage::Available(Offer {
        version: version.into(),
        portable,
        files,
    }))
}

// Use the OS copy and ignore user curl configuration. Bound the pipe even on older curl versions.
fn fetch(url: &str, limit: u64, ticket: &Ticket) -> io::Result<Vec<u8>> {
    let system = windows::known_folder(windows::KnownFolder::System).ok_or_else(invalid)?;
    let mut child = Command::new(Path::new(&system).join("curl.exe"))
        .current_dir(&system)
        .args([
            "-q",
            "--silent",
            "--fail",
            "--location",
            "--max-redirs",
            "4",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            if url == LATEST { "20" } else { "120" },
            "--user-agent",
            concat!("flowGo/", env!("CARGO_PKG_VERSION")),
            "--max-filesize",
        ])
        .arg(limit.to_string())
        .arg(url)
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut data = Vec::new();
    let mut buf = [0; 65536];
    let mut pipe = child.stdout.take().unwrap();
    let read = loop {
        match pipe.read(&mut buf) {
            Ok(0) => break Ok(()),
            Ok(n) if ticket.current() && data.len() + n <= limit as usize => {
                data.extend_from_slice(&buf[..n])
            }
            Ok(_) => break Err(invalid()),
            Err(e) => break Err(e),
        }
    };
    if read.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    read?;
    if !status.success() || !ticket.current() {
        return Err(io::Error::other("GitHub request failed"));
    }
    Ok(data)
}

pub(super) fn check(portable: bool, ticket: &Ticket) -> io::Result<ResultPage> {
    parse(&fetch(LATEST, 1_048_576, ticket)?, current(), portable)
}

fn download(offer: &Offer, file: &Asset, ticket: &Ticket) -> io::Result<Vec<u8>> {
    let url = format!("{DOWNLOAD}/v{}/{}", offer.version, file.name);
    let bytes = fetch(&url, file.size, ticket)?;
    let digest = format!("sha256:{:x}", Sha256::digest(&bytes));
    if file.size != bytes.len() as u64 || file.digest.as_ref() != Some(&digest) {
        return Err(invalid());
    }
    Ok(bytes)
}

fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    if path.extension().is_some_and(|s| s == "exe") {
        let mut zone = path.as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        // Removable FAT volumes do not support alternate streams.
        let _ = fs::write(zone, b"[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    Ok(())
}

pub(in crate::desktop) fn cleanup_staged(updates_dir: &Path) {
    let Ok(entries) = fs::read_dir(updates_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let is_staged = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("flowGo-"));
        if is_staged && fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
            let _ = fs::remove_dir_all(&path);
        }
    }
}

pub(super) fn prepare(offer: &Offer, ticket: &Ticket) -> io::Result<ResultPage> {
    prepare_to(offer, None, ticket)
}

pub(super) fn prepare_in(
    offer: &Offer,
    dest_root: &Path,
    ticket: &Ticket,
) -> io::Result<ResultPage> {
    prepare_to(offer, Some(dest_root), ticket)
}

fn prepare_to(offer: &Offer, dest_root: Option<&Path>, ticket: &Ticket) -> io::Result<ResultPage> {
    if offer.portable {
        let exe = std::env::current_exe()?;
        if !exe
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(PROGRAM))
        {
            return Err(invalid());
        }
        let dir = exe.parent().ok_or_else(invalid)?;
        let data = download(offer, &offer.files[0], ticket)?;
        return stage(dir, &data).map(ResultPage::Portable);
    }
    let folder = match dest_root {
        Some(dir) => {
            fs::create_dir_all(dir)?;
            dir.to_path_buf()
        }
        None => windows::known_folder(windows::KnownFolder::Downloads)
            .ok_or_else(invalid)?
            .into(),
    };
    let stage = tempfile::Builder::new()
        .prefix(&format!("flowGo-{}-", offer.version))
        .tempdir_in(folder)?;
    stage_installer(stage, &offer.files, |file| download(offer, file, ticket))
}

fn stage_installer(
    stage: TempDir,
    files: &[Asset],
    mut fetch_asset: impl FnMut(&Asset) -> io::Result<Vec<u8>>,
) -> io::Result<ResultPage> {
    let (installer, companions) = files.split_first().ok_or_else(invalid)?;
    let path = stage.path().join(&installer.name);
    let bytes = fetch_asset(installer)?;
    write(&path, &bytes)?;
    // Only old installers need companion downloads. Both formats still go
    // through update::check before confirmation and again before launch.
    let embedded = update::has_embedded_marker(&bytes);
    if !embedded {
        for file in companions {
            write(&stage.path().join(&file.name), &fetch_asset(file)?)?;
        }
    }
    let has_manifest = embedded || companions.len() == 2;
    Ok(ResultPage::Installer(stage, path, has_manifest))
}

fn stage(dir: &Path, data: &[u8]) -> io::Result<TempDir> {
    let mut zip = zip::ZipArchive::new(io::Cursor::new(data))?;
    if zip.len() > FILES.len() || zip.file_names().any(|name| !FILES.contains(&name)) {
        return Err(invalid());
    }
    let stage = tempfile::Builder::new()
        .prefix("flowGo-update-")
        .tempdir_in(dir)?;
    for name in FILES {
        if name.starts_with("OFL-") && !zip.file_names().any(|n| n == name) {
            continue;
        }
        let file = zip.by_name(name)?;
        let limit = if name.ends_with(".exe") {
            128_000_000
        } else {
            8_000_000
        };
        if !file.is_file() || file.is_symlink() || !(1..=limit).contains(&file.size()) {
            return Err(invalid());
        }
        let size = file.size();
        let mut bytes = Vec::new();
        file.take(size + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != size || (name.ends_with(".exe") && !bytes.starts_with(b"MZ")) {
            return Err(invalid());
        }
        write(&stage.path().join(name), &bytes)?;
    }
    Ok(stage)
}

// Only commit on the UI thread after confirming the ticket is still active.
// On Windows a running image can be renamed but cannot be overwritten.
pub(super) fn replace(stage: TempDir) -> io::Result<PathBuf> {
    let dir = stage.path().parent().ok_or_else(invalid)?;
    let backup = tempfile::Builder::new()
        .prefix("flowGo-backup-")
        .tempdir_in(dir)?;
    let mut moved = Vec::new();
    let mut added = Vec::new();
    let result = (|| -> io::Result<()> {
        for name in FILES {
            if name.starts_with("OFL-") && !stage.path().join(name).try_exists()? {
                continue;
            }
            let old = dir.join(name);
            if old.try_exists()? {
                if !fs::symlink_metadata(&old)?.is_file() {
                    return Err(invalid());
                }
                fs::rename(&old, backup.path().join(name))?;
                moved.push(name);
            } else if name == PROGRAM {
                return Err(invalid());
            }
            fs::rename(stage.path().join(name), &old)?;
            added.push(name);
        }
        Ok(())
    })();
    if let Err(e) = result {
        for name in added.into_iter().rev() {
            let _ = fs::rename(dir.join(name), stage.path().join(name));
        }
        for name in moved.into_iter().rev() {
            let _ = fs::rename(backup.path().join(name), dir.join(name));
        }
        let _ = backup.keep();
        return Err(e);
    }
    Ok(backup.keep())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn companion_downloads_are_only_needed_for_legacy_installers() -> io::Result<()> {
        let files = ["setup.exe", "setup.exe.json", "setup.exe.sig"].map(|name| Asset {
            name: name.into(),
            size: 16,
            digest: None,
        });
        for (embedded, offered, expected, has_manifest) in [
            (true, 3, 1, true),
            (true, 1, 1, true),
            (false, 3, 3, true),
            (false, 1, 1, false),
        ] {
            let mut requests = 0;
            let result = stage_installer(tempfile::tempdir()?, &files[..offered], |_| {
                requests += 1;
                Ok(if embedded {
                    b"MZFGOSIG01".to_vec()
                } else {
                    b"MZ".to_vec()
                })
            })?;
            let ResultPage::Installer(_stage, path, found) = result else {
                panic!()
            };
            assert_eq!(requests, expected);
            assert_eq!(found, has_manifest);
            assert!(path.is_file());
            assert_eq!(path.with_added_extension("json").exists(), expected == 3);
            assert_eq!(path.with_added_extension("sig").exists(), expected == 3);
        }
        Ok(())
    }

    #[test]
    fn stable_release_selects_only_the_matching_asset() {
        let asset = |suffix: &str| json!({"name":format!("flowGo-0.10.0-windows-x64-{suffix}"),"size":16,"digest":format!("sha256:{}","f".repeat(64))});
        let mut release = json!({"tag_name":"v0.10.0","draft":false,"prerelease":false,
            "assets":[asset("portable.zip"),asset("setup.exe"),asset("setup.exe.json"),asset("setup.exe.sig")]});
        let check = |doc: &serde_json::Value, portable| {
            parse(doc.to_string().as_bytes(), [0, 9, 9], portable)
        };
        for (portable, n) in [(true, 1), (false, 3)] {
            let ResultPage::Available(item) = check(&release, portable).unwrap() else {
                panic!()
            };
            assert_eq!(item.files.len(), n);
            assert_eq!(item.files[0].name.ends_with("portable.zip"), portable);
        }
        assert!(matches!(
            parse(release.to_string().as_bytes(), [0, 10, 0], false),
            Ok(ResultPage::Current(_))
        ));
        release["assets"][0]["digest"] = json!(null);
        assert!(check(&release, true).is_err());
        release["assets"].as_array_mut().unwrap().pop();
        assert!(check(&release, false).is_err());
        release["assets"].as_array_mut().unwrap().pop();
        assert!(check(&release, false).is_ok());
        release["prerelease"] = json!(true);
        assert!(check(&release, false).is_err());
        release["prerelease"] = json!(false);
        release["tag_name"] = json!("v0.10.0/../other");
        assert!(check(&release, false).is_err());
    }

    #[test]
    fn portable_replacement_backs_up_and_rolls_back_partial_changes() -> io::Result<()> {
        for fail in [false, true] {
            let dir = tempfile::tempdir()?;
            let root = dir.path();
            let temp = tempfile::tempdir_in(root)?;
            fs::write(root.join("flowgo-display.json"), b"settings")?;
            for name in FILES {
                fs::write(root.join(name), b"old")?;
                if !fail || name != PROGRAM {
                    fs::write(temp.path().join(name), b"new")?;
                }
            }
            let result = replace(temp);
            assert_eq!(result.is_err(), fail);
            for name in FILES {
                if let Ok(ref backup) = result {
                    assert_eq!(fs::read(backup.join(name))?, b"old");
                }
                assert_eq!(
                    fs::read(root.join(name))?,
                    if fail { b"old" } else { b"new" }
                );
            }
            assert_eq!(fs::read(root.join("flowgo-display.json"))?, b"settings");
        }
        Ok(())
    }

    #[test]
    fn portable_can_replace_a_running_image() -> io::Result<()> {
        // Run only a copy of this test harness, never a downloaded executable.
        if std::env::var_os("FLOWGO_TEST_PORTABLE_CHILD").is_some() {
            io::stdin().read_exact(&mut [0; 1])?;
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let old = dir.path().join(PROGRAM);
        fs::copy(std::env::current_exe()?, &old)?;
        let temp = tempfile::tempdir_in(dir.path())?;
        for name in FILES {
            fs::write(temp.path().join(name), b"replacement")?;
        }
        let mut child = Command::new(&old)
            .arg("portable_can_replace_a_running_image")
            .env("FLOWGO_TEST_PORTABLE_CHILD", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .creation_flags(0x08000000)
            .spawn()?;
        let result = replace(temp);
        child.stdin.take().unwrap().write_all(b"x")?;
        assert!(child.wait()?.success());
        assert!(result?.join(PROGRAM).is_file());
        assert_eq!(fs::read(old)?, b"replacement");
        Ok(())
    }

    #[test]
    #[ignore = "live GitHub release and both Windows artifacts, no execution"]
    fn github_artifacts_match_digests_and_portable_layout() -> io::Result<()> {
        let ticket = Generation::default().begin();
        let data = fetch(LATEST, 1_048_576, &ticket)?;
        for portable in [true, false] {
            let ResultPage::Available(offer) = parse(&data, [0; 3], portable)? else {
                panic!()
            };
            let bytes = download(&offer, &offer.files[0], &ticket)?;
            if portable {
                let dir = tempfile::tempdir()?;
                let prepared = stage(dir.path(), &bytes)?;
                for name in FILES {
                    assert!(name.starts_with("OFL-") || prepared.path().join(name).is_file());
                }
            } else {
                assert!(bytes.starts_with(b"MZ"));
            }
        }
        Ok(())
    }
}

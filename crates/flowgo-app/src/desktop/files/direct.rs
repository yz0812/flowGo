//! One explicitly typed path and at most one level of local completions.
//! This never creates a Root, Hit or Page, even when the path is indexed.
use super::*;
use flowgo_core::Glyph;
use std::{env, fs, os::windows::fs::MetadataExt, path::Path, time::Duration};

const MAX_ROWS: usize = 16;
const MAX_SCAN: usize = 2048;
const BUDGET: Duration = Duration::from_millis(250);
// FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE. Looking up names
// must not follow a junction or recall an offline file.
const SKIP_ATTRIBUTES: u32 = 0x400 | 0x1000;

pub(in crate::desktop) struct Reply {
    input: String,
    expanded: Option<String>,
    items: Vec<Target>,
    partial: bool,
}

/// Expand only a leading directory token. Never interpret arguments, scripts,
/// arbitrary shell names or a second variable from the expansion.
fn expand(input: &str) -> Option<String> {
    let input = if let Some(rest) = input.strip_prefix('"') {
        rest.strip_suffix('"')?
    } else {
        input
    };
    if input.len() > 4096 || input.chars().any(char::is_control) {
        return None;
    }
    let text = input.replace('/', "\\");
    let (head, suffix) = text.split_at(text.find('\\').unwrap_or(text.len()));
    let base = if head == "~" {
        env::var("USERPROFILE").ok()?
    } else if head.eq_ignore_ascii_case("shell:startup") {
        windows::known_folder(windows::KnownFolder::Startup)?
    } else if let Some(var) = head.strip_prefix('%') {
        let var = var.strip_suffix('%')?;
        if var.is_empty()
            || !var
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '(' | ')'))
        {
            return None;
        }
        env::var(var).ok()?
    } else {
        head.to_owned()
    };
    let mut path = base.replace('/', "\\");
    if !suffix.is_empty() && path.ends_with('\\') {
        path.pop();
    }
    path.push_str(suffix);
    let [drive, b':', b'\\', ..] = path.as_bytes() else {
        return None;
    };
    // Check raw components before Path can normalize "." and extra separators.
    if !drive.is_ascii_alphabetic()
        || path.chars().count() > 1024
        || path.chars().any(char::is_control)
        || path.contains(r"\\")
        || path[3..]
            .split('\\')
            .any(|name| name.ends_with([' ', '.']) || name.encode_utf16().count() > 255)
        || !windows::fixed_path(Path::new(&path))
    {
        return None;
    }
    Some(path)
}

fn inspect(path: &Path) -> io::Result<Target> {
    if !windows::fixed_path(path) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // Check ancestors before probing even the leaf. A junction may point off-disk.
    let parent = path.parent().map(windows::directory_identity).transpose()?;
    let meta = fs::symlink_metadata(path)?;
    if meta.file_attributes() & SKIP_ATTRIBUTES != 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let (glyph, destination, id) = if meta.is_dir() {
        (
            Glyph::Folder,
            Destination::Folder(path.into()),
            windows::directory_identity(path)?,
        )
    } else if meta.is_file() {
        (
            Glyph::File,
            Destination::Document(path.into()),
            windows::file_identity(path)?,
        )
    } else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let title = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_str()
        .ok_or(io::ErrorKind::InvalidInput)?;
    Ok(Target::new(
        format!(
            "temporary:path:{}:{id}",
            parent.as_deref().unwrap_or_default()
        ),
        title,
        glyph,
        destination,
        "",
    ))
}

impl Reply {
    fn query(input: String, ticket: &Ticket) -> Self {
        let mut reply = Self {
            expanded: ticket.current().then(|| expand(&input)).flatten(),
            input,
            items: Vec::new(),
            partial: false,
        };
        if let Some(expanded) = &reply.expanded {
            reply.partial = lookup(expanded, ticket, &mut reply.items);
        }
        reply
    }

    fn verify(&self, input: &str, item: &Target) -> bool {
        self.input == input
            && self.items.contains(item)
            && self.expanded.is_some()
            && self.expanded == expand(input)
            && item
                .destination
                .path()
                .is_some_and(|path| inspect(path).as_ref().ok() == Some(item))
    }
}

/// Return whether the bounded enumeration left possible matches undisplayed.
fn lookup(expanded: &str, ticket: &Ticket, items: &mut Vec<Target>) -> bool {
    if !ticket.current() {
        return true;
    }
    let list = expanded.ends_with('\\');
    let path = Path::new(if list && expanded.len() > 3 {
        &expanded[..expanded.len() - 1]
    } else {
        expanded
    });
    let (dir, prefix) = match inspect(path) {
        Ok(item) => {
            if list && !matches!(item.destination, Destination::Folder(_)) {
                return false;
            }
            items.push(item);
            if !list {
                return false;
            }
            (path, String::new())
        }
        Err(e) if !list && e.kind() == io::ErrorKind::NotFound => {
            let Some((dir, name)) = path.parent().zip(path.file_name()) else {
                return false;
            };
            (dir, name.to_string_lossy().to_lowercase())
        }
        Err(_) => return false,
    };
    if !ticket.current() {
        return true;
    }
    if windows::directory_identity(dir).is_err() {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    let mut matches = Vec::new();
    let mut scanned = 0;
    for entry in entries.take(MAX_SCAN) {
        if !ticket.current() {
            return true;
        }
        scanned += 1;
        let Ok(entry) = entry else { continue };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let key = name.to_lowercase();
        if !key.starts_with(&prefix) || name.chars().any(char::is_control) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.file_attributes() & SKIP_ATTRIBUTES == 0 {
            matches.push((!meta.is_dir(), key, entry.path()));
        }
    }
    matches.sort_unstable();
    for (_, _, candidate) in matches {
        if items.len() == MAX_ROWS || !ticket.current() {
            return true;
        }
        if candidate
            .to_str()
            .is_some_and(|s| s.chars().count() <= 1024)
            && let Ok(item) = inspect(&candidate)
        {
            items.push(item);
        }
    }
    scanned == MAX_SCAN
}

impl Desktop {
    pub(in crate::desktop) fn has_current_path(&self) -> bool {
        self.file_ops.direct.as_ref().is_some_and(|reply| {
            route(&self.launcher.effective_query(), &self.prefs) == Route::Path(&reply.input)
        })
    }

    pub(super) fn query_path(&mut self, ticket: Ticket, input: String) {
        let Some(port) = self.port.clone() else {
            self.launcher.results.source = None;
            self.launcher.results.warning = Some(tr("文件检索尚未就绪").into());
            return;
        };
        let worker = &mut self.file_ops.mixed.files;
        if worker
            .submit(port, ticket, move |ticket| {
                let timed = ticket.clone().until(Instant::now() + BUDGET);
                Answer::Path(Box::new(Reply::query(input, &timed)))
            })
            .is_err()
        {
            self.launcher.results.source = None;
            self.launcher.results.warning = Some(tr("无法启动文件检索").into());
        }
    }

    pub(super) fn accept_path(&mut self, reply: Reply) {
        if !self.active
            || route(&self.launcher.effective_query(), &self.prefs) != Route::Path(&reply.input)
        {
            return;
        }
        let source = match (language::english(), reply.partial) {
            (true, true) => "Partial results · Tab to complete",
            (true, false) => "Tab complete · Ctrl+Enter locate · Ctrl+Shift+C copy path",
            (false, true) => "仅显示部分结果 · Tab 补全",
            (false, false) => "Tab 补全 · Ctrl+Enter 定位 · Ctrl+Shift+C 复制路径",
        };
        let completed = self.launcher.accept_path_results(Results {
            source: Some(source),
            items: reply.items.clone(),
            warning: reply.expanded.is_none().then(|| {
                if language::english() {
                    "Enter a valid path on a local fixed drive."
                } else {
                    "请输入本机固定磁盘上的有效路径。"
                }
                .into()
            }),
            ..Default::default()
        });
        if completed {
            self.refresh(false);
        } else {
            self.file_ops.direct = Some(reply);
        }
    }

    pub(in crate::desktop) fn path_action(
        &mut self,
        ui: &mut Ui<'_>,
        item: &Target,
        action: Action,
    ) -> Result<(), String> {
        let stale = tr("目标已变化，请重新选择。");
        let input = self.launcher.effective_query();
        let Route::Path(text) = route(&input, &self.prefs) else {
            return Err(stale.into());
        };
        if !self.active
            || !matches!(action, Action::Open | Action::Copy | Action::Locate)
            || !self
                .file_ops
                .direct
                .as_ref()
                .is_some_and(|r| r.verify(text, item))
        {
            return Err(stale.into());
        }
        // A drive root is its own location.
        let action = if action == Action::Locate
            && item.destination.path().and_then(Path::parent).is_none()
        {
            Action::Open
        } else {
            action
        };
        match flowgo_actions::prepare(item, action, &[])
            .map_err(|_| tr("操作失败，请检查目标与参数"))?
        {
            flowgo_actions::Prepared::Immediate(Outcome::Copy(value)) => {
                ui.copy_text(value);
                self.launcher.close_menu();
                self.finish_open(ui, item, false);
            }
            flowgo_actions::Prepared::Immediate(_) => {
                self.launcher.close_menu();
                self.finish_open(ui, item, false);
            }
            flowgo_actions::Prepared::Launch(pending) => {
                self.launcher.close_menu();
                self.finish_open(ui, item, false);
                self.dispatch_pending(pending, "操作失败，请检查目标与参数")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(input: &str) -> Reply {
        Reply::query(input.into(), &Generation::default().begin())
    }

    #[test]
    fn drive_and_directory_tokens_expand_without_interpreting_a_command() {
        let profile = env::var("USERPROFILE").unwrap();
        assert_eq!(expand("~"), Some(profile.clone()));
        assert_eq!(expand("~/Desktop"), Some(format!(r"{profile}\Desktop")));
        for key in ["userprofile", "APPDATA", "localappdata", "TEMP"] {
            let dir = env::var(key).unwrap();
            let expected = windows::fixed_path(Path::new(&dir)).then_some(dir);
            assert_eq!(expand(&format!("%{key}%")), expected);
        }
        let startup = windows::known_folder(windows::KnownFolder::Startup)
            .filter(|path| windows::fixed_path(Path::new(path)));
        assert_eq!(expand("SHELL:Startup"), startup);
        let root = env::temp_dir().ancestors().last().unwrap().to_owned();
        let root = root.to_str().unwrap();
        let results = search(root);
        assert_eq!(
            results.items[0].destination,
            Destination::Folder(root.into())
        );
    }

    #[test]
    fn no_partial_completion_for_unsafe_paths_or_unknown_shell_names() {
        for bad in [
            r"\\server\share",
            "//server/share",
            r"\\?\C:\",
            r"\\.\C:\",
            r"\rooted",
            r"C:relative",
            "C:",
            r"C:\..\work",
            r"C:\.\work",
            r"C:\dir\\sub",
            "C:/bad. ",
            r"C:\file:ads",
            "C:\\foo\0bar",
            r"C:\a?",
            r"C:\*.rs",
            r"C:\con.txt",
            r"C:\LPT1",
            r"C:\NUL",
            r#"C:\bad"name"#,
            r#""C:\file" --flag"#,
            "shell:AppsFolder",
            "shell:startup extra",
            "%TEMP%more",
            "%TEMP",
            "%FLOWGO_TEST_MISSING_PATH%",
            r"%TEMP%\..\work",
            "~/../file",
            "https://example.invalid/",
        ] {
            assert!(expand(bad).is_none(), "{bad:?}");
        }
        assert!(expand(&format!("C:/{}", "x".repeat(256))).is_none());
    }

    #[test]
    fn completions_are_shallow_bounded_and_cancellable() -> io::Result<()> {
        let dir = env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&dir)?;
        let folder = dir.join("Meet 项目");
        fs::create_dir(&folder)?;
        fs::write(folder.join("meeting-inside.txt"), [])?;
        for n in 0..MAX_ROWS {
            fs::write(dir.join(format!("meeting-{n:02}.txt")), [])?;
        }
        let prefix = dir.join("mEe");
        let result = search(prefix.to_str().unwrap());
        assert!(result.partial);
        assert_eq!(result.items.len(), MAX_ROWS);
        assert_eq!(result.items[0].destination, Destination::Folder(folder));
        assert_eq!(result.items[1].title, "meeting-00.txt");
        assert!(
            result
                .items
                .iter()
                .all(|t| t.destination.path().unwrap().parent() == Some(dir.as_path()))
        );
        let listing = search(&format!("{}\\", dir.display()));
        assert_eq!(listing.items[0].destination.path(), Some(dir.as_path()));
        assert_eq!(listing.items[1].title, "Meet 项目");
        let generation = Generation::default();
        let old = generation.begin();
        generation.cancel();
        assert!(Reply::query(listing.input.clone(), &old).items.is_empty());
        let expired = generation.begin().until(Instant::now());
        assert!(Reply::query(listing.input, &expired).items.is_empty());
        fs::remove_dir_all(dir)
    }

    #[test]
    fn launch_rechecks_the_exact_input_row_and_live_object() -> io::Result<()> {
        let dir = env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&dir)?;
        let file = dir.join("中文 -- 100%.txt");
        fs::write(&file, b"one")?;
        let input = format!("\"{}\"", file.display());
        let found = search(&input);
        assert_eq!(found.items.len(), 1);
        let target = &found.items[0];
        assert!(!target.persistent() && !target.configurable);
        assert!(found.verify(&input, target));
        assert!(!found.verify(file.to_str().unwrap(), target));
        let mut forged = target.clone();
        forged.destination = Destination::Folder(dir.clone());
        assert!(!found.verify(&input, &forged));
        assert_eq!(
            perform(target, Action::Copy, &[])?,
            Outcome::Copy(file.display().to_string())
        );
        fs::rename(&file, dir.join("old.txt"))?;
        fs::write(&file, b"two")?;
        assert!(!found.verify(&input, target));
        assert!(search(&format!("{}\\", file.display())).items.is_empty());
        fs::remove_dir_all(dir)
    }

    #[test]
    fn directory_replacement_invalidates_the_original_selection() -> io::Result<()> {
        let dir = env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&dir)?;
        let child = dir.join("sub");
        fs::create_dir(&child)?;
        let input = child.to_str().unwrap();
        let found = search(input);
        let row = &found.items[0];
        assert!(found.verify(input, row));
        fs::rename(&child, dir.join("original"))?;
        fs::create_dir(&child)?;
        assert!(!found.verify(input, row));
        fs::remove_dir_all(dir)
    }

    #[test]
    fn direct_results_cannot_grant_index_access_or_replace_another_query() -> io::Result<()> {
        let dir = env::temp_dir().join(Operation::begin().id());
        fs::create_dir(&dir)?;
        let mut desktop = Desktop::new(
            dir.clone(),
            Log::open(dir.join("logs")),
            Store::new(&dir),
            Preferences::default(),
            None,
            None,
        );
        desktop.active = true;
        desktop.prefs.files.enabled = false;
        let input = dir.to_str().unwrap();
        desktop.launcher.prefill("@unknown".into());
        desktop.accept_path(search(input));
        assert!(desktop.file_ops.direct.is_none());
        desktop.launcher.prefill(input.to_owned());
        desktop.accept_path(search(input));
        let item = &desktop.launcher.results.items[0];
        assert!(item.id.starts_with("temporary:path:"));
        assert!(desktop.launcher.results.directory.is_none());
        assert!(desktop.file_ops.quick.is_none());
        assert!(desktop.prefs.files.roots.is_empty());
        assert!(verify_directory_target(&desktop.prefs, input, item).is_err());
        desktop.refresh(true);
        assert!(desktop.has_current_path());
        assert_eq!(desktop.launcher.results.items.len(), 1);
        desktop.file_ops.hide();
        assert!(desktop.file_ops.direct.is_none());
        drop(desktop);
        fs::remove_dir_all(dir)
    }
}

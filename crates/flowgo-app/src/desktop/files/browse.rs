use super::*;
use flowgo_ui::browse::{Location, Navigation};

const UNAVAILABLE: &str = "文件夹已移动、被替换或不在授权范围内，请返回上一级。";

/// Only replay a filter and page if the parent still has the same identity.
fn restore_parent(parents: &mut Vec<Request>, request: Request) -> Request {
    if let Some(previous) = parents.pop()
        && previous.root == request.root
        && previous.folder == request.folder
    {
        return previous;
    }
    parents.clear();
    request
}

impl Desktop {
    fn browse_root(&self, id: &str) -> Result<Root, String> {
        self.prefs
            .files
            .roots
            .iter()
            .find(|r| self.prefs.files.enabled && r.identity == id)
            .cloned()
            .ok_or_else(|| tr(UNAVAILABLE).into())
    }
    fn folder_target(&self, quick: bool, index: usize) -> Result<(Root, PathBuf), String> {
        let ops = &self.file_ops;
        let hit = if quick {
            let item = self
                .launcher
                .results
                .items
                .get(index)
                .ok_or(tr(UNAVAILABLE))?;
            if let Some(Directory::Open(root)) = &self.launcher.results.directory
                && root.launcher_target() == *item
            {
                verify_directory_target(&self.prefs, &self.launcher.effective_query(), item)?;
                return Ok((root.clone(), PathBuf::new()));
            }
            ops.quick
                .as_ref()
                .and_then(|p| p.items.iter().find(|h| h.as_target() == *item))
        } else {
            ops.browser.hit(index)
        };
        let hit = hit.filter(|h| h.entry.directory).ok_or(tr(UNAVAILABLE))?;
        let root = self.browse_root(&hit.root)?;
        self.files.verify_hit(hit).map_err(|_| tr(UNAVAILABLE))?;
        let path = hit
            .path
            .strip_prefix(&root.path)
            .map_err(|_| tr(UNAVAILABLE))?;
        Ok((root, path.into()))
    }
    fn leave_folder(&mut self, quick: bool) {
        if quick {
            let (text, wanted) = self.launcher.origin.take().unwrap_or_default();
            self.launcher.prefill(text);
            self.refresh(false);
            self.file_ops.previous = wanted;
        } else {
            let browser = &mut self.file_ops.browser;
            let (request, wanted) = browser.origin.take().unwrap_or_default();
            browser.begin(request, wanted);
            self.query_files(false);
        }
    }
    pub(in crate::desktop) fn navigate(
        &mut self,
        quick: bool,
        nav: Navigation,
    ) -> Result<(), String> {
        let (root, relative, wanted) = match nav {
            Navigation::Exit => {
                self.leave_folder(quick);
                return Ok(());
            }
            Navigation::Page(offset) => {
                let location = self
                    .launcher
                    .location
                    .as_mut()
                    .filter(|l| quick && offset < l.total)
                    .ok_or(tr(UNAVAILABLE))?;
                location.offset = offset;
                self.refresh(false);
                return Ok(());
            }
            Navigation::Up => {
                let (id, folder) = if quick {
                    let loc = self.launcher.location.as_ref().ok_or(tr(UNAVAILABLE))?;
                    (&loc.root.identity, &loc.folder)
                } else {
                    let request = &self.file_ops.browser.request;
                    (
                        request.root.as_ref().ok_or(tr(UNAVAILABLE))?,
                        request.folder.as_ref().ok_or(tr(UNAVAILABLE))?,
                    )
                };
                let Some(parent) = folder.relative.parent() else {
                    self.leave_folder(quick);
                    return Ok(());
                };
                let root = self.browse_root(id)?;
                let previous = root.path.join(&folder.relative);
                (root, parent.to_path_buf(), Some(previous))
            }
            Navigation::Enter(index) => {
                self.current_folder(quick)?;
                let (root, path) = self.folder_target(quick, index)?;
                (root, path, None)
            }
        };
        let path = root.path.join(&relative);
        if self.prefs.files.excludes(&path) {
            return Err(tr(UNAVAILABLE).into());
        }
        let folder = self
            .files
            .folder(&root.identity, &relative)
            .map_err(|_| tr(UNAVAILABLE))?;
        let mut request = Request {
            root: Some(root.identity.clone()),
            folder: Some(folder.clone()),
            ..Default::default()
        };
        if quick {
            let mut parents = vec![];
            if let Some(loc) = &mut self.launcher.location {
                parents = std::mem::take(&mut loc.parents);
                if nav == Navigation::Up {
                    request = restore_parent(&mut parents, request);
                } else {
                    parents.push(loc.request(&self.launcher.query));
                }
            }
            let origin = self
                .launcher
                .origin
                .take()
                .unwrap_or_else(|| (self.launcher.effective_query().into_owned(), Some(path)));
            self.launcher.prefill(request.input);
            self.launcher.origin = Some(origin);
            self.launcher.location = Some(Location {
                root,
                folder,
                parents,
                offset: request.offset,
                total: 0,
            });
            self.refresh(false);
            self.file_ops.previous = wanted;
        } else {
            let browser = &mut self.file_ops.browser;
            let origin = browser.origin.take().or_else(|| {
                browser
                    .request
                    .folder
                    .is_none()
                    .then(|| (browser.request.clone(), Some(path)))
            });
            let mut parents = std::mem::take(&mut browser.parents);
            if nav == Navigation::Up {
                request = restore_parent(&mut parents, request);
            } else if browser.request.folder.is_some() {
                parents.push(browser.request.clone());
            }
            browser.begin(request, wanted);
            browser.parents = parents;
            browser.origin = origin;
            self.query_files(false);
        }
        Ok(())
    }

    pub(in crate::desktop) fn current_folder(&self, quick: bool) -> Result<(), String> {
        let request;
        let scope = if quick {
            let Some(location) = &self.launcher.location else {
                return Ok(());
            };
            request = location.request(&self.launcher.query);
            &request
        } else {
            &self.file_ops.browser.request
        };
        if let Some(folder) = &scope.folder {
            let root = self.browse_root(scope.root.as_deref().ok_or(tr(UNAVAILABLE))?)?;
            let path = root.path.join(&folder.relative);
            if self.prefs.files.excludes(&path)
                || self.files.folder(&root.identity, &folder.relative).as_ref() != Ok(folder)
            {
                return Err(tr(UNAVAILABLE).into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::index::Folder;

    #[test]
    fn return_restores_the_parent_page_and_filter_only_for_the_same_directory() {
        let request = Request {
            root: Some("dir:root".into()),
            folder: Some(Folder {
                relative: "design".into(),
                identity: "dir:first".into(),
            }),
            ..Default::default()
        };
        let old = Request {
            input: "notes".into(),
            offset: 16,
            limit: 8,
            ..request.clone()
        };
        let mut parents = vec![old.clone(), old.clone()];
        assert_eq!(restore_parent(&mut parents, request.clone()), old);
        let mut replacement = request;
        replacement.folder.as_mut().unwrap().identity = "dir:second".into();
        assert_eq!(
            restore_parent(&mut parents, replacement.clone()),
            replacement
        );
        assert!(parents.is_empty());
    }
}

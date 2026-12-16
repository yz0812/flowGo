//! Session-only window associations. Captions and project paths live only in
//! the open chooser. Process identity includes creation time to reject reused PIDs.
use super::{
    Action, Code, Desktop, LaunchProfile, Module, Preferences, Stage, Target, Ui, is_profile,
};
use flowgo_core::{
    Destination,
    launch::{WindowDecision, WindowMode},
};
use flowgo_platform::windows::tasks::{self, ProcessStamp, ProgramWindow, WindowKey};
use flowgo_ui::language::tr;
use flowgo_ui::launcher::{WindowAction, WindowRow};
use std::{collections::VecDeque, path::PathBuf};

const CHANGED: &str = "启动目标或配置已变化，请返回搜索结果重新选择。";
const STALE: &str = "窗口已变化或系统拒绝了请求，请刷新并核对窗口。";

pub(super) enum PreparedProgram {
    Link(flowgo_actions::PendingLaunch),
    Profile(flowgo_actions::PreparedProfile, String, bool),
}

pub(super) enum DispatchOutcome {
    Picker,
    Activated,
    Launch(PreparedProgram),
}

pub(super) enum Input<'a> {
    Manual(&'a dyn Fn() -> Option<String>),
    Quick(std::num::NonZeroIsize),
}

#[derive(Default)]
pub(super) struct Sessions {
    recent: VecDeque<WindowKey>,
    launches: VecDeque<(ProcessStamp, String)>,
    picker: Option<Snapshot>,
}

#[derive(Clone, PartialEq, Eq)]
struct Request {
    target: Target,
    program: PathBuf,
    profile: LaunchProfile,
}

struct Snapshot {
    request: Request,
    windows: Vec<ProgramWindow>,
}

impl Sessions {
    pub(super) fn reset_picker(&mut self) {
        self.picker = None;
    }
    pub(super) fn wake(&mut self, private: bool) {
        self.reset_picker();
        if !private && let Some(key) = tasks::foreground() {
            self.remember(key);
        }
    }
    pub(super) fn on_commit(&mut self, old: &Preferences, new: &Preferences) {
        if old.private != new.private {
            self.recent.clear();
            self.launches.clear();
        }
        let group_changed = old.environment_groups != new.environment_groups;
        self.launches.retain(|(_, id)| {
            let group = old
                .launch_profiles
                .get(id)
                .and_then(|v| v.environment.group.as_ref());
            if group_changed
                && group
                    .is_some_and(|k| old.environment_groups.get(k) != new.environment_groups.get(k))
            {
                return false;
            }
            old.launch_profiles.get(id) == new.launch_profiles.get(id)
                && old.arguments.get(id) == new.arguments.get(id)
        });
    }
    pub(super) fn remember(&mut self, key: WindowKey) {
        self.recent.retain(|k| *k != key);
        self.recent.push_front(key);
        self.recent.truncate(64);
    }
    pub(super) fn associate(&mut self, stamp: ProcessStamp, id: String) {
        self.launches.push_front((stamp, id));
        self.launches.truncate(128);
    }
    pub(super) fn id(&self, w: &ProgramWindow) -> Option<&str> {
        self.launches
            .iter()
            .find(|(stamp, _)| *stamp == w.key.process)
            .map(|(_, id)| id.as_str())
    }
    fn list(&self, r: Request) -> Result<Snapshot, String> {
        let mut windows = tasks::list(&r.program, &r.profile.program_id)
            .map_err(|_| tr("无法核实目标程序或读取窗口，请刷新应用并检查权限。"))?;
        windows.sort_by_key(|w| {
            self.recent
                .iter()
                .position(|k| k == &w.key)
                .unwrap_or(usize::MAX)
        });
        Ok(Snapshot {
            request: r,
            windows,
        })
    }
}

impl Desktop {
    pub(super) fn dismiss_picker(&mut self) {
        self.sessions.reset_picker();
        self.launcher.close_picker();
    }

    pub(super) fn workspace_launch(&self, id: &str) -> Option<flowgo_actions::workspace::Launch> {
        self.workspace_template(id, false)
    }
    pub(super) fn workspace_template(
        &self,
        id: &str,
        dynamic: bool,
    ) -> Option<flowgo_actions::workspace::Launch> {
        let item = self.catalog.get(id)?;
        if !matches!(item.destination, Destination::Program(_)) {
            return None;
        }
        let r = self.resolve_window_request(item).ok()?;
        if matches!(
            r.program
                .file_name()?
                .to_str()?
                .to_ascii_lowercase()
                .as_str(),
            "cmd.exe"
                | "powershell.exe"
                | "pwsh.exe"
                | "wscript.exe"
                | "cscript.exe"
                | "mshta.exe"
                | "rundll32.exe"
                | "regsvr32.exe"
                | "bash.exe"
                | "wsl.exe"
        ) || r.profile.policy.administrator
            || r.profile.dynamic != dynamic
            || (dynamic && r.profile.policy.mode == flowgo_core::launch::WindowMode::Only)
            || !r.profile.environment.credentials.is_empty()
        {
            return None;
        }
        Some(flowgo_actions::workspace::Launch {
            program: r.program,
            profile: r.profile,
        })
    }
    // Commands are existing fixed profiles only. Dynamic arguments, credentials and
    // elevation never cross from the action editor into a command interpreter.
    pub(super) fn fixed_command(&self, id: &str) -> Option<flowgo_actions::workspace::Launch> {
        let target = self.catalog.get(id)?;
        if !is_profile(id) || !matches!(target.destination, Destination::Program(_)) {
            return None;
        }
        let r = self.resolve_window_request(target).ok()?;
        if r.profile.policy.administrator
            || r.profile.dynamic
            || r.profile.arguments.is_empty()
            || !r.profile.environment.credentials.is_empty()
        {
            return None;
        }
        Some(flowgo_actions::workspace::Launch {
            program: r.program,
            profile: r.profile,
        })
    }
    fn resolve_window_request(&self, item: &Target) -> Result<Request, String> {
        if !item.configurable
            || !self
                .catalog
                .get(&item.id)
                .is_some_and(|t| t.configurable && t.destination == item.destination)
        {
            return Err(tr(CHANGED).into());
        }
        let profile = if is_profile(&item.id) {
            self.prefs
                .launch_profiles
                .get(&item.id)
                .ok_or(tr(CHANGED))?
                .effective(&self.prefs)
                .map_err(tr)?
                .into_owned()
        } else {
            let app = self
                .applications
                .iter()
                .find(|a| {
                    a.target.id == item.id
                        && a.target.destination == item.destination
                        && a.can_configure(&self.prefs)
                })
                .ok_or(tr(CHANGED))?;
            LaunchProfile {
                dynamic: false,
                application: item.id.clone(),
                program_id: app.program_id.clone().ok_or(tr(CHANGED))?,
                name: tr("默认启动").into(),
                arguments: self
                    .prefs
                    .arguments
                    .get(&item.id)
                    .cloned()
                    .unwrap_or_default(),
                working_dir: None,
                environment: Default::default(),
                policy: Default::default(),
                independent: false,
            }
        };
        let app = self.profile_app(&profile)?;
        if is_profile(&item.id) && item.destination.path() != Some(&app.program) {
            return Err(tr(CHANGED).into());
        }
        flowgo_actions::verify_launch(app, &self.prefs, &profile).map_err(|(hint, _)| tr(hint))?;
        Ok(Request {
            target: item.clone(),
            program: app.program.clone(),
            profile,
        })
    }

    fn prepare_program(
        &self,
        r: &Request,
        temporary: bool,
        clipboard: &dyn Fn() -> Option<String>,
    ) -> Result<PreparedProgram, String> {
        let app = self.profile_app(&r.profile)?;
        if matches!(r.target.destination, Destination::Link(_)) {
            // Keep the shell's original arguments, show flag and working directory intact.
            if r.profile.policy.administrator || !r.profile.arguments.is_empty() || temporary {
                return Err(tr("快捷方式不支持覆盖参数或权限，请通过启动配置运行。").into());
            }
            let prepared = flowgo_actions::prepare(&r.target, Action::Open, &[])
                .map_err(|_| tr("无法启动快捷方式，请检查目标。"))?;
            return match prepared {
                flowgo_actions::Prepared::Launch(pending) => Ok(PreparedProgram::Link(pending)),
                flowgo_actions::Prepared::Immediate(_) => {
                    Err(tr("无法启动快捷方式，请检查目标。").into())
                }
            };
        }
        let transient = self.process_profile(
            app,
            &r.profile,
            super::arguments::Inputs {
                query: &self.launcher.query,
                selection: self.launcher.selected_text(),
                clipboard,
            },
        )?;
        let prepared = flowgo_actions::prepare_profile_verified(app, &self.prefs, &transient)
            .map_err(|(hint, e)| {
                self.failure(
                    Module::Action,
                    Stage::Execute,
                    Code::LaunchFailed,
                    &e,
                    tr(hint),
                )
            })?;
        Ok(PreparedProgram::Profile(
            prepared,
            r.target.id.clone(),
            temporary,
        ))
    }

    pub(super) fn run_prepared_program(
        &mut self,
        prepared: PreparedProgram,
    ) -> Result<(), String> {
        match prepared {
            PreparedProgram::Link(pending) => {
                self.dispatch_pending(pending, "无法启动快捷方式，请检查目标。")
            }
            PreparedProgram::Profile(job, id, temporary) => {
                self.dispatch_profile_launch(id, temporary, job)
            }
        }
    }

    fn activate_window(&mut self, r: &Request, w: &ProgramWindow) -> Result<(), String> {
        w.activate(&r.program, &r.profile.program_id)
            .map_err(|_| tr(STALE))?;
        if !self.prefs.private {
            self.sessions.remember(w.key);
        }
        Ok(())
    }

    fn present_picker(&mut self, snapshot: Snapshot, selection: Option<usize>) {
        let r = &snapshot.request;
        let rows = snapshot
            .windows
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let known = self.sessions.id(w);
                let profile = known
                    .and_then(|id| self.prefs.launch_profiles.get(id))
                    .filter(|v| {
                        v.program_id == r.profile.program_id && self.profile_app(v).is_ok()
                    });
                let base = known == Some(r.profile.application.as_str());
                WindowRow {
                    title: w.title.replace(['\r', '\n', '\t'], " "),
                    screen: w.screen,
                    minimized: w.minimized,
                    recent: i == 0 && self.sessions.recent.contains(&w.key),
                    profile: profile
                        .map(|v| v.name.clone())
                        .or_else(|| base.then(|| tr("默认启动").into())),
                    directory: profile
                        .and_then(|v| v.working_dir.as_ref())
                        .map(|p| p.display().to_string()),
                }
            })
            .collect();
        let name = r.target.profile_owner.as_ref().map_or_else(
            || r.target.title.clone(),
            |app| format!("{app} · {}", r.target.title),
        );
        self.launcher.open_picker(
            Some(r.program.clone()),
            name,
            rows,
            r.profile.policy.mode != WindowMode::Only,
            selection,
        );
        self.sessions.picker = Some(snapshot);
    }
    /// True means an open completed. Merely displaying candidates never changes history.
    #[cfg(test)]
    fn launch_program(
        &mut self,
        item: &Target,
        action: Action,
        args: Vec<String>,
        temporary: bool,
    ) -> Result<bool, String> {
        match self.dispatch_program(item, action, args, temporary, Input::Manual(&|| None))? {
            DispatchOutcome::Picker => Ok(false),
            DispatchOutcome::Activated => Ok(true),
            DispatchOutcome::Launch(prepared) => {
                self.run_prepared_program(prepared)?;
                Ok(true)
            }
        }
    }

    pub(super) fn dispatch_program(
        &mut self,
        item: &Target,
        action: Action,
        args: Vec<String>,
        temporary: bool,
        input: Input<'_>,
    ) -> Result<DispatchOutcome, String> {
        let (quick, clipboard): (Option<_>, &dyn Fn() -> Option<String>) = match input {
            Input::Quick(hwnd) => (Some(hwnd), &|| None),
            Input::Manual(read) => (None, read),
        };
        let interrupted =
            || quick.is_some_and(|hwnd| !flowgo_platform::windows::keyboard_current(hwnd));
        let mut request = self.resolve_window_request(item)?;
        if quick.is_some()
            && (action != Action::Open
                || temporary
                || !args.is_empty()
                || request.profile.policy.administrator
                || request.profile.has_process_settings()
                || !matches!(item.destination, Destination::Program(_)))
        {
            return Err(tr(CHANGED).into());
        }
        let profile = &mut request.profile;
        profile.arguments = args;
        if temporary {
            profile.dynamic = false;
        }
        if action == Action::Administrator {
            if !matches!(item.destination, Destination::Program(_)) {
                return Err(tr("该目标不支持管理员启动。").into());
            }
            profile.policy.administrator = true;
        }
        profile.validate().map_err(tr)?;
        let policy = profile.policy;
        let configured = profile.has_process_settings()
            || (matches!(item.destination, Destination::Link(_))
                && profile.application != profile.program_id);
        if action == Action::Windows && temporary {
            return Err(tr("切换已有窗口无法传递临时参数，请移除参数或选择新建窗口。").into());
        }
        if action == Action::NewWindow && policy.mode == WindowMode::Only {
            return Err(tr("当前配置仅允许激活已有窗口。").into());
        }
        let skip = policy.needs_process(temporary, configured).map_err(tr)?;
        if action != Action::Windows && (action == Action::NewWindow || skip) {
            if interrupted() {
                return Ok(DispatchOutcome::Picker);
            }
            return Ok(DispatchOutcome::Launch(
                self.prepare_program(&request, temporary, clipboard)?,
            ));
        }
        // An unassociated process can match a plain application only when
        // there's no competing entry point or profile for this executable.
        let plain = !is_profile(&item.id)
            && !configured
            && !self
                .prefs
                .launch_profiles
                .values()
                .any(|v| v.program_id == profile.program_id)
            && !self.applications.iter().any(|a| {
                a.target.id != item.id && a.program_id.as_ref() == Some(&profile.program_id)
            });
        let snapshot = self.sessions.list(request)?;
        let matches = snapshot
            .windows
            .iter()
            .map(|w| self.sessions.id(w).map_or(plain, |id| id == item.id))
            .collect::<Vec<_>>();
        let decision = if action == Action::Windows {
            WindowDecision::Pick
        } else {
            policy.decide(&matches, configured)
        };
        if interrupted() {
            return Ok(DispatchOutcome::Picker);
        }
        match decision {
            WindowDecision::Start => Ok(DispatchOutcome::Launch(self.prepare_program(
                &snapshot.request,
                temporary,
                clipboard,
            )?)),
            WindowDecision::Activate(i) => {
                self.activate_window(&snapshot.request, &snapshot.windows[i])?;
                Ok(DispatchOutcome::Activated)
            }
            WindowDecision::NoWindow => {
                Err(tr("未找到可激活的窗口。当前配置仅允许激活已有窗口。").into())
            }
            WindowDecision::Pick => {
                let selection = (!snapshot.windows.is_empty()).then_some(0);
                self.present_picker(snapshot, selection);
                Ok(DispatchOutcome::Picker)
            }
        }
    }

    fn current_picker(&self) -> Result<(&Snapshot, Request), String> {
        let snapshot = self.sessions.picker.as_ref().ok_or(tr(CHANGED))?;
        let request = self.resolve_window_request(&snapshot.request.target)?;
        if request != snapshot.request {
            return Err(tr(CHANGED).into());
        }
        Ok((snapshot, request))
    }

    pub(super) fn window_action(
        &mut self,
        ui: &mut Ui<'_>,
        action: WindowAction,
    ) -> Result<(), String> {
        if action == WindowAction::Back {
            self.dismiss_picker();
            return Ok(());
        }
        let (snapshot, r) = self.current_picker()?;
        let pending = match action {
            WindowAction::Back => unreachable!(),
            WindowAction::Refresh => {
                let selected = self
                    .launcher
                    .picker_selection()
                    .and_then(|i| snapshot.windows.get(i));
                let updated = self.sessions.list(r)?;
                // A refreshed row at the same index might belong to a different window.
                let selection = selected.and_then(|old| {
                    updated
                        .windows
                        .iter()
                        .position(|v| v.key == old.key && v.title == old.title)
                });
                self.present_picker(updated, selection);
                return Ok(());
            }
            WindowAction::New => Some(self.prepare_program(&r, false, &|| ui.clipboard_text())?),
            WindowAction::Activate(index) => {
                let w = snapshot.windows.get(index).ok_or(tr(STALE))?.clone();
                self.activate_window(&r, &w)?;
                None
            }
            WindowAction::Close(index) => {
                let w = snapshot.windows.get(index).ok_or(tr(STALE))?;
                w.request_close(&r.program, &r.profile.program_id)
                    .map_err(|_| tr(STALE))?;
                let mut snapshot = self.sessions.picker.take().ok_or(tr(CHANGED))?;
                snapshot.windows.remove(index);
                self.present_picker(snapshot, None);
                self.launcher.notice =
                    Some(tr("已请求关闭，应用可能提示保存。请刷新查看窗口状态。").into());
                return Ok(());
            }
        };
        self.dismiss_picker();
        self.finish_open(ui, &r.target, true);
        if let Some(prepared) = pending {
            self.run_prepared_program(prepared)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{Log, Store};
    use flowgo_core::{applications::SourceKind, launch::new_id};
    use std::{fs, io};

    #[test]
    fn picker_revalidates_identity_policy_and_access_before_operations() -> io::Result<()> {
        let root = std::env::temp_dir().join(new_id().replace(':', "-"));
        fs::create_dir(&root)?;
        let path = root.join("unlaunchable.exe");
        fs::write(&path, b"fixture")?;
        let app = flowgo_providers::inspect_program(&path)?;
        let mut desk = Desktop::new(
            root.clone(),
            Log::open(root.join("logs")),
            Store::new(&root),
            Preferences::default(),
            None,
            None,
        );
        let id = new_id();
        let mut p = desk.prefs.clone();
        let mut v = LaunchProfile {
            dynamic: false,
            application: app.target.id.clone(),
            program_id: app.program_id.clone().unwrap(),
            name: "样本".into(),
            arguments: vec![],
            working_dir: None,
            environment: Default::default(),
            policy: Default::default(),
            independent: true,
        };
        p.approved_apps.insert(v.application.clone());
        v.policy.mode = WindowMode::Only;
        p.launch_profiles.insert(id.clone(), v.clone());
        desk.applications.push(app);
        desk.commit(p).unwrap();
        let target = desk.catalog.get(&id).unwrap().clone();
        assert!(
            desk.launch_program(&target, Action::Open, vec![], false)
                .unwrap_err()
                .contains("未找到")
        );
        assert!(
            desk.launch_program(&target, Action::NewWindow, vec![], false)
                .is_err()
        );
        assert!(
            desk.launch_program(&target, Action::Windows, vec!["a".into()], true)
                .is_err()
        );
        assert!(
            desk.launch_program(&target, Action::Open, vec!["a".into()], true)
                .is_err()
        );
        v.policy.mode = WindowMode::Choose;
        let mut p = desk.prefs.clone();
        p.launch_profiles.insert(id.clone(), v.clone());
        desk.commit(p).unwrap();
        assert!(
            !desk
                .launch_program(&target, Action::Open, vec![], false)
                .unwrap()
        );
        assert!(desk.current_picker().is_ok());
        desk.applications[0].sources[0].kind = SourceKind::Indexed;
        assert!(desk.current_picker().is_err());
        desk.applications[0].sources[0].kind = SourceKind::Manual;
        let mut p = desk.prefs.clone();
        let group_id = flowgo_core::launch::EnvironmentGroup::new_id();
        let mut group = flowgo_core::launch::EnvironmentGroup {
            name: "示例".into(),
            ..Default::default()
        };
        v.environment.group = Some(group_id.clone());
        p.save_group(group_id.clone(), group.clone()).unwrap();
        p.launch_profiles.insert(id.clone(), v.clone());
        desk.commit(p).unwrap();
        assert!(desk.current_picker().is_err());
        assert!(
            !desk
                .launch_program(&target, Action::Windows, vec![], false)
                .unwrap()
        );
        assert!(desk.current_picker().is_ok());
        group
            .environment
            .variables
            .push(flowgo_core::launch::Variable {
                name: "DEMO".into(),
                value: Some("group".into()),
            });
        let mut p = desk.prefs.clone();
        p.save_group(group_id, group).unwrap();
        desk.commit(p).unwrap();
        assert!(desk.current_picker().is_err());
        assert!(
            !desk
                .launch_program(&target, Action::Windows, vec![], false)
                .unwrap()
        );
        let mut p = desk.prefs.clone();
        v.arguments.push("changed".into());
        p.launch_profiles.insert(id.clone(), v.clone());
        desk.commit(p).unwrap();
        assert!(desk.current_picker().is_err());
        desk.dismiss_picker();
        assert!(
            !desk
                .launch_program(&target, Action::Windows, v.arguments, false)
                .unwrap()
        );
        fs::rename(&path, root.join("renamed.exe"))?;
        fs::write(&path, b"replacement")?;
        assert!(desk.current_picker().is_err());
        desk.hide(false);
        assert!(desk.sessions.picker.is_none());
        assert!(desk.prefs.history.is_empty());
        drop(desk);
        fs::remove_dir_all(root)
    }
}

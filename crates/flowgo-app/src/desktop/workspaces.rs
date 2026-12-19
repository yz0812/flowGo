//! Run saved workspaces from the launcher. Each step is re-verified against the current
//! catalog before it starts (see `flowgo_actions::workspace::Run::advance`).
use super::{Desktop, Message};
use flowgo_actions::workspace::{self, Binding, Launch, Run, State, Step};
use flowgo_ui::language::tr;
use std::{thread, time::Duration};

#[derive(Default)]
pub(super) struct Workspaces {
    run: Option<(String, Vec<Step>, Run)>,
}

impl Workspaces {
    pub(super) fn busy(&self) -> bool {
        self.run.as_ref().is_some_and(|(_, _, r)| !r.finished())
    }
}

fn resolve(d: &Desktop, steps: &[Step], i: usize) -> Option<Launch> {
    let s = steps.get(i)?;
    // Launcher runs have no free-text input, so Input bindings are rejected.
    if s.binding == Binding::Input {
        return None;
    }
    let mut launch = d.workspace_template(&s.id, s.binding != Binding::None)?;
    if s.binding == Binding::None {
        return Some(launch);
    }
    let prior = || {
        let n = s.after.unwrap_or(i).checked_sub(1)?;
        let step = steps.get(..i)?.get(n)?;
        d.workspace_template(&step.id, step.binding != Binding::None)
    };
    let value = match s.binding {
        Binding::Profile => prior()?.profile.name,
        Binding::Folder => prior()?.profile.working_dir?.to_str()?.to_owned(),
        Binding::None | Binding::Input => return None,
    };
    if value.trim().is_empty() || value.len() > 4096 || value.chars().any(char::is_control) {
        return None;
    }
    let mut used = false;
    launch.profile = launch
        .profile
        .expand(|key| {
            used = true;
            match key {
                "text" | "query" | "input" => Ok(value.clone()),
                "url" => Ok(flowgo_core::launch::template::url_component(&value)),
                _ => Err("unsupported input"),
            }
        })
        .ok()?;
    used.then_some(launch)
}

impl Desktop {
    pub(super) fn run_workspace(&mut self, name: &str) -> Result<(), String> {
        if self.read_only {
            return Err(tr("只读模式下无法启动工作空间").into());
        }
        if self.workspaces.run.as_ref().is_some_and(|(_, _, r)| !r.finished()) {
            return Err(tr("上一个工作空间仍在执行").into());
        }
        let steps = self
            .prefs
            .plugins
            .workspaces
            .get(name)
            .cloned()
            .ok_or(tr("工作空间已删除"))?;
        workspace::validate(&steps).map_err(|i| format!("{} {i}", tr("工作空间步骤无效：第")))?;
        let reviewed = (0..steps.len())
            .map(|i| resolve(self, &steps, i).map(|l| (steps[i].clone(), l)))
            .collect::<Option<Vec<_>>>()
            .ok_or(tr("工作空间中的应用已变化，请在设置中重新核对"))?;
        self.workspaces.run = Some((name.to_owned(), steps, Run::start(reviewed)));
        let Some(port) = self.port.clone() else {
            return Err(tr("工作空间暂不可用").into());
        };
        thread::Builder::new()
            .name("flowgo-workspace".into())
            .spawn(move || {
                // At most five minutes, matching Run's own deadline.
                for _ in 0..2000 {
                    thread::sleep(Duration::from_millis(150));
                    if !port.send_checked(Message::WorkspaceTick) {
                        break;
                    }
                }
            })
            .map_err(|_| tr("工作空间暂不可用"))?;
        Ok(())
    }

    /// Returns false when the run has finished, so the timer can stop.
    pub(super) fn tick_workspace(&mut self) -> bool {
        let Some((name, steps, mut run)) = self.workspaces.run.take() else {
            return false;
        };
        if run.finished() {
            return false;
        }
        let mut started = None;
        run.advance(
            |_, i| resolve(self, &steps, i),
            |id, launch| {
                let owner = self.profile_app(&launch.profile).ok()?;
                let stamp = flowgo_actions::spawn_profile(owner, &self.prefs, &launch.profile).ok()??;
                started = Some((stamp, id.to_owned()));
                Some(stamp)
            },
            |w| self.sessions.id(w).map(str::to_owned),
        );
        if let Some((stamp, id)) = started {
            self.sessions.associate(stamp, id)
        }
        let finished = run.finished();
        if finished {
            let failed = run.results.iter().filter(|s| **s == State::Failed).count();
            if failed > 0 {
                self.launcher.notice = Some(format!("{name} · {} {failed}", tr("工作空间步骤失败：")));
            }
        }
        self.workspaces.run = Some((name, steps, run));
        !finished
    }
}

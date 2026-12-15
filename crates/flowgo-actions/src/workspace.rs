//! Data-only workflows. All targets are reviewed, existing launch IDs.
use flowgo_core::launch::LaunchProfile;
use flowgo_platform::windows::{self, tasks};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum When {
    #[default]
    Always,
    Success,
    Failure,
    Skipped,
    AllSucceeded,
    AnyFailure,
    Running,
    Absent,
}
#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Binding {
    #[default]
    None,
    Input,
    Profile,
    Folder,
}
#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Step {
    pub id: String,
    pub when: When,
    /// One-based index of a prior step. None means previous.
    pub after: Option<usize>,
    pub skip_errors: bool,
    #[serde(skip_serializing_if = "default_binding")]
    pub binding: Binding,
    #[serde(skip_serializing_if = "default_timeout")]
    pub timeout_secs: u32,
    pub monitor: u32,
    pub right: bool,
}
fn default_binding(b: &Binding) -> bool {
    *b == Binding::None
}
fn default_timeout(t: &u32) -> bool {
    *t == 0
}
impl Step {
    pub fn timeout(&self) -> u32 {
        if self.timeout_secs == 0 {
            8
        } else {
            self.timeout_secs
        }
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub profile: LaunchProfile,
}
pub fn validate(steps: &[Step]) -> Result<(), usize> {
    if steps.is_empty() || steps.len() > 32 {
        return Err(0);
    }
    let mut ids = BTreeSet::new();
    for (i, s) in steps.iter().enumerate() {
        if s.id.is_empty()
            || s.id.len() > 512
            || s.id.chars().any(char::is_control)
            || !ids.insert(&s.id)
            || s.monitor > 16
            || s.after.is_some_and(|v| v == 0 || v > i)
            || s.timeout_secs > 60
            || (i == 0
                && (matches!(
                    s.when,
                    When::Success
                        | When::Failure
                        | When::Skipped
                        | When::AllSucceeded
                        | When::AnyFailure
                ) || matches!(s.binding, Binding::Profile | Binding::Folder)))
            || (matches!(s.binding, Binding::Profile | Binding::Folder)
                && matches!(s.when, When::Skipped | When::Failure))
        {
            return Err(i + 1);
        }
    }
    Ok(())
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Pending,
    Skipped,
    Done,
    Failed,
    Cancelled,
}
#[derive(Clone, Copy, Debug)]
pub enum Failure {
    Deadline,
    Changed,
    Windows,
    Ambiguous,
    Launch,
    Activate,
    Timeout,
    Layout,
    NoTarget,
    Input,
}
pub struct Run {
    pub steps: Vec<(Step, Launch)>,
    pub results: Vec<State>,
    pub next: usize,
    pub elapsed: Vec<Duration>,
    pub failures: Vec<Option<Failure>>,
    since: Instant,
    waiting: Option<Instant>,
    spawned: Option<tasks::ProcessStamp>,
    end: Instant,
}
impl Run {
    pub fn start(steps: Vec<(Step, Launch)>) -> Self {
        Self {
            results: vec![State::Pending; steps.len()],
            elapsed: vec![Duration::ZERO; steps.len()],
            failures: vec![None; steps.len()],
            since: Instant::now(),
            steps,
            next: 0,
            spawned: None,
            waiting: None,
            end: Instant::now() + Duration::from_secs(300),
        }
    }
    pub fn cancel(&mut self) {
        if !self.finished() {
            self.elapsed[self.next] = self.since.elapsed();
        }
        self.results[self.next..].fill(State::Cancelled);
        self.next = self.steps.len()
    }
    pub fn finished(&self) -> bool {
        self.next >= self.steps.len()
    }
    /// One side effect at most per UI tick. Waiting for an identifiable window never retries launch.
    pub fn advance(
        &mut self,
        verify: impl FnOnce(&Step, usize) -> Option<Launch>,
        start: impl FnOnce(&str, &Launch) -> Option<tasks::ProcessStamp>,
        belongs: impl Fn(&tasks::ProgramWindow) -> Option<String>,
    ) {
        if self.finished() {
            return;
        }
        let i = self.next;
        let (s, l) = &self.steps[i];
        let mut reason = Failure::Changed;
        let result = (|| {
            if Instant::now() > self.end {
                reason = Failure::Deadline;
                return State::Failed;
            }
            if self.waiting.is_some_and(|t| Instant::now() >= t) {
                reason = Failure::Timeout;
                return State::Failed;
            }
            if verify(s, i).as_ref() != Some(l) {
                return State::Failed;
            }
            let dep = s
                .after
                .unwrap_or(i)
                .checked_sub(1)
                .and_then(|n| self.results.get(n));
            reason = Failure::Windows;
            let Ok(mut wins) = tasks::list(&l.program, &l.profile.program_id) else {
                return State::Failed;
            };
            let any = !wins.is_empty();
            wins.retain(|w| {
                if let Some(pid) = self.spawned {
                    return w.key.process == pid;
                }
                match belongs(w) {
                    Some(id) => id == s.id,
                    None => {
                        !l.profile.has_process_settings() && !flowgo_core::launch::is_profile(&s.id)
                    }
                }
            });
            if self.waiting.is_none() {
                let run = match s.when {
                    When::Always => true,
                    When::Success => dep == Some(&State::Done),
                    When::Failure => dep == Some(&State::Failed),
                    When::Skipped => dep == Some(&State::Skipped),
                    When::AllSucceeded => self.results[..i].iter().all(|r| *r == State::Done),
                    When::AnyFailure => self.results[..i].contains(&State::Failed),
                    When::Running => !wins.is_empty(),
                    When::Absent => wins.is_empty(),
                };
                if !run {
                    return State::Skipped;
                }
                if matches!(s.binding, Binding::Folder | Binding::Profile)
                    && dep != Some(&State::Done)
                {
                    reason = Failure::Input;
                    return State::Failed;
                }
                reason = Failure::Ambiguous;
                if wins.is_empty() {
                    if any {
                        return State::Failed;
                    }
                    if l.profile.policy.mode == flowgo_core::launch::WindowMode::Only {
                        reason = Failure::NoTarget;
                        return State::Failed;
                    }
                    reason = Failure::Launch;
                    self.spawned = start(&s.id, l);
                    if self.spawned.is_none() {
                        return State::Failed;
                    }
                    if s.monitor == 0 {
                        return State::Done;
                    }
                    self.waiting = Some(Instant::now() + Duration::from_secs(s.timeout().into()));
                    return State::Pending;
                }
                if wins.len() != 1 {
                    return State::Failed;
                }
                if s.binding != Binding::None {
                    reason = Failure::Input;
                    return State::Failed;
                }
                reason = Failure::Activate;
                if wins[0].activate(&l.program, &l.profile.program_id).is_err() {
                    return State::Failed;
                }
            }
            if wins.is_empty() && self.waiting.is_some_and(|t| Instant::now() < t) {
                return State::Pending;
            }
            if wins.len() != 1 {
                reason = if wins.is_empty() {
                    Failure::Timeout
                } else {
                    Failure::Ambiguous
                };
                return State::Failed;
            }
            reason = Failure::Layout;
            if s.monitor > 0
                && wins[0]
                    .arrange(&l.program, &l.profile.program_id, s.monitor, s.right)
                    .is_err()
            {
                return State::Failed;
            }
            State::Done
        })();
        if result != State::Pending {
            self.elapsed[i] = self.since.elapsed();
            self.since = Instant::now();
            if result == State::Failed {
                self.failures[i] = Some(reason);
            }
            self.results[i] = result;
            self.waiting = None;
            self.spawned = None;
            self.next = if result == State::Failed && !s.skip_errors {
                self.results[i + 1..].fill(State::Cancelled);
                self.steps.len()
            } else {
                i + 1
            };
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Move {
    pub source: PathBuf,
    pub target: PathBuf,
    pub identity: String,
    pub from: String,
    pub directory: String,
}
impl Move {
    pub fn crosses_volume(&self) -> bool {
        self.source.components().next() != self.target.components().next()
    }
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Conflict {
    #[default]
    Reject,
    Skip,
    Number,
}
pub fn moves(paths: &[PathBuf], names: &str, folder: Option<PathBuf>) -> Result<Vec<Move>, usize> {
    prepare_transfers(paths, names, folder, Conflict::Reject, false)
}
pub fn prepare_transfers(
    paths: &[PathBuf],
    names: &str,
    folder: Option<PathBuf>,
    conflict: Conflict,
    allow_cross_volume: bool,
) -> Result<Vec<Move>, usize> {
    let names: Vec<_> = names.lines().collect();
    if paths.is_empty() || paths.len() > 250 || names.len() != paths.len() {
        return Err(0);
    }
    let mut seen = BTreeSet::new();
    let mut sources = BTreeSet::new();
    paths
        .iter()
        .zip(names)
        .enumerate()
        .map(|(i, (source, name))| {
            let n = i + 1;
            if name.is_empty()
                || name.trim() != name
                || name.contains(['/', '\\', ':', '*', '?', '<', '>', '|', '"'])
                || name.chars().any(char::is_control)
                || name.ends_with('.')
                || name.encode_utf16().count() > 255
            {
                return Err(n);
            }
            let parent = source.parent().ok_or(n)?;
            let dest = folder.as_deref().unwrap_or(parent);
            let mut target = dest.join(name);
            let identity = windows::file_identity(source).map_err(|_| n)?;
            if source.extension() != target.extension()
                || !windows::fixed_path(&target)
                || !sources.insert(identity.clone())
            {
                return Err(n);
            }
            let from = windows::directory_identity(parent).map_err(|_| n)?;
            if !allow_cross_volume && source.components().next() != target.components().next() {
                return Err(n);
            }
            let directory = windows::directory_identity(dest).map_err(|_| n)?;
            let mut count = 0;
            while seen.contains(&target.to_string_lossy().to_lowercase())
                || target.try_exists().map_err(|_| n)?
            {
                match conflict {
                    Conflict::Reject => return Err(n),
                    Conflict::Skip => return Ok(None),
                    Conflict::Number => {
                        count += 1;
                        if count > 1000 {
                            return Err(n);
                        }
                        let p = std::path::Path::new(name);
                        let stem = p.file_stem().and_then(|s| s.to_str()).ok_or(n)?;
                        let ext = p
                            .extension()
                            .and_then(|s| s.to_str())
                            .map_or(String::new(), |s| format!(".{s}"));
                        let candidate = format!("{stem} ({count}){ext}");
                        if candidate.encode_utf16().count() > 255 {
                            return Err(n);
                        }
                        target = dest.join(candidate);
                        if !windows::fixed_path(&target) {
                            return Err(n);
                        }
                    }
                }
            }
            seen.insert(target.to_string_lossy().to_lowercase());
            Ok(Some(Move {
                source: source.clone(),
                target,
                identity,
                from,
                directory,
            }))
        })
        .filter_map(Result::transpose)
        .collect()
}

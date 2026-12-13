//! A batch owns the original targets. Reordering a view never changes the
//! executable set. Checking a row does not authorize any later operation.
use flowgo_core::{Destination, Target};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Open,
    CopyPaths,
    Favorite,
}

impl Operation {
    pub fn supports_many(self, target: &Target) -> bool {
        match self {
            // Program launch policies, arguments and elevation are single-item flows.
            Self::Open => {
                target.id.starts_with("temporary:file:")
                    && matches!(
                        target.destination,
                        Destination::Document(_) | Destination::Folder(_)
                    )
            }
            Self::CopyPaths => target.destination.path().is_some_and(|p| {
                p.is_absolute() && p.to_str().is_some_and(|s| !s.contains(['\n', '\r', '\0']))
            }),
            Self::Favorite => target.persistent(),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "打开",
            Self::CopyPaths => "复制路径",
            Self::Favorite => "加入收藏",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Checking,
    Review,
    Running,
    Done,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Waiting,
    Ready,
    Prepared,
    Success,
    Failed(&'static str),
    Skipped(&'static str),
    Cancelled,
}

pub struct Item<T> {
    pub target: Target,
    pub snapshot: T,
    pub status: Status,
}

pub struct Plan<T> {
    pub op: Operation,
    pub items: Vec<Item<T>>,
    pub phase: Phase,
    pub cursor: usize,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Counts {
    pub succeeded: usize,
    pub failed: usize,
    pub skipped: usize,
    pub cancelled: usize,
    pub ready: usize,
}

impl<T> Plan<T> {
    pub fn new(op: Operation, targets: impl IntoIterator<Item = (Target, T)>) -> Option<Self> {
        let mut seen = HashSet::new();
        let mut items = vec![];
        for (target, snapshot) in targets {
            if !op.supports_many(&target) {
                return None;
            }
            let status = if seen.insert(target.id.clone()) {
                Status::Waiting
            } else {
                Status::Skipped("重复目标")
            };
            items.push(Item {
                target,
                snapshot,
                status,
            });
        }
        (!items.is_empty()).then_some(Self {
            op,
            items,
            phase: Phase::Checking,
            cursor: 0,
        })
    }
    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for item in &self.items {
            match item.status {
                Status::Success => c.succeeded += 1,
                Status::Ready => c.ready += 1,
                Status::Skipped(_) => c.skipped += 1,
                Status::Failed(_) => c.failed += 1,
                Status::Cancelled => c.cancelled += 1,
                Status::Waiting | Status::Prepared => (),
            }
        }
        c
    }
    pub fn confirm(&mut self) {
        if self.phase == Phase::Review && self.counts().ready > 0 {
            self.phase = Phase::Running;
            self.cursor = 0;
        }
    }
    pub fn cancel(&mut self) {
        for item in &mut self.items {
            if matches!(
                item.status,
                Status::Waiting | Status::Ready | Status::Prepared
            ) {
                item.status = Status::Cancelled;
            }
        }
        self.phase = Phase::Done;
    }

    /// One bounded step. The caller re-resolves authority and identity on
    /// both passes. Only explicit confirmation can start the second pass.
    pub fn advance(
        &mut self,
        verify: impl FnOnce(&Target, &T) -> Result<(), &'static str>,
        execute: impl FnOnce(Operation, &Target) -> Result<(), &'static str>,
    ) {
        if !matches!(self.phase, Phase::Checking | Phase::Running) {
            return;
        }
        let row = &mut self.items[self.cursor];
        if matches!(row.status, Status::Waiting | Status::Ready) {
            row.status = match verify(&row.target, &row.snapshot) {
                Err(reason) => Status::Skipped(reason),
                Ok(()) if self.phase == Phase::Checking => Status::Ready,
                Ok(()) => match execute(self.op, &row.target) {
                    Ok(()) if self.op != Operation::Open => Status::Prepared,
                    Ok(()) => Status::Success,
                    Err(reason) => Status::Failed(reason),
                },
            };
        }
        self.cursor += 1;
        if self.cursor == self.items.len() {
            self.phase = if self.phase == Phase::Checking && self.counts().ready > 0 {
                Phase::Review
            } else {
                Phase::Done
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_core::Glyph;
    fn docs() -> Vec<(Target, usize)> {
        (0..4)
            .map(|i| {
                (
                    Target::new(
                        format!("temporary:file:{i}"),
                        format!("文档{i}"),
                        Glyph::File,
                        Destination::Document(format!(r"D:\Demo\{i}.txt").into()),
                        "",
                    ),
                    i,
                )
            })
            .collect()
    }
    #[test]
    fn intersection_disallows_implicit_program_launch_and_duplicate_execution() {
        let mut targets = docs();
        let mut program = targets[0].0.clone();
        program.id = "app:example".into();
        program.destination = Destination::Program(r"D:\Demo\App.exe".into());
        assert!(Operation::Favorite.supports_many(&program));
        targets.push((program, 4));
        assert!(Plan::new(Operation::Open, targets.clone()).is_none());
        assert!(Plan::new(Operation::Favorite, targets.clone()).is_none());
        targets.push(targets[0].clone());
        assert_eq!(
            Plan::new(Operation::CopyPaths, targets)
                .unwrap()
                .counts()
                .skipped,
            1
        );
    }
    #[test]
    fn cancellation_before_clipboard_submission_records_no_success() {
        let mut plan = Plan::new(Operation::CopyPaths, docs()).unwrap();
        while plan.phase == Phase::Checking {
            plan.advance(|_, _| Ok(()), |_, _| panic!());
        }
        plan.confirm();
        plan.advance(|_, _| Ok(()), |_, _| Ok(()));
        assert_eq!(plan.counts().succeeded, 0);
        plan.cancel();
        assert_eq!(plan.counts().cancelled, 4);
    }
    #[test]
    fn review_freezes_identity_and_rechecks_then_counts_every_outcome() {
        let mut plan = Plan::new(Operation::Open, docs()).unwrap();
        plan.confirm();
        for _ in 0..5 {
            plan.advance(|_, _| Ok(()), |_, _| panic!("executed before confirmation"));
        }
        assert_eq!(plan.phase, Phase::Review);
        plan.confirm();
        plan.advance(
            |_, i| {
                assert_eq!(*i, 0);
                Ok(())
            },
            |_, _| Ok(()),
        );
        plan.advance(|_, _| Err("已失效"), |_, _| panic!("stale target"));
        plan.advance(|_, _| Ok(()), |_, _| Err("拒绝访问"));
        plan.cancel();
        plan.confirm();
        plan.advance(|_, _| Ok(()), |_, _| panic!("executed after cancellation"));
        assert_eq!(
            plan.counts(),
            Counts {
                succeeded: 1,
                skipped: 1,
                failed: 1,
                cancelled: 1,
                ready: 0
            }
        );
    }
}

//! Review source identities and paths in the UI. Copy, verification and Shell
//! recycling run on a bounded worker. There is no implicit second phase.
use super::*;
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering},
};
use windows::{RecycleOutcome, RecycleTarget, ScopedFile};
use workspace::Move;

const MOVING: u8 = 0;
const COPYING: u8 = 1;
const VERIFYING: u8 = 2;
const RECYCLING: u8 = 3;

#[derive(Default)]
pub(super) struct Progress {
    cancelled: AtomicBool,
    current: AtomicUsize,
    count: usize,
    stage: AtomicU8,
    bytes: AtomicU64,
    size: AtomicU64,
}

#[derive(Clone)]
struct VerifiedCopy {
    plan: Move,
    identity: String,
}
#[derive(Clone)]
struct Original {
    hit: Hit,
    target: RecycleTarget,
    copy: Option<VerifiedCopy>,
}
#[derive(Clone)]
pub(super) struct Review {
    items: Vec<Original>,
    confirmed: bool,
}

impl Progress {
    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    fn begin(&self, index: usize, stage: u8) {
        self.current.store(index + 1, Ordering::Relaxed);
        self.bytes.store(0, Ordering::Relaxed);
        self.size.store(0, Ordering::Relaxed);
        self.stage.store(stage, Ordering::Relaxed);
    }
    fn active(&self, ticket: &Ticket) -> bool {
        ticket.current() && !self.cancelled.load(Ordering::Acquire)
    }
    pub(super) fn render(&self, ui: &mut Ui<'_>) {
        let stage = self.stage.load(Ordering::Relaxed);
        let label = if self.cancelled.load(Ordering::Acquire) {
            l(
                "正在停止，等待当前系统操作返回",
                "Stopping after the current system call",
            )
        } else {
            match stage {
                COPYING => l("复制中", "Copying"),
                VERIFYING => l("核对副本中", "Comparing contents"),
                RECYCLING => l("移入回收站中", "Recycling"),
                _ => l("改名 / 移动中", "Renaming / moving"),
            }
        };
        let mut message = format!(
            "{label} · {} / {}",
            self.current.load(Ordering::Relaxed),
            self.count
        );
        if matches!(stage, COPYING | VERIFYING) {
            message.push_str(&format!(
                " · {} / {} B",
                self.bytes.load(Ordering::Relaxed),
                self.size.load(Ordering::Relaxed)
            ));
        }
        hint(ui, &message);
    }

    // Return the locked destination. The caller keeps it alive while the
    // original is sent to the bin, closing the copy-then-replace window.
    fn compare(
        &self,
        copy: &VerifiedCopy,
        expected: u64,
        ticket: &Ticket,
    ) -> io::Result<windows::CopyGuard> {
        self.stage.store(VERIFYING, Ordering::Relaxed);
        self.size.store(expected, Ordering::Relaxed);
        self.bytes.store(0, Ordering::Relaxed);
        let m = &copy.plan;
        let stale = || io::Error::from(io::ErrorKind::InvalidData);
        let mut left = ScopedFile::open(m.source.parent().ok_or_else(stale)?, &m.from, &m.source)?;
        let right = ScopedFile::open(
            m.target.parent().ok_or_else(stale)?,
            &m.directory,
            &m.target,
        )?;
        if left.metadata()?.len() != expected
            || right.metadata()?.len() != expected
            || windows::file_identity(&m.source)? != m.identity
            || windows::file_identity(&m.target)? != copy.identity
        {
            return Err(stale());
        }
        left.compare_copy(right, |done, total| {
            self.size.store(total, Ordering::Relaxed);
            self.bytes.store(done, Ordering::Relaxed);
            self.active(ticket)
        })
    }

    fn transfer(
        &self,
        view: FileView,
        files: Vec<Hit>,
        plan: Vec<Move>,
        copy_only: bool,
        mut report: String,
        ticket: Ticket,
    ) -> R<Answer> {
        let mut originals = vec![];
        let mut stopped = false;
        for (i, m) in plan.iter().enumerate() {
            let status = if stopped || !self.active(&ticket) {
                l("未执行", "Not run")
            } else {
                self.begin(i, MOVING);
                let hit = files.iter().find(|h| h.path == m.source).ok_or_else(bad)?;
                match self.process(&view, hit, m, copy_only, &ticket) {
                    Ok(Some(item)) => {
                        originals.push(item);
                        l("副本已核对，原件保留", "Verified copy, original retained")
                    }
                    Ok(None) if copy_only => l("已复制", "Copied"),
                    Ok(None) => l("已改名 / 移动", "Renamed / moved"),
                    Err(reason) => {
                        stopped = true;
                        reason
                    }
                }
            };
            report.push_str(&format!(
                "{status} · {} → {}\n",
                m.source.display(),
                m.target.display()
            ));
        }
        self.stage.store(0, Ordering::Relaxed);
        if !originals.is_empty() && !stopped && self.active(&ticket) {
            Ok(Answer::VerifyOriginals(
                Review {
                    items: originals,
                    confirmed: false,
                },
                report,
            ))
        } else {
            Ok(Answer::Output(report))
        }
    }

    fn process(
        &self,
        view: &FileView,
        hit: &Hit,
        m: &Move,
        copy_only: bool,
        ticket: &Ticket,
    ) -> Result<Option<Original>, &'static str> {
        let changed = l(
            "文件或目录已变化，未执行",
            "File or folder changed, not run",
        );
        let cancelled = l("已停止，检查目标文件", "Stopped, check destination");
        view.verify_hit(hit).map_err(|_| changed)?;
        if !self.active(ticket) {
            return Err(cancelled);
        }
        if !copy_only && !m.crosses_volume() {
            windows::move_checked(&m.source, &m.identity, &m.from, &m.target, &m.directory)
                .map_err(|_| l("改名或移动失败", "Rename or move failed"))?;
            return Ok(None);
        }
        let original = if !copy_only {
            let target = RecycleTarget::capture(&m.source).map_err(|_| changed)?;
            if target.identity() != m.identity {
                return Err(changed);
            }
            Some(target)
        } else {
            None
        };
        self.stage.store(COPYING, Ordering::Relaxed);
        windows::copy_checked(
            &m.source,
            &m.identity,
            &m.from,
            &m.target,
            &m.directory,
            |done, size| {
                self.bytes.store(done, Ordering::Relaxed);
                self.size.store(size, Ordering::Relaxed);
                self.active(ticket)
            },
        )
        .map_err(|_| {
            if self.active(ticket) {
                l(
                    "复制失败，请核对目标、权限和空间",
                    "Copy failed. Check destination, permissions and space",
                )
            } else {
                cancelled
            }
        })?;
        let Some(target) = original else {
            return Ok(None);
        };
        let unverified = l(
            "无法确认副本，原件保留",
            "Copy unverified, original retained",
        );
        let copy = VerifiedCopy {
            plan: m.clone(),
            identity: windows::file_identity(&m.target).map_err(|_| unverified)?,
        };
        let _locked = self
            .compare(&copy, hit.entry.size, ticket)
            .map_err(|_| unverified)?;
        view.verify_hit(hit).map_err(|_| unverified)?;
        Ok(Some(Original {
            hit: hit.clone(),
            target,
            copy: Some(copy),
        }))
    }

    fn recycle(
        &self,
        view: FileView,
        review: Review,
        mut report: String,
        ticket: Ticket,
    ) -> R<Answer> {
        let mut stopped = false;
        for (i, item) in review.items.iter().enumerate() {
            let status = if stopped || !self.active(&ticket) {
                l("未执行", "Not run")
            } else {
                self.begin(i, RECYCLING);
                let result = self.recycle_one(&view, item, &ticket);
                stopped = result != RecycleOutcome::Recycled;
                match result {
                    RecycleOutcome::Recycled if item.copy.is_some() => l(
                        "跨盘移动完成，原件已移入回收站",
                        "Move complete, original recycled",
                    ),
                    RecycleOutcome::Recycled => l("已移入回收站", "Recycled"),
                    RecycleOutcome::Changed => l(
                        "原件或副本核对失败，未回收",
                        "Original or copy check failed, not recycled",
                    ),
                    RecycleOutcome::Unavailable => l(
                        "系统回收服务不可用，未回收",
                        "Recycling unavailable, not recycled",
                    ),
                    RecycleOutcome::Cancelled => l("已取消，未回收", "Cancelled, not recycled"),
                    RecycleOutcome::Unconfirmed => l(
                        "结果未确认，请核对原路径与系统回收站",
                        "Unconfirmed. Check the source and Recycle Bin",
                    ),
                }
            };
            report.push_str(&format!("{status} · {}\n", item.hit.path.display()));
        }
        self.stage.store(0, Ordering::Relaxed);
        Ok(Answer::Output(report))
    }

    fn recycle_one(&self, view: &FileView, item: &Original, ticket: &Ticket) -> RecycleOutcome {
        if view.verify_hit(&item.hit).is_err() {
            return RecycleOutcome::Changed;
        }
        let _locked = if let Some(copy) = &item.copy {
            match self.compare(copy, item.hit.entry.size, ticket) {
                Ok(file) => Some(file),
                Err(_) if !self.active(ticket) => return RecycleOutcome::Cancelled,
                Err(_) => return RecycleOutcome::Changed,
            }
        } else {
            None
        };
        self.stage.store(RECYCLING, Ordering::Relaxed);
        item.target.recycle(|| self.active(ticket))
    }
    pub(super) fn is_active(&self) -> bool {
        self.stage.load(Ordering::Relaxed) != 0
    }
}

impl Studio {
    pub(super) fn prepare_recycle(&mut self, d: &Desktop) -> R<()> {
        self.task.stop();
        self.model.clear_advice();
        self.moves.clear();
        self.output.clear();
        self.notice.clear();
        self.recycle = None;
        if self.selection.len() > 250 {
            return Err(l("每次最多选择 250 项。", "Select at most 250 items.").into());
        }
        let mut seen = BTreeSet::new();
        let mut items = vec![];
        let hits = self.selection(d)?;
        let mut remaining = 250 - hits.len();
        for (i, hit) in hits.iter().cloned().enumerate() {
            let invalid = || {
                format!(
                    "{} {} · {} · {}",
                    l("第", "Row"),
                    i + 1,
                    hit.path.display(),
                    l(
                        "不支持或重复，整批未执行。",
                        "Unsupported or duplicate item. No changes."
                    )
                )
            };
            let private = flowgo_core::portable::data_boundary(&d.root);
            let covered = flowgo_core::index::covered;
            if covered(&hit.path, private)
                || covered(private, &hit.path)
                || hits
                    .iter()
                    .enumerate()
                    .any(|(j, h)| j != i && covered(&h.path, &hit.path))
            {
                return Err(invalid());
            }
            let target = if hit.entry.directory {
                let scope = d
                    .files
                    .coverage
                    .iter()
                    .find(|r| r.visible() && r.root.identity == hit.root)
                    .ok_or_else(invalid)?;
                if d.prefs.files.excluded.iter().any(|p| covered(p, &hit.path)) {
                    return Err(invalid());
                }
                let target = RecycleTarget::capture_directory(&hit.path, remaining, |p| {
                    !flowgo_files::text::sensitive(p)
                        && !d.prefs.files.excludes(p)
                        && !covered(p, private)
                        && p.strip_prefix(&scope.root.path)
                            .is_ok_and(|rel| scope.entries.contains_key(rel))
                })
                .map_err(|_| invalid())?;
                remaining -= target.contents().count();
                target
            } else {
                RecycleTarget::capture(&hit.path).map_err(|_| invalid())?
            };
            if !seen.insert(target.identity().to_owned()) {
                return Err(invalid());
            }
            items.push(Original {
                hit,
                target,
                copy: None,
            });
        }
        self.recycle = Some(Review {
            items,
            confirmed: false,
        });
        Ok(())
    }

    pub(super) fn start_transfers(&mut self, d: &Desktop) -> R<()> {
        let progress = Arc::new(Progress {
            count: self.moves.len(),
            ..Default::default()
        });
        let view = d.files.clone();
        let files = self.selection.clone();
        let plan = self.moves.clone();
        let report = self.output.clone();
        let copy_only = self.copy_files;
        self.transfer = progress.clone();
        self.task
            .start(move |t| progress.transfer(view, files, plan, copy_only, report, t))?;
        self.begin_transfer();
        Ok(())
    }

    fn begin_transfer(&mut self) {
        self.task.kind = JobKind::Transfer;
        self.selection.clear();
        self.moves.clear();
        self.output.clear();
        self.recycle = None;
        self.model.clear_advice();
        self.notice.clear();
    }

    pub(super) fn review_recycle(&mut self, d: &Desktop, ui: &mut Ui<'_>) -> R<()> {
        let review = self.recycle.as_mut().ok_or_else(bad)?;
        let staged = review.items.iter().any(|i| i.copy.is_some());
        let count = review.items.len();
        let bytes: u128 = review
            .items
            .iter()
            .map(|i| {
                i.hit.entry.size as u128
                    + i.target
                        .contents()
                        .map(|(_, n)| u128::from(n))
                        .sum::<u128>()
            })
            .sum();
        let children = review
            .items
            .iter()
            .map(|i| i.target.contents().count())
            .sum::<usize>();
        ui.text(format!(
            "{} · {count} {} · {bytes} B",
            l("核对移入回收站的原件", "Review originals to recycle"),
            l("个原件", "originals")
        ))
        .font_semibold()
        .w_fill();
        hint(
            ui,
            if staged {
                l(
                    "跨盘副本已核对。可在此结束并保留两份。继续时将再次核对副本，再把左侧原件移入系统回收站。",
                    "Cross-drive copies verified. Keep both, or recheck copies and recycle the originals on the left.",
                )
            } else {
                l(
                    "仅处理下列原件及列出的目录内容，名称草稿和目标目录不参与本次操作。需要恢复时请使用 Windows 回收站。",
                    "Only these originals are affected. Draft names and destination are ignored. Restore from the Windows Recycle Bin.",
                )
            },
        );
        hint(
            ui,
            l(
                "无法回收时停止，不尝试永久删除。停止不会撤销已完成项。",
                "Stops if recycling fails. No permanent delete fallback. Completed items are not rolled back.",
            ),
        );
        if review.items.iter().any(|i| i.hit.entry.directory) {
            hint(
                ui,
                &format!(
                    "{} {children}",
                    l(
                        "整个目录将移入回收站，包含子项数",
                        "Entire folders will be recycled, including this many descendants"
                    )
                ),
            );
        }
        for (i, item) in review.items.iter().enumerate() {
            let mut row = format!(
                "{} · {} B · {}",
                i + 1,
                item.hit.entry.size,
                item.hit.path.display()
            );
            if let Some(copy) = &item.copy {
                row.push_str(&format!(" → {}", copy.plan.target.display()));
            }
            hint(ui, &row);
            for (path, bytes) in item.target.contents() {
                hint(ui, &format!("    ↳ {bytes} B · {}", path.display()));
            }
        }
        if ui
            .button(if staged {
                l("保留两份并结束", "Keep both and finish")
            } else {
                l("取消回收", "Cancel recycling")
            })
            .outline()
            .clicked()
        {
            self.recycle = None;
            self.notice = l("未回收原件。", "Originals were not recycled.").into();
            ui.request_repaint();
            return Ok(());
        }
        if count == 0
            || d.index_paused
            || !d.prefs.files.enabled
            || review
                .items
                .iter()
                .any(|item| !d.files.current_entry(&item.hit))
        {
            review.confirmed = false;
            hint(
                ui,
                l(
                    "原件已变化或索引不可用，请取消并重新选择。",
                    "Originals changed or index unavailable. Cancel and reselect.",
                ),
            );
            return Ok(());
        }
        ui.checkbox(
            &mut review.confirmed,
            l(
                "我已核对上述原件的完整路径",
                "I verified all original paths",
            ),
        );
        if ui
            .button(format!(
                "{} {count} {}",
                l("确认将", "Confirm recycling"),
                l("个原件移入回收站", "originals")
            ))
            .disabled(!review.confirmed)
            .clicked()
            && review.confirmed
        {
            let progress = Arc::new(Progress {
                count,
                ..Default::default()
            });
            let view = d.files.clone();
            let review = review.clone();
            let report = if staged {
                self.output.clone()
            } else {
                String::new()
            };
            self.transfer = progress.clone();
            self.task
                .start(move |t| progress.recycle(view, review, report, t))?;
            self.begin_transfer();
            ui.request_repaint();
        }
        Ok(())
    }
}

//! Pure-Rust USN checkpoint continuity and idempotent batch replay.
use crate::ChangeKind;
use flowgo_platform::windows::{JournalBatch, JournalWindow, usn_reason};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, io};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JournalCheckpoint {
    pub journal_id: u64,
    pub next_usn: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetReason {
    Initial,
    JournalIdChanged,
    ExpiredCursor,
    FutureCursor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JournalDecision {
    Continue(JournalCheckpoint),
    Reset {
        checkpoint: JournalCheckpoint,
        reason: ResetReason,
    },
    Fallback,
}

/// Compare a saved USN checkpoint against the live volume journal window.
/// Permission errors or non-NTFS volumes fall back to directory notifications.
pub fn reconcile_checkpoint(
    saved: Option<JournalCheckpoint>,
    window: io::Result<JournalWindow>,
) -> JournalDecision {
    let Ok(w) = window else {
        return JournalDecision::Fallback;
    };
    let latest = JournalCheckpoint {
        journal_id: w.id,
        next_usn: w.end,
    };
    match saved {
        None => JournalDecision::Reset {
            checkpoint: latest,
            reason: ResetReason::Initial,
        },
        Some(prev) if w.contains(prev.journal_id, prev.next_usn) => JournalDecision::Continue(prev),
        Some(prev) if prev.journal_id != w.id => JournalDecision::Reset {
            checkpoint: latest,
            reason: ResetReason::JournalIdChanged,
        },
        Some(prev) if prev.next_usn < w.first => JournalDecision::Reset {
            checkpoint: latest,
            reason: ResetReason::ExpiredCursor,
        },
        Some(_) => JournalDecision::Reset {
            checkpoint: latest,
            reason: ResetReason::FutureCursor,
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalEntry {
    pub file_ref: u64,
    pub parent_ref: u64,
    pub name: String,
    pub directory: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalState {
    pub checkpoint: JournalCheckpoint,
    pub root_ref: u64,
    pub entries: HashMap<u64, JournalEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalEvent {
    pub usn: i64,
    pub file_ref: u64,
    pub kind: ChangeKind,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReplayOutcome {
    pub applied: usize,
    pub skipped_duplicates: usize,
    pub invalidated: bool,
    pub events: Vec<JournalEvent>,
}

/// Apply a USN journal batch idempotently, coalescing repeated writes and
/// distinguishing renames, cross-directory moves, and file-ID reuse.
pub fn apply_journal_batch(state: &mut JournalState, batch: &JournalBatch) -> ReplayOutcome {
    const DIR_ATTR: u32 = 0x10;
    let reject = || ReplayOutcome {
        invalidated: true,
        ..Default::default()
    };
    if batch.next_usn < state.checkpoint.next_usn {
        return reject();
    }

    // Validate the entire batch before exposing entries or events. Only stage
    // changes to parent eligibility, not a second copy of the whole index.
    let mut parents = HashMap::new();
    let mut last = None;
    for rec in &batch.records {
        if rec.usn >= batch.next_usn || last.replace(rec.usn).is_some_and(|n| n >= rec.usn) {
            return reject();
        }
        if rec.usn < state.checkpoint.next_usn {
            continue;
        }
        if rec.file_ref == state.root_ref || rec.file_ref == rec.parent_ref {
            return reject();
        }
        if rec.reason & usn_reason::USN_REASON_FILE_DELETE != 0 {
            parents.insert(rec.file_ref, false);
        } else if rec.reason & usn_reason::USN_REASON_RENAME_OLD_NAME == 0 {
            if rec.parent_ref != state.root_ref
                && !parents.get(&rec.parent_ref).copied().unwrap_or_else(|| {
                    state
                        .entries
                        .get(&rec.parent_ref)
                        .is_some_and(|e| e.directory)
                })
            {
                return reject();
            }
            parents.insert(rec.file_ref, rec.attributes & DIR_ATTR != 0);
        }
    }
    drop(parents);
    let mut outcome = ReplayOutcome::default();
    let mut old_parents: HashMap<u64, u64> = HashMap::new();
    let mut coalesced: HashMap<u64, usize> = HashMap::new();

    for rec in &batch.records {
        if rec.usn < state.checkpoint.next_usn {
            outcome.skipped_duplicates += 1;
            continue;
        }

        let is_dir = (rec.attributes & DIR_ATTR) != 0;

        if rec.reason & usn_reason::USN_REASON_FILE_DELETE != 0 {
            state.entries.remove(&rec.file_ref);
            old_parents.remove(&rec.file_ref);
            coalesced.remove(&rec.file_ref);
            outcome.events.push(JournalEvent {
                usn: rec.usn,
                file_ref: rec.file_ref,
                kind: ChangeKind::Removed,
                name: rec.file_name.clone(),
            });
            outcome.applied += 1;
            continue;
        }

        if rec.reason & usn_reason::USN_REASON_RENAME_OLD_NAME != 0 {
            let prev = state
                .entries
                .get(&rec.file_ref)
                .map_or(rec.parent_ref, |e| e.parent_ref);
            old_parents.insert(rec.file_ref, prev);
            outcome.applied += 1;
            continue;
        }

        if rec.reason & usn_reason::USN_REASON_RENAME_NEW_NAME != 0 {
            let prev_parent = old_parents
                .remove(&rec.file_ref)
                .or_else(|| state.entries.get(&rec.file_ref).map(|e| e.parent_ref));
            let kind = match prev_parent {
                Some(p) if p == rec.parent_ref => ChangeKind::Renamed,
                Some(_) => ChangeKind::Moved,
                None => ChangeKind::Added,
            };
            state.entries.insert(
                rec.file_ref,
                JournalEntry {
                    file_ref: rec.file_ref,
                    parent_ref: rec.parent_ref,
                    name: rec.file_name.clone(),
                    directory: is_dir,
                },
            );
            if let Some(&idx) = coalesced.get(&rec.file_ref) {
                outcome.events[idx].usn = rec.usn;
                outcome.events[idx].name = rec.file_name.clone();
                if outcome.events[idx].kind == ChangeKind::Modified
                    || (outcome.events[idx].kind == ChangeKind::Renamed
                        && kind == ChangeKind::Moved)
                {
                    outcome.events[idx].kind = kind;
                }
            } else {
                coalesced.insert(rec.file_ref, outcome.events.len());
                outcome.events.push(JournalEvent {
                    usn: rec.usn,
                    file_ref: rec.file_ref,
                    kind,
                    name: rec.file_name.clone(),
                });
            }
            outcome.applied += 1;
            continue;
        }

        if rec.reason & usn_reason::USN_REASON_FILE_CREATE != 0 {
            state.entries.insert(
                rec.file_ref,
                JournalEntry {
                    file_ref: rec.file_ref,
                    parent_ref: rec.parent_ref,
                    name: rec.file_name.clone(),
                    directory: is_dir,
                },
            );
            coalesced.insert(rec.file_ref, outcome.events.len());
            outcome.events.push(JournalEvent {
                usn: rec.usn,
                file_ref: rec.file_ref,
                kind: ChangeKind::Added,
                name: rec.file_name.clone(),
            });
            outcome.applied += 1;
            continue;
        }

        state.entries.insert(
            rec.file_ref,
            JournalEntry {
                file_ref: rec.file_ref,
                parent_ref: rec.parent_ref,
                name: rec.file_name.clone(),
                directory: is_dir,
            },
        );
        if let Some(&idx) = coalesced.get(&rec.file_ref) {
            outcome.events[idx].usn = rec.usn;
        } else {
            coalesced.insert(rec.file_ref, outcome.events.len());
            outcome.events.push(JournalEvent {
                usn: rec.usn,
                file_ref: rec.file_ref,
                kind: ChangeKind::Modified,
                name: rec.file_name.clone(),
            });
        }
        outcome.applied += 1;
    }

    state.checkpoint.next_usn = batch.next_usn;
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use flowgo_platform::windows::JournalRecord;

    #[test]
    fn rejected_tail_never_commits_an_earlier_change() {
        let before = JournalState {
            checkpoint: JournalCheckpoint {
                journal_id: 1,
                next_usn: 100,
            },
            root_ref: 5,
            entries: HashMap::new(),
        };
        let first = JournalRecord {
            usn: 101,
            file_ref: 10,
            parent_ref: 5,
            reason: usn_reason::USN_REASON_FILE_CREATE,
            attributes: 0x20,
            file_name: "one".into(),
        };
        for (usn, parent_ref) in [(102, 999), (102, 10), (100, 5), (101, 5), (120, 5)] {
            let mut state = before.clone();
            let batch = JournalBatch {
                next_usn: 120,
                records: vec![
                    first.clone(),
                    JournalRecord {
                        usn,
                        file_ref: 11,
                        parent_ref,
                        file_name: "two".into(),
                        ..first.clone()
                    },
                ],
            };
            let result = apply_journal_batch(&mut state, &batch);
            assert!(result.invalidated);
            assert_eq!(state, before);
            assert_eq!(result.applied, 0);
            assert!(result.events.is_empty());
        }
    }

    #[test]
    fn permission_denied_falls_back_and_continuity_detects_id_wrap_and_future() {
        assert_eq!(
            reconcile_checkpoint(
                Some(JournalCheckpoint {
                    journal_id: 7,
                    next_usn: 100,
                }),
                Err(io::ErrorKind::PermissionDenied.into())
            ),
            JournalDecision::Fallback
        );
        let win = JournalWindow {
            id: 7,
            first: 50,
            end: 200,
        };
        assert_eq!(
            reconcile_checkpoint(None, Ok(win)),
            JournalDecision::Reset {
                checkpoint: JournalCheckpoint {
                    journal_id: 7,
                    next_usn: 200,
                },
                reason: ResetReason::Initial,
            }
        );
        assert_eq!(
            reconcile_checkpoint(
                Some(JournalCheckpoint {
                    journal_id: 7,
                    next_usn: 120,
                }),
                Ok(win)
            ),
            JournalDecision::Continue(JournalCheckpoint {
                journal_id: 7,
                next_usn: 120,
            })
        );
        assert_eq!(
            reconcile_checkpoint(
                Some(JournalCheckpoint {
                    journal_id: 8,
                    next_usn: 120,
                }),
                Ok(win)
            ),
            JournalDecision::Reset {
                checkpoint: JournalCheckpoint {
                    journal_id: 7,
                    next_usn: 200,
                },
                reason: ResetReason::JournalIdChanged,
            }
        );
        assert_eq!(
            reconcile_checkpoint(
                Some(JournalCheckpoint {
                    journal_id: 7,
                    next_usn: 49,
                }),
                Ok(win)
            ),
            JournalDecision::Reset {
                checkpoint: JournalCheckpoint {
                    journal_id: 7,
                    next_usn: 200,
                },
                reason: ResetReason::ExpiredCursor,
            }
        );
        assert_eq!(
            reconcile_checkpoint(
                Some(JournalCheckpoint {
                    journal_id: 7,
                    next_usn: 201,
                }),
                Ok(win)
            ),
            JournalDecision::Reset {
                checkpoint: JournalCheckpoint {
                    journal_id: 7,
                    next_usn: 200,
                },
                reason: ResetReason::FutureCursor,
            }
        );
    }

    #[test]
    fn replay_is_idempotent_coalesces_writes_tracks_renames_moves_and_id_reuse() {
        let root_ref = 5;
        let sub_ref = 20;
        let mut state = JournalState {
            checkpoint: JournalCheckpoint {
                journal_id: 1,
                next_usn: 100,
            },
            root_ref,
            entries: HashMap::from([
                (
                    sub_ref,
                    JournalEntry {
                        file_ref: sub_ref,
                        parent_ref: root_ref,
                        name: "src".into(),
                        directory: true,
                    },
                ),
                (
                    10,
                    JournalEntry {
                        file_ref: 10,
                        parent_ref: root_ref,
                        name: "old.txt".into(),
                        directory: false,
                    },
                ),
                (
                    11,
                    JournalEntry {
                        file_ref: 11,
                        parent_ref: root_ref,
                        name: "note.txt".into(),
                        directory: false,
                    },
                ),
            ]),
        };

        let batch = JournalBatch {
            next_usn: 200,
            records: vec![
                JournalRecord {
                    usn: 90,
                    file_ref: 99,
                    parent_ref: root_ref,
                    reason: usn_reason::USN_REASON_FILE_CREATE,
                    attributes: 0x20,
                    file_name: "stale.txt".into(),
                },
                JournalRecord {
                    usn: 100,
                    file_ref: 11,
                    parent_ref: root_ref,
                    reason: usn_reason::USN_REASON_DATA_OVERWRITE,
                    attributes: 0x20,
                    file_name: "note.txt".into(),
                },
                JournalRecord {
                    usn: 120,
                    file_ref: 11,
                    parent_ref: root_ref,
                    reason: usn_reason::USN_REASON_DATA_EXTEND | usn_reason::USN_REASON_CLOSE,
                    attributes: 0x20,
                    file_name: "note.txt".into(),
                },
                JournalRecord {
                    usn: 130,
                    file_ref: 10,
                    parent_ref: root_ref,
                    reason: usn_reason::USN_REASON_RENAME_OLD_NAME,
                    attributes: 0x20,
                    file_name: "old.txt".into(),
                },
                JournalRecord {
                    usn: 140,
                    file_ref: 10,
                    parent_ref: root_ref,
                    reason: usn_reason::USN_REASON_RENAME_NEW_NAME,
                    attributes: 0x20,
                    file_name: "renamed.txt".into(),
                },
                JournalRecord {
                    usn: 150,
                    file_ref: 10,
                    parent_ref: root_ref,
                    reason: usn_reason::USN_REASON_RENAME_OLD_NAME,
                    attributes: 0x20,
                    file_name: "renamed.txt".into(),
                },
                JournalRecord {
                    usn: 160,
                    file_ref: 10,
                    parent_ref: sub_ref,
                    reason: usn_reason::USN_REASON_RENAME_NEW_NAME,
                    attributes: 0x20,
                    file_name: "moved.txt".into(),
                },
                JournalRecord {
                    usn: 170,
                    file_ref: 11,
                    parent_ref: root_ref,
                    reason: usn_reason::USN_REASON_FILE_DELETE,
                    attributes: 0x20,
                    file_name: "note.txt".into(),
                },
                JournalRecord {
                    usn: 180,
                    file_ref: 11,
                    parent_ref: sub_ref,
                    reason: usn_reason::USN_REASON_FILE_CREATE,
                    attributes: 0x20,
                    file_name: "reused.txt".into(),
                },
            ],
        };

        let first = apply_journal_batch(&mut state, &batch);
        assert!(!first.invalidated);
        assert_eq!(first.skipped_duplicates, 1);
        assert_eq!(first.applied, 8);
        assert_eq!(state.checkpoint.next_usn, 200);
        assert_eq!(
            first.events,
            vec![
                JournalEvent {
                    usn: 120,
                    file_ref: 11,
                    kind: ChangeKind::Modified,
                    name: "note.txt".into(),
                },
                JournalEvent {
                    usn: 160,
                    file_ref: 10,
                    kind: ChangeKind::Moved,
                    name: "moved.txt".into(),
                },
                JournalEvent {
                    usn: 170,
                    file_ref: 11,
                    kind: ChangeKind::Removed,
                    name: "note.txt".into(),
                },
                JournalEvent {
                    usn: 180,
                    file_ref: 11,
                    kind: ChangeKind::Added,
                    name: "reused.txt".into(),
                },
            ]
        );
        assert_eq!(state.entries[&10].parent_ref, sub_ref);
        assert_eq!(state.entries[&11].name, "reused.txt");

        let second = apply_journal_batch(&mut state, &batch);
        assert!(!second.invalidated);
        assert_eq!(second.applied, 0);
        assert_eq!(second.skipped_duplicates, 9);
        assert!(second.events.is_empty());
    }

    #[test]
    fn replay_invalidates_on_unknown_parent_or_regressed_cursor() {
        let mut state = JournalState {
            checkpoint: JournalCheckpoint {
                journal_id: 1,
                next_usn: 100,
            },
            root_ref: 5,
            entries: HashMap::new(),
        };
        let regressed = JournalBatch {
            next_usn: 90,
            records: vec![],
        };
        assert!(apply_journal_batch(&mut state, &regressed).invalidated);

        let unknown_parent = JournalBatch {
            next_usn: 120,
            records: vec![JournalRecord {
                usn: 110,
                file_ref: 77,
                parent_ref: 999,
                reason: usn_reason::USN_REASON_FILE_CREATE,
                attributes: 0x20,
                file_name: "outside.txt".into(),
            }],
        };
        assert!(apply_journal_batch(&mut state, &unknown_parent).invalidated);
        assert_eq!(state.checkpoint.next_usn, 100);
        assert!(state.entries.is_empty());
    }
}

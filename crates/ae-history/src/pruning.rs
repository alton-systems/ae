//! When pruning runs, and only one at a time: `crate::checkpoint` has
//! what goes and what stays
//! (docs/decisions/0005-historico-com-autoria.md §5, amendment of
//! 2026-12-23, pruning is on).

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::checkpoint::{
    MAX_AUTOMATIC_CHECKPOINTS, MAX_TOTAL_SIZE_BYTES, PruneReport, prune_with_limits,
};

/// How long after a pruning started the next one is due: a day.
const EVERY: u64 = 24 * 60 * 60;

/// The last pruning, in `last_prune.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastPrune {
    pub started_at: u64,
    /// `None` until it is done, and for good if it was stopped.
    pub report: Option<PruneReport>,
}

/// `None` if there was none, or its record can't be read.
pub fn last_prune(history_dir: &Path) -> Option<LastPrune> {
    let text = fs::read_to_string(record_path(history_dir)).ok()?;
    serde_json::from_str(&text).ok()
}

fn record_path(history_dir: &Path) -> PathBuf {
    history_dir.join("last_prune.json")
}

/// Prunes with the usual limits. `None` when another pruning is running:
/// it does the same work.
pub fn prune(history_dir: &Path) -> io::Result<Option<PruneReport>> {
    prune_if(history_dir, crate::now_unix(), |_| true)
}

/// [`prune`], unless one started less than a day before `now`. One that
/// was stopped counts: the next goes on from there, a day later.
pub fn prune_daily(history_dir: &Path, now: u64) -> io::Result<Option<PruneReport>> {
    prune_if(history_dir, now, |last| {
        // Later than now: the clock went back.
        last.is_none_or(|last| last > now || now - last >= EVERY)
    })
}

fn prune_if(
    history_dir: &Path,
    now: u64,
    is_due: impl FnOnce(Option<u64>) -> bool,
) -> io::Result<Option<PruneReport>> {
    let Some(_lock) = lock(history_dir)? else {
        return Ok(None);
    };
    if !is_due(last_prune(history_dir).map(|last| last.started_at)) {
        return Ok(None);
    }
    let mut record = LastPrune {
        started_at: now,
        report: None,
    };
    write_record(history_dir, &record)?;
    let report = prune_with_limits(
        history_dir,
        MAX_AUTOMATIC_CHECKPOINTS,
        MAX_TOTAL_SIZE_BYTES,
        now,
    )?;
    record.report = Some(report.clone());
    write_record(history_dir, &record)?;
    Ok(Some(report))
}

fn write_record(history_dir: &Path, record: &LastPrune) -> io::Result<()> {
    let text = serde_json::to_string(record)?;
    crate::atomic::write_atomic(&record_path(history_dir), text.as_bytes())
}

/// The lock of a whole pruning, `None` if another has it. Not the
/// history's own (`crate::lock`), which everyone who writes waits for.
/// It goes with the process, so one that was killed leaves none behind.
fn lock(history_dir: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(history_dir.join(".prune.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(err)) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Author, create_checkpoint, list_checkpoints};

    /// One more automatic checkpoint than pruning leaves.
    fn too_many_checkpoints(history_dir: &Path) {
        for ts in 0..=MAX_AUTOMATIC_CHECKPOINTS as u64 {
            create_checkpoint(history_dir, "cp", Author::User, 100 + ts, true, &[]).unwrap();
        }
    }

    fn checkpoints(history_dir: &Path) -> usize {
        list_checkpoints(history_dir).unwrap().len()
    }

    #[test]
    fn a_second_pruning_skips_while_one_runs() {
        let dir = tempfile::tempdir().unwrap();
        too_many_checkpoints(dir.path());
        let first = lock(dir.path()).unwrap().expect("nobody has it");
        assert_eq!(prune(dir.path()).unwrap(), None);
        assert_eq!(checkpoints(dir.path()), MAX_AUTOMATIC_CHECKPOINTS + 1);

        drop(first);
        let report = prune(dir.path()).unwrap().expect("it runs");
        assert_eq!(report.removed_checkpoints.len(), 1);
        assert_eq!(checkpoints(dir.path()), MAX_AUTOMATIC_CHECKPOINTS);
    }

    #[test]
    fn it_runs_at_most_once_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let start = 1_000_000;
        let runs = |now| prune_daily(dir.path(), now).unwrap().is_some();
        assert!(runs(start), "never before");
        assert!(!runs(start));
        assert!(!runs(start + EVERY - 1));
        assert!(runs(start + EVERY));
        assert!(runs(start), "the clock went back");
        assert!(!runs(start + 1));

        fs::write(record_path(dir.path()), "{").unwrap();
        assert!(runs(start + 1), "nothing says when the last one was");
    }

    #[test]
    fn one_that_was_stopped_waits_for_the_next_day_too() {
        let dir = tempfile::tempdir().unwrap();
        // The journal's first line isn't one: pruning can't go on.
        fs::write(crate::journal_path(dir.path()), "broken\nbroken\n").unwrap();
        assert!(prune_daily(dir.path(), 1_000_000).is_err());
        let last = last_prune(dir.path()).unwrap();
        assert_eq!((last.started_at, last.report), (1_000_000, None));
        assert_eq!(prune_daily(dir.path(), 1_000_001).unwrap(), None);
        assert!(prune_daily(dir.path(), 1_000_000 + EVERY).is_err());
    }
}

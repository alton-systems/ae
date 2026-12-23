//! When pruning runs, and only one at a time: `crate::checkpoint` has
//! what goes and what stays
//! (docs/decisions/0005-historico-com-autoria.md §5, amendment of
//! 2026-12-23, pruning is on).

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;

use crate::checkpoint::{
    MAX_AUTOMATIC_CHECKPOINTS, MAX_TOTAL_SIZE_BYTES, PruneReport, prune_with_limits,
};

/// Prunes with the usual limits. `None` when another pruning is running:
/// it does the same work.
pub fn prune(history_dir: &Path) -> io::Result<Option<PruneReport>> {
    let Some(_lock) = lock(history_dir)? else {
        return Ok(None);
    };
    run(history_dir, crate::now_unix()).map(Some)
}

fn run(history_dir: &Path, now: u64) -> io::Result<PruneReport> {
    prune_with_limits(
        history_dir,
        MAX_AUTOMATIC_CHECKPOINTS,
        MAX_TOTAL_SIZE_BYTES,
        now,
    )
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
}

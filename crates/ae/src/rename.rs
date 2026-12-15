//! What "nas" left behind when it became ae (docs/decisions/
//! 0024-the-name.md): the old directories move to their new names the
//! first time `ae` runs, and the old environment variables still work.
//! Nothing happens silently — every move and every leftover is told
//! once, in the echo area (or on stderr, for a command that opens no
//! terminal).
//!
//! `ae hook` and `ae --mcp` have nobody to tell, yet they are often
//! what runs first. They move the history too — otherwise they would
//! create an empty new one beside it, and the old would look lost —
//! and leave the notice on disk for the next run that can show it.

use std::fs;
use std::path::{Path, PathBuf};

use ae_translations::{Catalog, tr};
use serde::{Deserialize, Serialize};

const OLD_NAME: &str = "nas";
const NEW_NAME: &str = "ae";

const KEYBOARD_LAYOUT: &str = "AE_KEYBOARD_LAYOUT";
const OLD_KEYBOARD_LAYOUT: &str = "NAS_KEYBOARD_LAYOUT";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Notice {
    Moved {
        old: PathBuf,
        new: PathBuf,
    },
    /// Both exist: the new one is in use, neither was touched.
    BothExist {
        old: PathBuf,
        new: PathBuf,
    },
    MoveFailed {
        old: PathBuf,
        new: PathBuf,
        error: String,
    },
    OldVariable {
        old: String,
        new: String,
    },
}

impl Notice {
    /// Whether the same notice would come back on every run, so that
    /// having told it once has to be remembered.
    fn is_lasting(&self) -> bool {
        matches!(self, Notice::BothExist { .. } | Notice::OldVariable { .. })
    }

    pub fn text(&self, catalog: &Catalog) -> String {
        match self {
            Notice::Moved { old, new } => {
                tr!(catalog, "rename-moved", "old" => shown(old), "new" => shown(new))
            }
            Notice::BothExist { old, new } => {
                tr!(catalog, "rename-both-exist", "old" => shown(old), "new" => shown(new))
            }
            Notice::MoveFailed { old, new, error } => tr!(
                catalog,
                "rename-move-failed",
                "old" => shown(old),
                "new" => shown(new),
                "error" => error.clone()
            ),
            Notice::OldVariable { old, new } => {
                tr!(catalog, "rename-old-variable", "old" => old.clone(), "new" => new.clone())
            }
        }
    }
}

/// All of `notices` on one line (the echo area has only one), `None`
/// when there are none.
pub fn text(catalog: &Catalog, notices: &[Notice]) -> Option<String> {
    let texts: Vec<String> = notices.iter().map(|notice| notice.text(catalog)).collect();
    (!texts.is_empty()).then(|| texts.join(" · "))
}

/// `path` with the home directory as `~`.
fn shown(path: &Path) -> String {
    match std::env::var_os("HOME").map(|home| path.strip_prefix(home).map(Path::to_path_buf)) {
        Some(Ok(rest)) => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// What this run uses, and so what it may move.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// History and log only: `ae hook`, `ae --mcp`, `--no-config`.
    State,
    /// Also the user's and the project's configuration.
    Everything,
}

/// Moves what still has the old name. Must run before anything
/// (the log included) creates the new directories.
pub fn migrate(scope: Scope) -> Vec<Notice> {
    let mut notices = Vec::new();
    if let Ok(home) = ae_history::state_home() {
        notices.extend(move_state(&home));
    }
    if scope == Scope::Everything {
        if let Ok(new) = ae_config::user_config_dir() {
            notices.extend(move_dir(&new.with_file_name(OLD_NAME), &new));
        }
        let project = std::env::current_dir()
            .and_then(|cwd| ae_history::ProjectId::discover(&cwd))
            .ok();
        if let Some(project) = project {
            let root = project.root();
            notices.extend(move_dir(&root.join(".nas"), &root.join(".ae")));
        }
    }
    if uses_old_variable(KEYBOARD_LAYOUT, OLD_KEYBOARD_LAYOUT) {
        notices.push(Notice::OldVariable {
            old: OLD_KEYBOARD_LAYOUT.to_string(),
            new: KEYBOARD_LAYOUT.to_string(),
        });
    }
    notices
}

fn move_state(state_home: &Path) -> Option<Notice> {
    let new = state_home.join(NEW_NAME);
    let notice = move_dir(&state_home.join(OLD_NAME), &new);
    if matches!(notice, Some(Notice::Moved { .. })) {
        let _ = fs::rename(new.join("nas.log"), new.join("ae.log"));
    }
    notice
}

/// Renames `old` to `new`, unless `new` already exists.
fn move_dir(old: &Path, new: &Path) -> Option<Notice> {
    if !old.is_dir() {
        return None;
    }
    let both_exist = || Notice::BothExist {
        old: old.to_path_buf(),
        new: new.to_path_buf(),
    };
    // Not `exists`: a dangling link is still something in the way.
    if new.symlink_metadata().is_ok() {
        return Some(both_exist());
    }
    match fs::rename(old, new) {
        Ok(()) => Some(Notice::Moved {
            old: old.to_path_buf(),
            new: new.to_path_buf(),
        }),
        // Another `ae` got here first.
        Err(_) if !old.exists() => None,
        Err(_) if new.symlink_metadata().is_ok() => Some(both_exist()),
        Err(err) => Some(Notice::MoveFailed {
            old: old.to_path_buf(),
            new: new.to_path_buf(),
            error: err.to_string(),
        }),
    }
}

/// The notices still to show and the lasting ones already shown:
/// `<state_home>/ae/rename.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Record {
    pending: Vec<Notice>,
    told: Vec<Notice>,
}

fn record_path() -> Option<PathBuf> {
    let home = ae_history::state_home().ok()?;
    Some(home.join(NEW_NAME).join("rename.json"))
}

/// Keeps `notices` for the next run that has someone to tell.
pub fn keep_for_later(notices: Vec<Notice>) {
    if let Some(path) = record_path() {
        keep_at(&path, notices);
    }
}

/// The notices to show now: `notices` plus the ones kept by
/// [`keep_for_later`], minus the lasting ones already told.
pub fn take_untold(notices: Vec<Notice>) -> Vec<Notice> {
    match record_path() {
        Some(path) => take_at(&path, notices),
        None => notices,
    }
}

fn keep_at(path: &Path, notices: Vec<Notice>) {
    let mut record = read_record(path);
    if add(&mut record, notices) {
        write_record(path, &record);
    }
}

fn take_at(path: &Path, notices: Vec<Notice>) -> Vec<Notice> {
    let mut record = read_record(path);
    add(&mut record, notices);
    let pending = std::mem::take(&mut record.pending);
    if !pending.is_empty() {
        let lasting = pending.iter().filter(|notice| notice.is_lasting());
        record.told.extend(lasting.cloned());
        write_record(path, &record);
    }
    pending
}

/// Queues what is neither queued nor already told; whether anything
/// was.
fn add(record: &mut Record, notices: Vec<Notice>) -> bool {
    let before = record.pending.len();
    for notice in notices {
        if !record.pending.contains(&notice) && !record.told.contains(&notice) {
            record.pending.push(notice);
        }
    }
    record.pending.len() != before
}

fn read_record(path: &Path) -> Record {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Best effort: if it can't be written, the worst case is a notice
/// shown twice.
fn write_record(path: &Path, record: &Record) {
    let Ok(json) = serde_json::to_vec_pretty(record) else {
        return;
    };
    let written = path
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| ae_history::write_atomic(path, &json));
    if let Err(err) = written {
        tracing::warn!(error = %err, "could not write the rename record");
    }
}

fn uses_old_variable(new: &str, old: &str) -> bool {
    std::env::var_os(new).is_none() && std::env::var_os(old).is_some()
}

/// The keyboard layout's variable, under its new or its old name; the
/// new one wins.
pub fn keyboard_layout_variable() -> Option<String> {
    let name = if uses_old_variable(KEYBOARD_LAYOUT, OLD_KEYBOARD_LAYOUT) {
        OLD_KEYBOARD_LAYOUT
    } else {
        KEYBOARD_LAYOUT
    };
    std::env::var(name).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        Catalog::load("en", None).0
    }

    #[test]
    fn only_the_old_directory_is_moved_with_everything_in_it() {
        let home = tempfile::tempdir().unwrap();
        let (old, new) = (home.path().join("nas"), home.path().join("ae"));
        fs::create_dir_all(old.join("history/abc")).unwrap();
        fs::write(old.join("history/abc/journal.jsonl"), "{}\n").unwrap();
        fs::write(old.join("nas.log"), "old log\n").unwrap();

        let notice = move_state(home.path());

        assert_eq!(
            notice,
            Some(Notice::Moved {
                old: old.clone(),
                new: new.clone()
            })
        );
        assert!(!old.exists(), "a rename, not a copy");
        assert_eq!(
            fs::read_to_string(new.join("history/abc/journal.jsonl")).unwrap(),
            "{}\n"
        );
        assert_eq!(fs::read_to_string(new.join("ae.log")).unwrap(), "old log\n");
    }

    #[test]
    fn with_both_directories_nothing_is_touched() {
        let home = tempfile::tempdir().unwrap();
        let (old, new) = (home.path().join("nas"), home.path().join("ae"));
        for (dir, content) in [(&old, "old"), (&new, "new")] {
            fs::create_dir(dir).unwrap();
            fs::write(dir.join("config.toml"), content).unwrap();
        }

        let notice = move_dir(&old, &new);

        assert!(matches!(notice, Some(Notice::BothExist { .. })));
        assert_eq!(fs::read_to_string(old.join("config.toml")).unwrap(), "old");
        assert_eq!(fs::read_to_string(new.join("config.toml")).unwrap(), "new");
    }

    #[test]
    fn without_an_old_directory_there_is_nothing_to_say() {
        let home = tempfile::tempdir().unwrap();
        let (old, new) = (home.path().join("nas"), home.path().join("ae"));
        assert_eq!(move_dir(&old, &new), None);
        assert!(!new.exists());

        fs::create_dir(&new).unwrap();
        assert_eq!(move_dir(&old, &new), None);
    }

    #[test]
    fn a_lasting_notice_is_told_once_and_a_kept_move_is_not_lost() {
        let home = tempfile::tempdir().unwrap();
        let record = home.path().join("ae/rename.json");
        let moved = Notice::Moved {
            old: "/s/nas".into(),
            new: "/s/ae".into(),
        };
        let both = Notice::BothExist {
            old: "/c/nas".into(),
            new: "/c/ae".into(),
        };

        // What `ae hook` does: it moved the history, nobody saw it.
        keep_at(&record, vec![moved.clone(), both.clone()]);
        keep_at(&record, vec![both.clone()]);

        assert_eq!(
            take_at(&record, vec![both.clone()]),
            vec![moved, both.clone()]
        );
        assert_eq!(take_at(&record, vec![both]), vec![]);
    }

    #[test]
    fn several_notices_fit_one_line() {
        let notices = [
            Notice::Moved {
                old: "/s/nas".into(),
                new: "/s/ae".into(),
            },
            Notice::OldVariable {
                old: "NAS_X".into(),
                new: "AE_X".into(),
            },
        ];
        let line = text(&catalog(), &notices).unwrap();
        assert!(!line.contains('\n'), "{line}");
        assert!(line.contains("/s/ae") && line.contains("AE_X"), "{line}");
        assert_eq!(text(&catalog(), &[]), None);
    }
}

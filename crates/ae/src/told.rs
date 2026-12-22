//! What ae tells only once, ever: a warning whose reader needs it no
//! more once read, and that would otherwise come back on every start.
//! Kept by name in `<state_home>/ae/told.json`.

use std::fs;
use std::path::{Path, PathBuf};

fn record_path() -> Option<PathBuf> {
    Some(ae_history::state_home().ok()?.join("ae").join("told.json"))
}

/// Whether `name` is still to be told, and from now on told: `true`
/// the first time, `false` after. Without a state directory, or when
/// the record can't be written, it is told, as a warning would be.
pub fn first_time(name: &str) -> bool {
    match record_path() {
        Some(path) => first_time_at(&path, name),
        None => true,
    }
}

fn first_time_at(path: &Path, name: &str) -> bool {
    let mut told: Vec<String> = fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    if told.iter().any(|told| told == name) {
        return false;
    }
    told.push(name.to_string());
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(&told)
        && let Err(err) = fs::write(path, text)
    {
        tracing::warn!(error = %err, path = %path.display(), "could not record a told warning");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_told_once_and_others_still_are() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ae").join("told.json");
        assert!(first_time_at(&path, "switch-buffer-now"));
        assert!(!first_time_at(&path, "switch-buffer-now"));
        assert!(first_time_at(&path, "another"));
        assert!(!first_time_at(&path, "another"));
        assert!(!first_time_at(&path, "switch-buffer-now"));
    }

    #[test]
    fn a_record_that_doesnt_read_is_started_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("told.json");
        std::fs::write(&path, "not json").unwrap();
        assert!(first_time_at(&path, "x"));
        assert!(!first_time_at(&path, "x"));
    }
}

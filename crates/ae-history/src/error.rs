//! The history's own failures, carried inside `io::Error` — the type
//! every history function already returns — so a caller that shows one
//! to a person can find it again ([`HistoryError::of`]) and render it
//! through the interface catalog ([`HistoryError::catalog_key`],
//! docs/decisions/0016-i18n.md §2). `Display` is English, for logs, the
//! AI tools' JSON and tests; never shown to a person directly.

use std::fmt;
use std::io;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryError {
    /// An atomic write was asked for a path with no file name.
    NoFileNameToWrite,
    /// A path with no file name can't go to the trash.
    NoFileNameToTrash,
    /// No checkpoint has this id.
    CheckpointNotFound(String),
    /// `HOME` is not set, and neither is the XDG variable that would
    /// replace it.
    HomeNotSet,
    /// A path that can't be resolved: it ends in no file name, or no
    /// ancestor of it exists.
    UnresolvablePath,
}

impl fmt::Display for HistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HistoryError::NoFileNameToWrite => {
                write!(f, "path has no file name for an atomic write")
            }
            HistoryError::NoFileNameToTrash => {
                write!(f, "path has no file name, so it can't go to the trash")
            }
            HistoryError::CheckpointNotFound(id) => write!(f, "checkpoint not found: {id}"),
            HistoryError::HomeNotSet => write!(f, "the HOME environment variable is not set"),
            HistoryError::UnresolvablePath => write!(f, "path can't be resolved"),
        }
    }
}

impl std::error::Error for HistoryError {}

impl HistoryError {
    /// The interface catalog key for this error.
    pub fn catalog_key(&self) -> &'static str {
        match self {
            HistoryError::NoFileNameToWrite => "history-error-no-file-name-to-write",
            HistoryError::NoFileNameToTrash => "history-error-no-file-name-to-trash",
            HistoryError::CheckpointNotFound(_) => "history-error-checkpoint-not-found",
            HistoryError::HomeNotSet => "history-error-home-not-set",
            HistoryError::UnresolvablePath => "history-error-unresolvable-path",
        }
    }

    /// The Fluent placeables [`HistoryError::catalog_key`]'s message
    /// needs.
    pub fn catalog_args(&self) -> Vec<(&'static str, ae_translations::FluentValue<'static>)> {
        match self {
            HistoryError::CheckpointNotFound(id) => vec![("id", id.clone().into())],
            _ => vec![],
        }
    }

    /// The history error inside `err`, if it carries one.
    pub fn of(err: &io::Error) -> Option<&HistoryError> {
        err.get_ref()?.downcast_ref::<HistoryError>()
    }

    pub(crate) fn into_io(self) -> io::Error {
        let kind = match self {
            HistoryError::NoFileNameToWrite
            | HistoryError::NoFileNameToTrash
            | HistoryError::UnresolvablePath => io::ErrorKind::InvalidInput,
            HistoryError::CheckpointNotFound(_) | HistoryError::HomeNotSet => {
                io::ErrorKind::NotFound
            }
        };
        io::Error::new(kind, self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_io_error_gives_its_history_error_back() {
        let err = HistoryError::CheckpointNotFound("cp1".to_string()).into_io();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert_eq!(
            HistoryError::of(&err),
            Some(&HistoryError::CheckpointNotFound("cp1".to_string()))
        );
        assert_eq!(err.to_string(), "checkpoint not found: cp1");
        assert!(HistoryError::of(&io::Error::other("x")).is_none());
    }

    #[test]
    fn every_catalog_key_is_in_both_catalogs() {
        for error in [
            HistoryError::NoFileNameToWrite,
            HistoryError::NoFileNameToTrash,
            HistoryError::CheckpointNotFound("cp1".to_string()),
            HistoryError::HomeNotSet,
            HistoryError::UnresolvablePath,
        ] {
            let key = error.catalog_key();
            let (english, _) = ae_translations::Catalog::load("en", None);
            assert_ne!(english.get(key), key, "missing in en.ftl");
            let portuguese = include_str!("../../ae-translations/catalogs/pt-BR.ftl");
            assert!(
                portuguese
                    .lines()
                    .any(|line| line.starts_with(&format!("{key} ="))),
                "missing in pt-BR.ftl: {key}"
            );
        }
    }
}

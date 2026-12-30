//! `--json`: what every command that prints state writes for a program.
//! The rules and the shape of each are in docs/json.md, whose examples
//! are what the tests compare with.

use std::fmt;
use std::io;

use ae_translations::Catalog;
use serde_json::{Map, Value, json};

/// Goes up when a program that reads the output would have to change.
const SCHEMA: u32 = 1;

/// Whether `args` ask for JSON, right or wrong as the rest of them may be.
pub fn asked(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--json")
}

/// The catalog of all that is JSON: the same in any language.
pub fn catalog() -> Catalog {
    Catalog::load("en", None).0
}

/// The one object a command prints: `fields`, after the schema.
pub fn document(fields: Value) -> String {
    let mut whole = Map::new();
    whole.insert("schema".to_string(), SCHEMA.into());
    if let Value::Object(fields) = fields {
        whole.extend(fields);
    }
    crate::hooks_install::pretty(&Value::Object(whole))
}

/// Why a command has nothing to print.
#[derive(Debug)]
struct Failure {
    kind: &'static str,
    message: String,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for Failure {}

/// `kind` is one of those in docs/json.md, and `message` is for a person.
pub fn failure(kind: &'static str, message: String) -> io::Error {
    io::Error::other(Failure { kind, message })
}

/// The object on stderr when a command fails.
fn error_document(error: &io::Error) -> String {
    let failure = error.get_ref().and_then(|e| e.downcast_ref::<Failure>());
    let (kind, message) = match failure {
        Some(Failure { kind, message }) => (*kind, message.clone()),
        None => ("io", crate::app::error_text(&catalog(), error)),
    };
    document(json!({ "error": { "kind": kind, "message": message } }))
}

/// The end of a command asked for JSON: an error goes to stderr as JSON,
/// not as `main` would write it, and the process ends with 1.
pub fn finish(result: io::Result<()>) -> io::Result<()> {
    if let Err(error) = result {
        eprint!("{}", error_document(&error));
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const DOCS: &str = include_str!("../../../docs/json.md");

    /// The examples under the heading of `command` in docs/json.md.
    fn documented(command: &str) -> Vec<Value> {
        let heading = format!("\n## {command}\n");
        let (_, section) = DOCS
            .split_once(&heading)
            .expect("a section in docs/json.md");
        let section = section.split("\n## ").next().unwrap();
        let examples = section.split("```json\n").skip(1);
        examples
            .map(|example| {
                let example = example.split("```").next().unwrap();
                serde_json::from_str(example).expect("the example is JSON")
            })
            .collect()
    }

    /// `written` is, field by field, the only example of `command`.
    pub(crate) fn assert_documented(command: &str, written: &str) {
        let written: Value = serde_json::from_str(written).expect("nothing but JSON");
        assert_eq!(documented(command), [written], "docs/json.md, {command}");
    }

    #[test]
    fn an_error_is_as_documented() {
        let error = failure(
            "unknown-option",
            "ae hooks: unknown option: --jsn".to_string(),
        );
        assert_documented("Errors", &error_document(&error));
    }

    #[test]
    fn an_error_of_the_system_is_io() {
        let error = io::Error::from(io::ErrorKind::PermissionDenied);
        let written: Value = serde_json::from_str(&error_document(&error)).unwrap();
        assert_eq!(written["error"]["kind"], "io");
        assert_eq!(written["error"]["message"], "permission denied");
    }

    /// Every kind of error or warning `ae --check-config` can tell is in
    /// its list.
    #[test]
    fn the_kinds_of_a_configuration_error_are_documented() {
        let keys = include_str!("../../ae-translations/catalogs/en.ftl")
            .lines()
            .filter_map(|line| line.split_once(" =").map(|(key, _)| key))
            .filter(|key| key.starts_with("config-error-") || key.starts_with("keymap-error-"))
            // Added to the message of any of them.
            .filter(|key| *key != "config-error-suggestion");
        let missing: Vec<_> = keys
            .map(crate::config_render::kind_of)
            .filter(|kind| !DOCS.contains(&format!("`{kind}`")))
            .collect();
        assert!(missing.is_empty(), "not in docs/json.md: {missing:?}");
    }
}

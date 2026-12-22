//! ae's host for Ashilla (docs/decisions/0025-ashilla-for-the-light-tier.md):
//! the one place where Ashilla code meets ae's buffers, files and
//! permissions.
//!
//! Ashilla's own host (`ashilla::Host`) keeps the capability records:
//! who holds what, what was narrowed, passed on or revoked, and a log of
//! every use. For a call, ae lends it [`Lent`], which owns ae's buffers
//! for that call and is asked to approve each use before it performs
//! it. Approval is ae's permissions by effect: each Ashilla effect is
//! one of `ae_commands::Effect` ([`ae_effect`]), and one that needs
//! approval goes through the project's policy (`permissions.toml`), its
//! decision recorded in the project's decision log, like an agent's
//! (docs/decisions/0006-ia-trabalha-pelo-nas.md §5).
//!
//! Edits are transactions against the version the package read: the
//! buffer's `Document::revision`. They are applied here as one undo
//! step each, and listed in [`Lent::applied`]; the app journals them,
//! with their author, once the call returns.

use std::path::{Path, PathBuf};

use ae_commands::Effect as AeEffect;
use ae_history::{Author, PermissionDecision, PermissionDecisionEntry, PermissionSource};
use ashilla::{BufferId, Effect, Effects, Use};

use crate::app::Buffer;

/// The engine `>(` evaluates in: your own session's. Its edits are
/// yours.
pub const SESSION_ENGINE: &str = "you";

/// The ae effect an Ashilla effect is, for permission and for `? Space`.
pub fn ae_effect(effect: Effect) -> AeEffect {
    match effect {
        Effect::FsRead => AeEffect::ReadFile,
        Effect::BufferEdit => AeEffect::WriteBuffer,
    }
}

/// Who an engine's edits are by, in ae's history.
pub fn author_of(engine: &str) -> Author {
    if engine == SESSION_ENGINE {
        Author::User
    } else {
        Author::Extension {
            name: engine.to_string(),
        }
    }
}

/// The policy key of a read outside the project. No policy allows it
/// yet, so it is always refused; the decision is still recorded, like
/// any other that needed approval.
const READ_OUTSIDE_PROJECT: &str = "read-outside-project";

/// One edit transaction applied during a call.
pub struct Applied {
    pub buffer: u64,
    pub author: Author,
    pub changes: Vec<ae_text::TextChange>,
}

/// What ae lends Ashilla's host for one call.
pub struct Lent {
    pub buffers: Vec<Buffer>,
    pub project_root: Option<PathBuf>,
    pub history_dir: Option<PathBuf>,
    pub applied: Vec<Applied>,
}

impl Lent {
    fn buffer(&self, id: BufferId) -> Result<&Buffer, String> {
        self.buffers
            .iter()
            .find(|b| b.uid.raw() == id.raw() as u64)
            .ok_or_else(|| "the buffer is closed".to_string())
    }

    /// Decides a use that needs approval by the project's policy, and
    /// records the decision.
    fn ask(&self, by: &str, op: &str, key: &str, effect: Option<AeEffect>) -> Result<(), String> {
        let allowed = match (effect, self.history_dir.as_deref()) {
            (Some(effect), Some(dir)) => ae_history::load_permissions(dir)
                .map(|policy| ae_commands::allowed_by_policy(effect, &policy))
                .unwrap_or(false),
            _ => false,
        };
        if let Some(dir) = self.history_dir.as_deref() {
            let entry = PermissionDecisionEntry {
                ts: ae_history::now_unix(),
                agent: "ashilla".to_string(),
                session: by.to_string(),
                command: op.to_string(),
                effect: key.to_string(),
                decision: if allowed {
                    PermissionDecision::Allowed {
                        source: PermissionSource::File,
                    }
                } else {
                    PermissionDecision::Denied
                },
            };
            if let Err(err) = ae_history::record_permission_decision(dir, &entry) {
                tracing::warn!(error = %err, "could not record an Ashilla permission decision");
            }
        }
        if allowed {
            Ok(())
        } else {
            Err(format!(
                "{op} needs approval ({key}), and this project doesn't allow it; run ae --permissions to see the policy"
            ))
        }
    }

    fn inside_project(&self, path: &Path) -> bool {
        self.project_root
            .as_deref()
            .is_some_and(|root| path.starts_with(root))
    }
}

impl Effects for Lent {
    fn approve(&mut self, request: &Use) -> Result<(), String> {
        tracing::info!(
            engine = request.by,
            op = request.op,
            effect = request.effect.name(),
            path = ?request.path,
            "ashilla use"
        );
        if let Some(path) = request.path
            && !self.inside_project(path)
        {
            return self.ask(request.by, request.op, READ_OUTSIDE_PROJECT, None);
        }
        let effect = ae_effect(request.effect);
        match effect.policy_key() {
            Some(key) => self.ask(request.by, request.op, key, Some(effect)),
            None => Ok(()),
        }
    }

    fn read_file(&mut self, path: &Path, max: usize) -> Result<String, String> {
        let name = path.display();
        let len = std::fs::metadata(path)
            .map_err(|e| format!("{name}: {e}"))?
            .len();
        if len > max as u64 {
            return Err(format!(
                "{name}: {len} bytes don't fit in the package's memory"
            ));
        }
        std::fs::read_to_string(path).map_err(|e| format!("{name}: {e}"))
    }

    fn buffer_read(&mut self, buffer: BufferId, max: usize) -> Result<(u64, String), String> {
        let document = &self.buffer(buffer)?.document;
        if document.len_bytes() > max {
            return Err(format!(
                "the buffer's {} bytes don't fit in the package's memory",
                document.len_bytes()
            ));
        }
        Ok((document.revision(), document.full_text()))
    }

    fn buffer_edit(
        &mut self,
        by: &str,
        buffer: BufferId,
        base: u64,
        changes: &[(usize, usize, String)],
    ) -> Result<u64, String> {
        let index = self
            .buffers
            .iter()
            .position(|b| b.uid.raw() == buffer.raw() as u64)
            .ok_or("the buffer is closed")?;
        let target = &mut self.buffers[index];
        if target.read_only {
            return Err("the buffer is read-only".into());
        }
        let document = &mut target.document;
        let version = document.revision();
        if base != version {
            return Err(format!(
                "stale edit: it read version {base}, and the buffer is at version {version}"
            ));
        }
        let text = document.full_text();
        let mut changes = changes.to_vec();
        ashilla::check_changes(&text, &mut changes)?;
        let replacements = to_chars(&text, &changes);
        let mut scratch = ae_text::Cursor::at_start();
        let applied = document.apply_replacements(&mut scratch, &replacements);
        let version = document.revision();
        if !applied.is_empty() {
            self.applied.push(Applied {
                buffer: buffer.raw() as u64,
                author: author_of(by),
                changes: applied,
            });
        }
        Ok(version)
    }
}

/// How a call ended, for the echo area.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Value(ashilla::Data),
    /// It failed, ran out of fuel, memory or time, or was refused:
    /// stopped for this call, the engine kept.
    Failed(String),
    /// A bug in the VM: a panic, or an invariant it reported as broken.
    /// The engine is dropped; the next call starts a new one.
    Bug(String),
}

/// The memory a session engine may use.
const SESSION_MEMORY: usize = 32 << 20;

/// Your session's engine (`>(`) and the host it lives in, made on
/// first use.
#[derive(Default)]
pub struct Session {
    host: Option<ashilla::Host>,
    engine: Option<ashilla::Package>,
    /// The buffer its `buffer` capability names.
    buffer: Option<u64>,
}

impl Session {
    /// Evaluates `source` in the session's engine, as a new version of
    /// its module, with `lent` doing the uses. `active` is the buffer
    /// `buffer` names in its `caps`; `files` is a read capability for
    /// the whole file system, where a read outside the project asks
    /// for approval.
    pub fn eval(&mut self, source: &str, lent: Lent, active: u64) -> (Outcome, Lent) {
        let host = self
            .host
            .get_or_insert_with(|| {
                ashilla::Host::new(file_system_root(lent.project_root.as_deref()))
            })
            .clone();
        if self.engine.is_none() {
            match new_session_engine(&host) {
                Ok(engine) => {
                    self.engine = Some(engine);
                    self.buffer = None;
                }
                Err(err) => return (Outcome::Bug(err.to_string()), lent),
            }
        }
        let Some(engine) = self.engine.as_mut() else {
            return (Outcome::Bug("no engine".into()), lent);
        };
        if self.buffer != Some(active) {
            let cap = host.buffer_cap(BufferId::from_raw(active as usize));
            if let Err(err) = engine.grant("buffer", cap) {
                return (Outcome::Failed(err.to_string()), lent);
            }
            self.buffer = Some(active);
        }
        let (result, lent) = host.lend(lent, || ashilla::repl::eval(source, engine));
        let outcome = match result {
            Ok(Ok(value)) => Outcome::Value(value),
            Ok(Err(ashilla::Error::Internal(message))) => Outcome::Bug(message),
            Ok(Err(err)) => Outcome::Failed(err.to_string()),
            Err(panic) => Outcome::Bug(panic_message(panic.as_ref())),
        };
        if matches!(outcome, Outcome::Bug(_)) {
            self.engine = None;
            self.buffer = None;
        }
        (outcome, lent)
    }
}

fn new_session_engine(host: &ashilla::Host) -> Result<ashilla::Package, ashilla::Error> {
    let limits = ashilla::Limits {
        memory: SESSION_MEMORY,
        fuel: ashilla::repl::LINE_FUEL,
    };
    let mut engine = ashilla::Package::new(
        SESSION_ENGINE,
        &[Effect::FsRead, Effect::BufferEdit],
        host,
        limits,
    )?;
    engine.grant("files", host.fs_cap())?;
    Ok(engine)
}

/// The root above the project (or the current directory): the session
/// engine's `files` reaches everything, and ae approves each read.
fn file_system_root(project: Option<&Path>) -> PathBuf {
    let start = project
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    start
        .ancestors()
        .last()
        .map(Path::to_path_buf)
        .unwrap_or(start)
}

fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic".to_string())
}

/// Byte offsets (Ashilla's) as character offsets (the document's), in
/// one pass: `changes` are sorted and on character boundaries.
fn to_chars(text: &str, changes: &[(usize, usize, String)]) -> Vec<ae_text::Replacement> {
    let mut chars = 0;
    let mut at = 0;
    let mut char_at = |byte: usize| {
        chars += text[at..byte].chars().count();
        at = byte;
        chars
    };
    changes
        .iter()
        .map(|(start, end, insert)| {
            let from = char_at(*start);
            let to = char_at(*end);
            ae_text::Replacement {
                from,
                to,
                text: insert.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_offsets_become_character_offsets() {
        let text = "aé b ção";
        let changes = vec![
            (1, 3, "e".to_string()),
            (4, 5, "B".to_string()),
            (6, 11, String::new()),
        ];
        let got: Vec<(usize, usize)> = to_chars(text, &changes)
            .iter()
            .map(|r| (r.from, r.to))
            .collect();
        assert_eq!(got, vec![(1, 2), (3, 4), (5, 8)]);
    }

    #[test]
    fn the_session_engine_is_you_and_a_package_is_an_extension() {
        assert_eq!(author_of(SESSION_ENGINE), Author::User);
        assert_eq!(
            author_of("lines"),
            Author::Extension {
                name: "lines".into()
            }
        );
    }

    #[test]
    fn effects_are_ae_effects() {
        assert_eq!(ae_effect(Effect::FsRead), AeEffect::ReadFile);
        assert_eq!(ae_effect(Effect::BufferEdit), AeEffect::WriteBuffer);
    }
}

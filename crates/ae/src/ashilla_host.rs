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
use ashilla::{BufferId, Effect, Effects, LineAnswer, LineQuery, Use};

use crate::app::Buffer;
use ae_config::BufferKind;

/// The engine `>(` evaluates in: your own session's. Its edits are
/// yours.
pub const SESSION_ENGINE: &str = "you";

/// The ae effect an Ashilla effect is, for permission and for `? Space`.
pub fn ae_effect(effect: Effect) -> AeEffect {
    match effect {
        Effect::FsRead => AeEffect::ReadFile,
        Effect::BufferEdit | Effect::BufferOpen => AeEffect::WriteBuffer,
    }
}

/// The engine `init.ashl` runs in: your configuration. Its edits are
/// yours too.
pub const INIT_ENGINE: &str = "init";

/// Who an engine's edits are by, in ae's history.
pub fn author_of(engine: &str) -> Author {
    if engine == SESSION_ENGINE || engine == INIT_ENGINE {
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

/// A buffer an engine asked to show during a call, for the app to open
/// once it returns, where the window rules say.
#[derive(Debug, PartialEq, Eq)]
pub struct Shown {
    pub owner: String,
    /// Without the stars it shows with.
    pub name: String,
    pub text: String,
}

/// How many buffers an engine may have open, and how long the text of
/// each may be, in bytes. ae's copy of the text is outside the
/// package's own memory, so it has a limit of its own.
const MAX_OPENED: usize = 8;
const MAX_OPENED_TEXT: usize = 8 << 20;

/// What ae lends Ashilla's host for one call.
pub struct Lent {
    pub buffers: Vec<Buffer>,
    pub project_root: Option<PathBuf>,
    pub history_dir: Option<PathBuf>,
    pub applied: Vec<Applied>,
    /// What `buffer-open` asked for, each buffer once.
    pub shown: Vec<Shown>,
    /// The active window's cursors, for `buffer-selections`, and where
    /// an edit that says so leaves them.
    pub selections: Option<Active>,
}

/// The active window's buffer and cursors, lent for a call.
pub struct Active {
    pub buffer: u64,
    pub cursors: ae_text::Cursors,
}

impl Active {
    /// The ranges in the order `buffer-selections` gives them: the
    /// primary first, then the rest in document order. Indices into
    /// `cursors.ranges()`.
    fn order(&self) -> Vec<usize> {
        let primary = self.cursors.primary_index();
        std::iter::once(primary)
            .chain((0..self.cursors.len()).filter(|i| *i != primary))
            .collect()
    }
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

    fn buffer_read(
        &mut self,
        buffer: BufferId,
        range: Option<(usize, usize)>,
        max: usize,
    ) -> Result<(u64, String), String> {
        let document = &self.buffer(buffer)?.document;
        let (start, end) = range.unwrap_or((0, document.len_bytes()));
        ashilla::check_range(&Bytes(document), start, end)?;
        if end - start > max {
            return Err(format!(
                "the buffer's {} bytes don't fit in the package's memory",
                end - start
            ));
        }
        let text = match range {
            None => document.full_text(),
            Some(_) => document.text_in_bytes(start, end),
        };
        Ok((document.revision(), text))
    }

    fn buffer_lines(
        &mut self,
        buffer: BufferId,
        query: LineQuery,
    ) -> Result<(u64, LineAnswer), String> {
        let document = &self.buffer(buffer)?.document;
        Ok((document.revision(), lines_of(document, query)?))
    }

    fn buffer_selections(
        &mut self,
        buffer: BufferId,
    ) -> Result<(u64, ashilla::Selections), String> {
        let document = &self.buffer(buffer)?.document;
        let byte = |at: usize| document.char_to_byte(at.min(document.len_chars()));
        let selections = match &self.selections {
            Some(active) if active.buffer == buffer.raw() as u64 => {
                let ranges = active.cursors.ranges();
                active
                    .order()
                    .into_iter()
                    .map(|i| {
                        let range = ranges[i];
                        let head = range.position;
                        (byte(range.selection_anchor.unwrap_or(head)), byte(head))
                    })
                    .collect()
            }
            // A buffer no window has active: where its cursor was left.
            _ => {
                let at = byte(self.buffer(buffer)?.cursor_to_resume().position);
                vec![(at, at)]
            }
        };
        Ok((document.revision(), selections))
    }

    fn buffer_edit(
        &mut self,
        by: &str,
        buffer: BufferId,
        base: u64,
        changes: &[(usize, usize, String)],
        selections: Option<&[(usize, usize)]>,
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
        let mut changes = changes.to_vec();
        ashilla::check_changes(&Bytes(document), &mut changes)?;
        let replacements = to_chars(document, &changes);
        let applied = match selections {
            None => {
                let mut scratch = ae_text::Cursor::at_start();
                let applied = document.apply_replacements(&mut scratch, &replacements);
                // The active window's cursors follow the edit, as any
                // window's do.
                if let Some(active) = self
                    .selections
                    .as_mut()
                    .filter(|active| active.buffer == buffer.raw() as u64)
                {
                    active.cursors.after_changes(&applied);
                }
                applied
            }
            Some(selections) => {
                let Some(active) = self
                    .selections
                    .as_mut()
                    .filter(|active| active.buffer == buffer.raw() as u64)
                else {
                    return Err("only the active buffer's selections can be placed".into());
                };
                ashilla::check_selections_after(&Bytes(document), &changes, selections)?;
                let (landed, primary) =
                    landing(active, selections, |at| char_after(document, &changes, at));
                document.apply_replacements_landing(
                    &mut active.cursors,
                    &replacements,
                    landed,
                    primary,
                )
            }
        };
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

    fn buffer_open(&mut self, by: &str, name: &str, text: &str) -> Result<(), String> {
        // The shape of a command's name: never a path, so never a
        // file's buffer.
        if !is_command_name(name) {
            return Err(format!(
                "{name:?}: a buffer's name is lowercase letters, digits and dashes"
            ));
        }
        let shown_as = format!("*{name}*");
        if BufferKind::of(&shown_as) != BufferKind::Package {
            return Err(format!("{shown_as} is ae's own buffer"));
        }
        let taken = self
            .buffers
            .iter()
            .find(|buffer| buffer.special.as_deref() == Some(name));
        if taken.is_some_and(|buffer| buffer.owner.as_deref() != Some(by)) {
            return Err(format!("{shown_as} is another package's buffer"));
        }
        if text.len() > MAX_OPENED_TEXT {
            return Err(format!(
                "{shown_as}: {} bytes are too many to show (the most is {MAX_OPENED_TEXT})",
                text.len()
            ));
        }
        if let Some(shown) = self.shown.iter_mut().find(|shown| shown.name == name) {
            shown.text = text.to_string();
            return Ok(());
        }
        let is_open = |shown: &&Shown| {
            let name = Some(shown.name.as_str());
            self.buffers.iter().any(|b| b.special.as_deref() == name)
        };
        let owned = self
            .buffers
            .iter()
            .filter(|b| b.owner.as_deref() == Some(by));
        let new = self.shown.len() - self.shown.iter().filter(is_open).count();
        if taken.is_none() && owned.count() + new >= MAX_OPENED {
            return Err(format!("{by} already has {MAX_OPENED} buffers open"));
        }
        self.shown.push(Shown {
            owner: by.to_string(),
            name: name.to_string(),
            text: text.to_string(),
        });
        Ok(())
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
    /// `init.ashl`'s engine, once loaded.
    init: Option<ashilla::Package>,
    commands: Vec<UserCommand>,
    /// The official packages loaded so far, each in an engine of its
    /// own.
    packages: Vec<Loaded>,
    /// A line has only its fuel and memory, which are the same on a busy
    /// machine, and not its second.
    #[cfg(test)]
    pub without_clock: bool,
}

/// An official package, loaded.
struct Loaded {
    name: String,
    engine: ashilla::Package,
    commands: Vec<UserCommand>,
}

/// The memory an official package may use: the buffer it reads is a
/// copy in it.
const PACKAGE_MEMORY: usize = 64 << 20;

/// A command `init.ashl` defined.
#[derive(Debug, Clone, PartialEq)]
pub struct UserCommand {
    pub name: String,
    pub description: String,
    /// What it may do: it gets the capabilities of these, and only for
    /// the time it runs.
    pub effects: Vec<Effect>,
    run: ashilla::Data,
}

/// Fuel and time for loading `init.ashl`, and for one run of a command.
const INIT_FUEL: u64 = 200_000_000;
const INIT_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

impl Session {
    fn host(&mut self, project_root: Option<&Path>) -> ashilla::Host {
        self.host
            .get_or_insert_with(|| ashilla::Host::new(file_system_root(project_root)))
            .clone()
    }

    /// The commands `init.ashl` defined, as last loaded.
    pub fn commands(&self) -> &[UserCommand] {
        &self.commands
    }

    pub fn command(&self, name: &str) -> Option<&UserCommand> {
        self.commands.iter().find(|command| command.name == name)
    }

    /// Loads `source` as `init.ashl`: a new engine, which replaces the
    /// one before only if the whole file loads and its `commands` are
    /// well formed. Returns how many commands it defines.
    pub fn load_init(
        &mut self,
        source: &str,
        project_root: Option<&Path>,
    ) -> Result<usize, String> {
        let host = self.host(project_root);
        // The engine before must leave the host first: a name is one
        // engine's. It comes back if the new one fails.
        let previous = self.init.take();
        drop(previous);
        let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            load_init_engine(&host, source)
        }));
        match loaded {
            Ok(Ok((engine, commands))) => {
                let count = commands.len();
                self.init = Some(engine);
                self.commands = commands;
                Ok(count)
            }
            Ok(Err(message)) => {
                self.commands.clear();
                Err(message)
            }
            Err(panic) => {
                self.commands.clear();
                Err(panic_message(panic.as_ref()))
            }
        }
    }

    /// Runs the command `name` from `init.ashl`, with the capabilities
    /// of the effects it declared, granted for this run and revoked
    /// after it: `buffer` for the active buffer (`buffer.edit`),
    /// `files` (`fs.read`) and `buffers` (`buffer.open`).
    pub fn run_command(&mut self, name: &str, lent: Lent, active: u64) -> (Outcome, Lent) {
        let host = self.host(lent.project_root.as_deref());
        let Some(command) = self.command(name).cloned() else {
            return (Outcome::Failed(format!("no command named {name}")), lent);
        };
        let Some(engine) = self.init.as_mut() else {
            return (Outcome::Failed("init.ashl isn't loaded".into()), lent);
        };
        let (outcome, lent) = run_in(&host, engine, &command, lent, active);
        if matches!(outcome, Outcome::Bug(_)) {
            self.init = None;
            self.commands.clear();
        }
        (outcome, lent)
    }

    /// Runs `command` of the official package `official`, loading it
    /// first if this is its first use, with its messages in `language`.
    pub fn run_package(
        &mut self,
        official: &crate::packages::Official,
        command: &str,
        language: &str,
        lent: Lent,
        active: u64,
    ) -> (Outcome, Lent) {
        let host = self.host(lent.project_root.as_deref());
        let name = &official.manifest.name;
        if !self.packages.iter().any(|p| &p.name == name) {
            let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                load_package_engine(&host, official, language)
            }));
            match loaded {
                Ok(Ok(loaded)) => self.packages.push(loaded),
                Ok(Err(message)) => {
                    return (Outcome::Failed(format!("package {name}: {message}")), lent);
                }
                Err(panic) => return (Outcome::Bug(panic_message(panic.as_ref())), lent),
            }
        }
        let Some(index) = self.packages.iter().position(|p| &p.name == name) else {
            return (Outcome::Bug("a package loaded and gone".into()), lent);
        };
        let loaded = &mut self.packages[index];
        let Some(command) = loaded.commands.iter().find(|c| c.name == command).cloned() else {
            return (
                Outcome::Failed(format!("package {name} has no command {command}")),
                lent,
            );
        };
        let (outcome, lent) = run_in(&host, &mut loaded.engine, &command, lent, active);
        if matches!(outcome, Outcome::Bug(_)) {
            self.packages.remove(index);
        }
        (outcome, lent)
    }

    /// Whether the official package `name` is loaded.
    #[cfg(test)]
    pub fn package_loaded(&self, name: &str) -> bool {
        self.packages.iter().any(|p| p.name == name)
    }
}

/// Runs `command` in `engine`, with the capabilities of the effects it
/// declared, granted for this run and revoked after it: `buffer` for
/// the active buffer (`buffer.edit`), `files` (`fs.read`) and `buffers`
/// (`buffer.open`).
fn run_in(
    host: &ashilla::Host,
    engine: &mut ashilla::Package,
    command: &UserCommand,
    lent: Lent,
    active: u64,
) -> (Outcome, Lent) {
    {
        let mut granted = Vec::new();
        for effect in &command.effects {
            let (cap_name, cap) = match effect {
                Effect::BufferEdit => (
                    "buffer",
                    host.buffer_cap(BufferId::from_raw(active as usize)),
                ),
                Effect::FsRead => ("files", host.fs_cap()),
                Effect::BufferOpen => ("buffers", host.open_cap()),
            };
            granted.push(cap);
            if let Err(err) = engine.grant(cap_name, cap) {
                granted.iter().for_each(|cap| host.revoke(*cap));
                return (Outcome::Failed(err.to_string()), lent);
            }
        }
        let (result, lent) = host.lend(lent, || {
            engine.set_fuel(INIT_FUEL);
            engine
                .with_budget(INIT_BUDGET, |p| p.call_value(&command.run, &[]))
                .value
        });
        granted.iter().for_each(|cap| host.revoke(*cap));
        let outcome = match result {
            Ok(Ok(value)) => Outcome::Value(value),
            Ok(Err(ashilla::Error::Internal(message))) => Outcome::Bug(message),
            Ok(Err(err)) => Outcome::Failed(err.to_string()),
            Err(panic) => Outcome::Bug(panic_message(panic.as_ref())),
        };
        (outcome, lent)
    }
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
        #[cfg(test)]
        let without_clock = self.without_clock;
        let (result, lent) = host.lend(lent, || {
            // The engine's own fuel is a line's.
            #[cfg(test)]
            if without_clock {
                return engine.run(source);
            }
            ashilla::repl::eval(source, engine)
        });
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

/// Loads an official package: its messages, as `messages`, then its
/// source, whose `commands` must be the ones its manifest names, each
/// within the manifest's effects.
fn load_package_engine(
    host: &ashilla::Host,
    official: &crate::packages::Official,
    language: &str,
) -> Result<Loaded, String> {
    let manifest = &official.manifest;
    let limits = ashilla::Limits {
        memory: PACKAGE_MEMORY,
        fuel: INIT_FUEL,
    };
    let mut engine = ashilla::Package::new(&manifest.name, &manifest.effects, host, limits)
        .map_err(|e| e.to_string())?;
    let mut messages = String::from("(define messages (make-map))");
    for (key, text) in manifest.messages_in(language) {
        let text = ashilla::Data::Str(text);
        messages.push_str(&format!("\n(map-set! messages '{key} {text})"));
    }
    engine.run(&messages).map_err(|e| e.to_string())?;
    engine
        .with_budget(INIT_BUDGET, |p| p.run(official.source))
        .value
        .map_err(|e| format!("{}: {e}", manifest.source))?;
    let data = engine.function("commands").map_err(|e| e.to_string())?;
    let commands = parse_commands(&data)?;
    let mut defined: Vec<_> = commands.iter().map(|c| c.name.as_str()).collect();
    let mut named: Vec<_> = manifest.commands.iter().map(String::as_str).collect();
    defined.sort();
    named.sort();
    if defined != named {
        return Err(format!(
            "it defines {}, and its manifest names {}",
            defined.join(", "),
            named.join(", ")
        ));
    }
    for command in &commands {
        if let Some(effect) = command
            .effects
            .iter()
            .find(|effect| !manifest.effects.contains(effect))
        {
            return Err(format!(
                "{} declares {}, which its manifest doesn't",
                command.name,
                effect.name()
            ));
        }
    }
    Ok(Loaded {
        name: manifest.name.clone(),
        engine,
        commands,
    })
}

fn load_init_engine(
    host: &ashilla::Host,
    source: &str,
) -> Result<(ashilla::Package, Vec<UserCommand>), String> {
    let limits = ashilla::Limits {
        memory: SESSION_MEMORY,
        fuel: INIT_FUEL,
    };
    let mut engine =
        ashilla::Package::new(INIT_ENGINE, ALL_EFFECTS, host, limits).map_err(|e| e.to_string())?;
    engine
        .with_budget(INIT_BUDGET, |p| p.run(source))
        .value
        .map_err(|e| e.to_string())?;
    let commands = match engine.function("commands") {
        Ok(data) => parse_commands(&data)?,
        // No `commands`: a file of definitions only.
        Err(ashilla::Error::Raised(_)) => Vec::new(),
        Err(err) => return Err(err.to_string()),
    };
    Ok((engine, commands))
}

/// `commands`: a list of `(name description effects procedure)`, the
/// name a symbol, the effects a list of the names in [`ALL_EFFECTS`].
fn parse_commands(data: &ashilla::Data) -> Result<Vec<UserCommand>, String> {
    use ashilla::Data;
    let Data::List(entries) = data else {
        return Err("commands: expected a list of (name description effects procedure)".into());
    };
    let mut commands: Vec<UserCommand> = Vec::new();
    for entry in entries {
        let shape = || format!("commands: {entry} isn't (name description effects procedure)");
        let Data::List(parts) = entry else {
            return Err(shape());
        };
        let [
            Data::Sym(name),
            Data::Str(description),
            effects,
            run @ Data::Procedure(_),
        ] = parts.as_slice()
        else {
            return Err(shape());
        };
        if !is_command_name(name) {
            return Err(format!(
                "commands: {name}: a command name is lowercase letters, digits and dashes"
            ));
        }
        if commands.iter().any(|command| &command.name == name) {
            return Err(format!("commands: {name} is defined twice"));
        }
        let effects = match effects {
            Data::Nil => Vec::new(),
            Data::List(effects) => effects
                .iter()
                .map(|effect| {
                    let known = match effect {
                        Data::Sym(s) => effect_named(s),
                        _ => None,
                    };
                    known.ok_or_else(|| {
                        format!(
                            "commands: {name}: unknown effect {effect}; the effects are {EFFECT_NAMES}"
                        )
                    })
                })
                .collect::<Result<Vec<_>, _>>()?,
            _ => return Err(shape()),
        };
        commands.push(UserCommand {
            name: name.clone(),
            description: description.clone(),
            effects,
            run: run.clone(),
        });
    }
    Ok(commands)
}

/// Every effect Ashilla has, and their names for a message.
const ALL_EFFECTS: &[Effect] = &[Effect::FsRead, Effect::BufferEdit, Effect::BufferOpen];
pub const EFFECT_NAMES: &str = "fs.read, buffer.edit and buffer.open";

/// The Ashilla effect `name` names, as `commands` and a manifest write it.
pub fn effect_named(name: &str) -> Option<Effect> {
    ALL_EFFECTS.iter().copied().find(|e| e.name() == name)
}

pub fn is_command_name(name: &str) -> bool {
    !name.is_empty()
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn new_session_engine(host: &ashilla::Host) -> Result<ashilla::Package, ashilla::Error> {
    let limits = ashilla::Limits {
        memory: SESSION_MEMORY,
        fuel: ashilla::repl::LINE_FUEL,
    };
    let mut engine = ashilla::Package::new(SESSION_ENGINE, ALL_EFFECTS, host, limits)?;
    engine.grant("files", host.fs_cap())?;
    engine.grant("buffers", host.open_cap())?;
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

/// `text` with `changes` (sorted, checked) applied.
/// What `query` asks of `document`'s lines, from the rope's index: the
/// same answers `ashilla::answer_lines` gives by scanning the text.
fn lines_of(document: &ae_text::Document, query: LineQuery) -> Result<LineAnswer, String> {
    Ok(match query {
        LineQuery::Count => LineAnswer::Count(document.len_lines()),
        LineQuery::Of(at) if at > document.len_bytes() => {
            return Err(format!("offset {at} is out of range"));
        }
        LineQuery::Of(at) => LineAnswer::Line(document.byte_to_line(at)),
        LineQuery::Bounds(line) if line >= document.len_lines() => {
            return Err(format!("line {line} is out of range"));
        }
        LineQuery::Bounds(line) => {
            let (start, content_end, end) = document.line_bytes(line);
            LineAnswer::Bounds {
                start,
                content_end,
                end,
            }
        }
    })
}

/// A document as the bytes Ashilla's checks see, answered from the
/// rope's index.
struct Bytes<'a>(&'a ae_text::Document);

impl ashilla::Text for Bytes<'_> {
    fn byte_len(&self) -> usize {
        self.0.len_bytes()
    }
    fn char_boundary(&self, at: usize) -> bool {
        self.0.is_char_boundary(at)
    }
}

/// Byte `at` of the text `changes` (sorted, checked) make of `document`,
/// as a character offset into that text, without making it.
fn char_after(
    document: &ae_text::Document,
    changes: &[(usize, usize, String)],
    at: usize,
) -> usize {
    let (mut bytes, mut chars) = (0isize, 0isize);
    for (start, end, insert) in changes {
        let new_start = (*start as isize + bytes) as usize;
        if at < new_start {
            break;
        }
        if at <= new_start + insert.len() {
            let before = (document.byte_to_char(*start) as isize + chars) as usize;
            return before + insert[..at - new_start].chars().count();
        }
        bytes += insert.len() as isize - (end - start) as isize;
        chars += insert.chars().count() as isize
            - (document.byte_to_char(*end) - document.byte_to_char(*start)) as isize;
    }
    (document.byte_to_char((at as isize - bytes) as usize) as isize + chars) as usize
}

/// The cursors `selections` (byte offsets, `char_at` their characters, in the order
/// `buffer-selections` gave them) make, and which is the primary. When
/// there are as many as there were, each takes the place of the one it
/// was given for, and keeps being a selection even where its anchor
/// meets its head (`s` just pressed); otherwise the first is the
/// primary.
fn landing(
    active: &Active,
    selections: &[(usize, usize)],
    char_at: impl Fn(usize) -> usize,
) -> (Vec<ae_text::Cursor>, usize) {
    let ranges = active.cursors.ranges();
    let cursor = |(anchor, head): (usize, usize), had_anchor: bool| ae_text::Cursor {
        position: char_at(head),
        selection_anchor: (anchor != head || had_anchor).then(|| char_at(anchor)),
    };
    if selections.len() != ranges.len() {
        let landed = selections.iter().map(|s| cursor(*s, false)).collect();
        return (landed, 0);
    }
    let mut landed = ranges.to_vec();
    for (given, original) in selections.iter().zip(active.order()) {
        landed[original] = cursor(*given, ranges[original].selection_anchor.is_some());
    }
    (landed, active.cursors.primary_index())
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
fn to_chars(
    document: &ae_text::Document,
    changes: &[(usize, usize, String)],
) -> Vec<ae_text::Replacement> {
    changes
        .iter()
        .map(|(start, end, insert)| ae_text::Replacement {
            from: document.byte_to_char(*start),
            to: document.byte_to_char(*end),
            text: insert.clone(),
        })
        .collect()
}

/// A line whose value is `depth` lists for the engine, each with the one
/// before twice, and 2^`depth` numbers for whoever copies it.
#[cfg(test)]
pub(crate) fn shared(depth: u32) -> String {
    format!("(let loop ((i 0) (v 5)) (if (= i {depth}) v (loop (+ i 1) (list v v))))")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_offsets_become_character_offsets() {
        let text = "aé b ção";
        let document = document_of(text);
        let changes = vec![
            (1, 3, "e".to_string()),
            (4, 5, "B".to_string()),
            (6, 11, String::new()),
        ];
        let got: Vec<(usize, usize)> = to_chars(&document, &changes)
            .iter()
            .map(|r| (r.from, r.to))
            .collect();
        assert_eq!(got, vec![(1, 2), (3, 4), (5, 8)]);
    }

    fn document_of(text: &str) -> ae_text::Document {
        let mut document = ae_text::Document::empty();
        document.replace_all(&mut ae_text::Cursor::at_start(), text);
        document
    }

    #[test]
    fn a_byte_of_the_new_text_is_the_character_it_would_be() {
        let text = "aé\r\nb ção";
        let document = document_of(text);
        let changes = vec![
            (1, 3, "日本".to_string()),
            (6, 6, "x".to_string()),
            (9, 11, String::new()),
        ];
        let mut new_text = text.to_string();
        for (start, end, insert) in changes.iter().rev() {
            new_text.replace_range(*start..*end, insert);
        }
        for at in (0..=new_text.len()).filter(|at| new_text.is_char_boundary(*at)) {
            assert_eq!(
                char_after(&document, &changes, at),
                new_text[..at].chars().count(),
                "byte {at} of {new_text:?}"
            );
        }
    }

    #[test]
    fn the_rope_answers_lines_as_ashilla_does_for_a_string() {
        for text in ["", "a", "a\n", "a\r\nb", "\n\n", "a\rb\r\n\r", "é\nçã\r\n"] {
            let document = document_of(text);
            let mut queries = vec![LineQuery::Count];
            queries.extend((0..=text.len() + 1).map(LineQuery::Of));
            queries.extend((0..=document.len_lines()).map(LineQuery::Bounds));
            for query in queries {
                assert_eq!(
                    lines_of(&document, query),
                    ashilla::answer_lines(text, query),
                    "{text:?} {query:?}"
                );
            }
        }
    }

    /// What the engine is charged for making a value and copying it for
    /// ae, with no clock: `Package::run` has none.
    #[test]
    fn a_copy_is_charged_memory_and_fuel_until_it_is_refused() {
        use ashilla::Error::{OutOfFuel, OutOfMemory};

        let host = ashilla::Host::new(std::env::temp_dir());
        let mut engine = new_session_engine(&host).unwrap();
        let mut refusal = |depth, memory, fuel| {
            engine.set_memory_limit(memory);
            engine.set_fuel(fuel);
            let refused = engine.run(&shared(depth)).err();
            engine.collect_garbage();
            (refused, engine.memory_used())
        };
        let line = ashilla::repl::LINE_FUEL;

        // Memory: a value of twice the size needs twice as much.
        let small = SESSION_MEMORY / 16;
        assert_eq!(refusal(14, small, line).0, None);
        // With no lists in it, once the stack is as large as they need.
        let (_, before) = refusal(0, small, line);
        assert_eq!(refusal(15, small, line).0, Some(OutOfMemory));
        assert_eq!(refusal(15, small * 2, line).0, None);
        assert_eq!(refusal(16, small * 2, line).0, Some(OutOfMemory));

        // Fuel: every part copied burns it, and what fills the memory of
        // a session is far from a line's.
        let (refused, after) = refusal(40, SESSION_MEMORY, line / 10);
        assert_eq!(refused, Some(OutOfMemory));
        assert_eq!(refusal(40, SESSION_MEMORY, line / 50).0, Some(OutOfFuel));

        // The copy that was refused gives back all it was charged.
        assert_eq!(after, before);
    }

    #[test]
    fn effects_are_ae_effects() {
        assert_eq!(ae_effect(Effect::FsRead), AeEffect::ReadFile);
        assert_eq!(ae_effect(Effect::BufferEdit), AeEffect::WriteBuffer);
        assert_eq!(ae_effect(Effect::BufferOpen), AeEffect::WriteBuffer);
        for effect in ALL_EFFECTS {
            assert!(EFFECT_NAMES.contains(effect.name()));
            assert_eq!(effect_named(effect.name()), Some(*effect));
        }
    }
}

//! The host: ae's core in miniature. It owns every effect (reading
//! files, editing buffers) and a record of every capability it made.
//!
//! A capability is a record here: what it allows (an effect and a
//! target: a directory, a buffer), who holds it (one package), and
//! where it came from (its parent). A package only ever holds an index
//! into its own engine's list of the records it was given. Every use
//! goes through [`Host::invoke`], the one function that touches a file
//! or a buffer. It checks the record against the caller and the
//! revocations above it, and it logs the use. There is no rule for any
//! one package, and none about the VM's internals.
//!
//! What a use does is the host's backend's: by default the host's own
//! files and buffers, as in the tests; an editor lends its own
//! [`Effects`] for a call with [`Host::lend`], and is asked to approve
//! every use before it performs it.

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

/// An effect a package may declare.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    FsRead,
    BufferEdit,
}

impl Effect {
    pub fn name(self) -> &'static str {
        match self {
            Effect::FsRead => "fs.read",
            Effect::BufferEdit => "buffer.edit",
        }
    }
}

/// A capability record, as the host knows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CapId(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BufferId(usize);

impl BufferId {
    /// The editor's own name for a buffer, for a backend that keeps
    /// its buffers itself.
    pub fn from_raw(id: usize) -> BufferId {
        BufferId(id)
    }

    pub fn raw(self) -> usize {
        self.0
    }
}

/// One use of a capability, as the backend is asked to approve it:
/// who, under which effect, what, and on what.
#[derive(Clone, Copy, Debug)]
pub struct Use<'a> {
    pub by: &'a str,
    pub effect: Effect,
    /// `read`, `buffer-read` or `buffer-edit`.
    pub op: &'static str,
    /// The file, after the capability's directory was applied and
    /// symbolic links resolved.
    pub path: Option<&'a Path>,
    pub buffer: Option<BufferId>,
}

/// What uses do, when an editor lends its own (see [`Host::lend`]).
/// The host has already checked the capability: that the caller holds
/// it, that nothing above it was revoked, and that the request fits its
/// effect and target. The backend decides whether the use is allowed
/// now, and performs it. Its refusals reach the package as errors, and
/// the host logs every use, allowed or refused.
pub trait Effects: Any {
    /// Asked before every use.
    fn approve(&mut self, request: &Use) -> Result<(), String>;
    /// The text of a file, refused if longer than `max` bytes.
    fn read_file(&mut self, path: &Path, max: usize) -> Result<String, String>;
    /// A buffer's version and text, refused if longer than `max` bytes.
    fn buffer_read(&mut self, buffer: BufferId, max: usize) -> Result<(u64, String), String>;
    /// A buffer's version and its selections, as `(anchor, head)` byte
    /// offsets into that version, the primary first. A read on the
    /// buffer capability, like [`Effects::buffer_read`].
    fn buffer_selections(&mut self, buffer: BufferId) -> Result<(u64, Selections), String>;
    /// One transaction, against version `base`: every change applies,
    /// or none, and a stale `base` is refused. `changes` are byte
    /// offsets into version `base`, sorted; the backend checks the rest
    /// against that version's text with [`check_changes`]. `selections`,
    /// when given, are where the selections land, as byte offsets into
    /// the new version, checked with [`check_selections`]. Returns the
    /// new version.
    fn buffer_edit(
        &mut self,
        by: &str,
        buffer: BufferId,
        base: u64,
        changes: &[(usize, usize, String)],
        selections: Option<&[(usize, usize)]>,
    ) -> Result<u64, String>;
}

/// A buffer's selections: `(anchor, head)` byte offsets, the primary
/// first. A cursor with nothing selected has its anchor at its head.
pub type Selections = Vec<(usize, usize)>;

/// Checks selections against the text they are offsets into: at least
/// one, each in range and on a character boundary.
pub fn check_selections(text: &str, selections: &[(usize, usize)]) -> Result<(), String> {
    if selections.is_empty() {
        return Err("a buffer has at least one selection".into());
    }
    for (anchor, head) in selections {
        for at in [*anchor, *head] {
            if at > text.len() {
                return Err(format!("selection offset {at} is out of range"));
            }
            if !text.is_char_boundary(at) {
                return Err(format!("selection offset {at} cuts a character"));
            }
        }
    }
    Ok(())
}

/// Sorts `changes` and checks them against `text`: in range, not
/// overlapping, not cutting a character.
pub fn check_changes(text: &str, changes: &mut [(usize, usize, String)]) -> Result<(), String> {
    changes.sort_by_key(|c| (c.0, c.1));
    let mut at = 0;
    for (start, end, _) in changes.iter() {
        let (start, end) = (*start, *end);
        if start < at || end < start || end > text.len() {
            return Err(format!(
                "change {start}..{end} overlaps another or is out of range"
            ));
        }
        if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
            return Err(format!("change {start}..{end} cuts a character"));
        }
        at = end;
    }
    Ok(())
}

/// What the host records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The host gave `to` a capability, derived from `from`.
    Granted {
        to: String,
        from: CapId,
        cap: CapId,
    },
    /// `by` made a narrower capability from one it holds.
    Narrowed {
        by: String,
        from: CapId,
        cap: CapId,
        dir: String,
    },
    /// `from` passed a capability on to `to`, through the host.
    Delegated {
        from: String,
        to: String,
        sent: CapId,
        cap: CapId,
    },
    /// A use, allowed or not.
    Used {
        by: String,
        cap: CapId,
        op: &'static str,
        detail: String,
        allowed: bool,
    },
    Revoked {
        cap: CapId,
    },
}

/// One edit transaction on a buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    /// Who made it: the package holding the capability, as the host
    /// knows it. Not something the package says.
    pub author: String,
    /// The version the package read, and edited against.
    pub base: u64,
    /// The version the edit made.
    pub version: u64,
    /// `(start, end, text)`, byte offsets into the base version.
    pub changes: Vec<(usize, usize, String)>,
}

/// What a package asks the host for. Its text is the package's own
/// strings, shared, not copied.
pub(crate) enum Request<'a> {
    Read {
        path: Rc<str>,
        max: usize,
    },
    Narrow(Rc<str>),
    /// The text is refused if longer than `max`.
    BufferRead {
        max: usize,
    },
    BufferSelections,
    BufferEdit {
        base: u64,
        changes: &'a [(usize, usize, Rc<str>)],
        selections: Option<&'a [(usize, usize)]>,
    },
}

pub(crate) enum Reply {
    Text(String),
    Cap(CapId),
    Snapshot(u64, String),
    Selections(u64, Selections),
    Version(u64),
}

#[derive(Clone)]
enum Target {
    /// Canonical, so a symlink can't lead out of it.
    Dir(PathBuf),
    Buffer(usize),
}

struct Record {
    effect: Effect,
    target: Target,
    parent: Option<CapId>,
    /// The package that holds it; `None` for the host's own.
    holder: Option<String>,
    revoked: bool,
}

struct Buffer {
    text: String,
    version: u64,
    history: Vec<Edit>,
    selections: Selections,
}

struct State {
    root: PathBuf,
    records: Vec<Record>,
    log: Vec<Event>,
    reads: usize,
    buffers: Vec<Buffer>,
    packages: HashSet<String>,
    /// The editor's backend, while one is lent.
    lent: Option<Box<dyn Effects>>,
}

#[derive(Clone)]
pub struct Host(Rc<RefCell<State>>);

impl Host {
    /// A host whose file system is the directory `root`.
    pub fn new(root: impl Into<PathBuf>) -> Host {
        let root: PathBuf = root.into();
        Host(Rc::new(RefCell::new(State {
            root: root.canonicalize().unwrap_or(root),
            records: Vec::new(),
            log: Vec::new(),
            reads: 0,
            buffers: Vec::new(),
            packages: HashSet::new(),
            lent: None,
        })))
    }

    /// Runs `f` with `effects` doing what uses do, and gives `effects`
    /// back, whatever `f` did: if it panicked, the panic comes back as
    /// the result's error, so a bug in a package's call can't take the
    /// editor's state with it.
    pub fn lend<E: Effects, R>(
        &self,
        effects: E,
        f: impl FnOnce() -> R,
    ) -> (std::thread::Result<R>, E) {
        let previous = self.0.borrow_mut().lent.replace(Box::new(effects));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        let lent = std::mem::replace(&mut self.0.borrow_mut().lent, previous);
        let any: Box<dyn Any> = match lent {
            Some(lent) => lent,
            None => unreachable!("the host lost a lent backend"),
        };
        match any.downcast::<E>() {
            Ok(effects) => (result, *effects),
            Err(_) => unreachable!("the host swapped a lent backend"),
        }
    }

    /// The root of the host's file system.
    pub fn root(&self) -> PathBuf {
        self.0.borrow().root.clone()
    }

    /// The whole of `fs.read`: every file under the host's root. The
    /// host's own; it grants packages capabilities derived from it.
    pub fn fs_cap(&self) -> CapId {
        let mut s = self.0.borrow_mut();
        let root = s.root.clone();
        s.push(Effect::FsRead, Target::Dir(root), None, None)
    }

    pub fn new_buffer(&self, text: &str) -> BufferId {
        let mut s = self.0.borrow_mut();
        s.buffers.push(Buffer {
            text: text.to_string(),
            version: 0,
            history: Vec::new(),
            selections: vec![(0, 0)],
        });
        BufferId(s.buffers.len() - 1)
    }

    /// Places a host-owned buffer's selections, as an editor would.
    pub fn set_selections(&self, buffer: BufferId, selections: Selections) -> Result<(), String> {
        let mut s = self.0.borrow_mut();
        let b = s.buffers.get_mut(buffer.0).ok_or("no such buffer")?;
        check_selections(&b.text, &selections)?;
        b.selections = selections;
        Ok(())
    }

    /// A host-owned buffer's selections.
    pub fn selections(&self, buffer: BufferId) -> Selections {
        self.0.borrow().buffers[buffer.0].selections.clone()
    }

    /// The host's capability to edit one buffer.
    pub fn buffer_cap(&self, buffer: BufferId) -> CapId {
        self.0
            .borrow_mut()
            .push(Effect::BufferEdit, Target::Buffer(buffer.0), None, None)
    }

    /// A narrower capability of the host's own, to grant at load.
    pub fn narrow(&self, cap: CapId, dir: &str) -> Result<CapId, String> {
        let mut s = self.0.borrow_mut();
        let (effect, root) = match s.records.get(cap.0 as usize) {
            Some(Record {
                effect,
                target: Target::Dir(root),
                ..
            }) => (*effect, root.clone()),
            _ => return Err("not a directory capability".into()),
        };
        let path = resolve(&root, dir)?;
        if !path.is_dir() {
            return Err(format!("not a directory: {dir}"));
        }
        Ok(s.push(effect, Target::Dir(path), Some(cap), None))
    }

    /// Revokes `cap` and, with it, everything derived from it: narrowed
    /// ones, the ones granted from it, the ones passed on.
    pub fn revoke(&self, cap: CapId) {
        let mut s = self.0.borrow_mut();
        if let Some(r) = s.records.get_mut(cap.0 as usize) {
            r.revoked = true;
            s.log.push(Event::Revoked { cap });
        }
    }

    pub fn is_live(&self, cap: CapId) -> bool {
        self.0.borrow().live(cap)
    }

    /// How many files have been read through the host.
    pub fn reads(&self) -> usize {
        self.0.borrow().reads
    }

    pub fn log(&self) -> Vec<Event> {
        self.0.borrow().log.clone()
    }

    /// A buffer's version and text.
    pub fn buffer(&self, buffer: BufferId) -> (u64, String) {
        let s = self.0.borrow();
        let b = &s.buffers[buffer.0];
        (b.version, b.text.clone())
    }

    pub fn history(&self, buffer: BufferId) -> Vec<Edit> {
        self.0.borrow().buffers[buffer.0].history.clone()
    }

    pub(crate) fn register(&self, name: &str) -> Result<(), String> {
        if self.0.borrow_mut().packages.insert(name.to_string()) {
            Ok(())
        } else {
            Err(format!("a package named {name} is already loaded"))
        }
    }

    pub(crate) fn unregister(&self, name: &str) {
        self.0.borrow_mut().packages.remove(name);
    }

    /// Gives package `to` its own record, derived from `cap`, if it
    /// declared the effect.
    pub(crate) fn grant(&self, cap: CapId, to: &str, declared: &[Effect]) -> Result<CapId, String> {
        let mut s = self.0.borrow_mut();
        let (effect, target) = s.usable(cap)?;
        if !declared.contains(&effect) {
            return Err(format!("{to} didn't declare {}", effect.name()));
        }
        let id = s.push(effect, target, Some(cap), Some(to.to_string()));
        s.log.push(Event::Granted {
            to: to.to_string(),
            from: cap,
            cap: id,
        });
        Ok(id)
    }

    /// Passes a capability that `from` holds on to `to`: allowed only if
    /// `to` declared its effect, and recorded.
    pub(crate) fn delegate(
        &self,
        cap: CapId,
        from: &str,
        to: &str,
        declared: &[Effect],
    ) -> Result<CapId, String> {
        let mut s = self.0.borrow_mut();
        if s.records
            .get(cap.0 as usize)
            .and_then(|r| r.holder.as_deref())
            != Some(from)
        {
            return Err(format!("{from} doesn't hold that capability"));
        }
        let (effect, target) = s.usable(cap)?;
        if !declared.contains(&effect) {
            return Err(format!("{to} didn't declare {}", effect.name()));
        }
        let id = s.push(effect, target, Some(cap), Some(to.to_string()));
        s.log.push(Event::Delegated {
            from: from.to_string(),
            to: to.to_string(),
            sent: cap,
            cap: id,
        });
        Ok(id)
    }

    /// The one way any package reaches any effect.
    pub(crate) fn invoke(&self, by: &str, cap: CapId, request: Request) -> Result<Reply, String> {
        let mut s = self.0.borrow_mut();
        let (op, detail) = match &request {
            Request::Read { path, .. } => ("read", path.to_string()),
            Request::Narrow(dir) => ("narrow", dir.to_string()),
            Request::BufferRead { .. } => ("buffer-read", String::new()),
            Request::BufferSelections => ("buffer-selections", String::new()),
            Request::BufferEdit { base, changes, .. } => (
                "buffer-edit",
                format!("{} change(s) against version {base}", changes.len()),
            ),
        };
        let result = s.perform(by, cap, request);
        s.log.push(Event::Used {
            by: by.to_string(),
            cap,
            op,
            detail,
            allowed: result.is_ok(),
        });
        result
    }
}

impl State {
    fn push(
        &mut self,
        effect: Effect,
        target: Target,
        parent: Option<CapId>,
        holder: Option<String>,
    ) -> CapId {
        self.records.push(Record {
            effect,
            target,
            parent,
            holder,
            revoked: false,
        });
        CapId(self.records.len() as u32 - 1)
    }

    /// Live if neither it nor anything it came from was revoked.
    fn live(&self, cap: CapId) -> bool {
        let mut next = Some(cap);
        while let Some(id) = next {
            match self.records.get(id.0 as usize) {
                Some(r) if !r.revoked => next = r.parent,
                _ => return false,
            }
        }
        true
    }

    fn usable(&self, cap: CapId) -> Result<(Effect, Target), String> {
        let r = self
            .records
            .get(cap.0 as usize)
            .ok_or("not a capability the host made")?;
        if !self.live(cap) {
            return Err("the capability was revoked".into());
        }
        Ok((r.effect, r.target.clone()))
    }

    fn perform(&mut self, by: &str, cap: CapId, request: Request) -> Result<Reply, String> {
        if self
            .records
            .get(cap.0 as usize)
            .and_then(|r| r.holder.as_deref())
            != Some(by)
        {
            return Err(format!("{by} doesn't hold that capability"));
        }
        let (effect, target) = self.usable(cap)?;
        if let Some(lent) = self.lent.as_mut()
            && !matches!(request, Request::Narrow(_))
        {
            return perform_lent(lent.as_mut(), by, effect, request, target);
        }
        match (request, target) {
            (Request::Read { path, max }, Target::Dir(root)) => {
                let file = resolve(&root, &path)?;
                let len = std::fs::metadata(&file)
                    .map_err(|e| format!("{path}: {e}"))?
                    .len();
                if len > max as u64 {
                    return Err(format!(
                        "{path}: {len} bytes don't fit in the package's memory"
                    ));
                }
                let text = std::fs::read_to_string(&file).map_err(|e| format!("{path}: {e}"))?;
                self.reads += 1;
                Ok(Reply::Text(text))
            }
            (Request::Narrow(dir), Target::Dir(root)) => {
                let path = resolve(&root, &dir)?;
                if !path.is_dir() {
                    return Err(format!("not a directory: {dir}"));
                }
                let id = self.push(effect, Target::Dir(path), Some(cap), Some(by.to_string()));
                self.log.push(Event::Narrowed {
                    by: by.to_string(),
                    from: cap,
                    cap: id,
                    dir: dir.to_string(),
                });
                Ok(Reply::Cap(id))
            }
            (Request::BufferRead { max }, Target::Buffer(b)) => {
                let buf = self.buffers.get(b).ok_or("no such buffer")?;
                if buf.text.len() > max {
                    return Err(format!(
                        "the buffer's {} bytes don't fit in the package's memory",
                        buf.text.len()
                    ));
                }
                Ok(Reply::Snapshot(buf.version, buf.text.clone()))
            }
            (Request::BufferSelections, Target::Buffer(b)) => {
                let buf = self.buffers.get(b).ok_or("no such buffer")?;
                Ok(Reply::Selections(buf.version, buf.selections.clone()))
            }
            (
                Request::BufferEdit {
                    base,
                    changes,
                    selections,
                },
                Target::Buffer(b),
            ) => self.edit(by, b, base, changes, selections.map(<[_]>::to_vec)),
            _ => Err("this capability doesn't allow that".into()),
        }
    }

    /// Applies all the changes or none, and only against the version
    /// the package read.
    fn edit(
        &mut self,
        by: &str,
        b: usize,
        base: u64,
        changes: &[(usize, usize, Rc<str>)],
        selections: Option<Selections>,
    ) -> Result<Reply, String> {
        let buf = self.buffers.get_mut(b).ok_or("no such buffer")?;
        if base != buf.version {
            return Err(format!(
                "stale edit: it read version {base}, and the buffer is at version {}",
                buf.version
            ));
        }
        let mut changes = owned(changes);
        check_changes(&buf.text, &mut changes)?;
        let mut text = String::with_capacity(buf.text.len());
        let mut at = 0;
        for (start, end, insert) in &changes {
            let (start, end) = (*start, *end);
            text.push_str(&buf.text[at..start]);
            text.push_str(insert);
            at = end;
        }
        text.push_str(&buf.text[at..]);
        if let Some(selections) = &selections {
            check_selections(&text, selections)?;
        }
        let len = text.len();
        buf.selections = match selections {
            Some(selections) => selections,
            None => buf
                .selections
                .iter()
                .map(|(a, h)| ((*a).min(len), (*h).min(len)))
                .collect(),
        };
        buf.text = text;
        buf.version += 1;
        buf.history.push(Edit {
            author: by.to_string(),
            base,
            version: buf.version,
            changes,
        });
        Ok(Reply::Version(buf.version))
    }
}

fn owned(changes: &[(usize, usize, Rc<str>)]) -> Vec<(usize, usize, String)> {
    changes
        .iter()
        .map(|(s, e, t)| (*s, *e, t.to_string()))
        .collect()
}

/// A use, performed by a lent backend. Narrowing makes a record, not an
/// effect, so it stays the host's own.
fn perform_lent(
    lent: &mut dyn Effects,
    by: &str,
    effect: Effect,
    request: Request,
    target: Target,
) -> Result<Reply, String> {
    match (request, target) {
        (Request::Read { path, max }, Target::Dir(root)) => {
            let file = resolve(&root, &path)?;
            lent.approve(&Use {
                by,
                effect,
                op: "read",
                path: Some(&file),
                buffer: None,
            })?;
            Ok(Reply::Text(lent.read_file(&file, max)?))
        }
        (Request::BufferRead { max }, Target::Buffer(b)) => {
            let buffer = BufferId(b);
            lent.approve(&Use {
                by,
                effect,
                op: "buffer-read",
                path: None,
                buffer: Some(buffer),
            })?;
            let (version, text) = lent.buffer_read(buffer, max)?;
            Ok(Reply::Snapshot(version, text))
        }
        (Request::BufferSelections, Target::Buffer(b)) => {
            let buffer = BufferId(b);
            lent.approve(&Use {
                by,
                effect,
                op: "buffer-selections",
                path: None,
                buffer: Some(buffer),
            })?;
            let (version, selections) = lent.buffer_selections(buffer)?;
            Ok(Reply::Selections(version, selections))
        }
        (
            Request::BufferEdit {
                base,
                changes,
                selections,
            },
            Target::Buffer(b),
        ) => {
            let buffer = BufferId(b);
            lent.approve(&Use {
                by,
                effect,
                op: "buffer-edit",
                path: None,
                buffer: Some(buffer),
            })?;
            let mut changes = owned(changes);
            changes.sort_by_key(|c| (c.0, c.1));
            Ok(Reply::Version(
                lent.buffer_edit(by, buffer, base, &changes, selections)?,
            ))
        }
        _ => Err("this capability doesn't allow that".into()),
    }
}

fn confine(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let rel = Path::new(relative);
    if rel.is_absolute() || rel.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(format!("outside the capability's directory: {relative}"));
    }
    Ok(root.join(rel))
}

/// `relative` under `root`, after symlinks are resolved.
fn resolve(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let path = confine(root, relative)?
        .canonicalize()
        .map_err(|e| format!("{relative}: {e}"))?;
    if !path.starts_with(root) {
        return Err(format!("outside the capability's directory: {relative}"));
    }
    Ok(path)
}

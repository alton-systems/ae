// SPDX-License-Identifier: MPL-2.0

//! The host: what stands between packages and the program that embeds
//! them. It owns every effect (reading files, editing and opening buffers) and a
//! record of every capability it made.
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
//! files and in-memory buffers, for tests and for a program with no
//! buffers of its own; an editor lends its own [`Effects`] for a call
//! with [`Host::lend`], and is asked to approve every use before it
//! performs it. The editor's buffers, history and permissions stay the
//! editor's: nothing here knows which editor it is.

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
    /// Opening buffers of the package's own, by name, to show text in.
    BufferOpen,
}

impl Effect {
    pub fn name(self) -> &'static str {
        match self {
            Effect::FsRead => "fs.read",
            Effect::BufferEdit => "buffer.edit",
            Effect::BufferOpen => "buffer.open",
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
    /// `read`, `buffer-read`, `buffer-selections`, `buffer-line-count`,
    /// `buffer-line-of`, `buffer-line`, `buffer-edit` or `buffer-open`.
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
    /// A buffer's version and text, or the text of the byte `range` of
    /// it (checked with [`check_range`]), refused if longer than `max`
    /// bytes.
    fn buffer_read(
        &mut self,
        buffer: BufferId,
        range: Option<(usize, usize)>,
        max: usize,
    ) -> Result<(u64, String), String>;
    /// A buffer's version and what it says about its lines, as
    /// [`answer_lines`] answers it for a text. A read on the buffer
    /// capability, like [`Effects::buffer_read`], meant to be answered
    /// from the editor's own index of lines.
    fn buffer_lines(
        &mut self,
        buffer: BufferId,
        query: LineQuery,
    ) -> Result<(u64, LineAnswer), String>;
    /// A buffer's version and its selections, as `(anchor, head)` byte
    /// offsets into that version, the primary first. A read on the
    /// buffer capability, like [`Effects::buffer_read`].
    fn buffer_selections(&mut self, buffer: BufferId) -> Result<(u64, Selections), String>;
    /// One transaction, against version `base`: every change applies,
    /// or none, and a stale `base` is refused. `changes` are byte
    /// offsets into version `base`, sorted; the backend checks the rest
    /// against that version's text with [`check_changes`]. `selections`,
    /// when given, are where the selections land, as byte offsets into
    /// the new version, checked with [`check_selections_after`]. Returns
    /// the new version.
    fn buffer_edit(
        &mut self,
        by: &str,
        buffer: BufferId,
        base: u64,
        changes: &[(usize, usize, String)],
        selections: Option<&[(usize, usize)]>,
    ) -> Result<u64, String>;
    /// Shows `text` in the read-only buffer `name` of the package `by`:
    /// a new one, or the one it opened before, brought up to date. The
    /// backend refuses a name it can't use, and a buffer that isn't
    /// `by`'s own. Where the buffer shows is the backend's to decide:
    /// the package has no way to say it.
    fn buffer_open(&mut self, by: &str, name: &str, text: &str) -> Result<(), String>;
}

/// A buffer's selections: `(anchor, head)` byte offsets, the primary
/// first. A cursor with nothing selected has its anchor at its head.
pub type Selections = Vec<(usize, usize)>;

/// What the host's checks need of a buffer's text, so that a backend
/// can answer them from its own structure without making a `String` of
/// the whole buffer.
pub trait Text {
    /// Its length in bytes.
    fn byte_len(&self) -> usize;
    /// Whether byte `at` (at most the length) starts a character, or
    /// is the end.
    fn char_boundary(&self, at: usize) -> bool;
}

impl Text for str {
    fn byte_len(&self) -> usize {
        self.len()
    }
    fn char_boundary(&self, at: usize) -> bool {
        self.is_char_boundary(at)
    }
}

/// A question about a buffer's lines. A line ends after a `"\n"`
/// (with the `"\r"` before it, if there is one, as its break); the last
/// line has no break, and is empty when the text ends in one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineQuery {
    /// How many lines: one more than the line breaks.
    Count,
    /// The line byte `at` is in (at most the length).
    Of(usize),
    /// Where a line starts, where its content ends, and where it ends
    /// after its break.
    Bounds(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineAnswer {
    Count(usize),
    Line(usize),
    Bounds {
        start: usize,
        content_end: usize,
        end: usize,
    },
}

/// Answers `query` about `text`, by scanning it: for a backend that
/// keeps no index of lines.
pub fn answer_lines(text: &str, query: LineQuery) -> Result<LineAnswer, String> {
    let bytes = text.as_bytes();
    let breaks = |upto: usize| bytes[..upto].iter().filter(|b| **b == b'\n').count();
    match query {
        LineQuery::Count => Ok(LineAnswer::Count(breaks(bytes.len()) + 1)),
        LineQuery::Of(at) if at > bytes.len() => Err(format!("offset {at} is out of range")),
        LineQuery::Of(at) => Ok(LineAnswer::Line(breaks(at))),
        LineQuery::Bounds(line) => {
            let start = match line {
                0 => 0,
                _ => match bytes
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| **b == b'\n')
                    .nth(line - 1)
                {
                    Some((i, _)) => i + 1,
                    None => return Err(format!("line {line} is out of range")),
                },
            };
            let end = bytes[start..]
                .iter()
                .position(|b| *b == b'\n')
                .map_or(bytes.len(), |i| start + i + 1);
            Ok(LineAnswer::Bounds {
                start,
                content_end: (end - line_break_before(bytes, end)).max(start),
                end,
            })
        }
    }
}

/// How long the line break that ends at `end` is: 2 for `"\r\n"`, 1
/// for `"\n"`, 0 for none.
pub fn line_break_before(bytes: &[u8], end: usize) -> usize {
    match end {
        0 => 0,
        _ if bytes[end - 1] != b'\n' => 0,
        1 => 1,
        _ if bytes[end - 2] == b'\r' => 2,
        _ => 1,
    }
}

/// Checks a byte range of `text`: in order, in range, not cutting a
/// character.
pub fn check_range<T: Text + ?Sized>(text: &T, start: usize, end: usize) -> Result<(), String> {
    if end < start || end > text.byte_len() {
        return Err(format!("range {start}..{end} is out of range"));
    }
    if !text.char_boundary(start) || !text.char_boundary(end) {
        return Err(format!("range {start}..{end} cuts a character"));
    }
    Ok(())
}

/// Checks selections against the text they are offsets into: at least
/// one, each in range and on a character boundary.
pub fn check_selections(text: &str, selections: &[(usize, usize)]) -> Result<(), String> {
    check_selections_after(text, &[], selections)
}

/// Checks selections against the text `changes` (sorted and checked
/// with [`check_changes`]) make of `text`, without making it: at least
/// one, each in range and on a character boundary.
pub fn check_selections_after<T: Text + ?Sized>(
    text: &T,
    changes: &[(usize, usize, String)],
    selections: &[(usize, usize)],
) -> Result<(), String> {
    if selections.is_empty() {
        return Err("a buffer has at least one selection".into());
    }
    let grown = changes
        .iter()
        .map(|(s, e, t)| t.len() as isize - (e - s) as isize)
        .sum::<isize>();
    let len = (text.byte_len() as isize + grown) as usize;
    // Whether byte `at` of the new text starts a character: inside an
    // inserted text, by that text; elsewhere, by the old one.
    let boundary = |at: usize| {
        let mut delta = 0isize;
        for (start, end, insert) in changes {
            let new_start = (*start as isize + delta) as usize;
            if at < new_start {
                break;
            }
            if at <= new_start + insert.len() {
                return insert.is_char_boundary(at - new_start);
            }
            delta += insert.len() as isize - (end - start) as isize;
        }
        text.char_boundary((at as isize - delta) as usize)
    };
    for (anchor, head) in selections {
        for at in [*anchor, *head] {
            if at > len {
                return Err(format!("selection offset {at} is out of range"));
            }
            if !boundary(at) {
                return Err(format!("selection offset {at} cuts a character"));
            }
        }
    }
    Ok(())
}

/// Sorts `changes` and checks them against `text`: in range, not
/// overlapping, not cutting a character.
pub fn check_changes<T: Text + ?Sized>(
    text: &T,
    changes: &mut [(usize, usize, String)],
) -> Result<(), String> {
    changes.sort_by_key(|c| (c.0, c.1));
    let mut at = 0;
    for (start, end, _) in changes.iter() {
        let (start, end) = (*start, *end);
        if start < at || end < start || end > text.byte_len() {
            return Err(format!(
                "change {start}..{end} overlaps another or is out of range"
            ));
        }
        if !text.char_boundary(start) || !text.char_boundary(end) {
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
    /// The text, or that of `range`, is refused if longer than `max`.
    BufferRead {
        range: Option<(usize, usize)>,
        max: usize,
    },
    BufferSelections,
    BufferLines(LineQuery),
    BufferEdit {
        base: u64,
        changes: &'a [(usize, usize, Rc<str>)],
        selections: Option<&'a [(usize, usize)]>,
    },
    BufferOpen {
        name: Rc<str>,
        text: Rc<str>,
    },
}

pub(crate) enum Reply {
    Text(String),
    Cap(CapId),
    Snapshot(u64, String),
    Selections(u64, Selections),
    Lines(u64, LineAnswer),
    Version(u64),
    Opened,
}

#[derive(Clone)]
enum Target {
    /// Canonical, so a symlink can't lead out of it.
    Dir(PathBuf),
    Buffer(usize),
    /// The buffers its holder opened, and no others.
    OwnBuffers,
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

/// A buffer a package opened by name, when no editor is lent.
struct Opened {
    by: String,
    name: String,
    text: String,
}

struct State {
    root: PathBuf,
    records: Vec<Record>,
    log: std::collections::VecDeque<Event>,
    reads: usize,
    buffers: Vec<Buffer>,
    opened: Vec<Opened>,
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
            log: std::collections::VecDeque::new(),
            reads: 0,
            buffers: Vec::new(),
            opened: Vec::new(),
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

    /// The whole of `buffer.open`: buffers of the holder's own, by name.
    pub fn open_cap(&self) -> CapId {
        self.0
            .borrow_mut()
            .push(Effect::BufferOpen, Target::OwnBuffers, None, None)
    }

    /// Who opened the host-owned buffer `name`, and its text.
    pub fn opened(&self, name: &str) -> Option<(String, String)> {
        let s = self.0.borrow();
        let found = s.opened.iter().find(|o| o.name == name)?;
        Some((found.by.clone(), found.text.clone()))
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
            s.record(Event::Revoked { cap });
        }
    }

    pub fn is_live(&self, cap: CapId) -> bool {
        self.0.borrow().live(cap)
    }

    /// How many files have been read through the host.
    pub fn reads(&self) -> usize {
        self.0.borrow().reads
    }

    /// What the host recorded, oldest first: the last [`LOG_LIMIT`]
    /// events.
    pub fn log(&self) -> Vec<Event> {
        self.0.borrow().log.iter().cloned().collect()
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
        s.record(Event::Granted {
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
        s.record(Event::Delegated {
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
            Request::BufferRead { range: None, .. } => ("buffer-read", String::new()),
            Request::BufferRead {
                range: Some((start, end)),
                ..
            } => ("buffer-read", format!("{start}..{end}")),
            Request::BufferSelections => ("buffer-selections", String::new()),
            Request::BufferLines(query) => lines_op(*query),
            Request::BufferEdit { base, changes, .. } => (
                "buffer-edit",
                format!("{} change(s) against version {base}", changes.len()),
            ),
            Request::BufferOpen { name, .. } => ("buffer-open", name.to_string()),
        };
        let result = s.perform(by, cap, request);
        s.record(Event::Used {
            by: by.to_string(),
            cap,
            op,
            detail,
            allowed: result.is_ok(),
        });
        result
    }
}

/// How many events the host keeps: the newest, so that an editor
/// running packages all day doesn't grow its log without end.
pub const LOG_LIMIT: usize = 10_000;

impl State {
    fn record(&mut self, event: Event) {
        if self.log.len() == LOG_LIMIT {
            self.log.pop_front();
        }
        self.log.push_back(event);
    }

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
                self.record(Event::Narrowed {
                    by: by.to_string(),
                    from: cap,
                    cap: id,
                    dir: dir.to_string(),
                });
                Ok(Reply::Cap(id))
            }
            (Request::BufferRead { range, max }, Target::Buffer(b)) => {
                let buf = self.buffers.get(b).ok_or("no such buffer")?;
                let (start, end) = range.unwrap_or((0, buf.text.len()));
                check_range(buf.text.as_str(), start, end)?;
                if end - start > max {
                    return Err(format!(
                        "the buffer's {} bytes don't fit in the package's memory",
                        end - start
                    ));
                }
                Ok(Reply::Snapshot(
                    buf.version,
                    buf.text[start..end].to_string(),
                ))
            }
            (Request::BufferSelections, Target::Buffer(b)) => {
                let buf = self.buffers.get(b).ok_or("no such buffer")?;
                Ok(Reply::Selections(buf.version, buf.selections.clone()))
            }
            (Request::BufferLines(query), Target::Buffer(b)) => {
                let buf = self.buffers.get(b).ok_or("no such buffer")?;
                Ok(Reply::Lines(buf.version, answer_lines(&buf.text, query)?))
            }
            (
                Request::BufferEdit {
                    base,
                    changes,
                    selections,
                },
                Target::Buffer(b),
            ) => self.edit(by, b, base, changes, selections.map(<[_]>::to_vec)),
            (Request::BufferOpen { name, text }, Target::OwnBuffers) => {
                match self.opened.iter_mut().find(|o| *o.name == *name) {
                    Some(opened) if opened.by != by => {
                        return Err(format!("{name} is another package's buffer"));
                    }
                    Some(opened) => opened.text = text.to_string(),
                    None => self.opened.push(Opened {
                        by: by.to_string(),
                        name: name.to_string(),
                        text: text.to_string(),
                    }),
                }
                Ok(Reply::Opened)
            }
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
        check_changes(buf.text.as_str(), &mut changes)?;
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

/// The name a line read is logged and approved under, and its detail.
fn lines_op(query: LineQuery) -> (&'static str, String) {
    match query {
        LineQuery::Count => ("buffer-line-count", String::new()),
        LineQuery::Of(at) => ("buffer-line-of", at.to_string()),
        LineQuery::Bounds(line) => ("buffer-line", line.to_string()),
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
        (Request::BufferRead { range, max }, Target::Buffer(b)) => {
            let buffer = BufferId(b);
            lent.approve(&Use {
                by,
                effect,
                op: "buffer-read",
                path: None,
                buffer: Some(buffer),
            })?;
            let (version, text) = lent.buffer_read(buffer, range, max)?;
            Ok(Reply::Snapshot(version, text))
        }
        (Request::BufferLines(query), Target::Buffer(b)) => {
            let buffer = BufferId(b);
            lent.approve(&Use {
                by,
                effect,
                op: lines_op(query).0,
                path: None,
                buffer: Some(buffer),
            })?;
            let (version, answer) = lent.buffer_lines(buffer, query)?;
            Ok(Reply::Lines(version, answer))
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
        (Request::BufferOpen { name, text }, Target::OwnBuffers) => {
            lent.approve(&Use {
                by,
                effect,
                op: "buffer-open",
                path: None,
                buffer: None,
            })?;
            lent.buffer_open(by, &name, &text)?;
            Ok(Reply::Opened)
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

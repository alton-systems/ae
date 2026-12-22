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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferId(usize);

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
    BufferEdit {
        base: u64,
        changes: &'a [(usize, usize, Rc<str>)],
    },
}

pub(crate) enum Reply {
    Text(String),
    Cap(CapId),
    Snapshot(u64, String),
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
}

struct State {
    root: PathBuf,
    records: Vec<Record>,
    log: Vec<Event>,
    reads: usize,
    buffers: Vec<Buffer>,
    packages: HashSet<String>,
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
        })))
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
        });
        BufferId(s.buffers.len() - 1)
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
            Request::BufferEdit { base, changes } => (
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
                let buf = &self.buffers[b];
                if buf.text.len() > max {
                    return Err(format!(
                        "the buffer's {} bytes don't fit in the package's memory",
                        buf.text.len()
                    ));
                }
                Ok(Reply::Snapshot(buf.version, buf.text.clone()))
            }
            (Request::BufferEdit { base, changes }, Target::Buffer(b)) => {
                self.edit(by, b, base, changes)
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
    ) -> Result<Reply, String> {
        let buf = &mut self.buffers[b];
        if base != buf.version {
            return Err(format!(
                "stale edit: it read version {base}, and the buffer is at version {}",
                buf.version
            ));
        }
        let mut changes: Vec<(usize, usize, String)> = changes
            .iter()
            .map(|(s, e, t)| (*s, *e, t.to_string()))
            .collect();
        changes.sort_by_key(|c| (c.0, c.1));
        let mut text = String::with_capacity(buf.text.len());
        let mut at = 0;
        for (start, end, insert) in &changes {
            let (start, end) = (*start, *end);
            if start < at || end < start || end > buf.text.len() {
                return Err(format!(
                    "change {start}..{end} overlaps another or is out of range"
                ));
            }
            if !buf.text.is_char_boundary(start) || !buf.text.is_char_boundary(end) {
                return Err(format!("change {start}..{end} cuts a character"));
            }
            text.push_str(&buf.text[at..start]);
            text.push_str(insert);
            at = end;
        }
        text.push_str(&buf.text[at..]);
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

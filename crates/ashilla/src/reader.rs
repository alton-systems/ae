// SPDX-License-Identifier: MPL-2.0

//! The reader: text to data. Symbols are interned per engine, in its
//! heap, which charges them.

use std::rc::Rc;

/// How deeply data may nest, in source and in macro output. The
/// reader, the expander and the compiler recurse on Rust's stack, so
/// this bounds them.
pub(crate) const MAX_DEPTH: usize = 200;

pub(crate) use crate::heap::Sym;
use crate::heap::{Buf, Heap, OutOfMemory};

/// Why reading failed.
#[derive(Debug)]
pub(crate) enum ReadError {
    Syntax(String),
    /// A new symbol didn't fit in the budget.
    OutOfMemory,
}

impl From<OutOfMemory> for ReadError {
    fn from(_: OutOfMemory) -> ReadError {
        ReadError::OutOfMemory
    }
}

type RResult<T> = Result<T, ReadError>;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Datum {
    Nil,
    Bool(bool),
    Int(i64),
    Str(Rc<str>),
    Sym(Sym),
    /// A non-empty list, and its tail if it is dotted.
    List(Items, Option<Rc<Datum>>),
    Vector(Items),
}

/// The items of a list or a vector of data: a charged buffer, shared.
/// It can only be made from a [`Buf`], so every datum the reader, the
/// expander or the compiler makes is charged while it lives.
#[derive(Clone)]
pub(crate) struct Items(Rc<Buf<Datum>>);

impl From<Buf<Datum>> for Items {
    fn from(items: Buf<Datum>) -> Items {
        Items(Rc::new(items))
    }
}

impl std::ops::Deref for Items {
    type Target = [Datum];
    fn deref(&self) -> &[Datum] {
        &self.0
    }
}

impl PartialEq for Items {
    fn eq(&self, other: &Items) -> bool {
        **self == **other
    }
}

impl std::fmt::Debug for Items {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl Datum {
    /// Whether the datum nests no deeper than `limit`. Stops early, so
    /// it never recurses further than that.
    pub(crate) fn depth_within(&self, limit: usize) -> bool {
        match self {
            Datum::List(items, tail) => {
                limit > 0
                    && items.iter().all(|x| x.depth_within(limit - 1))
                    && tail.as_deref().is_none_or(|t| t.depth_within(limit - 1))
            }
            Datum::Vector(items) => limit > 0 && items.iter().all(|x| x.depth_within(limit - 1)),
            _ => true,
        }
    }
}

/// A list of `items` ending in `tail`, flattened if `tail` is itself a
/// list.
pub(crate) fn make_list(mut items: Buf<Datum>, tail: Datum) -> Result<Datum, OutOfMemory> {
    let tail = match tail {
        Datum::Nil => None,
        Datum::List(more, t) => {
            items.extend_from_slice(&more)?;
            t
        }
        other => Some(Rc::new(other)),
    };
    Ok(if items.is_empty() {
        match tail {
            Some(t) => (*t).clone(),
            None => Datum::Nil,
        }
    } else {
        Datum::List(items.into(), tail)
    })
}

/// The data in `src`, in order.
pub(crate) fn read_all(src: &str, heap: &mut Heap) -> RResult<Buf<Datum>> {
    let mut r = Reader {
        src,
        b: src.as_bytes(),
        i: 0,
    };
    let mut out = heap.buf();
    loop {
        r.skip()?;
        if r.i >= r.b.len() {
            return Ok(out);
        }
        let d = r.datum(heap, 0)?;
        out.push(d)?;
    }
}

struct Reader<'a> {
    src: &'a str,
    b: &'a [u8],
    i: usize,
}

fn delimiter(c: u8) -> bool {
    c.is_ascii_whitespace() || matches!(c, b'(' | b')' | b'[' | b']' | b'"' | b';' | b'\'')
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn skip(&mut self) -> RResult<()> {
        loop {
            match self.peek() {
                Some(c) if c.is_ascii_whitespace() => self.i += 1,
                Some(b';') => {
                    while let Some(c) = self.peek() {
                        self.i += 1;
                        if c == b'\n' {
                            break;
                        }
                    }
                }
                Some(b'#') if self.b.get(self.i + 1) == Some(&b'|') => {
                    let start = self.i;
                    self.i += 2;
                    loop {
                        match self.peek() {
                            None => {
                                return Err(ReadError::Syntax(format!(
                                    "comment opened at byte {start} never ends"
                                )));
                            }
                            Some(b'|') if self.b.get(self.i + 1) == Some(&b'#') => {
                                self.i += 2;
                                break;
                            }
                            Some(_) => self.i += 1,
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn datum(&mut self, heap: &mut Heap, depth: usize) -> RResult<Datum> {
        if depth > MAX_DEPTH {
            return Err(ReadError::Syntax(format!(
                "nested more than {MAX_DEPTH} deep at byte {}",
                self.i
            )));
        }
        self.skip()?;
        let at = self.i;
        let Some(c) = self.peek() else {
            return Err(ReadError::Syntax("unexpected end of input".to_string()));
        };
        match c {
            b'(' => {
                self.i += 1;
                self.list(heap, depth, b')')
            }
            b'[' => {
                self.i += 1;
                self.list(heap, depth, b']')
            }
            b')' | b']' => Err(ReadError::Syntax(format!(
                "unexpected '{}' at byte {at}",
                c as char
            ))),
            b'\'' => {
                self.i += 1;
                let quoted = self.datum(heap, depth + 1)?;
                let mut items = heap.buf();
                items.push(Datum::Sym(heap.intern("quote")?))?;
                items.push(quoted)?;
                Ok(Datum::List(items.into(), None))
            }
            b'"' => self.string(),
            b'#' if self.b.get(self.i + 1) == Some(&b'(') => {
                self.i += 2;
                match self.list(heap, depth, b')')? {
                    Datum::Nil => Ok(Datum::Vector(heap.buf().into())),
                    Datum::List(items, None) => Ok(Datum::Vector(items)),
                    _ => Err(ReadError::Syntax(format!(
                        "a vector can't be dotted (byte {at})"
                    ))),
                }
            }
            _ => {
                while let Some(c) = self.peek() {
                    if delimiter(c) {
                        break;
                    }
                    self.i += 1;
                }
                atom(&self.src[at..self.i], at, heap)
            }
        }
    }

    fn list(&mut self, heap: &mut Heap, depth: usize, close: u8) -> RResult<Datum> {
        let open = self.i - 1;
        let mut items = heap.buf();
        loop {
            self.skip()?;
            match self.peek() {
                None => {
                    return Err(ReadError::Syntax(format!(
                        "list opened at byte {open} is never closed"
                    )));
                }
                Some(c) if c == close => {
                    self.i += 1;
                    break;
                }
                Some(c @ (b')' | b']')) => {
                    return Err(ReadError::Syntax(format!(
                        "mismatched '{}' at byte {}",
                        c as char, self.i
                    )));
                }
                Some(b'.') if self.b.get(self.i + 1).is_none_or(|&c| delimiter(c)) => {
                    if items.is_empty() {
                        return Err(ReadError::Syntax(format!(
                            "nothing before '.' at byte {}",
                            self.i
                        )));
                    }
                    self.i += 1;
                    let tail = self.datum(heap, depth + 1)?;
                    self.skip()?;
                    if self.peek() != Some(close) {
                        return Err(ReadError::Syntax(format!(
                            "expected '{}' after a dotted tail, at byte {}",
                            close as char, self.i
                        )));
                    }
                    self.i += 1;
                    return Ok(make_list(items, tail)?);
                }
                Some(_) => {
                    let d = self.datum(heap, depth + 1)?;
                    items.push(d)?;
                }
            }
        }
        Ok(make_list(items, Datum::Nil)?)
    }

    fn string(&mut self) -> RResult<Datum> {
        let start = self.i;
        self.i += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return Err(ReadError::Syntax(format!(
                    "string opened at byte {start} never ends"
                )));
            };
            match c {
                b'"' => {
                    self.i += 1;
                    return Ok(Datum::Str(out.into()));
                }
                b'\\' => {
                    let escaped = self.b.get(self.i + 1).copied();
                    out.push(match escaped {
                        Some(b'n') => '\n',
                        Some(b't') => '\t',
                        Some(b'r') => '\r',
                        Some(b'0') => '\0',
                        Some(b'\\') => '\\',
                        Some(b'"') => '"',
                        _ => {
                            return Err(ReadError::Syntax(format!(
                                "unknown escape at byte {}",
                                self.i
                            )));
                        }
                    });
                    self.i += 2;
                }
                _ => {
                    // A run of plain text, cut only at ASCII bytes, so
                    // always at a character boundary.
                    let run = self.i;
                    while let Some(c) = self.peek() {
                        if c == b'"' || c == b'\\' {
                            break;
                        }
                        self.i += 1;
                    }
                    out.push_str(&self.src[run..self.i]);
                }
            }
        }
    }
}

fn atom(token: &str, at: usize, heap: &mut Heap) -> RResult<Datum> {
    match token {
        "#t" | "#true" => Ok(Datum::Bool(true)),
        "#f" | "#false" => Ok(Datum::Bool(false)),
        "." => Err(ReadError::Syntax(format!("unexpected '.' at byte {at}"))),
        _ if token.starts_with('#') => Err(ReadError::Syntax(format!(
            "unknown syntax {token} at byte {at}"
        ))),
        _ => {
            let digits = token.strip_prefix(['+', '-']).unwrap_or(token);
            if !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit()) {
                token
                    .parse::<i64>()
                    .map(Datum::Int)
                    .map_err(|_| ReadError::Syntax(format!("integer out of range: {token}")))
            } else {
                Ok(Datum::Sym(heap.intern(token)?))
            }
        }
    }
}

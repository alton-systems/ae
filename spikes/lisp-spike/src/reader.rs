//! The reader: text to data. Symbols are interned per engine.

use std::collections::HashMap;
use std::rc::Rc;

/// How deeply data may nest, in source and in macro output. The
/// reader, the expander and the compiler recurse on Rust's stack, so
/// this bounds them.
pub(crate) const MAX_DEPTH: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub(crate) struct Sym(pub(crate) u32);

/// One engine's symbols. A macro expansion adds aliases: fresh symbols
/// that print like the original but that no source text can name.
#[derive(Default)]
pub(crate) struct Symbols {
    names: Vec<Rc<str>>,
    ids: HashMap<Rc<str>, Sym>,
    alias_of: Vec<Option<Sym>>,
    /// The bytes of every distinct name, which live as long as the
    /// engine (aliases share their original's).
    bytes: usize,
}

impl Symbols {
    pub(crate) fn intern(&mut self, name: &str) -> Sym {
        if let Some(&s) = self.ids.get(name) {
            return s;
        }
        let s = Sym(self.names.len() as u32);
        self.bytes += name.len();
        let name: Rc<str> = name.into();
        self.names.push(name.clone());
        self.alias_of.push(None);
        self.ids.insert(name, s);
        s
    }

    /// A fresh symbol standing for `orig` in one macro expansion.
    pub(crate) fn alias(&mut self, orig: Sym) -> Sym {
        let s = Sym(self.names.len() as u32);
        self.names.push(self.names[orig.0 as usize].clone());
        self.alias_of.push(Some(orig));
        s
    }

    pub(crate) fn name(&self, s: Sym) -> &str {
        &self.names[s.0 as usize]
    }

    /// The symbol an alias stands for, through any number of
    /// expansions; a plain symbol is its own root.
    pub(crate) fn root(&self, mut s: Sym) -> Sym {
        while let Some(orig) = self.alias_of[s.0 as usize] {
            s = orig;
        }
        s
    }

    pub(crate) fn len(&self) -> usize {
        self.names.len()
    }

    pub(crate) fn name_bytes(&self) -> usize {
        self.bytes
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Datum {
    Nil,
    Bool(bool),
    Int(i64),
    Str(Rc<str>),
    Sym(Sym),
    /// A non-empty list, and its tail if it is dotted.
    List(Rc<[Datum]>, Option<Rc<Datum>>),
    Vector(Rc<[Datum]>),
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
pub(crate) fn make_list(mut items: Vec<Datum>, tail: Datum) -> Datum {
    let tail = match tail {
        Datum::Nil => None,
        Datum::List(more, t) => {
            items.extend(more.iter().cloned());
            t
        }
        other => Some(Rc::new(other)),
    };
    if items.is_empty() {
        match tail {
            Some(t) => (*t).clone(),
            None => Datum::Nil,
        }
    } else {
        Datum::List(items.into(), tail)
    }
}

pub(crate) fn read_all(src: &str, syms: &mut Symbols) -> Result<Vec<Datum>, String> {
    let mut r = Reader {
        src,
        b: src.as_bytes(),
        i: 0,
    };
    let mut out = Vec::new();
    loop {
        r.skip()?;
        if r.i >= r.b.len() {
            return Ok(out);
        }
        out.push(r.datum(syms, 0)?);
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

    fn skip(&mut self) -> Result<(), String> {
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
                                return Err(format!("comment opened at byte {start} never ends"));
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

    fn datum(&mut self, syms: &mut Symbols, depth: usize) -> Result<Datum, String> {
        if depth > MAX_DEPTH {
            return Err(format!(
                "nested more than {MAX_DEPTH} deep at byte {}",
                self.i
            ));
        }
        self.skip()?;
        let at = self.i;
        let Some(c) = self.peek() else {
            return Err("unexpected end of input".to_string());
        };
        match c {
            b'(' => {
                self.i += 1;
                self.list(syms, depth, b')')
            }
            b'[' => {
                self.i += 1;
                self.list(syms, depth, b']')
            }
            b')' | b']' => Err(format!("unexpected '{}' at byte {at}", c as char)),
            b'\'' => {
                self.i += 1;
                let quoted = self.datum(syms, depth + 1)?;
                Ok(Datum::List(
                    vec![Datum::Sym(syms.intern("quote")), quoted].into(),
                    None,
                ))
            }
            b'"' => self.string(),
            b'#' if self.b.get(self.i + 1) == Some(&b'(') => {
                self.i += 2;
                match self.list(syms, depth, b')')? {
                    Datum::Nil => Ok(Datum::Vector(Vec::new().into())),
                    Datum::List(items, None) => Ok(Datum::Vector(items)),
                    _ => Err(format!("a vector can't be dotted (byte {at})")),
                }
            }
            _ => {
                while let Some(c) = self.peek() {
                    if delimiter(c) {
                        break;
                    }
                    self.i += 1;
                }
                atom(&self.src[at..self.i], at, syms)
            }
        }
    }

    fn list(&mut self, syms: &mut Symbols, depth: usize, close: u8) -> Result<Datum, String> {
        let open = self.i - 1;
        let mut items = Vec::new();
        loop {
            self.skip()?;
            match self.peek() {
                None => return Err(format!("list opened at byte {open} is never closed")),
                Some(c) if c == close => {
                    self.i += 1;
                    break;
                }
                Some(c @ (b')' | b']')) => {
                    return Err(format!("mismatched '{}' at byte {}", c as char, self.i));
                }
                Some(b'.') if self.b.get(self.i + 1).is_none_or(|&c| delimiter(c)) => {
                    if items.is_empty() {
                        return Err(format!("nothing before '.' at byte {}", self.i));
                    }
                    self.i += 1;
                    let tail = self.datum(syms, depth + 1)?;
                    self.skip()?;
                    if self.peek() != Some(close) {
                        return Err(format!(
                            "expected '{}' after a dotted tail, at byte {}",
                            close as char, self.i
                        ));
                    }
                    self.i += 1;
                    return Ok(make_list(items, tail));
                }
                Some(_) => items.push(self.datum(syms, depth + 1)?),
            }
        }
        Ok(make_list(items, Datum::Nil))
    }

    fn string(&mut self) -> Result<Datum, String> {
        let start = self.i;
        self.i += 1;
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return Err(format!("string opened at byte {start} never ends"));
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
                        _ => return Err(format!("unknown escape at byte {}", self.i)),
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

fn atom(token: &str, at: usize, syms: &mut Symbols) -> Result<Datum, String> {
    match token {
        "#t" | "#true" => Ok(Datum::Bool(true)),
        "#f" | "#false" => Ok(Datum::Bool(false)),
        "." => Err(format!("unexpected '.' at byte {at}")),
        _ if token.starts_with('#') => Err(format!("unknown syntax {token} at byte {at}")),
        _ => {
            let digits = token.strip_prefix(['+', '-']).unwrap_or(token);
            if !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit()) {
                token
                    .parse::<i64>()
                    .map(Datum::Int)
                    .map_err(|_| format!("integer out of range: {token}"))
            } else {
                Ok(Datum::Sym(syms.intern(token)))
            }
        }
    }
}

// SPDX-License-Identifier: MPL-2.0

//! `syntax-rules` macros: pattern and template, nothing else.
//!
//! Expanding a macro runs no code of the package's, so the expansion
//! environment holds nothing: no capability, no function, not even the
//! package's globals. It is limited like everything else: every
//! pattern step and every template node burns fuel, the output can't
//! nest deeper than the reader allows, and the compiler bounds how many
//! expansions can nest.
//!
//! Hygiene, by renaming: every symbol a template introduces becomes a
//! fresh alias (`Symbols::alias`), the same alias throughout one
//! expansion. A binding the template introduces binds the alias, so it
//! can't capture the user's variables. A free alias is looked up as
//! its original at the module's level, skipping local bindings, so the
//! user's locals can't capture the template's references either. This
//! is exact for macros defined at a module's top level, the only place
//! `define-syntax` is allowed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::compile::{CErr, Specials};
use crate::heap::{Buf, Heap};
use crate::reader::{Datum, MAX_DEPTH, Sym, make_list};

/// A macro: its literals and its rules, kept as data, so charged like
/// any other data for as long as the macro is defined.
pub(crate) struct Rules {
    literals: Buf<Sym>,
    ellipsis: Sym,
    underscore: Sym,
    clauses: Buf<(Datum, Datum)>,
}

/// The fuel and the interrupt flag compilation runs under: the same as
/// the package's.
pub(crate) struct Budget<'a> {
    pub(crate) fuel: &'a mut u64,
    pub(crate) stop: &'a AtomicBool,
}

impl Budget<'_> {
    pub(crate) fn burn(&mut self, n: u64) -> Result<(), CErr> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(CErr::Interrupted);
        }
        *self.fuel = self.fuel.checked_sub(n).ok_or(CErr::Fuel)?;
        Ok(())
    }
}

#[derive(Clone)]
enum Bind {
    One(Datum),
    Many(Vec<Bind>),
}

type Binds = HashMap<Sym, Bind>;

fn msg(text: impl Into<String>) -> CErr {
    CErr::Msg(text.into())
}

impl Rules {
    /// `spec` is the whole `(syntax-rules (literal ...) (pattern
    /// template) ...)` form.
    pub(crate) fn parse(spec: &[Datum], sp: &Specials, heap: &Heap) -> Result<Rules, CErr> {
        let mut literals = heap.buf();
        match spec.get(1) {
            Some(Datum::Nil) => {}
            Some(Datum::List(xs, None)) => {
                for x in xs.iter() {
                    match x {
                        Datum::Sym(s) => literals.push(*s)?,
                        _ => return Err(msg("syntax-rules: literals are symbols")),
                    }
                }
            }
            _ => return Err(msg("syntax-rules: expected a list of literals")),
        };
        let mut clauses = heap.buf();
        for clause in spec.iter().skip(2) {
            match clause {
                Datum::List(parts, None)
                    if parts.len() == 2 && matches!(parts[0], Datum::List(..)) =>
                {
                    clauses.push((parts[0].clone(), parts[1].clone()))?;
                }
                _ => {
                    return Err(msg(
                        "syntax-rules: each rule is (pattern template), and a pattern is a list",
                    ));
                }
            }
        }
        Ok(Rules {
            literals,
            ellipsis: sp.ellipsis,
            underscore: sp.underscore,
            clauses,
        })
    }

    pub(crate) fn expand(
        &self,
        form: &Datum,
        heap: &mut Heap,
        budget: &mut Budget,
    ) -> Result<Datum, CErr> {
        let Datum::List(items, tail) = form else {
            return Err(msg("a macro use is a list"));
        };
        for (pattern, template) in self.clauses.iter() {
            let Datum::List(ps, pt) = pattern else {
                continue;
            };
            // The macro's own name, first in both, isn't matched.
            let mut b = Binds::new();
            if self.match_seq(
                &ps[1..],
                pt.as_deref(),
                &items[1..],
                tail.as_deref(),
                &mut b,
                heap,
                budget,
            )? {
                let mut renames = HashMap::new();
                let out = self.instantiate(template, &b, &mut renames, heap, budget, 0)?;
                if !out.depth_within(2 * MAX_DEPTH) {
                    return Err(msg("macro expansion nested too deep"));
                }
                return Ok(out);
            }
        }
        Err(msg(format!(
            "no syntax-rules pattern of {} matches this use",
            match &items[0] {
                Datum::Sym(s) => heap.name(*s).to_string(),
                _ => "the macro".to_string(),
            }
        )))
    }

    fn matches(
        &self,
        p: &Datum,
        f: &Datum,
        b: &mut Binds,
        heap: &Heap,
        budget: &mut Budget,
    ) -> Result<bool, CErr> {
        budget.burn(1)?;
        Ok(match p {
            Datum::Sym(s) if *s == self.underscore => true,
            Datum::Sym(s) if self.literals.contains(s) => {
                matches!(f, Datum::Sym(x) if heap.root(*x) == heap.root(*s))
            }
            Datum::Sym(s) => {
                b.insert(*s, Bind::One(f.clone()));
                true
            }
            Datum::List(ps, pt) => match f {
                Datum::List(fs, ft) => {
                    self.match_seq(ps, pt.as_deref(), fs, ft.as_deref(), b, heap, budget)?
                }
                Datum::Nil => self.match_seq(ps, pt.as_deref(), &[], None, b, heap, budget)?,
                _ => false,
            },
            other => other == f,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn match_seq(
        &self,
        ps: &[Datum],
        pt: Option<&Datum>,
        fs: &[Datum],
        ft: Option<&Datum>,
        b: &mut Binds,
        heap: &Heap,
        budget: &mut Budget,
    ) -> Result<bool, CErr> {
        let ellipsis = ps
            .iter()
            .position(|p| matches!(p, Datum::Sym(s) if *s == self.ellipsis));
        match ellipsis {
            None => {
                if fs.len() < ps.len() {
                    return Ok(false);
                }
                for (p, f) in ps.iter().zip(fs) {
                    if !self.matches(p, f, b, heap, budget)? {
                        return Ok(false);
                    }
                }
                let rest = &fs[ps.len()..];
                match pt {
                    None => Ok(rest.is_empty() && ft.is_none()),
                    Some(tail_pattern) => {
                        let tail = ft.cloned().unwrap_or(Datum::Nil);
                        let mut items = heap.buf();
                        items.extend_from_slice(rest)?;
                        let rest = make_list(items, tail)?;
                        self.matches(tail_pattern, &rest, b, heap, budget)
                    }
                }
            }
            Some(0) => Err(msg("syntax-rules: '...' must follow a pattern")),
            Some(k) => {
                if pt.is_some() {
                    return Err(msg(
                        "syntax-rules: a pattern with '...' can't also be dotted",
                    ));
                }
                if ft.is_some() {
                    return Ok(false);
                }
                let (before, repeated, after) = (&ps[..k - 1], &ps[k - 1], &ps[k + 1..]);
                if fs.len() < before.len() + after.len() {
                    return Ok(false);
                }
                let n = fs.len() - before.len() - after.len();
                for (p, f) in before.iter().zip(fs) {
                    if !self.matches(p, f, b, heap, budget)? {
                        return Ok(false);
                    }
                }
                let mut each: Vec<Binds> = Vec::with_capacity(n);
                for f in &fs[before.len()..before.len() + n] {
                    let mut bi = Binds::new();
                    if !self.matches(repeated, f, &mut bi, heap, budget)? {
                        return Ok(false);
                    }
                    each.push(bi);
                }
                let mut vars = Vec::new();
                self.pattern_vars(repeated, &mut vars);
                for v in vars {
                    let seq = each
                        .iter_mut()
                        .map(|bi| bi.remove(&v).unwrap_or(Bind::Many(Vec::new())))
                        .collect();
                    b.insert(v, Bind::Many(seq));
                }
                for (p, f) in after.iter().zip(&fs[before.len() + n..]) {
                    if !self.matches(p, f, b, heap, budget)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
        }
    }

    fn pattern_vars(&self, p: &Datum, out: &mut Vec<Sym>) {
        match p {
            Datum::Sym(s)
                if *s != self.ellipsis && *s != self.underscore && !self.literals.contains(s) =>
            {
                out.push(*s);
            }
            Datum::List(xs, tail) => {
                xs.iter().for_each(|x| self.pattern_vars(x, out));
                if let Some(t) = tail {
                    self.pattern_vars(t, out);
                }
            }
            Datum::Vector(xs) => xs.iter().for_each(|x| self.pattern_vars(x, out)),
            _ => {}
        }
    }

    fn instantiate(
        &self,
        t: &Datum,
        b: &Binds,
        renames: &mut HashMap<Sym, Sym>,
        heap: &mut Heap,
        budget: &mut Budget,
        depth: usize,
    ) -> Result<Datum, CErr> {
        budget.burn(1)?;
        if depth > MAX_DEPTH {
            return Err(msg("macro template nested too deep"));
        }
        Ok(match t {
            Datum::Sym(s) => match b.get(s) {
                Some(Bind::One(d)) => d.clone(),
                Some(Bind::Many(_)) => {
                    return Err(msg(format!(
                        "pattern variable {} needs a '...' after it",
                        heap.name(*s)
                    )));
                }
                None if *s == self.ellipsis => return Err(msg("unexpected '...' in a template")),
                None => match renames.get(s) {
                    Some(alias) => Datum::Sym(*alias),
                    None => {
                        let alias = heap.alias(*s)?;
                        renames.insert(*s, alias);
                        Datum::Sym(alias)
                    }
                },
            },
            Datum::List(items, tail) => {
                let out = self.instantiate_seq(items, b, renames, heap, budget, depth)?;
                let tail = match tail {
                    Some(t) => self.instantiate(t, b, renames, heap, budget, depth + 1)?,
                    None => Datum::Nil,
                };
                make_list(out, tail)?
            }
            Datum::Vector(items) => Datum::Vector(
                self.instantiate_seq(items, b, renames, heap, budget, depth)?
                    .into(),
            ),
            other => other.clone(),
        })
    }

    fn instantiate_seq(
        &self,
        items: &[Datum],
        b: &Binds,
        renames: &mut HashMap<Sym, Sym>,
        heap: &mut Heap,
        budget: &mut Budget,
        depth: usize,
    ) -> Result<Buf<Datum>, CErr> {
        let mut out = heap.buf();
        let mut i = 0;
        while i < items.len() {
            let item = &items[i];
            let repeated = items
                .get(i + 1)
                .is_some_and(|n| matches!(n, Datum::Sym(s) if *s == self.ellipsis));
            if !repeated {
                let d = self.instantiate(item, b, renames, heap, budget, depth + 1)?;
                out.push(d)?;
                i += 1;
                continue;
            }
            let mut vars = Vec::new();
            self.pattern_vars(item, &mut vars);
            let seqs: Vec<(Sym, &Vec<Bind>)> = vars
                .iter()
                .filter_map(|v| match b.get(v) {
                    Some(Bind::Many(xs)) => Some((*v, xs)),
                    _ => None,
                })
                .collect();
            let Some(n) = seqs.first().map(|(_, xs)| xs.len()) else {
                return Err(msg(
                    "a '...' in a template must follow a pattern variable matched with '...'",
                ));
            };
            if seqs.iter().any(|(_, xs)| xs.len() != n) {
                return Err(msg(
                    "pattern variables under one '...' matched different lengths",
                ));
            }
            for j in 0..n {
                let mut bj = b.clone();
                budget.burn(bj.len() as u64)?;
                for (v, xs) in &seqs {
                    bj.insert(*v, xs[j].clone());
                }
                let d = self.instantiate(item, &bj, renames, heap, budget, depth + 1)?;
                out.push(d)?;
            }
            i += 2;
        }
        Ok(out)
    }
}

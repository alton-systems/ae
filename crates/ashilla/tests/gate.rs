// SPDX-License-Identifier: MPL-2.0

//! The memory budget is closed by construction: nothing outside the
//! heap module can put a value in the heap, mint a symbol or run code
//! without the heap charging it first (`src/heap.rs`).
//!
//! A type rule is only worth something if breaking it fails to
//! compile. Each test here copies the crate's sources, adds a few lines
//! to `builtins.rs` (a module like any other outside the heap, so the
//! same privacy rules apply as to the VM's own code) and compiles the
//! copy with `rustc`. The crate has no dependencies, so `rustc` alone
//! builds it.
//!
//! Two of the probes are the two holes PR #89 found in the accounting,
//! as they were written then (the second with the closure constructor
//! renamed to today's):
//!
//! - `string->symbol` interned a name in the symbol table and let the
//!   machine set the heap's counter of "other" bytes to what it
//!   computed, which left out the name;
//! - `eval-in` put freshly compiled code straight into a closure, so
//!   the code was never charged.
//!
//! The others are the ways one might try the same thing today. A
//! control probe that goes through the gate must compile, so a failure
//! is known to come from the rule and not from the harness.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// Compiles the crate with `probe` added to `builtins.rs`. `Ok` if it
/// compiles, otherwise the compiler's errors.
fn compile_with(probe: &str) -> Result<(), String> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let dir: PathBuf = std::env::temp_dir().join(format!(
        "ashilla-gate-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    for entry in std::fs::read_dir(&src).unwrap() {
        let path = entry.unwrap().path();
        std::fs::copy(&path, dir.join(path.file_name().unwrap())).unwrap();
    }
    let builtins = dir.join("builtins.rs");
    let mut text = std::fs::read_to_string(&builtins).unwrap();
    text.push_str("\n#[allow(dead_code, unused)]\nmod probe {\n    use super::*;\n");
    text.push_str(probe);
    text.push_str("\n}\n");
    std::fs::write(&builtins, text).unwrap();

    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let output = Command::new(rustc)
        .args([
            "--edition",
            "2024",
            "--crate-type",
            "lib",
            "--crate-name",
            "ashilla_probe",
            "--emit=metadata",
            "--cap-lints",
            "allow",
            "--out-dir",
        ])
        .arg(&dir)
        .arg(dir.join("lib.rs"))
        .output()
        .expect("rustc runs");
    std::fs::remove_dir_all(&dir).ok();
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).into_owned())
    }
}

/// `probe` must not compile, and the compiler must say why with `code`.
fn refused(probe: &str, code: &str) {
    match compile_with(probe) {
        Ok(()) => panic!("compiled, but must not:\n{probe}"),
        Err(errors) => assert!(
            errors.contains(&format!("error[{code}]")),
            "refused, but not with {code}:\n{errors}"
        ),
    }
}

#[test]
fn going_through_the_gate_compiles() {
    compile_with(
        r#"
    use crate::heap::OutOfMemory;
    fn through_the_gate(m: &mut Machine) -> Result<(), OutOfMemory> {
        let s = m.heap.intern("x")?;
        let text = m.heap.string("x")?;
        let list = m.heap.pair(Value::Sym(s), Value::Obj(text))?;
        let map = m.heap.map()?;
        m.heap.map_set(map, Key::Int(1), Value::Obj(list))?;
        Ok(())
    }
    "#,
    )
    .unwrap();
}

// --- Hole 1: string->symbol (PR #89, before 7ebd482) ---------------------

#[test]
fn pr_89_string_to_symbol_does_not_compile() {
    // `string_to_symbol` and `Machine::account` as they were. The
    // machine no longer has a symbol table, a capability list or a
    // counter to set: they moved into the heap, as private fields (the
    // next three tests).
    let errors = compile_with(
        r#"
    fn string_to_symbol(m: &mut Machine, a: &[Value]) -> R {
        let s = m.str_of(a[0], "string->symbol")?;
        m.ensure(SYM_BYTES + s.len())?;
        let sym = m.syms.intern(&s);
        m.heap.other = m.syms.len() * SYM_BYTES + m.clist.len() * CAP_BYTES;
        val(Value::Sym(sym))
    }
    "#,
    )
    .unwrap_err();
    for gone in [
        "no field `syms`",
        "no field `clist`",
        "no field `other` on type `Heap`",
    ] {
        assert!(errors.contains(gone), "{errors}");
    }
}

#[test]
fn a_symbol_cannot_be_minted_outside_the_heap() {
    refused(
        "fn mint() -> crate::heap::Sym { crate::heap::Sym(0) }",
        "E0603",
    );
}

#[test]
fn the_symbol_table_cannot_be_reached_outside_the_heap() {
    refused(
        "fn reach(m: &mut Machine) -> usize { m.heap.symbols.names.len() }",
        "E0616",
    );
}

#[test]
fn what_is_charged_cannot_be_set_outside_the_heap() {
    // The old accounting let the machine write the counter itself.
    // The counters are in the heap's meter now, a private field.
    refused(
        "fn set(m: &mut Machine) { m.heap.meter.charged[0].set(0); }",
        "E0616",
    );
    refused(
        "fn charge(m: &mut Machine) { let _ = m.heap.charge(crate::heap::Kind::Symbols, 64); }",
        "E0603",
    );
}

// --- Hole 2: code compiled by eval-in (PR #89, before 7ebd482) ---------------

#[test]
fn pr_89_eval_in_does_not_compile() {
    // The lines of `eval_in` that made the procedure, as they were,
    // with `heap.alloc(Obj::Closure(proto, None))` spelled as today's
    // closure constructor: the compiled function went straight into a
    // closure. A closure now holds `Code`, which only the heap's `admit`
    // makes, after charging it.
    refused(
        r#"
    fn eval_in(m: &mut Machine, proto: std::rc::Rc<crate::compile::Proto>) -> R {
        m.ensure(HEADER)?;
        let f = Value::Obj(m.heap.closure(proto, None)?);
        Ok(Action::Call(f, Vec::new()))
    }
    "#,
        "E0308",
    );
}

#[test]
fn code_cannot_be_admitted_outside_the_heap() {
    refused(
        "fn admit(p: std::rc::Rc<crate::compile::Proto>) -> crate::heap::Code { crate::heap::Code(p) }",
        "E0603",
    );
}

#[test]
fn a_handle_cannot_be_made_outside_the_heap() {
    refused(
        "fn forge() -> Handle { Handle { index: 0, generation: 0 } }",
        "E0451",
    );
}

#[test]
fn an_object_cannot_be_stored_without_the_gate() {
    refused(
        "fn store(m: &mut Machine) -> Handle { m.heap.store(64, Obj::Pair(Value::Nil, Value::Nil)) }",
        "E0624",
    );
}

#[test]
fn an_object_cannot_be_grown_in_place_outside_the_heap() {
    // PR #89 handed out `&mut Obj`; a vector could be pushed to.
    refused(
        r#"fn grow(m: &mut Machine, h: Handle) {
            if let Some(slot) = m.heap.get_mut(h) { let _ = slot; }
        }"#,
        "E0624",
    );
}

#[test]
fn a_frame_cannot_be_pushed_without_the_gate() {
    refused(
        "fn push(f: &mut crate::heap::Frames<u8>) { f.0.push(1); }",
        "E0616",
    );
}

// --- Working memory (phase 6a) --------------------------------------------
//
// The value stack, the `try` records, the globals, the compiler's output,
// every datum's items and builtins' temporaries are `Buf`s or `Text`s:
// storage private to the heap module, charged as it grows.

#[test]
fn a_buffer_cannot_grow_without_the_gate() {
    refused(
        "fn grow(b: &mut crate::heap::Buf<Value>) { b.items.push(Value::Nil); }",
        "E0616",
    );
    refused(
        "fn grow(t: &mut crate::heap::Text) { t.s.push('x'); }",
        "E0616",
    );
    // It derefs to a slice, which has no `push`.
    refused(
        "fn grow(b: &mut crate::heap::Buf<Value>) { Vec::push(b, Value::Nil); }",
        "E0308",
    );
}

#[test]
fn a_buffer_cannot_be_made_outside_the_heap() {
    refused(
        "fn make() -> crate::heap::Buf<Value> { crate::heap::Buf { items: Vec::new(), cap: 0, meter: todo!() } }",
        "E0451",
    );
}

#[test]
fn the_globals_cannot_be_a_plain_vector() {
    // The table of globals is working memory: a `Vec` doesn't fit.
    refused(
        "fn swap(m: &mut Machine) { m.globals = Vec::new(); }",
        "E0308",
    );
}

#[test]
fn a_datum_list_cannot_be_made_from_a_plain_vector() {
    // What the reader, the expander and the compiler build is charged:
    // a list's items can only come from a `Buf`.
    refused(
        "fn list() -> crate::reader::Datum { crate::reader::Datum::List(vec![crate::reader::Datum::Nil].into(), None) }",
        "E0277",
    );
}

#[test]
fn compiled_code_cannot_be_built_from_plain_vectors() {
    // A function's code is a `Buf` filled as it compiles, and its own
    // part a `Charge` only the heap makes.
    let with = |code: &str, charge: &str| {
        format!(
            "fn build() -> crate::compile::Proto {{
                crate::compile::Proto {{
                    name: \"f\".into(), nparams: 0, rest: false, frame_size: 0,
                    code: {code}, consts: {code}, quotes: {code}, protos: {code}, captures: {code},
                    {charge}
                }}
            }}"
        )
    };
    refused(&with("Vec::new()", "_charge: todo!(),"), "E0308");
    refused(&with("todo!()", "_charge: todo!(),"), "E0451");
    refused(
        "fn mint() -> crate::heap::Charge { crate::heap::Charge { kind: todo!(), bytes: 0, meter: todo!() } }",
        "E0451",
    );
}

#[test]
fn going_through_the_gate_with_working_memory_compiles() {
    compile_with(
        r#"
    use crate::heap::OutOfMemory;
    fn through_the_gate(m: &mut Machine) -> Result<(), OutOfMemory> {
        let mut b = m.heap.buf();
        b.push(Value::Nil)?;
        b.extend_from_slice(&[Value::Int(1)])?;
        let mut t = m.heap.text();
        t.push_str("x")?;
        let _ = m.heap.string_from(t)?;
        Ok(())
    }
    "#,
    )
    .unwrap();
}

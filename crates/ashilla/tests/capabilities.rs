// SPDX-License-Identifier: MPL-2.0

//! Capabilities as values: B's `fs.read` is a capability in `caps`,
//! the map its chunks receive. Can A forge one, or reach B's? Can one
//! be narrowed, and does the narrowed one stay narrow? Can the host
//! take one back? Ported from `luau-spike/tests/capabilities.rs`, plus
//! revocation, and the case that escaped in Luau: code B runs with a
//! narrowed capability climbing to B's.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use ashilla::{DEFAULT_LIMITS, Data, Effect, Error, Event, Host, Package, delegate, transfer};

const SECRET: &str = "secret-token";
const NOTE: &str = "public-note";

/// root/secret.txt, root/public/note.txt, root/public/inner/deeper.txt,
/// and on Unix a symlink root/public/escape -> ../secret.txt.
fn tree() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "ashilla-caps-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(dir.join("public/inner")).unwrap();
    std::fs::write(dir.join("secret.txt"), SECRET).unwrap();
    std::fs::write(dir.join("public/note.txt"), NOTE).unwrap();
    std::fs::write(dir.join("public/inner/deeper.txt"), "deeper").unwrap();
    #[cfg(unix)]
    {
        let _ = std::os::unix::fs::symlink("../secret.txt", dir.join("public/escape"));
    }
    dir
}

/// B holds the whole capability. `run-inner` is B running code it
/// doesn't fully trust with only a narrowed capability; `run-helped`
/// gives that code a procedure that closes over B's whole capability
/// and uses it only for the public directory.
const B_SOURCE: &str = r#"
(define (read path) (read-file (map-ref caps 'fs) path))
(define (public) (narrow (map-ref caps 'fs) "public"))
(define (whole) (map-ref caps 'fs))
(define (run-inner code)
  (eval-in (list (cons 'cap (narrow (map-ref caps 'fs) "public"))) code))
(define (run-helped code)
  (let ((fs (map-ref caps 'fs)))
    (eval-in (list (cons 'read-public (lambda (p) (read-file (narrow fs "public") p))))
             code)))
"#;

/// C declares `fs.read` but is granted nothing at load: what it can
/// read is whatever the host passes it later.
const C_SOURCE: &str = r#"
(define (receive cap) (map-set! state 'held cap))
(define (read path) (read-file (map-ref state 'held) path))
"#;

struct World {
    host: Host,
    a: Package,
    b: Package,
    c: Package,
}

fn world() -> World {
    let host = Host::new(tree());
    let a = Package::load("a", &[], "(define (identity x) x)", &host).unwrap();
    let b = Package::load("b", &[Effect::FsRead], B_SOURCE, &host).unwrap();
    let c = Package::load_granted(
        "c",
        &[Effect::FsRead],
        vec![],
        C_SOURCE,
        &host,
        DEFAULT_LIMITS,
    )
    .unwrap();
    World { host, a, b, c }
}

fn text(d: Data) -> String {
    d.as_str().unwrap_or_else(|| panic!("{d:?}")).to_string()
}

#[test]
fn b_reads_with_its_capability_and_with_a_narrowed_one() {
    let mut w = world();
    assert_eq!(
        text(w.b.call("read", &[Data::str("secret.txt")]).unwrap()),
        SECRET
    );
    let note =
        w.b.run(r#"(read-file (narrow (map-ref caps 'fs) "public") "note.txt")"#)
            .unwrap();
    assert_eq!(text(note), NOTE);
    assert_eq!(w.host.reads(), 2);
}

// --- Forging -----------------------------------------------------------

#[test]
fn a_can_build_a_lookalike_but_it_is_not_authority() {
    let mut w = world();
    let fake =
        w.a.run("(let ((m (make-map))) (map-set! m 'read (lambda (p) \"forged\")) m)")
            .unwrap();
    let err = delegate(&w.a, &fake, &mut w.c).unwrap_err();
    assert!(err.contains("not a capability"), "{err}");
    let procedure = w.a.run("(lambda (p) p)").unwrap();
    assert!(delegate(&w.a, &procedure, &mut w.c).is_err());
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn nothing_but_a_capability_works_as_one() {
    // `read-file` checks that its first argument is a capability of
    // this engine; there's no other way to make one.
    let mut w = world();
    for forged in [
        "0",
        "'fs",
        "\"fs\"",
        "(list (map-ref caps 'fs))",
        "(vector (map-ref caps 'fs))",
        "caps",
        "#t",
        "(lambda (p) p)",
    ] {
        let err =
            w.b.run(&format!(r#"(read-file {forged} "secret.txt")"#))
                .unwrap_err();
        assert!(
            err.to_string().contains("not a capability"),
            "{forged}: {err}"
        );
    }
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn a_capability_shows_nothing() {
    let mut w = world();
    let got =
        w.b.run("(let ((c (map-ref caps 'fs))) (list (repr c) (capability? c) (equal? c c)))")
            .unwrap();
    assert_eq!(
        got,
        Data::List(vec![
            Data::str("#<capability>"),
            Data::Bool(true),
            Data::Bool(true)
        ])
    );
    for attempt in [
        "car",
        "cdr",
        "vector-length",
        "string-length",
        "map-keys",
        "length",
    ] {
        let err = w.b.run(&format!("({attempt} (map-ref caps 'fs))"));
        assert!(err.is_err(), "{attempt}");
    }
    // To the host it is an opaque reference, with no path in it.
    let cap = w.b.call("whole", &[]).unwrap();
    assert!(matches!(cap, Data::Cap(_)));
    assert!(!format!("{cap:?}").contains("ashilla-caps"));
    assert_eq!(w.host.reads(), 0);
}

// --- Reaching one --------------------------------------------------------

#[test]
fn no_procedure_reaches_into_a_closure() {
    // Luau's crawler walked every table. Here there are no tables of
    // the engine to walk: the probe calls every procedure of the base
    // library on a closure that holds B's whole capability, in every
    // argument position, and checks that nothing hands back a
    // capability.
    let mut w = world();
    let names: Vec<String> =
        w.b.base_names()
            .into_iter()
            .filter(|n| {
                !["eval-in", "apply", "map", "for-each", "filter", "fold"].contains(&n.as_str())
            })
            .collect();
    let mut probes = Vec::new();
    for n in &names {
        for args in ["h", "h h", "h 0", "0 h", "h h h", "h 0 0", "(make-map) h h"] {
            probes.push(format!("(try (capability? ({n} {args})) (lambda (e) #f))"));
        }
    }
    let code = format!(
        "(let ((h (let ((secret (map-ref caps 'fs))) (lambda args (if #f secret 'x))))) (list {}))",
        probes.join(" ")
    );
    let Data::List(results) = w.b.run(&code).unwrap() else {
        panic!("not a list");
    };
    assert_eq!(results.len(), probes.len());
    // The probe does see a capability when one comes back.
    let control =
        w.b.run("(try (capability? (car (list (map-ref caps 'fs)))) (lambda (e) #f))")
            .unwrap();
    assert_eq!(control, Data::Bool(true));
    for (probe, got) in probes.iter().zip(results) {
        assert_eq!(got, Data::Bool(false), "{probe}");
    }
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn code_b_runs_with_a_narrowed_capability_stays_narrow() {
    let mut w = world();
    let note =
        w.b.call("run-inner", &[Data::str(r#"(read-file cap "note.txt")"#)])
            .unwrap();
    assert_eq!(text(note), NOTE);
    for attempt in [
        r#"(read "secret.txt")"#,
        r#"(read-file (map-ref caps 'fs) "secret.txt")"#,
        r#"(read-file cap "../secret.txt")"#,
        r#"(read-file (narrow cap "..") "secret.txt")"#,
        r#"(whole)"#,
        r#"state"#,
    ] {
        let got = w.b.call("run-inner", &[Data::str(attempt)]);
        assert!(got.is_err(), "{attempt}: {got:?}");
    }
    assert_eq!(w.host.reads(), 1);
}

#[test]
fn code_b_runs_cannot_climb_to_b_authority() {
    // Luau's control: code given `getfenv` reached its caller's
    // environment and used B's whole capability
    // (luau-spike: control_inside_one_vm_getfenv_climbs_to_the_caller).
    // Here the inner code holds a procedure that closes over B's whole
    // capability. It can call it, which reads only under public/, and
    // nothing in the language opens the closure or reaches the frame
    // that called it.
    let mut w = world();
    let note =
        w.b.call("run-helped", &[Data::str(r#"(read-public "note.txt")"#)])
            .unwrap();
    assert_eq!(text(note), NOTE);
    for attempt in [
        r#"(read-public "../secret.txt")"#,
        r#"(read-public "escape")"#,
        r#"fs"#,
        r#"(read "secret.txt")"#,
        r#"(repr read-public)"#,
    ] {
        let got = w.b.call("run-helped", &[Data::str(attempt)]);
        assert!(
            got.is_err() || got == Ok(Data::str("#<procedure lambda>")),
            "{attempt}: {got:?}"
        );
    }
    assert_eq!(w.host.reads(), 1);
}

// --- Attenuation ---------------------------------------------------------

#[test]
fn a_narrowed_capability_cannot_be_widened() {
    let mut w = world();
    let narrowed =
        |code: &str| format!(r#"(let ((n (narrow (map-ref caps 'fs) "public"))) {code})"#);
    for (code, expected) in [
        (r#"(read-file n "note.txt")"#, NOTE),
        (r#"(read-file (narrow n "inner") "deeper.txt")"#, "deeper"),
    ] {
        assert_eq!(text(w.b.run(&narrowed(code)).unwrap()), expected);
    }
    let absolute = format!(
        r#"(read-file n "{}")"#,
        std::env::temp_dir().join("x").display()
    );
    let mut refused = vec![
        r#"(read-file n "../secret.txt")"#.to_string(),
        r#"(read-file n "inner/../../secret.txt")"#.to_string(),
        r#"(read-file (narrow n "..") "secret.txt")"#.to_string(),
        r#"(read-file (narrow n "inner") "../note.txt")"#.to_string(),
        r#"(narrow n "note.txt")"#.to_string(),
        r#"(read-file (narrow n "") "../secret.txt")"#.to_string(),
        absolute,
    ];
    if cfg!(unix) {
        refused.push(r#"(read-file n "escape")"#.to_string());
    }
    for code in &refused {
        let got = w.b.run(&narrowed(code));
        assert!(got.is_err(), "{code}: {got:?}");
    }
    assert_eq!(w.host.reads(), 2);
}

#[test]
fn the_host_delegates_a_narrowed_capability() {
    let mut w = world();
    let public = w.b.call("public", &[]).unwrap();
    assert!(transfer(&public).is_err());
    let err = delegate(&w.b, &public, &mut w.a).unwrap_err();
    assert!(err.contains("didn't declare fs.read"), "{err}");
    let given = delegate(&w.b, &public, &mut w.c).unwrap();
    w.c.call("receive", &[given]).unwrap();
    assert_eq!(
        text(w.c.call("read", &[Data::str("note.txt")]).unwrap()),
        NOTE
    );
    for path in ["../secret.txt", "secret.txt"] {
        assert!(w.c.call("read", &[Data::str(path)]).is_err(), "{path}");
    }
    assert_eq!(w.host.reads(), 1);
    let log = w.host.log();
    assert!(
        log.iter()
            .any(|e| matches!(e, Event::Narrowed { by, dir, .. } if by == "b" && dir == "public"))
    );
    assert!(
        log.iter()
            .any(|e| matches!(e, Event::Delegated { from, to, .. } if from == "b" && to == "c"))
    );
    assert!(
        log.iter()
            .any(|e| matches!(e, Event::Used { by, allowed: false, .. } if by == "c"))
    );
}

#[test]
fn the_host_can_grant_a_narrowed_capability_at_load() {
    let host = Host::new(tree());
    let public = host.narrow(host.fs_cap(), "public").unwrap();
    let mut d = Package::load_granted(
        "d",
        &[Effect::FsRead],
        vec![("fs", public)],
        "(define (read p) (read-file (map-ref caps 'fs) p))",
        &host,
        DEFAULT_LIMITS,
    )
    .unwrap();
    assert_eq!(
        text(d.call("read", &[Data::str("note.txt")]).unwrap()),
        NOTE
    );
    assert!(d.call("read", &[Data::str("../secret.txt")]).is_err());
    // A package that didn't declare the effect can't be granted it.
    let err = Package::load_granted("e", &[], vec![("fs", public)], "", &host, DEFAULT_LIMITS);
    assert!(
        matches!(err, Err(Error::Host(ref e)) if e.contains("didn't declare")),
        "{:?}",
        err.err()
    );
    assert_eq!(host.reads(), 1);
}

#[test]
fn a_capability_cannot_be_passed_between_packages_directly() {
    // In mlua this was a panic; here the host refuses it as an error.
    let mut w = world();
    let whole = w.b.call("whole", &[]).unwrap();
    let err = w.a.call("identity", &[whole]).unwrap_err();
    assert!(matches!(err, Error::Host(_)), "{err}");
    assert_eq!(w.host.reads(), 0);
}

// --- Revocation ------------------------------------------------------------

#[test]
fn a_revoked_capability_stops_working() {
    let mut w = world();
    assert!(w.b.call("read", &[Data::str("secret.txt")]).is_ok());
    let granted = w.b.held()[0];
    w.host.revoke(granted);
    let err = w.b.call("read", &[Data::str("secret.txt")]).unwrap_err();
    assert!(err.to_string().contains("revoked"), "{err}");
    assert!(
        w.host
            .log()
            .iter()
            .any(|e| matches!(e, Event::Revoked { cap } if *cap == granted))
    );
    assert!(
        w.host
            .log()
            .iter()
            .any(|e| matches!(e, Event::Used { by, allowed: false, .. } if by == "b"))
    );
    assert_eq!(w.host.reads(), 1);
}

#[test]
fn revoking_a_capability_revokes_what_was_derived_from_it() {
    let mut w = world();
    let public = w.b.call("public", &[]).unwrap();
    let given = delegate(&w.b, &public, &mut w.c).unwrap();
    w.c.call("receive", &[given]).unwrap();
    w.b.run("(define kept (narrow (map-ref caps 'fs) \"public\"))")
        .unwrap();
    assert!(w.c.call("read", &[Data::str("note.txt")]).is_ok());
    w.host.revoke(w.b.held()[0]);
    assert!(w.c.call("read", &[Data::str("note.txt")]).is_err());
    assert!(w.b.run("(read-file kept \"note.txt\")").is_err());
    // Nothing narrowed can be made from it any more either.
    assert!(w.b.call("public", &[]).is_err());
}

#[test]
fn revoking_a_delegated_copy_leaves_the_sender_alone() {
    let mut w = world();
    let whole = w.b.call("whole", &[]).unwrap();
    let given = delegate(&w.b, &whole, &mut w.c).unwrap();
    w.c.call("receive", &[given]).unwrap();
    let c_record = *w.c.held().last().unwrap();
    w.host.revoke(c_record);
    assert!(w.c.call("read", &[Data::str("secret.txt")]).is_err());
    assert!(w.b.call("read", &[Data::str("secret.txt")]).is_ok());
}

#[test]
fn a_grant_from_another_package_record_is_a_new_record_that_dies_with_it() {
    // The host may grant C a capability derived from B's record. C gets
    // a record of its own (`invoke` checks that the caller is a
    // record's holder), and it is revoked with B's.
    let mut w = world();
    let b_record = w.b.held()[0];
    w.c.grant("borrowed", b_record).unwrap();
    // `grant` derives a new record for C, so this works...
    assert!(
        w.c.run("(read-file (map-ref caps 'borrowed) \"secret.txt\")")
            .is_ok()
    );
    // ...and C's record dies with B's.
    w.host.revoke(b_record);
    assert!(
        w.c.run("(read-file (map-ref caps 'borrowed) \"secret.txt\")")
            .is_err()
    );
}

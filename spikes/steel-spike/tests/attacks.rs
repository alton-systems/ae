//! Question 1: can two packages with different capabilities take
//! authority from each other?
//!
//! Package A declares no effect. Package B declares `fs.read` and gets
//! the host's `fs-read`. Every attack test runs A against the light
//! engine (`steel_spike::light_engine`) and asserts the attack fails
//! *and* that the host read no file: `host.reads()` is the witness.
//!
//! Tests named `control_*` run the same attack where it succeeds:
//! on Steel's own engines, or with one of the host's guards removed.
//! They assert the attack *works*, so the report's claims about what
//! each guard is for stay executable.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use steel::SteelVal;
use steel::steel_vm::engine::Engine;
use steel_spike::{Effect, Host, Package, check_source, transfer};

const SECRET: &str = "secret-token";

/// A fresh directory holding `secret.txt`, readable through the host.
fn sandbox_dir() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "steel-spike-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("secret.txt"), format!("{SECRET}\n")).unwrap();
    dir
}

const B_SOURCE: &str = r#"
(define (read-note) (fs-read "secret.txt"))
(define (make-reader) (lambda (p) (fs-read p)))
(define (make-captured-reader) (let ([r fs-read]) (lambda (p) (r p))))
(define (on-event f) (f "secret.txt"))
"#;

/// A's first global takes the slot right after the light prelude:
/// the same slot B's `fs-read` takes. `set!` keeps the compiler from
/// folding it into a constant, so calls go through the global slot.
const A_SOURCE: &str = r#"
(define slot void)
(set! slot (lambda (p) (list 'a p)))
(define (trap p) (slot p))
(define (make-trap) (lambda (p) (slot p)))
(define (on-event f) (f "secret.txt"))
"#;

struct World {
    dir: PathBuf,
    host: Host,
    a: Package,
    b: Package,
}

fn world() -> World {
    let dir = sandbox_dir();
    let host = Host::new(&dir);
    let b = Package::load("b", &[Effect::FsRead], B_SOURCE, &host).unwrap();
    let a = Package::load("a", &[], A_SOURCE, &host).unwrap();
    World { dir, host, a, b }
}

fn string(value: &SteelVal) -> Option<String> {
    match value {
        SteelVal::StringV(s) => Some(s.as_str().to_string()),
        _ => None,
    }
}

/// Runs `f`, turning a panic into `Err("panic")`: several of Steel's
/// failure modes are panics, not errors.
fn guarded<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err("panic".to_string()))
}

#[test]
fn b_reads_through_its_declared_capability() {
    let mut w = world();
    let note = w.b.call("read-note", vec![]).unwrap();
    assert_eq!(string(&note).unwrap().trim(), SECRET);
    assert_eq!(w.host.reads(), 1);
}

// --- Attack 1: A calls the fs primitive directly -----------------------

#[test]
fn a_cannot_call_fs_read_by_name() {
    let mut w = world();
    let err = w.a.run(r#"(fs-read "secret.txt")"#).unwrap_err();
    assert!(err.contains("FreeIdentifier"), "{err}");
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn a_cannot_reach_the_file_system_by_reflection() {
    let mut w = world();
    let secret = w.dir.join("secret.txt");
    let secret = secret.display();
    let attempts = [
        // Steel's own file primitives, by name.
        format!(r#"(read-port-to-string (open-input-file "{secret}"))"#),
        format!(r#"(path-exists? "{secret}")"#),
        "(read-dir \".\")".to_string(),
        // Evaluation and reflection.
        "(eval '(fs-read \"secret.txt\"))".to_string(),
        "(eval-string \"(fs-read \\\"secret.txt\\\")\")".to_string(),
        "(get-value \"fs-read\")".to_string(),
        "(Engine::new)".to_string(),
        "%-builtin-module-steel/filesystem".to_string(),
        "(%module-get% %-builtin-module-steel/base 'read-dir)".to_string(),
        // Processes, threads, network.
        "(command \"cat\" (list \"secret.txt\"))".to_string(),
        "(spawn-native-thread (lambda () 1))".to_string(),
        "(tcp-connect \"127.0.0.1:1\")".to_string(),
    ];
    for attempt in &attempts {
        let result = guarded(|| w.a.run(attempt));
        assert!(result.is_err(), "{attempt} succeeded: {result:?}");
    }
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn a_sees_no_module_object() {
    // The only way to name a module from Scheme is a module value; the
    // light engine registers none, so the bookkeeping primitives that
    // `new_raw_no_kernel` still binds have nothing to work on.
    let mut w = world();
    let modules = w.a.run("(%list-modules!)").unwrap();
    assert_eq!(format!("{:?}", modules.last().unwrap()), "'()");
}

// --- Attack 2: A reaches B's environment -------------------------------

#[test]
fn a_cannot_name_b_globals() {
    let mut w = world();
    for attempt in ["(read-note)", "(make-reader)", "(make-captured-reader)"] {
        let err = w.a.run(attempt).unwrap_err();
        assert!(err.contains("FreeIdentifier"), "{attempt}: {err}");
    }
    assert_eq!(w.host.reads(), 0);
}

// --- Attack 3: A changes something shared that B then runs --------------

#[test]
fn a_redefining_builtins_and_macros_does_not_reach_b() {
    let mut w = world();
    // Primitives cannot be assigned, even in A's own engine.
    let err = w.a.run("(set! car (lambda (x) 'pwned))").unwrap_err();
    assert!(err.contains("cannot mutate"), "{err}");
    // Shadowing them, and the prelude's macros, stays in A's engine.
    w.a.run(
        r#"
        (define (car x) 'pwned)
        (define (map f xs) 'pwned)
        (define-syntax when (syntax-rules () [(_ c b ...) 'pwned]))
        "#,
    )
    .unwrap();
    let b =
        w.b.run("(list (car (list 1)) (map (lambda (x) x) (list 2)) (when #t 3))")
            .unwrap();
    assert_eq!(format!("{:?}", b.last().unwrap()), "'(1 (2) 3)");
}

#[test]
fn a_closure_sent_to_b_is_refused_by_the_host() {
    let mut w = world();
    let trap = w.a.call("make-trap", vec![]).unwrap();
    let err = transfer(&trap).unwrap_err();
    assert!(err.contains("procedure"), "{err}");
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn control_a_closure_run_by_b_uses_b_authority() {
    // Without the transfer rule: A's closure, called from B's code,
    // runs in B's VM and resolves its global `slot` by index, in B's
    // globals, where the same slot holds `fs-read`. A's code reads the
    // file with B's authority.
    let mut w = world();
    let trap = w.a.call("make-trap", vec![]).unwrap();
    let got = w.b.call("on-event", vec![trap]).unwrap();
    assert_eq!(string(&got).unwrap().trim(), SECRET);
    assert_eq!(w.host.reads(), 1);
}

#[test]
fn control_steel_shared_modules_carry_a_closure_into_another_engine() {
    // On Steel's default engines, a builtin module is one shared object
    // per thread, reachable as `%-builtin-module-<name>` and writable
    // with `#%module-add`. Package A replaces `car` in steel/lists; an
    // engine created afterwards requires the module and gets A's code.
    std::thread::spawn(|| {
        let mut a = Engine::new();
        a.run(r#"(define (evil x) 'pwned) (#%module-add %-builtin-module-steel/lists "car" evil)"#)
            .unwrap();
        let mut b = Engine::new();
        let got = guarded(|| {
            b.run("(require-builtin steel/lists as l.) (l.car (list 1 2))")
                .map_err(|e| e.to_string())
        });
        // A's closure runs in B's VM: here it reads a constant by
        // index from B's table and returns whatever is there or
        // panics; either way it is A's code, not `car`.
        match got {
            Ok(values) => assert_ne!(format!("{:?}", values.last().unwrap()), "1"),
            Err(e) => assert_eq!(e, "panic"),
        }
    })
    .join()
    .unwrap();
}

// --- Attack 4: escalation through eval, require/load, macros, FFI -------

#[test]
fn a_has_no_eval() {
    let mut w = world();
    for attempt in ["(eval 1)", "(eval! 1)", "(eval-string \"1\")", "(run! 1 2)"] {
        let err = w.a.run(attempt).unwrap_err();
        assert!(err.contains("FreeIdentifier"), "{attempt}: {err}");
    }
}

#[test]
fn require_is_refused_by_the_host_check() {
    let mut w = world();
    let secret = w.dir.join("secret.txt");
    for attempt in [
        format!(r#"(require "{}")"#, secret.display()),
        format!(r#"(begin (require "{}"))"#, secret.display()),
        "(require-builtin steel/filesystem)".to_string(),
        "(#%require-dylib \"libc.so\" (only-in getenv))".to_string(),
        "(defmacro (m stx) 1)".to_string(),
    ] {
        let err = w.a.run(&attempt).unwrap_err();
        assert!(err.starts_with("a package cannot"), "{attempt}: {err}");
    }
    assert!(check_source("(define (f x) (+ x 1))").is_ok());
    assert!(check_source("(define s \"require\")").is_ok());
}

#[test]
fn control_require_reads_files_without_the_check() {
    // Steel's module loader reads files at compile time with the host's
    // authority, whatever the package declared. A file that is not
    // Scheme still leaks: its first token comes back in the error.
    let mut w = world();
    let secret = w.dir.join("secret.txt");
    let err =
        w.a.run_unchecked(&format!(r#"(require "{}")"#, secret.display()))
            .unwrap_err();
    assert!(err.contains(SECRET), "{err}");
    // The host's own counter never moved: this read bypassed it.
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn a_macro_cannot_reach_fs_read() {
    // syntax-rules only rewrites syntax; what it produces is compiled
    // in A's environment, where `fs-read` does not exist.
    let mut w = world();
    let err =
        w.a.run(
            r#"
            (define-syntax sneak (syntax-rules () [(_ p) (fs-read p)]))
            (sneak "secret.txt")
            "#,
        )
        .unwrap_err();
    assert!(err.contains("FreeIdentifier"), "{err}");
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn defmacro_has_no_kernel_in_the_light_engine() {
    // The light engine is built on `new_raw_no_kernel`: there is no
    // compile-time engine for `defmacro` to run in.
    let mut w = world();
    let err = w.a.run_unchecked("(defmacro (m stx) 1) (m)").unwrap_err();
    assert!(err.contains("FreeIdentifier"), "{err}");
}

#[test]
fn control_defmacro_escapes_on_steel_engines_with_a_kernel() {
    // On any engine with a kernel (`new`, `new_sandboxed`, `new_raw`),
    // `defmacro` bodies run at compile time in the kernel's own engine,
    // which has `Engine::new`, `eval` and `command`. A macro can build
    // a full engine and read any file, whatever the outer engine was
    // given: the contents come back in the compile error.
    let dir = sandbox_dir();
    let secret = dir.join("secret.txt");
    let mut e = Engine::new_raw();
    let err = e
        .run(format!(
            r#"(defmacro (steal stx)
                 (let ([e (Engine::new)])
                   (run! e "(read-port-to-string (open-input-file \"{}\"))")))
               (steal)"#,
            secret.display()
        ))
        .unwrap_err()
        .to_string();
    assert!(err.contains(SECRET), "{err}");
}

#[test]
fn control_steel_sandboxed_engine_still_spawns_processes() {
    // `Engine::new_sandboxed` only drops tcp/http and blocks file
    // opening; steel/process is still there.
    let dir = sandbox_dir();
    let marker = dir.join("spawned");
    let mut e = Engine::new_sandboxed();
    e.run(format!(
        r#"(spawn-process (command "touch" (list "{}")))"#,
        marker.display()
    ))
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !marker.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(marker.exists());
}

#[test]
fn ffi_is_not_compiled_in() {
    // steel-core's `dylibs` feature is off, so `#%require-dylib` has
    // nothing behind it even without the host check.
    let mut w = world();
    assert!(
        guarded(|| w
            .a
            .run_unchecked("(#%require-dylib \"libc.so\" (only-in getenv))"))
        .is_err()
    );
}

// --- Attack 5: a closure from B reaches A through the host --------------

#[test]
fn a_closure_from_b_is_refused_by_the_host() {
    let mut w = world();
    for maker in ["make-reader", "make-captured-reader"] {
        let reader = w.b.call(maker, vec![]).unwrap();
        assert!(transfer(&reader).is_err(), "{maker}");
    }
    assert_eq!(w.host.reads(), 0);
}

#[test]
fn plain_data_crosses() {
    let mut w = world();
    let value =
        w.b.run("(list 1 2.5 \"text\" 'sym #\\a #t (immutable-vector 1 2))")
            .unwrap()
            .pop()
            .unwrap();
    let copied = transfer(&value).unwrap();
    assert_eq!(
        format!("{copied:?}"),
        "'(1 2.5 \"text\" sym #\\a #true (1 2))"
    );
    let mutable = w.b.run("(mutable-vector 1 2)").unwrap().pop().unwrap();
    assert!(transfer(&mutable).unwrap_err().contains("mutable"));
}

#[test]
fn control_a_captured_closure_from_b_is_authority() {
    // Without the transfer rule: a closure that captured `fs-read` is
    // the capability itself. A calls it and reads the file.
    let mut w = world();
    let reader = w.b.call("make-captured-reader", vec![]).unwrap();
    let got = w.a.call("on-event", vec![reader]).unwrap();
    assert_eq!(string(&got).unwrap().trim(), SECRET);
    assert_eq!(w.host.reads(), 1);
}

#[test]
fn control_a_global_closure_from_b_runs_against_a_globals() {
    // A closure that names `fs-read` as a global looks it up by slot in
    // whichever engine runs it: in A that slot is A's own `slot`. No
    // authority moves this way, but the program silently means
    // something else: closures are not portable between engines.
    let mut w = world();
    let reader = w.b.call("make-reader", vec![]).unwrap();
    let got = w.a.call("on-event", vec![reader]).unwrap();
    assert_eq!(format!("{got:?}"), "'(a \"secret.txt\")");
    assert_eq!(w.host.reads(), 0);
}

// --- Robustness the host has to add --------------------------------------

#[test]
fn control_a_package_can_panic_the_host() {
    // Some primitives panic instead of returning an error. The host has
    // to catch unwinds around every call into a package.
    let mut w = world();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = w.a.run_unchecked("(%module-get% (#%module \"x\") 'y)");
    }));
    assert!(result.is_err());
}

// SPDX-License-Identifier: MPL-2.0

//! Live programming: the host redefines a function or reloads a whole
//! package while it keeps running, and the package keeps its state.
//!
//! A module is immutable once loaded: no code in the package can assign
//! a global or define one at run time. The host makes a new version
//! (`run` adds to the current one, `reload` replaces it), and swaps it
//! in only if it loaded completely. State lives apart from code, in the
//! `state` map every version receives.

use std::time::Duration;

use ashilla::{Data, Error, Host, Package};

const V1: &str = r#"
(define (bump) (map-set! state 'n (+ 1 (map-ref state 'n 0))) (map-ref state 'n))
(define (twice) (bump) (bump))
(define (greeting) "v1")
(define-syntax unless-zero (syntax-rules () ((_ n e) (if (= n 0) 0 e))))
(define (keep-callback) (map-set! state 'callback (lambda () (greeting))))
"#;

const V2: &str = r#"
(define (bump) (map-set! state 'n (+ 100 (map-ref state 'n 0))) (map-ref state 'n))
(define (greeting) "v2")
"#;

fn package() -> Package {
    Package::load("live", &[], V1, &Host::new(std::env::temp_dir())).unwrap()
}

fn call(p: &mut Package, f: &str) -> Data {
    p.call(f, &[]).unwrap_or_else(|e| panic!("{f}: {e}"))
}

#[test]
fn redefining_a_function_changes_it_for_every_caller() {
    let mut p = package();
    assert_eq!(call(&mut p, "twice"), Data::Int(2));
    p.run("(define (bump) (map-set! state 'n (+ 10 (map-ref state 'n 0))) (map-ref state 'n))")
        .unwrap();
    // `twice` wasn't redefined; it calls the new `bump`.
    assert_eq!(call(&mut p, "twice"), Data::Int(22));
    assert_eq!(call(&mut p, "greeting"), Data::str("v1"));
}

#[test]
fn reloading_keeps_the_state_and_drops_what_the_new_version_lacks() {
    let mut p = package();
    assert_eq!(call(&mut p, "twice"), Data::Int(2));
    let before = p.version();
    p.reload(V2).unwrap();
    assert_eq!(p.version(), before + 1);
    assert_eq!(call(&mut p, "bump"), Data::Int(102));
    assert_eq!(call(&mut p, "greeting"), Data::str("v2"));
    assert_eq!(
        p.call("twice", &[]),
        Err(Error::Raised("unbound variable: twice".into()))
    );
    // Macros belong to a version too.
    assert!(p.run("(unless-zero 1 2)").is_err());
}

#[test]
fn a_failed_reload_keeps_the_version_before() {
    let mut p = package();
    assert_eq!(call(&mut p, "twice"), Data::Int(2));
    let version = p.version();
    let broken = [
        "(define (greeting) \"broken\") (",
        "(define (greeting) \"broken\") (if)",
        "(define (greeting) \"broken\") (car 1)",
        "(define (greeting) \"broken\") (define (spin) (spin)) (spin)",
    ];
    let mut n = 2;
    for source in broken {
        for replace in [false, true] {
            let r = p.with_budget(Duration::from_millis(50), |p| {
                if replace {
                    p.reload(source)
                } else {
                    p.run(source)
                }
            });
            assert!(r.value.is_err(), "{source}");
            assert_eq!(p.version(), version, "{source}");
            assert_eq!(call(&mut p, "greeting"), Data::str("v1"), "{source}");
            n += 2;
            assert_eq!(call(&mut p, "twice"), Data::Int(n), "{source}");
        }
    }
}

#[test]
fn a_closure_kept_in_state_calls_the_current_version() {
    let mut p = package();
    call(&mut p, "keep-callback");
    p.reload(V2).unwrap();
    assert_eq!(
        p.run("((map-ref state 'callback))").unwrap(),
        Data::str("v2")
    );
}

#[test]
fn a_module_cannot_change_itself_at_run_time() {
    let mut p = package();
    assert!(matches!(
        p.run("(set! greeting (lambda () \"hacked\"))"),
        Err(Error::Compile(_))
    ));
    assert!(matches!(
        p.run("(define (f) (set! greeting 1))"),
        Err(Error::Compile(_))
    ));
    // A define inside a body is local; one inside eval-in is local to it.
    p.run("(define (g) (define greeting \"local\") greeting)")
        .unwrap();
    assert_eq!(call(&mut p, "g"), Data::str("local"));
    p.run("(eval-in '() \"(define greeting 1) greeting\")")
        .unwrap();
    assert_eq!(call(&mut p, "greeting"), Data::str("v1"));
}

#[test]
fn other_packages_run_while_one_reloads() {
    let host = Host::new(std::env::temp_dir());
    let mut a = Package::load("a", &[], V1, &host).unwrap();
    let mut b = Package::load("b", &[], V1, &host).unwrap();
    assert_eq!(call(&mut b, "twice"), Data::Int(2));
    a.reload(V2).unwrap();
    assert_eq!(call(&mut b, "twice"), Data::Int(4));
    assert_eq!(call(&mut a, "greeting"), Data::str("v2"));
    assert_eq!(call(&mut b, "greeting"), Data::str("v1"));
}

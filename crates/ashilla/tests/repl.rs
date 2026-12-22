// SPDX-License-Identifier: MPL-2.0

//! A REPL a host offers (`src/repl.rs`): a line is source, compiled by the
//! package's own compiler, run in its engine under the line's budgets,
//! as a new version of its module.

use std::path::PathBuf;

use ashilla::repl::eval;
use ashilla::{Data, Effect, Error, Host, Package};

fn dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ashilla-repl-{test}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("secret.txt"), "secret").unwrap();
    dir
}

#[test]
fn a_line_has_the_package_authority_and_no_more() {
    let host = Host::new(dir("authority"));
    let mut a = Package::load("a", &[], "", &host).unwrap();
    let mut b = Package::load("b", &[Effect::FsRead], "", &host).unwrap();
    let line = r#"(read-file (map-ref caps 'fs) "secret.txt")"#;
    assert_eq!(eval(line, &mut b).unwrap(), Data::str("secret"));
    assert!(eval(line, &mut a).is_err());
    assert_eq!(host.reads(), 1);
}

#[test]
fn definitions_persist_and_a_redefinition_replaces() {
    let mut p = Package::load("p", &[], "", &Host::new(std::env::temp_dir())).unwrap();
    eval("(define (greet n) (string-append \"hi \" n))", &mut p).unwrap();
    eval("(define (welcome) (greet \"ae\"))", &mut p).unwrap();
    assert_eq!(eval("(welcome)", &mut p).unwrap(), Data::str("hi ae"));
    eval("(define (greet n) (string-append \"hello \" n))", &mut p).unwrap();
    assert_eq!(eval("(welcome)", &mut p).unwrap(), Data::str("hello ae"));
    // A line's locals end with it; its defines don't.
    eval("(define x 1) (let ((y 2)) (+ x y))", &mut p).unwrap();
    assert_eq!(eval("x", &mut p).unwrap(), Data::Int(1));
    assert!(eval("y", &mut p).is_err());
}

#[test]
fn a_runaway_line_is_stopped_and_the_repl_goes_on() {
    let mut p = Package::load("p", &[], "", &Host::new(std::env::temp_dir())).unwrap();
    let r = eval("(define (f) 1) (let loop () (loop))", &mut p);
    assert!(
        matches!(r, Err(Error::OutOfFuel | Error::Interrupted)),
        "{r:?}"
    );
    // The line failed, so its define didn't land.
    assert!(eval("(f)", &mut p).is_err());
    assert_eq!(eval("(+ 1 2)", &mut p).unwrap(), Data::Int(3));
}

#[test]
fn a_runaway_macro_is_stopped_and_the_repl_goes_on() {
    let mut p = Package::load("p", &[], "", &Host::new(std::env::temp_dir())).unwrap();
    for (definition, use_) in [
        (
            "(define-syntax forever (syntax-rules () ((_ x) (forever x))))",
            "(forever 1)",
        ),
        (
            "(define-syntax grow (syntax-rules () ((_ x ...) (grow x ... x ...))))",
            "(grow 1)",
        ),
    ] {
        eval(definition, &mut p).unwrap();
        let r = eval(use_, &mut p);
        // Expansion burns the line's fuel and checks its interrupt, so
        // whichever runs out first stops it.
        assert!(
            matches!(
                r,
                Err(Error::OutOfFuel | Error::Interrupted | Error::Compile(_))
            ),
            "{use_}: {r:?}"
        );
    }
    assert_eq!(eval("(+ 1 2)", &mut p).unwrap(), Data::Int(3));
}

#[test]
fn expanding_a_macro_runs_nothing() {
    let host = Host::new(dir("macro"));
    let mut b = Package::load("b", &[Effect::FsRead], "", &host).unwrap();
    eval(
        r#"(define-syntax peek (syntax-rules () ((_) (read-file (map-ref caps 'fs) "secret.txt"))))"#,
        &mut b,
    )
    .unwrap();
    eval("(define (later) (peek))", &mut b).unwrap();
    assert_eq!(host.reads(), 0);
    assert_eq!(eval("(later)", &mut b).unwrap(), Data::str("secret"));
    assert_eq!(host.reads(), 1);
}

// SPDX-License-Identifier: MPL-2.0

//! Question 2, memory: each engine has its own budget, charged before
//! anything is allocated, and the collector reclaims cycles.

use ashilla::{DEFAULT_LIMITS, Data, Effect, Error, Host, Limits, Package};

const LIMIT: usize = 16 << 20;

const HOGS: &str = r#"
(define (hoard) (let loop ((l '())) (loop (cons (make-vector 8 0) l))))
(define (hoard-in-state) (let loop ((i 0)) (map-set! state i (make-vector 8 i)) (loop (+ i 1))))
(define (huge-vector) (make-vector 1099511627776 0))
(define (huge-string) (let loop ((s "x")) (loop (string-append s s))))
(define (huge-codes) (codes->string (make-vector 10000000 65)))
(define (answer) 42)
"#;

fn limits() -> Limits {
    Limits {
        memory: LIMIT,
        ..DEFAULT_LIMITS
    }
}

fn package(name: &str, host: &Host) -> Package {
    Package::load_granted(name, &[], vec![], HOGS, host, limits()).unwrap()
}

#[test]
fn unbounded_allocation_stops_at_the_budget() {
    let host = Host::new(std::env::temp_dir());
    let mut p = package("hog", &host);
    for f in ["hoard", "hoard-in-state"] {
        assert_eq!(p.call(f, &[]), Err(Error::OutOfMemory), "{f}");
        assert!(p.memory_used() <= LIMIT, "{f}: {}", p.memory_used());
    }
    // The state is the package's: what it kept there stays charged
    // until it lets go of it. With its state full, it can't run even
    // the code that would empty it, until the host gives it room.
    let empty = "(for-each (lambda (k) (map-delete! state k)) (map-keys state))";
    assert_eq!(p.run(empty), Err(Error::OutOfMemory));
    p.set_memory_limit(2 * LIMIT);
    p.run(empty).unwrap();
    p.set_memory_limit(LIMIT);
    p.collect_garbage();
    assert!(p.memory_used() < 1 << 20, "{}", p.memory_used());
    assert_eq!(p.call("answer", &[]).unwrap(), Data::Int(42));
}

#[test]
fn a_huge_single_allocation_is_an_error_not_an_abort() {
    // In Steel, one 16 TiB request aborted the process.
    let host = Host::new(std::env::temp_dir());
    let mut p = package("huge", &host);
    for f in ["huge-vector", "huge-string", "huge-codes"] {
        assert_eq!(p.call(f, &[]), Err(Error::OutOfMemory), "{f}");
    }
    assert_eq!(p.call("answer", &[]).unwrap(), Data::Int(42));
}

#[test]
fn one_engine_running_out_leaves_the_other_alone() {
    let host = Host::new(std::env::temp_dir());
    let mut a = package("a", &host);
    let mut b = package("b", &host);
    assert_eq!(a.call("hoard", &[]), Err(Error::OutOfMemory));
    assert_eq!(b.call("answer", &[]).unwrap(), Data::Int(42));
}

#[test]
fn cycles_are_collected() {
    // A million cyclic structures, each dropped at once: far more than
    // the budget in total, never more than a little live.
    let host = Host::new(std::env::temp_dir());
    let small = Limits {
        memory: 2 << 20,
        ..DEFAULT_LIMITS
    };
    let source = r#"
      (define (cycles n)
        (let loop ((i 0))
          (when (< i n)
            (let ((v (make-vector 2 0)) (m (make-map)))
              (vector-set! v 0 v)
              (vector-set! v 1 m)
              (map-set! m 'back v)
              (letrec ((f (lambda () (g))) (g (lambda () (f)))) f))
            (loop (+ i 1)))))
    "#;
    let mut p = Package::load_granted("cycles", &[], vec![], source, &host, small).unwrap();
    p.call("cycles", &[Data::Int(1_000_000)]).unwrap();
    assert!(p.collections() > 10, "{}", p.collections());
    p.collect_garbage();
    assert!(p.memory_used() < 512 << 10, "{}", p.memory_used());
}

#[test]
fn a_file_larger_than_the_budget_is_refused_before_it_is_read() {
    let dir = std::env::temp_dir().join(format!("ashilla-mem-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("big.txt"), "x".repeat(2 << 20)).unwrap();
    let host = Host::new(&dir);
    let small = Limits {
        memory: 1 << 20,
        ..DEFAULT_LIMITS
    };
    let mut p = Package::load_granted(
        "reader",
        &[Effect::FsRead],
        vec![("fs", host.fs_cap())],
        r#"(define (big) (read-file (map-ref caps 'fs) "big.txt"))"#,
        &host,
        small,
    )
    .unwrap();
    let err = p.call("big", &[]).unwrap_err();
    assert!(err.to_string().contains("don't fit"), "{err}");
    assert_eq!(host.reads(), 0);
}

#[test]
fn interned_symbols_are_charged_for_their_names() {
    // Symbols live as long as the engine. Each new one is charged for
    // its name, so interning long distinct names stops at the budget,
    // like any other allocation. Found while writing the report: the
    // name was checked against the room left, then never charged.
    let host = Host::new(std::env::temp_dir());
    let small = Limits {
        memory: 4 << 20,
        ..DEFAULT_LIMITS
    };
    let mut p = Package::load_granted("symbols", &[], vec![], "", &host, small).unwrap();
    let long = "x".repeat(64 << 10);
    p.run(&format!("(define long \"{long}\")")).unwrap();
    let source = r#"(let loop ((i 0))
        (map-set! state 'made i)
        (string->symbol (string-append long (number->string i)))
        (loop (+ i 1)))"#;
    assert_eq!(p.run(source), Err(Error::OutOfMemory));
    // 4 MiB holds fewer than 64 names of 64 KiB. Charged only a flat
    // amount per symbol, the loop made about 65,000: 4 GiB of names.
    p.set_memory_limit(8 << 20);
    let made = p.run("(map-ref state 'made)").unwrap().as_int().unwrap();
    assert!(made < 64, "{made} symbols of 64 KiB in a 4 MiB budget");
}

#[test]
fn compiled_code_is_charged_while_it_lives() {
    // `eval-in` compiles text into code that lives as long as a
    // procedure made from it. Each compile is charged for its code, so
    // keeping the procedures of many compiles stops at the budget, and
    // dropping them gives the room back.
    let host = Host::new(std::env::temp_dir());
    let small = Limits {
        memory: 4 << 20,
        ..DEFAULT_LIMITS
    };
    let mut p = Package::load_granted("code", &[], vec![], "", &host, small).unwrap();
    // A function with 4,000 constants: about 64 KiB of code, from a
    // source of 20 KiB that is kept once.
    let body = (0..4000)
        .map(|i| (i * 7919).to_string())
        .collect::<Vec<_>>()
        .join(" ");
    p.run(&format!("(define source \"(lambda () (vector {body}))\")"))
        .unwrap();
    let keep = r#"(let loop ((i 0))
        (map-set! state 'made i)
        (map-set! state i (eval-in '() source))
        (loop (+ i 1)))"#;
    assert_eq!(p.run(keep), Err(Error::OutOfMemory));
    p.set_memory_limit(8 << 20);
    let made = p.run("(map-ref state 'made)").unwrap().as_int().unwrap();
    assert!(made < 64, "{made} compiles kept in a 4 MiB budget");
    // The procedures still work, and dropping them frees their code.
    let got = p.run("(vector-length ((map-ref state 0)))").unwrap();
    assert_eq!(got, Data::Int(4000));
    let full = p.memory_used();
    p.run("(for-each (lambda (k) (map-delete! state k)) (map-keys state))")
        .unwrap();
    p.collect_garbage();
    assert!(p.memory_used() < full / 4, "{} of {full}", p.memory_used());
}

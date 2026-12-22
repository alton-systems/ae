// SPDX-License-Identifier: MPL-2.0

//! An editor's semantics, as the host keeps them: an edit is a transaction, with an author and the
//! version it read. A package edits a buffer only through a capability
//! for it; the host applies all of an edit or none, refuses an edit
//! made against a version that is no longer current, and records the
//! author as the package that holds the capability, not as anything the
//! package says.

use ashilla::{DEFAULT_LIMITS, Data, Effect, Error, Host, Package, delegate};

const EDITOR: &str = r#"
(define (buf) (map-ref caps 'buffer))
(define (snapshot) (buffer-read (buf)))
(define (version) (car (snapshot)))
;; Replace the first `n` bytes with `text`, against the version read.
(define (replace-start n text)
  (let ((v (version)))
    (buffer-edit (buf) v (list (list 0 n text)))))
(define (edit-at v changes) (buffer-edit (buf) v changes))
;; Read, edit, and if someone edited in between, read again and retry.
(define (append-line text)
  (let retry ((tries 0))
    (let* ((s (snapshot)) (v (car s)) (end (string-length (car (cdr s)))))
      (try (buffer-edit (buf) v (list (list end end text)))
           (lambda (e) (if (< tries 3) (retry (+ tries 1)) (raise e)))))))
(define (give) (buf))
(define (receive cap) (map-set! state 'held cap))
(define (edit-held) (buffer-edit (map-ref state 'held) (car (buffer-read (map-ref state 'held))) (list (list 0 0 "c:"))))
"#;

struct World {
    host: Host,
    buffer: ashilla::BufferId,
    a: Package,
    b: Package,
}

fn world() -> World {
    let host = Host::new(std::env::temp_dir());
    let buffer = host.new_buffer("hello world\n");
    let cap = host.buffer_cap(buffer);
    let a = Package::load_granted(
        "a",
        &[Effect::BufferEdit],
        vec![("buffer", cap)],
        EDITOR,
        &host,
        DEFAULT_LIMITS,
    )
    .unwrap();
    let b = Package::load_granted(
        "b",
        &[Effect::BufferEdit],
        vec![("buffer", cap)],
        EDITOR,
        &host,
        DEFAULT_LIMITS,
    )
    .unwrap();
    World { host, buffer, a, b }
}

#[test]
fn an_edit_records_its_author_and_the_version_it_read() {
    let mut w = world();
    let v =
        w.a.call("replace-start", &[Data::Int(5), Data::str("howdy")])
            .unwrap();
    assert_eq!(v, Data::Int(1));
    assert_eq!(w.host.buffer(w.buffer), (1, "howdy world\n".to_string()));
    let history = w.host.history(w.buffer);
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].author, "a");
    assert_eq!(history[0].base, 0);
    assert_eq!(history[0].version, 1);
}

#[test]
fn an_edit_against_an_old_version_is_refused() {
    let mut w = world();
    w.a.call("replace-start", &[Data::Int(5), Data::str("howdy")])
        .unwrap();
    // B read version 0 before A's edit landed.
    let err =
        w.b.call(
            "edit-at",
            &[
                Data::Int(0),
                Data::List(vec![Data::List(vec![
                    Data::Int(0),
                    Data::Int(0),
                    Data::str("!"),
                ])]),
            ],
        )
        .unwrap_err();
    assert!(err.to_string().contains("stale edit"), "{err}");
    assert_eq!(w.host.buffer(w.buffer).1, "howdy world\n");
    // Reading again and retrying is the package's job, and works.
    w.b.call("append-line", &[Data::str("more\n")]).unwrap();
    assert_eq!(
        w.host.buffer(w.buffer),
        (2, "howdy world\nmore\n".to_string())
    );
    assert_eq!(w.host.history(w.buffer)[1].author, "b");
}

#[test]
fn an_edit_is_all_or_nothing() {
    let mut w = world();
    let change = |s, e, t: &str| Data::List(vec![Data::Int(s), Data::Int(e), Data::str(t)]);
    for changes in [
        vec![change(0, 5, "a"), change(3, 8, "b")],
        vec![change(0, 1, "a"), change(5, 100, "b")],
        vec![change(6, 5, "a")],
    ] {
        let err =
            w.a.call("edit-at", &[Data::Int(0), Data::List(changes.clone())]);
        assert!(err.is_err(), "{changes:?}");
        assert_eq!(w.host.buffer(w.buffer), (0, "hello world\n".to_string()));
    }
    let v =
        w.a.call(
            "edit-at",
            &[
                Data::Int(0),
                Data::List(vec![change(6, 11, "there"), change(0, 5, "hi")]),
            ],
        )
        .unwrap();
    assert_eq!(v, Data::Int(1));
    assert_eq!(w.host.buffer(w.buffer).1, "hi there\n");
    assert_eq!(w.host.history(w.buffer).len(), 1);
}

#[test]
fn the_author_is_who_holds_the_capability() {
    // B passes its capability to C through the host. C's edits are
    // C's, and there's no argument by which C could claim otherwise.
    let mut w = world();
    let mut c = Package::load_granted(
        "c",
        &[Effect::BufferEdit],
        vec![],
        EDITOR,
        &w.host,
        DEFAULT_LIMITS,
    )
    .unwrap();
    let cap = w.b.call("give", &[]).unwrap();
    let given = delegate(&w.b, &cap, &mut c).unwrap();
    c.call("receive", &[given]).unwrap();
    c.call("edit-held", &[]).unwrap();
    let history = w.host.history(w.buffer);
    assert_eq!(history.last().unwrap().author, "c");
    assert_eq!(w.host.buffer(w.buffer).1, "c:hello world\n");
}

#[test]
fn without_the_capability_there_is_no_edit() {
    let w = world();
    let mut d = Package::load("d", &[], EDITOR, &w.host).unwrap();
    assert!(
        d.call("replace-start", &[Data::Int(1), Data::str("x")])
            .is_err()
    );
    // Nor can the host give it one it didn't declare.
    let err = d.grant("buffer", w.host.buffer_cap(w.buffer)).unwrap_err();
    assert!(matches!(err, Error::Host(_)));
    assert_eq!(w.host.buffer(w.buffer).0, 0);
}

#[test]
fn a_revoked_buffer_capability_stops_editing() {
    let mut w = world();
    w.host.revoke(w.a.held()[0]);
    assert!(
        w.a.call("replace-start", &[Data::Int(1), Data::str("x")])
            .is_err()
    );
    assert!(
        w.b.call("replace-start", &[Data::Int(1), Data::str("x")])
            .is_ok()
    );
}

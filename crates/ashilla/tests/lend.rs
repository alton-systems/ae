// SPDX-License-Identifier: MPL-2.0

//! An editor lends the host its own backend for a call
//! (`Host::lend`): the host still checks every capability and logs
//! every use, and the backend approves and performs each one.

use std::collections::HashMap;
use std::path::Path;

use ashilla::{
    BufferId, DEFAULT_LIMITS, Data, Effect, Effects, Event, Host, LOG_LIMIT, LineAnswer, LineQuery,
    Package, Selections, Use, answer_lines, check_changes, check_range, check_selections,
    check_selections_after,
};

#[derive(Default)]
struct Editor {
    buffers: HashMap<BufferId, (u64, String)>,
    asked: Vec<String>,
    refuse_edits: bool,
    edits: Vec<(String, BufferId, u64)>,
    selections: HashMap<BufferId, Selections>,
    opened: Vec<(String, String, String)>,
}

impl Effects for Editor {
    fn approve(&mut self, request: &Use) -> Result<(), String> {
        self.asked.push(format!(
            "{} {} {}",
            request.by,
            request.op,
            request.effect.name()
        ));
        if self.refuse_edits && request.op == "buffer-edit" {
            return Err("not approved".into());
        }
        Ok(())
    }

    fn read_file(&mut self, path: &Path, _max: usize) -> Result<String, String> {
        Ok(format!(
            "file {}",
            path.file_name().unwrap().to_string_lossy()
        ))
    }

    fn buffer_read(
        &mut self,
        buffer: BufferId,
        range: Option<(usize, usize)>,
        _max: usize,
    ) -> Result<(u64, String), String> {
        let (version, text) = self.buffers.get(&buffer).ok_or("gone")?;
        let (start, end) = range.unwrap_or((0, text.len()));
        check_range(text.as_str(), start, end)?;
        Ok((*version, text[start..end].to_string()))
    }

    fn buffer_lines(
        &mut self,
        buffer: BufferId,
        query: LineQuery,
    ) -> Result<(u64, LineAnswer), String> {
        let (version, text) = self.buffers.get(&buffer).ok_or("gone")?;
        Ok((*version, answer_lines(text, query)?))
    }

    fn buffer_selections(&mut self, buffer: BufferId) -> Result<(u64, Selections), String> {
        let (version, _) = self.buffers.get(&buffer).ok_or("gone")?;
        let selections = self.selections.get(&buffer).cloned();
        Ok((*version, selections.unwrap_or(vec![(0, 0)])))
    }

    fn buffer_edit(
        &mut self,
        by: &str,
        buffer: BufferId,
        base: u64,
        changes: &[(usize, usize, String)],
        selections: Option<&[(usize, usize)]>,
    ) -> Result<u64, String> {
        let (version, text) = self.buffers.get_mut(&buffer).ok_or("gone")?;
        if base != *version {
            return Err("stale edit".into());
        }
        let mut changes = changes.to_vec();
        check_changes(text.as_str(), &mut changes)?;
        if let Some(selections) = selections {
            check_selections_after(text.as_str(), &changes, selections)?;
        }
        let mut new_text = text.clone();
        for (start, end, insert) in changes.iter().rev() {
            new_text.replace_range(*start..*end, insert);
        }
        if let Some(selections) = selections {
            self.selections.insert(buffer, selections.to_vec());
        }
        *text = new_text;
        *version += 1;
        self.edits.push((by.to_string(), buffer, *version));
        Ok(*version)
    }

    fn buffer_open(&mut self, by: &str, name: &str, text: &str) -> Result<(), String> {
        if name == "taken" {
            return Err("taken isn't yours".into());
        }
        self.opened
            .push((by.to_string(), name.to_string(), text.to_string()));
        Ok(())
    }
}

const EDITOR: &str = r#"
(define (buf) (map-ref caps 'buffer))
(define (shout)
  (let* ((s (buffer-read (buf))) (text (car (cdr s))))
    (buffer-edit (buf) (car s) (list (list 0 1 "H")))))
(define (boom) (car 1))
;; Selects what follows the primary cursor, to the end.
(define (select-rest)
  (let* ((s (buffer-read (buf)))
         (head (car (cdr (car (car (cdr (buffer-selections (buf)))))))))
    (buffer-edit (buf) (car s) (list (list 0 0 ">"))
                 (list (list (+ head 1) (+ (string-length (car (cdr s))) 1))))))
(define (lines-of at line)
  (list (buffer-line-count (buf)) (buffer-line-of (buf) at) (buffer-line (buf) line)))
(define (read-part start end) (buffer-read (buf) start end))
(define (select-badly)
  (let ((s (buffer-read (buf))))
    (buffer-edit (buf) (car s) '() '((0 99)))))
"#;

fn setup() -> (Host, Package, BufferId) {
    let host = Host::new(std::env::temp_dir());
    let id = BufferId::from_raw(42);
    let cap = host.buffer_cap(id);
    let p = Package::load_granted(
        "pkg",
        &[Effect::BufferEdit],
        vec![("buffer", cap)],
        EDITOR,
        &host,
        DEFAULT_LIMITS,
    )
    .unwrap();
    (host, p, id)
}

fn editor(id: BufferId) -> Editor {
    let mut e = Editor::default();
    e.buffers.insert(id, (7, "hello".to_string()));
    e
}

#[test]
fn a_lent_backend_performs_uses_and_is_asked_first() {
    let (host, mut p, id) = setup();
    let (result, e) = host.lend(editor(id), || p.call("shout", &[]));
    assert_eq!(result.unwrap().unwrap(), Data::Int(8));
    assert_eq!(e.buffers[&id], (8, "Hello".to_string()));
    assert_eq!(e.edits, vec![("pkg".to_string(), id, 8)]);
    assert_eq!(
        e.asked,
        vec!["pkg buffer-read buffer.edit", "pkg buffer-edit buffer.edit"]
    );
    let used: Vec<_> = host
        .log()
        .into_iter()
        .filter_map(|ev| match ev {
            Event::Used { op, allowed, .. } => Some((op, allowed)),
            _ => None,
        })
        .collect();
    assert_eq!(used, vec![("buffer-read", true), ("buffer-edit", true)]);
}

#[test]
fn a_refused_approval_is_an_error_the_host_logs() {
    let (host, mut p, id) = setup();
    let mut e = editor(id);
    e.refuse_edits = true;
    let (result, e) = host.lend(e, || p.call("shout", &[]));
    let err = result.unwrap().unwrap_err();
    assert!(err.to_string().contains("not approved"), "{err}");
    assert_eq!(e.buffers[&id], (7, "hello".to_string()));
    assert!(host.log().iter().any(|ev| matches!(
        ev,
        Event::Used {
            op: "buffer-edit",
            allowed: false,
            ..
        }
    )));
}

#[test]
fn a_revoked_capability_never_reaches_the_backend() {
    let (host, mut p, id) = setup();
    host.revoke(p.held()[0]);
    let (result, e) = host.lend(editor(id), || p.call("shout", &[]));
    assert!(result.unwrap().is_err());
    assert!(e.asked.is_empty());
}

#[test]
fn the_backend_comes_back_after_a_panic() {
    let (host, mut p, id) = setup();
    let (result, e) = host.lend(editor(id), || -> Result<Data, ashilla::Error> {
        let _ = p.call("boom", &[]);
        panic!("a bug");
    });
    assert!(result.is_err());
    assert_eq!(e.buffers[&id].1, "hello");
    // And the host is usable again, without a backend.
    assert!(p.call("shout", &[]).is_err());
}

#[test]
fn data_is_shown_in_its_written_form() {
    let mut p = Package::load("show", &[], "", &Host::new(std::env::temp_dir())).unwrap();
    for src in ["'(1 \"a\\n\\\"b\" sym #t #f ())", "#(1 2)", "-5"] {
        let shown = p.run(src).unwrap().to_string();
        let repr = p.run(&format!("(repr {src})")).unwrap();
        assert_eq!(Data::Str(shown), repr, "{src}");
    }
}

#[test]
fn selections_are_a_read_on_the_buffer_capability_and_an_edit_may_place_them() {
    let (host, mut p, id) = setup();
    let mut e = editor(id);
    e.selections.insert(id, vec![(2, 2), (4, 0)]);
    let (result, e) = host.lend(e, || p.call("select-rest", &[]));
    assert_eq!(result.unwrap().unwrap(), Data::Int(8));
    assert_eq!(e.buffers[&id].1, ">hello");
    assert_eq!(e.selections[&id], vec![(3, 6)]);
    assert_eq!(
        e.asked,
        vec![
            "pkg buffer-read buffer.edit",
            "pkg buffer-selections buffer.edit",
            "pkg buffer-edit buffer.edit"
        ]
    );

    let (result, e) = host.lend(editor(id), || p.call("select-badly", &[]));
    let err = result.unwrap().unwrap_err().to_string();
    assert!(err.contains("out of range"), "{err}");
    assert_eq!(e.buffers[&id], (7, "hello".to_string()), "all or nothing");
}

#[test]
fn a_host_owned_buffer_keeps_its_selections() {
    let host = Host::new(std::env::temp_dir());
    let id = host.new_buffer("hello");
    host.set_selections(id, vec![(1, 3)]).unwrap();
    assert!(host.set_selections(id, vec![]).is_err());
    let mut p = Package::load_granted(
        "pkg",
        &[Effect::BufferEdit],
        vec![("buffer", host.buffer_cap(id))],
        EDITOR,
        &host,
        DEFAULT_LIMITS,
    )
    .unwrap();
    p.call("select-rest", &[]).unwrap();
    assert_eq!(host.buffer(id).1, ">hello");
    assert_eq!(host.selections(id), vec![(4, 6)]);
    assert!(p.call("select-badly", &[]).is_err());
    assert_eq!(host.selections(id), vec![(4, 6)]);
}

#[test]
fn lines_are_answered_as_reads_on_the_buffer_capability() {
    let (host, mut p, id) = setup();
    let mut e = editor(id);
    e.buffers.insert(id, (3, "ab\r\ncé\n".to_string()));
    let (result, e) = host.lend(e, || p.call("lines-of", &[Data::Int(5), Data::Int(1)]));
    let list = |items: &[i64]| Data::List(items.iter().map(|n| Data::Int(*n)).collect());
    assert_eq!(
        result.unwrap().unwrap(),
        Data::List(vec![list(&[3, 3]), list(&[3, 1]), list(&[3, 4, 7, 8])])
    );
    assert_eq!(
        e.asked,
        [
            "pkg buffer-line-count buffer.edit",
            "pkg buffer-line-of buffer.edit",
            "pkg buffer-line buffer.edit"
        ]
    );
    let (result, _) = host.lend(e, || p.call("read-part", &[Data::Int(4), Data::Int(7)]));
    assert_eq!(
        result.unwrap().unwrap(),
        Data::List(vec![Data::Int(3), Data::Str("cé".into())])
    );
    let mut e = editor(id);
    e.buffers.insert(id, (3, "ab\r\ncé\n".to_string()));
    let (cut, e) = host.lend(e, || p.call("read-part", &[Data::Int(4), Data::Int(6)]));
    assert!(
        cut.unwrap()
            .unwrap_err()
            .to_string()
            .contains("cuts a character")
    );
    let (past, e) = host.lend(e, || p.call("lines-of", &[Data::Int(99), Data::Int(0)]));
    assert!(
        past.unwrap()
            .unwrap_err()
            .to_string()
            .contains("out of range")
    );
    let (past, _) = host.lend(e, || p.call("lines-of", &[Data::Int(0), Data::Int(3)]));
    assert!(
        past.unwrap()
            .unwrap_err()
            .to_string()
            .contains("line 3 is out of range")
    );
}

#[test]
fn a_host_owned_buffer_answers_lines_too() {
    let host = Host::new(std::env::temp_dir());
    let id = host.new_buffer("one\ntwo");
    let mut p = Package::load_granted(
        "pkg",
        &[Effect::BufferEdit],
        vec![("buffer", host.buffer_cap(id))],
        EDITOR,
        &host,
        DEFAULT_LIMITS,
    )
    .unwrap();
    let list = |items: &[i64]| Data::List(items.iter().map(|n| Data::Int(*n)).collect());
    assert_eq!(
        p.call("lines-of", &[Data::Int(4), Data::Int(1)]).unwrap(),
        Data::List(vec![list(&[0, 2]), list(&[0, 1]), list(&[0, 4, 7, 7])])
    );
    assert_eq!(
        p.call("read-part", &[Data::Int(1), Data::Int(5)]).unwrap(),
        Data::List(vec![Data::Int(0), Data::Str("ne\nt".into())])
    );
}

#[test]
fn lines_end_at_a_line_feed_with_the_carriage_return_before_it() {
    let bounds = |text: &str, line| match answer_lines(text, LineQuery::Bounds(line)) {
        Ok(LineAnswer::Bounds {
            start,
            content_end,
            end,
        }) => (start, content_end, end),
        other => panic!("{other:?}"),
    };
    assert_eq!(answer_lines("", LineQuery::Count), Ok(LineAnswer::Count(1)));
    assert_eq!(bounds("", 0), (0, 0, 0));
    assert_eq!(
        answer_lines("a\n", LineQuery::Count),
        Ok(LineAnswer::Count(2))
    );
    assert_eq!(
        bounds("a\n", 1),
        (2, 2, 2),
        "the empty line after a final break"
    );
    assert_eq!(
        answer_lines("a\rb", LineQuery::Count),
        Ok(LineAnswer::Count(1)),
        "a lone CR"
    );
    assert_eq!(bounds("a\r\nb", 0), (0, 1, 3));
    assert_eq!(bounds("\n\n", 1), (1, 1, 2));
    assert_eq!(
        answer_lines("a\nb", LineQuery::Of(1)),
        Ok(LineAnswer::Line(0))
    );
    assert_eq!(
        answer_lines("a\nb", LineQuery::Of(2)),
        Ok(LineAnswer::Line(1))
    );
    assert_eq!(
        answer_lines("a\nb", LineQuery::Of(3)),
        Ok(LineAnswer::Line(1))
    );
    assert!(answer_lines("a\nb", LineQuery::Of(4)).is_err());
    assert!(answer_lines("a\nb", LineQuery::Bounds(2)).is_err());
}

#[test]
fn selections_are_checked_against_the_new_text_without_making_it() {
    let texts = ["", "héllo", "a\r\nçb", "日本語"];
    let inserts = ["", "x", "é", "日本"];
    for text in texts {
        for insert in inserts {
            for start in (0..=text.len()).filter(|i| text.is_char_boundary(*i)) {
                for end in (start..=text.len()).filter(|i| text.is_char_boundary(*i)) {
                    let mut changes = vec![(start, end, insert.to_string())];
                    check_changes(text, &mut changes).unwrap();
                    let mut new_text = text.to_string();
                    new_text.replace_range(start..end, insert);
                    for at in 0..new_text.len() + 2 {
                        let selections = [(0, at)];
                        assert_eq!(
                            check_selections_after(text, &changes, &selections).is_ok(),
                            check_selections(&new_text, &selections).is_ok(),
                            "{text:?} {start}..{end} {insert:?} at {at}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn the_host_keeps_the_newest_events_and_no_more() {
    let host = Host::new(std::env::temp_dir());
    let id = host.new_buffer("one\ntwo");
    let mut p = Package::load_granted(
        "pkg",
        &[Effect::BufferEdit],
        vec![("buffer", host.buffer_cap(id))],
        EDITOR,
        &host,
        DEFAULT_LIMITS,
    )
    .unwrap();
    for _ in 0..LOG_LIMIT / 3 + 10 {
        p.call("lines-of", &[Data::Int(0), Data::Int(0)]).unwrap();
    }
    p.call("read-part", &[Data::Int(0), Data::Int(3)]).unwrap();
    let log = host.log();
    assert_eq!(log.len(), LOG_LIMIT);
    assert!(
        matches!(
            log.last(),
            Some(Event::Used {
                op: "buffer-read",
                ..
            })
        ),
        "the newest is kept"
    );
    assert!(
        matches!(log.first(), Some(Event::Used { .. })),
        "the oldest are gone, whatever they were"
    );
}

const OPENER: &str = r#"
(define (show name text) (buffer-open (map-ref caps 'buffers) name text))
(define (read-it) (buffer-read (map-ref caps 'buffers)))
(define (narrow-it) (narrow (map-ref caps 'buffers) "sub"))
"#;

fn opener(host: &Host, name: &str) -> Package {
    Package::load_granted(
        name,
        &[Effect::BufferOpen],
        vec![("buffers", host.open_cap())],
        OPENER,
        host,
        DEFAULT_LIMITS,
    )
    .unwrap()
}

fn shown(name: &str, text: &str) -> [Data; 2] {
    [Data::Str(name.into()), Data::Str(text.into())]
}

#[test]
fn a_package_opens_a_buffer_through_the_backend_which_may_refuse() {
    let host = Host::new(std::env::temp_dir());
    let mut p = opener(&host, "pkg");
    let (result, e) = host.lend(Editor::default(), || p.call("show", &shown("out", "é\n")));
    assert_eq!(result.unwrap().unwrap(), Data::Unspecified);
    assert_eq!(e.opened, [("pkg".into(), "out".into(), "é\n".into())]);
    assert_eq!(e.asked, ["pkg buffer-open buffer.open"]);

    let (result, e) = host.lend(Editor::default(), || p.call("show", &shown("taken", "")));
    let err = result.unwrap().unwrap_err().to_string();
    assert!(err.contains("taken isn't yours"), "{err}");
    assert!(e.opened.is_empty());
    assert!(host.log().iter().any(|ev| matches!(
        ev,
        Event::Used { op: "buffer-open", detail, allowed: false, .. } if detail == "taken"
    )));
}

#[test]
fn opening_takes_its_own_effect_and_gives_nothing_else() {
    let host = Host::new(std::env::temp_dir());
    // A package that didn't declare it can't be given it.
    let denied = Package::load_granted(
        "undeclared",
        &[Effect::BufferEdit, Effect::FsRead],
        vec![("buffers", host.open_cap())],
        OPENER,
        &host,
        DEFAULT_LIMITS,
    );
    let err = denied.err().unwrap().to_string();
    assert!(err.contains("didn't declare buffer.open"), "{err}");

    // The capability to edit a buffer doesn't open one, nor does one to
    // read files; and the one to open reads and narrows nothing.
    let id = host.new_buffer("hello");
    for (effect, cap) in [
        (Effect::BufferEdit, host.buffer_cap(id)),
        (Effect::FsRead, host.fs_cap()),
    ] {
        let mut p = Package::load_granted(
            effect.name(),
            &[effect],
            vec![("buffers", cap)],
            OPENER,
            &host,
            DEFAULT_LIMITS,
        )
        .unwrap();
        let err = p.call("show", &shown("out", "")).unwrap_err().to_string();
        assert!(err.contains("doesn't allow that"), "{err}");
    }
    let mut p = opener(&host, "pkg");
    for call in ["read-it", "narrow-it"] {
        let err = p.call(call, &[]).unwrap_err().to_string();
        assert!(err.contains("doesn't allow that"), "{call}: {err}");
    }

    // Revoked, it never reaches the backend.
    host.revoke(p.held()[0]);
    let (result, e) = host.lend(Editor::default(), || p.call("show", &shown("out", "")));
    assert!(result.unwrap().is_err());
    assert!(e.asked.is_empty());
}

#[test]
fn a_host_owned_buffer_opened_by_one_package_is_no_other_ones() {
    let host = Host::new(std::env::temp_dir());
    let (mut one, mut two) = (opener(&host, "one"), opener(&host, "two"));
    one.call("show", &shown("out", "a")).unwrap();
    one.call("show", &shown("out", "b")).unwrap();
    assert_eq!(host.opened("out"), Some(("one".into(), "b".into())));
    let err = two.call("show", &shown("out", "c")).unwrap_err();
    assert!(err.to_string().contains("another package's"), "{err}");
    assert_eq!(host.opened("out"), Some(("one".into(), "b".into())));
}

//! An editor lends the host its own backend for a call
//! (`Host::lend`): the host still checks every capability and logs
//! every use, and the backend approves and performs each one.

use std::collections::HashMap;
use std::path::Path;

use ashilla::{
    BufferId, DEFAULT_LIMITS, Data, Effect, Effects, Event, Host, Package, Selections, Use,
    check_changes, check_selections,
};

#[derive(Default)]
struct Editor {
    buffers: HashMap<BufferId, (u64, String)>,
    asked: Vec<String>,
    refuse_edits: bool,
    edits: Vec<(String, BufferId, u64)>,
    selections: HashMap<BufferId, Selections>,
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

    fn buffer_read(&mut self, buffer: BufferId, _max: usize) -> Result<(u64, String), String> {
        self.buffers.get(&buffer).cloned().ok_or("gone".into())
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
        check_changes(text, &mut changes)?;
        let mut new_text = text.clone();
        for (start, end, insert) in changes.iter().rev() {
            new_text.replace_range(*start..*end, insert);
        }
        if let Some(selections) = selections {
            check_selections(&new_text, selections)?;
            self.selections.insert(buffer, selections.to_vec());
        }
        *text = new_text;
        *version += 1;
        self.edits.push((by.to_string(), buffer, *version));
        Ok(*version)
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

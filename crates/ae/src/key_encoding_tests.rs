//! How keys arrive from the terminal, end to end: escape bytes →
//! crossterm's parser → `app::translate_key` → the key machine, on
//! qwerty and qwerty-abnt.
//!
//! crossterm's parser is crate-private, so the bytes go through it the
//! only way they can: a child process (this same test binary, running
//! `crossterm_child`) reads them from a pseudo-terminal with crossterm's
//! own `event::read`, and prints each event back. The parent writes the
//! bytes a terminal would send and checks what comes out.
//!
//! Three encodings are covered:
//! - Kitty with `DISAMBIGUATE_ESCAPE_CODES | REPORT_ALTERNATE_KEYS`
//!   (what ae asks for since the `@` prefix, main.rs): an Alt combo is
//!   `CSI code:shifted:base ; modifiers u`; Shift-only keys are text.
//! - Kitty with `DISAMBIGUATE_ESCAPE_CODES` only (what ae asked for
//!   before): `CSI code ; modifiers u`, no shifted character.
//! - Legacy (no Kitty protocol, e.g. inside tmux): Alt is `ESC` + char.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::FromRawFd;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ae_keys::{Key, Layout, Machine};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};

use crate::app::translate_key;

const CHILD_ENV: &str = "AE_KEY_ENCODING_CHILD";
/// Its name before the rename; still works for now.
const OLD_CHILD_ENV: &str = "NAS_KEY_ENCODING_CHILD";

/// One way a key reaches ae: the bytes the terminal sends, the event
/// crossterm makes of them, the layout typing it, and the canonical
/// (qwerty) key it must resolve as.
struct Case {
    label: &'static str,
    bytes: &'static [u8],
    code: KeyCode,
    modifiers: KeyModifiers,
    layout: Layout,
    /// Keys pressed first, canonical — the prefix a key lives in.
    before: &'static [char],
    canonical: Key,
}

const NONE: KeyModifiers = KeyModifiers::NONE;
const SHIFT: KeyModifiers = KeyModifiers::SHIFT;
const ALT: KeyModifiers = KeyModifiers::ALT;
const ALT_SHIFT: KeyModifiers = KeyModifiers::ALT.union(KeyModifiers::SHIFT);

fn cases() -> Vec<Case> {
    use Layout::{Qwerty, QwertyAbnt};
    let case = |label, bytes, code, modifiers, layout, canonical| Case {
        label,
        bytes,
        code,
        modifiers,
        layout,
        before: &[],
        canonical,
    };
    let after = |before, label, bytes, code, modifiers, layout, canonical| Case {
        label,
        bytes,
        code,
        modifiers,
        layout,
        before,
        canonical,
    };
    let c = KeyCode::Char;
    let mut cases = vec![
        // Kitty, alternate keys: the shifted character replaces the base.
        case(
            "kitty Alt+Shift+2",
            b"\x1b[50:64;4u",
            c('@'),
            ALT,
            Qwerty,
            Key::alt_char('@'),
        ),
        case(
            "kitty Alt+Shift+2",
            b"\x1b[50:64;4u",
            c('@'),
            ALT,
            QwertyAbnt,
            Key::alt_char('@'),
        ),
        case(
            "kitty Alt+Shift+3",
            b"\x1b[51:35;4u",
            c('#'),
            ALT,
            Qwerty,
            Key::alt_char('#'),
        ),
        case(
            "kitty Alt+Shift+3",
            b"\x1b[51:35;4u",
            c('#'),
            ALT,
            QwertyAbnt,
            Key::alt_char('#'),
        ),
        case(
            "kitty Alt+Shift+=",
            b"\x1b[61:43;4u",
            c('+'),
            ALT,
            Qwerty,
            Key::alt_char('+'),
        ),
        case(
            "kitty Alt+Shift+=",
            b"\x1b[61:43;4u",
            c('+'),
            ALT,
            QwertyAbnt,
            Key::alt_char('+'),
        ),
        case(
            "kitty Alt+/",
            b"\x1b[47;3u",
            c('/'),
            ALT,
            Qwerty,
            Key::alt_char('/'),
        ),
        // ABNT2's dedicated "/" key has no US position: no base field.
        case(
            "kitty Alt+/",
            b"\x1b[47;3u",
            c('/'),
            ALT,
            QwertyAbnt,
            Key::alt_char('/'),
        ),
        case(
            "kitty Alt+b",
            b"\x1b[98;3u",
            c('b'),
            ALT,
            Qwerty,
            Key::alt_char('b'),
        ),
        // ABNT2's ç sits where qwerty has ";": the base-layout field (59)
        // says so, crossterm drops it, the layout table translates.
        case(
            "kitty Alt+ç",
            b"\x1b[231::59;3u",
            c('ç'),
            ALT,
            QwertyAbnt,
            Key::alt_char(';'),
        ),
        case(
            "kitty Alt+-",
            b"\x1b[45;3u",
            c('-'),
            ALT,
            QwertyAbnt,
            Key::alt_char('-'),
        ),
        // Legacy: ESC + the character itself.
        case(
            "legacy Alt+@",
            b"\x1b@",
            c('@'),
            ALT,
            Qwerty,
            Key::alt_char('@'),
        ),
        case(
            "legacy Alt+@",
            b"\x1b@",
            c('@'),
            ALT,
            QwertyAbnt,
            Key::alt_char('@'),
        ),
        case(
            "legacy Alt+#",
            b"\x1b#",
            c('#'),
            ALT,
            Qwerty,
            Key::alt_char('#'),
        ),
        case(
            "legacy Alt++",
            b"\x1b+",
            c('+'),
            ALT,
            QwertyAbnt,
            Key::alt_char('+'),
        ),
        case(
            "legacy Alt+/",
            b"\x1b/",
            c('/'),
            ALT,
            Qwerty,
            Key::alt_char('/'),
        ),
        case(
            "legacy Alt+ç",
            b"\x1b\xc3\xa7",
            c('ç'),
            ALT,
            QwertyAbnt,
            Key::alt_char(';'),
        ),
        // Text keys, the same under every encoding.
        case("Shift+;", b":", c(':'), NONE, Qwerty, Key::char(':')),
        case(
            "Shift+ç",
            b"\xc3\x87",
            c('Ç'),
            SHIFT,
            QwertyAbnt,
            Key::char(':'),
        ),
        case("ç", b"\xc3\xa7", c('ç'), NONE, QwertyAbnt, Key::char(';')),
        case(
            "ABNT2 ; key",
            b";",
            c(';'),
            NONE,
            QwertyAbnt,
            Key::char('/'),
        ),
        case(
            "ABNT2 Shift+;",
            b":",
            c(':'),
            NONE,
            QwertyAbnt,
            Key::char('?'),
        ),
        case(
            "ABNT2 / key",
            b"/",
            c('/'),
            NONE,
            QwertyAbnt,
            Key::char('/'),
        ),
        after(
            &['*'],
            "* @",
            b"@",
            c('@'),
            NONE,
            QwertyAbnt,
            Key::char('@'),
        ),
        after(
            &['#', 'q'],
            "# q !",
            b"!",
            c('!'),
            NONE,
            QwertyAbnt,
            Key::char('!'),
        ),
        after(
            &['|'],
            "| Tab",
            b"\t",
            KeyCode::Tab,
            NONE,
            QwertyAbnt,
            Key::new(ae_keys::KeyCode::Tab),
        ),
        after(
            &['|'],
            "| !",
            b"!",
            c('!'),
            NONE,
            QwertyAbnt,
            Key::char('!'),
        ),
    ];
    // The bytes kitty 0.51's own encoder gives for the flags ae asks for
    // (5), except where the label says legacy.
    let named = Key::new;
    for layout in [Qwerty, QwertyAbnt] {
        use ae_keys::KeyCode as K;
        cases.extend([
            after(
                &['-'],
                "kitty - Shift+Enter",
                b"\x1b[13;2u",
                KeyCode::Enter,
                SHIFT,
                layout,
                named(K::ShiftEnter),
            ),
            after(
                &['-'],
                "legacy - Shift+Enter, a plain Enter",
                b"\r",
                KeyCode::Enter,
                NONE,
                layout,
                named(K::Enter),
            ),
            case(
                "kitty Shift+Tab",
                b"\x1b[9;2u",
                KeyCode::BackTab,
                SHIFT,
                layout,
                named(K::BackTab),
            ),
            case(
                "legacy Shift+Tab",
                b"\x1b[Z",
                KeyCode::BackTab,
                SHIFT,
                layout,
                named(K::BackTab),
            ),
            case("Tab", b"\t", KeyCode::Tab, NONE, layout, named(K::Tab)),
            case(
                "Page Down",
                b"\x1b[6~",
                KeyCode::PageDown,
                NONE,
                layout,
                named(K::PageDown),
            ),
            case(
                "Page Up",
                b"\x1b[5~",
                KeyCode::PageUp,
                NONE,
                layout,
                named(K::PageUp),
            ),
            case(
                "kitty F1",
                b"\x1b[P",
                KeyCode::F(1),
                NONE,
                layout,
                named(K::Function(1)),
            ),
            case(
                "legacy F1",
                b"\x1bOP",
                KeyCode::F(1),
                NONE,
                layout,
                named(K::Function(1)),
            ),
            case(
                "kitty Alt+Shift+8",
                b"\x1b[56:42;4u",
                c('*'),
                ALT,
                layout,
                Key::alt_char('*'),
            ),
            case(
                "legacy Alt+*",
                b"\x1b*",
                c('*'),
                ALT,
                layout,
                Key::alt_char('*'),
            ),
            after(&['*'], "* *", b"*", c('*'), NONE, layout, Key::char('*')),
            after(&['*'], "* #", b"#", c('#'), NONE, layout, Key::char('#')),
            after(&['#'], "# 1", b"1", c('1'), NONE, layout, Key::char('1')),
            after(&['#'], "# 9", b"9", c('9'), NONE, layout, Key::char('9')),
            after(&['?'], "? ?", b"?", c('?'), NONE, layout, Key::char('?')),
            after(
                &['?'],
                "? Space",
                b" ",
                c(' '),
                NONE,
                layout,
                Key::char(' '),
            ),
            after(&['!'], "! U", b"U", c('U'), SHIFT, layout, Key::char('U')),
            after(&['-'], "- k", b"k", c('k'), NONE, layout, Key::char('k')),
            after(&['p'], "p k", b"k", c('k'), NONE, layout, Key::char('k')),
            after(&['P'], "P l", b"l", c('l'), NONE, layout, Key::char('l')),
        ]);
        for (bytes, ch) in [
            (b"|" as &[u8], '|'),
            (b"!", '!'),
            (b"-", '-'),
            (b">", '>'),
            (b"@", '@'),
            (b"/", '/'),
            (b"*", '*'),
            (b"#", '#'),
            (b"?", '?'),
        ] {
            cases.push(case("symbol", bytes, c(ch), NONE, layout, Key::char(ch)));
        }
        for (bytes, ch) in [
            (b"J" as &[u8], 'J'),
            (b"K", 'K'),
            (b"L", 'L'),
            (b"W", 'W'),
            (b"S", 'S'),
            (b"U", 'U'),
            (b"P", 'P'),
        ] {
            cases.push(case("capital", bytes, c(ch), SHIFT, layout, Key::char(ch)));
        }
    }
    cases
}

/// What the machine does with `key` after `before`: its actions, its
/// state and its pending hint — everything a binding can change.
fn resolve(layout: Layout, before: &[char], key: Key) -> String {
    let mut machine = Machine::new(&crate::load_key_system(), layout);
    for &prefix in before {
        machine.handle_key(Key::char(prefix), false);
    }
    let actions = machine.handle_key(key, false);
    let catalog = ae_translations::Catalog::load("en", None).0;
    let hint = machine
        .pending_hint(&catalog)
        .map(|hint| format!("{} {}", hint.keys, hint.label));
    format!("{actions:?} {:?} {hint:?}", machine.state())
}

/// Every case resolves exactly as its canonical key does on qwerty,
/// and that canonical key is bound to something.
#[test]
fn every_encoding_resolves_like_its_canonical_key() {
    let idle = resolve(Layout::Qwerty, &[], Key::char('\u{1}'));
    for case in cases() {
        let event = KeyEvent::new(case.code, case.modifiers);
        let key = translate_key(event).unwrap_or_else(|| panic!("{}", case.label));
        let got = resolve(case.layout, case.before, key);
        let want = resolve(Layout::Qwerty, case.before, case.canonical);
        assert_eq!(got, want, "{} on {:?}: {key}", case.label, case.layout);
        if case.before.is_empty() {
            assert_ne!(
                want, idle,
                "{}: {} is bound to nothing",
                case.label, case.canonical
            );
        }
    }
}

/// And in Insert, whatever the encoding and the layout, a key without
/// Alt types the character that came.
#[test]
fn every_encoding_types_its_own_character_in_insert() {
    for case in cases() {
        let KeyCode::Char(c) = case.code else {
            continue;
        };
        if case.modifiers.contains(ALT) {
            continue;
        }
        let key = translate_key(KeyEvent::new(case.code, case.modifiers)).unwrap();
        let mut machine = Machine::new(&crate::load_key_system(), case.layout);
        machine.handle_key(Key::enter(), false);
        assert_eq!(
            machine.handle_key(key, false),
            [ae_keys::Action::InsertChar(c)],
            "{} on {:?}",
            case.label,
            case.layout
        );
    }
}

/// `U` lives in the replace prompt's confirm step, not the machine's
/// states: the same check, through `replace_action`.
#[test]
fn capital_u_resolves_in_the_replace_step_on_both_layouts() {
    let key = translate_key(KeyEvent::new(KeyCode::Char('U'), SHIFT)).unwrap();
    let want = Machine::new(&crate::load_key_system(), Layout::Qwerty)
        .replace_action(Key::char('U'), true);
    assert!(want.is_some());
    for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
        assert_eq!(
            Machine::new(&crate::load_key_system(), layout).replace_action(key, true),
            want
        );
    }
}

/// Why ae asks for alternate keys: without them, Alt+Shift+2 reaches
/// ae as Alt+2, and the uppercase fallback can't recover the "@".
#[test]
fn without_alternate_keys_alt_shift_2_would_read_as_alt_2() {
    let old = KeyEvent::new(KeyCode::Char('2'), ALT_SHIFT);
    assert_eq!(translate_key(old), Some(Key::alt_char('2')));
    // A letter does survive: the fallback makes it a capital, for a
    // key a keymap.toml binds (no default Alt key is one).
    let letter = KeyEvent::new(KeyCode::Char('q'), ALT_SHIFT);
    assert_eq!(translate_key(letter), Some(Key::alt_char('Q')));
}

/// Ctrl+Enter is told apart from Enter only by the Kitty protocol,
/// which sends it as `CSI 13;5u`; a legacy terminal sends the same
/// carriage return for both.
#[test]
fn ctrl_enter_saves_where_the_terminal_reports_it() {
    let machine = Machine::new(&crate::load_key_system(), Layout::Qwerty);
    let key = translate_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL)).unwrap();
    assert_eq!(
        machine.system_action(key),
        machine.system_action(Key::char('s'))
    );
}

/// The child half: reads events from its stdin (a pseudo-terminal) with
/// crossterm, one line per event. Does nothing unless the parent set
/// `CHILD_ENV`.
#[test]
fn crossterm_child() {
    if std::env::var_os(CHILD_ENV).is_none() {
        if std::env::var_os(OLD_CHILD_ENV).is_none() {
            return;
        }
        eprintln!("{OLD_CHILD_ENV} is now {CHILD_ENV}; the old name still works for now");
    }
    ratatui::crossterm::terminal::enable_raw_mode().expect("raw mode on the pty");
    let mut out = std::io::stdout();
    writeln!(out, "READY").unwrap();
    out.flush().unwrap();
    while event::poll(Duration::from_secs(5)).unwrap_or(false) {
        let line = match event::read() {
            Ok(Event::Key(key)) => format!("KEY {:?} {:?}", key.code, key.modifiers),
            Ok(other) => format!("OTHER {other:?}"),
            Err(err) => format!("ERROR {err}"),
        };
        writeln!(out, "{line}").unwrap();
        out.flush().unwrap();
    }
    let _ = ratatui::crossterm::terminal::disable_raw_mode();
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The bytes of every case, through crossterm's real parser, make the
/// event the case expects.
#[test]
fn crossterm_parses_each_encoding_as_expected() {
    let (mut master, slave) = open_pty();
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "key_encoding_tests::crossterm_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_ENV, "1")
        .stdin(Stdio::from(slave))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the child test");
    let mut child = ChildGuard(child);
    let mut lines = BufReader::new(child.0.stdout.take().unwrap()).lines();
    let mut next_line = || {
        lines
            .next()
            .expect("the child stopped early")
            .expect("read the child's output")
    };
    // The test harness prints "test ... " with no newline before it.
    while !next_line().ends_with("READY") {}

    let ctrl_enter = Case {
        label: "kitty Ctrl+Enter",
        bytes: b"\x1b[13;5u",
        code: KeyCode::Enter,
        modifiers: KeyModifiers::CONTROL,
        layout: Layout::Qwerty,
        before: &[],
        canonical: Key::enter(),
    };
    for case in cases().into_iter().chain([ctrl_enter]) {
        master.write_all(case.bytes).unwrap();
        master.flush().unwrap();
        let want = format!("KEY {:?} {:?}", case.code, case.modifiers);
        assert_eq!(next_line(), want, "{} on {:?}", case.label, case.layout);
    }
}

/// A pseudo-terminal: the master to write to, the slave as a file.
fn open_pty() -> (File, File) {
    let mut master = 0;
    let mut slave = 0;
    let result = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    assert_eq!(result, 0, "openpty failed");
    // SAFETY: openpty just returned these two descriptors, owned by no
    // one else.
    unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) }
}

//! Reading keys without running them, for "explain these keys"
//! (`Binding::ExplainKeys`): the same tables as `Machine::handle_key`,
//! from the same state, but only to say where each key leads. A test in
//! `machine.rs` holds the two together.

use crate::key::{Key, KeyCode};
use crate::keymap::{Binding, KeyResolution, Keymap};
use crate::machine::{ModalState, Object, Pending, base_key, plain_motion_for};
use crate::radicals;

/// A key as it was pressed while explaining, in qwerty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AskedKey {
    pub(crate) key: Key,
    pub(crate) ctrl: bool,
}

/// One key of the composition, with what the radicals' table needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Step {
    pub(crate) asked: AskedKey,
    /// Where the key was read, as an entry's `in` names it. `None` when
    /// it leads nowhere there, or the place has no name.
    pub(crate) place: Option<String>,
    pub(crate) role: Option<Role>,
}

/// The grammar's two open ends: a key that waits for an object, and one
/// that waits for a direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Verb,
    Unit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Incomplete: what the machine would be waiting on.
    Waits(Pending),
    /// Complete: the command it runs, or a verb and its object.
    Runs(Vec<&'static str>),
    /// Complete, but plain typing, which has no command name.
    Types,
    /// Complete: a key held for a command that isn't there yet.
    Reserved(String),
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reading {
    pub(crate) steps: Vec<Step>,
    pub(crate) outcome: Outcome,
}

/// Reads `asked` from `state`, up to where it resolves.
pub(crate) fn read(keymap: &Keymap, state: ModalState, asked: &[AskedKey]) -> Reading {
    let mut steps = Vec::new();
    let mut pending: Option<Pending> = None;
    let mut outcome = Outcome::Nothing;
    for &key in asked {
        let mut key = key;
        outcome = next(keymap, state, pending.as_ref(), key);
        // Shift+Enter is a plain Enter unless the table says otherwise.
        if outcome == Outcome::Nothing && key.key.code == KeyCode::ShiftEnter {
            key.key.code = KeyCode::Enter;
            outcome = next(keymap, state, pending.as_ref(), key);
        }
        let place = match &pending {
            _ if outcome == Outcome::Nothing => None,
            _ if key.ctrl => Some(radicals::SYSTEM.to_string()),
            Some(Pending::Prefix(name)) => Some(name.clone()),
            Some(Pending::Verb(_) | Pending::VerbUnit(..)) => {
                Some(radicals::AFTER_VERB.to_string())
            }
            None if key.key.alt => Some(radicals::UNIVERSAL.to_string()),
            _ => None,
        };
        let role = match &outcome {
            Outcome::Waits(Pending::Verb(_)) => Some(Role::Verb),
            Outcome::Waits(Pending::Unit(_) | Pending::VerbUnit(..)) => Some(Role::Unit),
            _ => None,
        };
        steps.push(Step {
            asked: key,
            place,
            role,
        });
        let Outcome::Waits(waiting) = &outcome else {
            break;
        };
        pending = Some(waiting.clone());
    }
    Reading { steps, outcome }
}

fn next(keymap: &Keymap, state: ModalState, pending: Option<&Pending>, asked: AskedKey) -> Outcome {
    let key = asked.key;
    if asked.ctrl {
        // The system class doesn't complete anything pending.
        return match (pending, keymap.system_action(&key)) {
            (None, Some(action)) => Outcome::Runs(vec![action.command_name()]),
            _ => Outcome::Nothing,
        };
    }
    match pending {
        None => match binding(keymap, state, &key) {
            Resolved::Binding(binding) => leads_to(&binding),
            Resolved::Blocked => Outcome::Nothing,
            Resolved::Unbound => match base_key(key) {
                Some(action) => named(action.command_name()),
                None => Outcome::Nothing,
            },
        },
        Some(Pending::Prefix(name)) => keymap
            .prefixes
            .get(name)
            .and_then(|bindings| bindings.get(&key))
            // As `Machine::resolve_pending` refuses it.
            .filter(|binding| state != ModalState::Review || !keymap.blocked_in_review(binding))
            .map_or(Outcome::Nothing, leads_to),
        Some(Pending::Verb(verb)) => {
            if let Some(object) = keymap.plain_object(&key) {
                return Outcome::Runs(vec![verb.command_name(), object.command_name()]);
            }
            match keymap.visual.get(&key) {
                Some(Binding::Verb(same)) if same == verb => Outcome::Runs(vec![
                    verb.command_name(),
                    Object::CurrentLine.command_name(),
                ]),
                Some(Binding::Unit(unit)) => Outcome::Waits(Pending::VerbUnit(*verb, *unit)),
                _ => Outcome::Nothing,
            }
        }
        Some(Pending::VerbUnit(verb, unit)) => match keymap.objects_for_unit(*unit).get(&key) {
            Some(object) => Outcome::Runs(vec![verb.command_name(), object.command_name()]),
            None => Outcome::Nothing,
        },
        Some(Pending::Unit(unit)) => keymap
            .objects_for_unit(*unit)
            .get(&key)
            .copied()
            .and_then(plain_motion_for)
            .map_or(Outcome::Nothing, |motion| named(motion.command_name())),
        // Never waited on here: reading doesn't re-arm or ask again.
        Some(Pending::RepeatPrefix(_) | Pending::Explain(_)) => Outcome::Nothing,
    }
}

enum Resolved {
    Binding(Binding),
    /// The review refuses it.
    Blocked,
    Unbound,
}

/// What `key` is bound to with nothing pending, in the order
/// `Machine::handle_key` looks.
fn binding(keymap: &Keymap, state: ModalState, key: &Key) -> Resolved {
    let own = match state {
        ModalState::Insert => keymap.insert.get(key).cloned(),
        // A phrase runs from Visual.
        ModalState::Visual | ModalState::Sequential => keymap.visual.get(key).cloned(),
        ModalState::Review => match keymap.review_resolution(key) {
            KeyResolution::Found(binding) => Some(binding),
            KeyResolution::Blocked => return Resolved::Blocked,
            KeyResolution::None => None,
        },
    };
    own.or_else(|| keymap.universal.get(key).cloned())
        .map_or(Resolved::Unbound, Resolved::Binding)
}

fn leads_to(binding: &Binding) -> Outcome {
    match binding {
        Binding::Prefix(name) => Outcome::Waits(Pending::Prefix(name.clone())),
        Binding::Verb(verb) => Outcome::Waits(Pending::Verb(*verb)),
        Binding::Unit(unit) => Outcome::Waits(Pending::Unit(*unit)),
        Binding::Action(action) => named(action.command_name()),
        Binding::EnterInsert => Outcome::Runs(vec!["enter-insert"]),
        Binding::EnterVisual => Outcome::Runs(vec!["enter-visual"]),
        Binding::EnterSequential => Outcome::Runs(vec!["enter-sequential"]),
        Binding::Repeat => Outcome::Runs(vec!["repeat"]),
        Binding::ExplainKeys => Outcome::Runs(vec!["explain-keys"]),
        Binding::Reserved(name) => Outcome::Reserved(name.clone()),
    }
}

fn named(name: Option<&'static str>) -> Outcome {
    name.map_or(Outcome::Types, |name| Outcome::Runs(vec![name]))
}

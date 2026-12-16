//! A key system, loaded from the files it is made of: a keymap and the
//! palette's groups. The machine runs any of them and knows none by
//! name; the one ae uses by default is the `zigen` crate.

use crate::groups::Groups;
use crate::keymap::{Keymap, KeymapError};

/// The emergency keys, the only keymap the core has of its own.
const EMERGENCY: &str = include_str!("../keymap/emergency.toml");

/// What [`crate::Machine`] runs on.
#[derive(Debug)]
pub struct KeySystem {
    pub(crate) keymap: Keymap,
    pub(crate) groups: Groups,
    source: Result<String, KeymapError>,
}

impl KeySystem {
    /// Loads a key system from its keymap and groups files. If either
    /// one is invalid, the result is the emergency keys, and
    /// [`KeySystem::error`] says why: ae always opens, with a way to
    /// write, save and quit.
    pub fn load(keymap: &str, groups: &str) -> Self {
        let loaded = Keymap::from_toml_str(keymap)
            .and_then(|parsed| Ok((parsed, Groups::from_toml_str(groups)?)));
        match loaded {
            Ok((parsed, groups)) => KeySystem {
                keymap: parsed,
                groups,
                source: Ok(keymap.to_string()),
            },
            Err(error) => KeySystem {
                keymap: Keymap::from_toml_str(EMERGENCY)
                    .expect("keymap/emergency.toml is embedded and valid"),
                groups: Groups::default(),
                source: Err(error),
            },
        }
    }

    /// The keymap file the user's `keymap.toml` goes on top of. `None`
    /// on the emergency keys: they take no user layer, so nothing in
    /// it can take them away.
    pub fn keymap_source(&self) -> Option<&str> {
        self.source.as_deref().ok()
    }

    /// Why the emergency keys are in use; `None` when they aren't.
    pub fn error(&self) -> Option<&KeymapError> {
        self.source.as_ref().err()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Key, KeyCode, Layout, Machine, ModalState, SystemAction};

    fn emergency() -> Machine {
        let system = KeySystem::load("not a keymap", zigen::GROUPS);
        assert!(system.error().is_some());
        assert_eq!(system.keymap_source(), None);
        Machine::new(&system, Layout::Qwerty)
    }

    #[test]
    fn zigen_loads_and_is_not_the_emergency_keys() {
        let system = KeySystem::load(zigen::KEYMAP, zigen::GROUPS);
        assert!(system.error().is_none());
        assert_eq!(system.keymap_source(), Some(zigen::KEYMAP));
        assert_eq!(system.keymap, Keymap::from_toml_str(zigen::KEYMAP).unwrap());
    }

    #[test]
    fn a_broken_file_of_either_kind_falls_back_to_the_emergency_keys() {
        let emergency = Keymap::from_toml_str(EMERGENCY).unwrap();
        for (keymap, groups) in [
            ("[visual]\nj = \"no-such-action\"\n", zigen::GROUPS),
            (zigen::KEYMAP, "[[group]]\n"),
        ] {
            let system = KeySystem::load(keymap, groups);
            assert!(system.error().is_some());
            assert_eq!(system.keymap, emergency);
        }
    }

    #[test]
    fn the_emergency_keys_write_move_save_and_quit() {
        let mut machine = emergency();
        assert_eq!(machine.state(), ModalState::Visual);
        assert_eq!(machine.handle_key(Key::enter(), false), vec![]);
        assert_eq!(machine.state(), ModalState::Insert);
        for (key, action) in [
            (Key::char('p'), Action::InsertChar('p')),
            (Key::enter(), Action::InsertNewline),
            (Key::backspace(), Action::DeleteBackward),
            (Key::new(KeyCode::Left), Action::MoveLeft),
            (Key::new(KeyCode::Right), Action::MoveRight),
            (Key::new(KeyCode::Up), Action::MoveUp),
            (Key::new(KeyCode::Down), Action::MoveDown),
        ] {
            assert_eq!(machine.handle_key(key, false), vec![action]);
        }
        assert_eq!(machine.handle_key(Key::escape(), false), vec![]);
        assert_eq!(machine.state(), ModalState::Visual);
        assert_eq!(
            machine.handle_key(Key::new(KeyCode::Down), false),
            vec![Action::MoveDown]
        );
        assert_eq!(
            machine.system_action(Key::char('s')),
            Some(SystemAction::Save)
        );
        assert_eq!(
            machine.system_action(Key::char('q')),
            Some(SystemAction::Quit)
        );
    }

    #[test]
    fn the_emergency_keys_open_the_palette_and_the_command_line() {
        let mut machine = emergency();
        assert_eq!(
            machine.handle_key(Key::char('p'), false),
            vec![Action::OpenCommandPalette]
        );
        assert_eq!(
            machine.handle_key(Key::char('>'), false),
            vec![Action::OpenCommandLine]
        );
    }

    #[test]
    fn enter_never_leaves_a_review_for_insert_on_the_emergency_keys() {
        let mut machine = emergency();
        machine.enter_review();
        assert_eq!(
            machine.handle_key(Key::enter(), false),
            vec![Action::ReviewAccept]
        );
        assert_eq!(machine.state(), ModalState::Review);
    }
}

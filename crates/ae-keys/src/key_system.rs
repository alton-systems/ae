//! A key system, loaded from the files it is made of: a keymap, the
//! palette's groups, what each key means and its manual. The machine runs any of them and knows none by
//! name; the one ae uses by default is the `zigen` crate.

use crate::groups::Groups;
use crate::keymap::{Keymap, KeymapError};
use crate::radicals::Radicals;

/// The emergency keys, the only keymap the core has of its own.
const EMERGENCY: &str = include_str!("../keymap/emergency.toml");

/// The files a key system is made of.
#[derive(Debug, Clone, Copy)]
pub struct KeySystemFiles<'a> {
    pub keymap: &'a str,
    /// The palette's areas.
    pub groups: &'a str,
    /// What each key means, for `explain-keys`.
    pub radicals: &'a str,
    /// The key system explained to a person, for `help`.
    pub manual: &'a str,
}

/// What [`crate::Machine`] runs on.
#[derive(Debug)]
pub struct KeySystem {
    pub(crate) keymap: Keymap,
    pub(crate) groups: Groups,
    pub(crate) radicals: Radicals,
    /// `None` on the emergency keys: the manual is about other ones.
    pub(crate) manual: Option<String>,
    source: Result<String, KeymapError>,
}

impl KeySystem {
    /// Loads a key system from its files. If one is invalid, the result
    /// is the emergency keys, and [`KeySystem::error`] says why: ae
    /// always opens, with a way to write, save and quit.
    pub fn load(files: KeySystemFiles) -> Self {
        match Self::parse(files) {
            Ok(system) => system,
            Err(error) => KeySystem {
                keymap: Keymap::from_toml_str(EMERGENCY)
                    .expect("keymap/emergency.toml is embedded and valid"),
                groups: Groups::default(),
                radicals: Radicals::default(),
                manual: None,
                source: Err(error),
            },
        }
    }

    fn parse(files: KeySystemFiles) -> Result<Self, KeymapError> {
        Ok(KeySystem {
            keymap: Keymap::from_toml_str(files.keymap)?,
            groups: Groups::from_toml_str(files.groups)?,
            radicals: Radicals::from_toml_str(files.radicals)?,
            manual: Some(files.manual.to_string()),
            source: Ok(files.keymap.to_string()),
        })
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

/// zigen's files, for this crate's tests.
#[cfg(test)]
pub(crate) const ZIGEN: KeySystemFiles = KeySystemFiles {
    keymap: zigen::KEYMAP,
    groups: zigen::GROUPS,
    radicals: zigen::RADICALS,
    manual: zigen::SPEC,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Key, KeyCode, Layout, Machine, ModalState, SystemAction};

    fn emergency() -> Machine {
        let system = KeySystem::load(KeySystemFiles {
            keymap: "not a keymap",
            ..ZIGEN
        });
        assert!(system.error().is_some());
        assert_eq!(system.keymap_source(), None);
        Machine::new(&system, Layout::Qwerty)
    }

    #[test]
    fn zigen_loads_and_is_not_the_emergency_keys() {
        let system = KeySystem::load(ZIGEN);
        assert!(system.error().is_none());
        assert_eq!(system.keymap_source(), Some(zigen::KEYMAP));
        assert_eq!(system.keymap, Keymap::from_toml_str(zigen::KEYMAP).unwrap());
    }

    #[test]
    fn a_broken_file_of_any_kind_falls_back_to_the_emergency_keys() {
        let emergency = Keymap::from_toml_str(EMERGENCY).unwrap();
        for files in [
            KeySystemFiles {
                keymap: "[visual]\nj = \"no-such-action\"\n",
                ..ZIGEN
            },
            KeySystemFiles {
                groups: "[[group]]\n",
                ..ZIGEN
            },
            KeySystemFiles {
                radicals: "[[radical]]\n",
                ..ZIGEN
            },
        ] {
            let system = KeySystem::load(files);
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

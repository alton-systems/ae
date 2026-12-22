//! The area each command belongs to, for the command palette: data
//! that comes with the key system, next to its keymap.

use std::collections::HashMap;

use serde::Deserialize;

use crate::keymap::KeymapError;

/// One area of the palette. Orders as the groups file lists them.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CommandGroup {
    position: usize,
    /// The title's catalog key is `palette-group-<name>`.
    pub name: String,
}

impl CommandGroup {
    /// A group of the host's own, after every group of the key system.
    pub fn after_the_key_system(name: &str) -> CommandGroup {
        CommandGroup {
            position: usize::MAX,
            name: name.to_string(),
        }
    }
}

#[derive(Deserialize)]
struct RawGroups {
    group: Vec<RawGroup>,
}

#[derive(Deserialize)]
struct RawGroup {
    name: String,
    commands: Vec<String>,
}

/// The group of each command. Empty for the emergency keys.
#[derive(Debug, Default, Clone)]
pub(crate) struct Groups(HashMap<String, CommandGroup>);

impl Groups {
    pub(crate) fn from_toml_str(source: &str) -> Result<Self, KeymapError> {
        let raw: RawGroups = toml::from_str(source)?;
        let mut group_of = HashMap::new();
        for (position, group) in raw.group.into_iter().enumerate() {
            for command in group.commands {
                let name = group.name.clone();
                group_of.insert(command, CommandGroup { position, name });
            }
        }
        Ok(Groups(group_of))
    }

    /// The group of `command`; `None` for a pure object.
    pub(crate) fn of(&self, command: &str) -> Option<CommandGroup> {
        self.0.get(command).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::command_target;
    use crate::machine::all_command_names;

    /// The raw list, not [`Groups`]: a command listed twice shows here.
    fn zigen_groups() -> Vec<RawGroup> {
        let raw: RawGroups = toml::from_str(zigen::GROUPS).expect("valid groups");
        raw.group
    }

    #[test]
    fn every_runnable_command_is_in_exactly_one_group() {
        let groups = zigen_groups();
        let mut listed: Vec<&str> = groups
            .iter()
            .flat_map(|group| group.commands.iter().map(String::as_str))
            .collect();
        listed.sort_unstable();
        let mut runnable: Vec<&str> = all_command_names()
            .into_iter()
            .filter(|name| command_target(name).is_some())
            .collect();
        runnable.sort_unstable();
        assert_eq!(listed, runnable);
    }

    #[test]
    fn every_group_has_a_title_in_both_languages() {
        for language in ["en", "pt-BR"] {
            let catalog = ae_translations::Catalog::load(language, None).0;
            for group in zigen_groups() {
                let key = format!("palette-group-{}", group.name);
                assert_ne!(catalog.get(&key), key, "{language}");
            }
        }
    }
}

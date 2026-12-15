//! The area each command belongs to, for the command palette —
//! `keymap/groups.toml`, data like the keymap itself.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;

/// One area of the palette. Orders as `groups.toml` lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CommandGroup {
    position: usize,
    /// The title's catalog key is `palette-group-<name>`.
    pub name: &'static str,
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

static GROUPS: LazyLock<Vec<RawGroup>> = LazyLock::new(|| {
    toml::from_str::<RawGroups>(include_str!("../keymap/groups.toml"))
        .expect("keymap/groups.toml is embedded and valid")
        .group
});

static GROUP_OF: LazyLock<HashMap<&'static str, CommandGroup>> = LazyLock::new(|| {
    let groups: &'static [RawGroup] = &GROUPS;
    let mut group_of = HashMap::new();
    for (position, group) in groups.iter().enumerate() {
        for command in &group.commands {
            group_of.insert(
                command.as_str(),
                CommandGroup {
                    position,
                    name: &group.name,
                },
            );
        }
    }
    group_of
});

/// The group of `command`; `None` for a pure object.
pub(crate) fn group_of(command: &str) -> Option<CommandGroup> {
    GROUP_OF.get(command).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::command_target;
    use crate::machine::all_command_names;

    #[test]
    fn every_runnable_command_is_in_exactly_one_group() {
        let mut listed: Vec<&str> = GROUPS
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
            for group in GROUPS.iter() {
                let key = format!("palette-group-{}", group.name);
                assert_ne!(catalog.get(&key), key, "{language}");
            }
        }
    }
}

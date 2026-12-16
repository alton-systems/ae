//! zigen, the key system ae uses by default. This crate is data: it
//! only hands out its files. What a key does with them is the key
//! machine's work (`ae-keys`). The specification is `SPEC.md`.

/// The keymap: every state, prefix, verb, unit and system key.
pub const KEYMAP: &str = include_str!("../keymap/default.toml");

/// The areas the command palette groups commands by.
pub const GROUPS: &str = include_str!("../keymap/groups.toml");

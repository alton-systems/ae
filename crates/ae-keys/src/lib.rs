//! The key machine: the modal states (Insert, Visual, Sequential,
//! Review), prefixes, verbs, units and re-arming, the hints for
//! what can follow, and the translation from the physical keyboard
//! layout ([`layout`]). Apart from the terminal interface, so it can be
//! tested without one.
//!
//! Which key does what comes from outside, as the files of a
//! [`KeySystem`] (the one ae uses by default is the `zigen` crate,
//! specified in `crates/zigen/SPEC.md`). The only keymap built in here
//! is the emergency one, for when no key system loads.

mod explain;
mod groups;
mod key;
mod key_system;
mod keymap;
mod layout;
mod machine;
mod radicals;

pub use groups::CommandGroup;
pub use key::{Key, KeyCode, key_label, keys_label};
pub use key_system::{KeySystem, KeySystemFiles};
pub use keymap::{Binding, Keymap, KeymapError, ReplaceAction};
pub use layout::Layout;
pub use machine::{
    Action, CatalogEntry, CommandTarget, ExplainedKey, Explanation, HostCommand, Machine,
    ModalState, Object, PendingHint, SystemAction, Unit, Verb,
};

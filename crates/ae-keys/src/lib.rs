//! The key machine: the modal states (Insert, Visual, Sequential,
//! Review, Resize), prefixes, verbs, units and re-arming, the hints for
//! what can follow, and the translation from the physical keyboard
//! layout ([`layout`]). Apart from the terminal interface, so it can be
//! tested without one.
//!
//! Which key does what comes from outside, as the files of a
//! [`KeySystem`] (the one ae uses by default is the `zigen` crate,
//! specified in `crates/zigen/SPEC.md`). The only keymap built in here
//! is the emergency one, for when no key system loads.

mod groups;
mod key;
mod key_system;
mod keymap;
mod layout;
mod machine;

pub use groups::CommandGroup;
pub use key::{Key, KeyCode};
pub use key_system::KeySystem;
pub use keymap::{Binding, Keymap, KeymapError, ReplaceAction};
pub use layout::Layout;
pub use machine::{
    Action, CatalogEntry, CommandTarget, Machine, ModalState, Object, PendingHint, SystemAction,
    Unit, Verb,
};

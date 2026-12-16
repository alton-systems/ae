//! What each key means on its own, for "explain these keys"
//! (`Machine::explanation`): data that comes with the key system, next
//! to its keymap. The text is in the interface catalog, under
//! `radical-<name>`.

use std::collections::HashMap;

use serde::Deserialize;

use crate::key::{Key, KeyCode};
use crate::keymap::KeymapError;

/// The place of the key after a verb, in an entry's `in`.
pub(crate) const AFTER_VERB: &str = "verb";
/// The place of a Ctrl key, in an entry's `in`.
pub(crate) const SYSTEM: &str = "system";
/// The place of an Alt key, in an entry's `in`.
pub(crate) const UNIVERSAL: &str = "universal";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRadicals {
    radical: Vec<RawRadical>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRadical {
    name: String,
    keys: Vec<String>,
    /// Where this meaning applies: prefix names, [`AFTER_VERB`],
    /// [`SYSTEM`] or [`UNIVERSAL`]. Empty: anywhere without one of its own.
    #[serde(default, rename = "in")]
    places: Vec<String>,
}

/// The name of each key's meaning, by place (`None`: the general one).
/// Empty for the emergency keys.
#[derive(Debug, Default, Clone)]
pub(crate) struct Radicals(HashMap<(Option<String>, Key), String>);

impl Radicals {
    pub(crate) fn from_toml_str(source: &str) -> Result<Self, KeymapError> {
        let raw: RawRadicals = toml::from_str(source)?;
        let mut names = HashMap::new();
        for radical in raw.radical {
            for spec in &radical.keys {
                let key: Key = spec
                    .parse()
                    .map_err(|_| KeymapError::InvalidKey(spec.clone()))?;
                if radical.places.is_empty() {
                    names.insert((None, key), radical.name.clone());
                }
                for place in &radical.places {
                    names.insert((Some(place.clone()), key), radical.name.clone());
                }
            }
        }
        Ok(Radicals(names))
    }

    /// What `key` (in qwerty, without Alt) means in `place`, as text. A
    /// capital with no meaning of its own is its letter, taken to the
    /// extreme. `None` for a key the table doesn't have.
    fn describe(
        &self,
        key: Key,
        place: Option<&str>,
        catalog: &ae_translations::Catalog,
    ) -> Option<String> {
        if let Some(name) = self.name(key, place) {
            return Some(catalog.get(&format!("radical-{name}")));
        }
        let KeyCode::Char(c) = key.code else {
            return None;
        };
        let letter = Key::char(c.to_lowercase().next().filter(|lower| *lower != c)?);
        let name = self.name(letter, place)?;
        let meaning = catalog.get(&format!("radical-{name}"));
        Some(ae_translations::tr!(catalog, "radical-with-shift", "meaning" => meaning))
    }

    fn name(&self, key: Key, place: Option<&str>) -> Option<&str> {
        let here = place.and_then(|place| self.0.get(&(Some(place.to_string()), key)));
        here.or_else(|| self.0.get(&(None, key)))
            .map(String::as_str)
    }

    /// [`Radicals::describe`] for a key as pressed: Alt and Ctrl are
    /// told by their class, not looked up.
    pub(crate) fn explain(
        &self,
        key: Key,
        ctrl: bool,
        place: Option<&str>,
        catalog: &ae_translations::Catalog,
    ) -> Option<String> {
        let meaning = self.describe(Key { alt: false, ..key }, place, catalog)?;
        Some(if ctrl {
            ae_translations::tr!(catalog, "radical-with-ctrl", "meaning" => meaning)
        } else if key.alt {
            ae_translations::tr!(catalog, "radical-with-alt", "meaning" => meaning)
        } else {
            meaning
        })
    }

    #[cfg(test)]
    pub(crate) fn names(&self) -> impl Iterator<Item = &String> {
        self.0.values()
    }

    #[cfg(test)]
    pub(crate) fn places(&self) -> impl Iterator<Item = &String> {
        self.0.keys().filter_map(|(place, _)| place.as_ref())
    }
}

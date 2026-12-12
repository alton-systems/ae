//! Loads the embedded Fluent catalogs plus an optional user override
//! file — `docs/decisions/0016-i18n.md`.

use std::path::Path;

use fluent_bundle::{FluentArgs, FluentBundle, FluentResource};
use unic_langid::LanguageIdentifier;

const EN_FTL: &str = include_str!("../catalogs/en.ftl");
const PT_BR_FTL: &str = include_str!("../catalogs/pt-BR.ftl");

/// The two catalogs we ship, as `(language, embedded .ftl source)` —
/// the one place a third language would be added.
const CATALOGS: &[(&str, &str)] = &[("en", EN_FTL), ("pt-BR", PT_BR_FTL)];

/// A resolved language's messages, with English always loaded
/// alongside as the fallback for a key missing from a non-English
/// catalog (never panics, never blanks the echo area — same rule
/// `docs/decisions/0007-configuracao-em-camadas.md` §3 applies to
/// configuration itself).
pub struct Catalog {
    bundle: FluentBundle<FluentResource>,
    /// `None` when `bundle` already *is* the English one.
    fallback: Option<FluentBundle<FluentResource>>,
}

/// The exact language names `config.toml`'s `language` option
/// accepts — stricter than [`crate::resolve_language`], which also
/// tolerates a loose POSIX locale value (`pt_BR.UTF-8`) from the
/// environment. A value a person *writes themselves* is expected to
/// name a catalog exactly, same as any other `config.toml` option
/// (`docs/decisions/0007-configuracao-em-camadas.md` §3).
pub fn supported_languages() -> Vec<&'static str> {
    CATALOGS.iter().map(|(name, _)| *name).collect()
}

impl Catalog {
    /// `language` is one of the values `locale::resolve_language`
    /// returns — always one of `CATALOGS`'s names, so this never
    /// needs to fall back to English for *not finding* the language
    /// itself, only for a key missing within it.
    ///
    /// `override_dir`, when given, is the user's config directory
    /// (`~/.config/nas/`, ADR 0007); a file at
    /// `<override_dir>/i18n/<language>.ftl` overrides individual
    /// keys of the embedded catalog for that language, same
    /// mechanism as `keymap.toml` overriding `default.toml`.
    pub fn load(language: &str, override_dir: Option<&Path>) -> Catalog {
        let bundle = build_bundle(language, override_dir);
        let fallback = (language != "en").then(|| build_bundle("en", override_dir));
        Catalog { bundle, fallback }
    }

    /// Looks up `key` with no arguments.
    pub fn get(&self, key: &str) -> String {
        self.get_args(key, None)
    }

    /// Looks up `key`, formatting any placeables with `args` — used
    /// by the [`crate::tr!`] macro, which builds `args` for you.
    pub fn get_args(&self, key: &str, args: Option<&FluentArgs>) -> String {
        format_from(&self.bundle, key, args)
            .or_else(|| {
                self.fallback
                    .as_ref()
                    .and_then(|f| format_from(f, key, args))
            })
            .unwrap_or_else(|| key.to_string())
    }
}

fn format_from(
    bundle: &FluentBundle<FluentResource>,
    key: &str,
    args: Option<&FluentArgs>,
) -> Option<String> {
    let message = bundle.get_message(key)?;
    let pattern = message.value()?;
    let mut errors = Vec::new();
    let value = bundle.format_pattern(pattern, args, &mut errors);
    Some(value.into_owned())
}

fn build_bundle(language: &str, override_dir: Option<&Path>) -> FluentBundle<FluentResource> {
    let embedded = CATALOGS
        .iter()
        .find(|(name, _)| *name == language)
        .map(|(_, source)| *source)
        .unwrap_or(EN_FTL);
    let langid: LanguageIdentifier = language
        .parse()
        .unwrap_or_else(|_| "en".parse().expect("\"en\" is a valid language identifier"));
    let mut bundle = FluentBundle::new(vec![langid]);
    // Fluent wraps every placeable in bidi isolation marks (U+2068/
    // U+2069) by default, meant for mixed-direction scripts in a
    // GUI — in a terminal they render as garbage or throw off column
    // widths. `nas` has no RTL text to isolate, so this is off for
    // every bundle (covered by `tests::no_message_contains_bidi_isolation_marks`).
    bundle.set_use_isolating(false);

    let resource = FluentResource::try_new(embedded.to_string())
        .unwrap_or_else(|(resource, _errors)| resource);
    let _ = bundle.add_resource(resource);

    if let Some(dir) = override_dir {
        let override_path = dir.join("i18n").join(format!("{language}.ftl"));
        if let Ok(text) = std::fs::read_to_string(&override_path) {
            let resource =
                FluentResource::try_new(text).unwrap_or_else(|(resource, _errors)| resource);
            bundle.add_resource_overriding(resource);
        }
    }

    bundle
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_key_resolves_in_its_own_language() {
        let catalog = Catalog::load("pt-BR", None);
        assert_eq!(
            catalog.get("window-close-only-window"),
            "Só há uma janela — nada para fechar."
        );
    }

    #[test]
    fn missing_key_falls_back_to_english_then_to_the_key_itself() {
        let catalog = Catalog::load("pt-BR", None);
        assert_eq!(
            catalog.get("does-not-exist-anywhere"),
            "does-not-exist-anywhere"
        );
    }

    #[test]
    fn english_catalog_has_no_fallback_to_itself() {
        let catalog = Catalog::load("en", None);
        assert_eq!(
            catalog.get("window-close-only-window"),
            "Only one window — nothing to close."
        );
    }

    #[test]
    fn user_override_file_replaces_an_embedded_key() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("i18n")).unwrap();
        std::fs::write(
            dir.path().join("i18n").join("en.ftl"),
            "window-close-only-window = Nothing else to close.\n",
        )
        .unwrap();

        let catalog = Catalog::load("en", Some(dir.path()));
        assert_eq!(
            catalog.get("window-close-only-window"),
            "Nothing else to close."
        );
        // A key the override file doesn't mention still comes from
        // the embedded catalog.
        assert_eq!(
            catalog.get("window-split-review-refused"),
            "Can't split the review window."
        );
    }

    #[test]
    fn no_message_contains_bidi_isolation_marks() {
        for (language, _) in CATALOGS {
            let catalog = Catalog::load(language, None);
            for key in ["window-split-review-refused", "window-close-only-window"] {
                let text = catalog.get(key);
                assert!(
                    !text.contains('\u{2068}') && !text.contains('\u{2069}'),
                    "{language}/{key} contains a bidi isolation mark: {text:?}"
                );
            }
        }
    }

    #[test]
    fn supported_languages_lists_both_shipped_catalogs() {
        assert_eq!(supported_languages(), vec!["en", "pt-BR"]);
    }
}

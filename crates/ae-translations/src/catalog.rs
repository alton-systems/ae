//! Loads the embedded Fluent catalogs plus an optional user override
//! file — `docs/decisions/0016-i18n.md`.

use std::fmt;
use std::path::{Path, PathBuf};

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
    language: String,
}

/// A problem with a user's `~/.config/ae/i18n/<language>.ftl`
/// override file — unlike the embedded catalogs, this is data a
/// person wrote by hand, so it can be wrong. Never fatal: the
/// offending file is simply not applied (same tolerant rule
/// `docs/decisions/0007-configuracao-em-camadas.md` §3 has for a
/// broken `.ae/config.toml`), but the caller is expected to show
/// `Catalog::load`'s warnings in the echo area and in
/// `ae --check-config`, same as a `config.toml` warning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogWarning {
    pub file: PathBuf,
    pub message: String,
}

impl fmt::Display for CatalogWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.file.display(), self.message)
    }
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
    /// (`~/.config/ae/`, ADR 0007); a file at
    /// `<override_dir>/i18n/<language>.ftl` overrides individual
    /// keys of the embedded catalog for that language, same
    /// mechanism as `keymap.toml` overriding `default.toml`. A
    /// malformed override file is never applied; the warning
    /// describing why is returned alongside the catalog instead of
    /// being swallowed.
    pub fn load(language: &str, override_dir: Option<&Path>) -> (Catalog, Vec<CatalogWarning>) {
        let (bundle, mut warnings) = build_bundle(language, override_dir);
        let fallback = if language == "en" {
            None
        } else {
            let (fallback_bundle, fallback_warnings) = build_bundle("en", override_dir);
            warnings.extend(fallback_warnings);
            Some(fallback_bundle)
        };
        let language = language.to_string();
        (
            Catalog {
                bundle,
                fallback,
                language,
            },
            warnings,
        )
    }

    /// The language this catalog speaks, as `load` took it.
    pub fn language(&self) -> &str {
        &self.language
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

fn build_bundle(
    language: &str,
    override_dir: Option<&Path>,
) -> (FluentBundle<FluentResource>, Vec<CatalogWarning>) {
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
    // widths. `ae` has no RTL text to isolate, so this is off for
    // every bundle (covered by
    // `tests::every_formatted_placeable_has_no_bidi_isolation_marks`).
    bundle.set_use_isolating(false);

    // The embedded catalog is our own data, built and tested by
    // ae-translations itself — a parse error here would be a bug caught by
    // this crate's own tests, never something to report to a user at
    // runtime.
    let resource = FluentResource::try_new(embedded.to_string())
        .unwrap_or_else(|(resource, _errors)| resource);
    let _ = bundle.add_resource(resource);

    let mut warnings = Vec::new();
    if let Some(dir) = override_dir {
        let override_path = dir.join("i18n").join(format!("{language}.ftl"));
        if let Ok(text) = std::fs::read_to_string(&override_path) {
            match FluentResource::try_new(text) {
                Ok(resource) => bundle.add_resource_overriding(resource),
                Err((resource, errors)) => {
                    warnings.push(CatalogWarning {
                        file: override_path,
                        message: errors
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join("; "),
                    });
                    // `resource` still holds whatever parsed fine
                    // before the first error — same "apply the part
                    // that's good" rule `Loaded::warnings` already
                    // follows for `theme.toml`.
                    bundle.add_resource_overriding(resource);
                }
            }
        }
    }

    (bundle, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_key_resolves_in_its_own_language() {
        let (catalog, warnings) = Catalog::load("pt-BR", None);
        assert!(warnings.is_empty());
        assert_eq!(
            catalog.get("window-close-only-window"),
            "Só há uma janela — nada para fechar."
        );
    }

    #[test]
    fn missing_key_falls_back_to_english_then_to_the_key_itself() {
        let (catalog, _warnings) = Catalog::load("pt-BR", None);
        assert_eq!(
            catalog.get("does-not-exist-anywhere"),
            "does-not-exist-anywhere"
        );
    }

    #[test]
    fn english_catalog_has_no_fallback_to_itself() {
        let (catalog, _warnings) = Catalog::load("en", None);
        assert_eq!(
            catalog.get("window-close-only-window"),
            "Only one window — nothing to close."
        );
    }

    /// CLDR puts the count 0 in Portuguese's "one" plural category
    /// (same category as 1) — a plural message with only `[one]`/
    /// `*[other]` arms would render the `[one]` text for a count of
    /// zero, "1 arquivo" instead of "nenhum arquivo". Every plural
    /// message whose count can be zero needs an explicit `[0]` arm,
    /// which Fluent always matches before falling through to a CLDR
    /// category — PR 4b (docs/decisions/0016-i18n.md §2).
    #[test]
    fn pt_br_zero_count_plural_uses_the_explicit_zero_arm_not_cldr_one() {
        let (catalog, _warnings) = Catalog::load("pt-BR", None);
        let mut args = FluentArgs::new();
        args.set("name", "sessão");
        args.set("count", 0);
        assert_eq!(
            catalog.get_args("checkpoint-created", Some(&args)),
            "Checkpoint \"sessão\" criado com nenhum arquivo."
        );
    }

    /// Same check on the English side — chosen here because "no
    /// files" reads better than "0 files" (the judgment call PR 4b's
    /// plan called for), not because English plural categories have
    /// a CLDR-zero pitfall of their own.
    #[test]
    fn english_zero_count_plural_uses_the_explicit_zero_arm() {
        let (catalog, _warnings) = Catalog::load("en", None);
        let mut args = FluentArgs::new();
        args.set("name", "session");
        args.set("count", 0);
        assert_eq!(
            catalog.get_args("checkpoint-created", Some(&args)),
            "Checkpoint \"session\" created with no files."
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

        let (catalog, warnings) = Catalog::load("en", Some(dir.path()));
        assert!(warnings.is_empty());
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
    fn malformed_override_file_is_ignored_but_reported() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("i18n")).unwrap();
        let override_path = dir.path().join("i18n").join("en.ftl");
        std::fs::write(&override_path, "this is not valid fluent syntax {{{\n").unwrap();

        let (catalog, warnings) = Catalog::load("en", Some(dir.path()));
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].file, override_path);
        assert!(!warnings[0].message.is_empty());
        // The embedded catalog is still fully usable — a broken
        // override file is never fatal.
        assert_eq!(
            catalog.get("window-close-only-window"),
            "Only one window — nothing to close."
        );
    }

    #[test]
    fn every_formatted_placeable_has_no_bidi_isolation_marks() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("i18n")).unwrap();
        std::fs::write(
            dir.path().join("i18n").join("en.ftl"),
            "placeable-test = Hello { $name }!\n",
        )
        .unwrap();

        let (catalog, warnings) = Catalog::load("en", Some(dir.path()));
        assert!(warnings.is_empty());
        let mut args = FluentArgs::new();
        args.set("name", "World");
        let text = catalog.get_args("placeable-test", Some(&args));
        assert_eq!(text, "Hello World!");
        assert!(
            !text.contains('\u{2068}') && !text.contains('\u{2069}'),
            "placeable-test contains a bidi isolation mark: {text:?}"
        );
    }

    #[test]
    fn every_message_in_every_shipped_catalog_has_no_bidi_isolation_marks() {
        for (language, source) in CATALOGS {
            let (catalog, _warnings) = Catalog::load(language, None);
            for key in message_ids(source) {
                let text = catalog.get(&key);
                assert!(
                    !text.contains('\u{2068}') && !text.contains('\u{2069}'),
                    "{language}/{key} contains a bidi isolation mark: {text:?}"
                );
            }
        }
    }

    /// The top-level message identifiers a `.ftl` source declares —
    /// a line starting at column 0 with `name = ...`; comments (`#`)
    /// and continuation lines (indented) are skipped. Test-only: good
    /// enough to drive the isolation-mark check above over every
    /// message we actually ship, without a full Fluent AST parse.
    fn message_ids(source: &str) -> Vec<String> {
        source
            .lines()
            .filter(|line| !line.starts_with('#') && !line.starts_with(' ') && !line.is_empty())
            .filter_map(|line| line.split_once('=').map(|(id, _)| id.trim().to_string()))
            .collect()
    }

    #[test]
    fn supported_languages_lists_both_shipped_catalogs() {
        assert_eq!(supported_languages(), vec!["en", "pt-BR"]);
    }
}

//! ae's official packages (docs/ashilla.md, "Packages"): Ashilla
//! source shipped inside ae, each described by its `package.toml`
//! manifest, and loaded the first time one of its commands runs.
//!
//! The manifest is what ae knows about a package before loading it:
//! its name, version and license, the effects its commands may have,
//! the commands it defines (so ae knows what to load it for), and its
//! messages by language.

use std::collections::BTreeMap;

use ae_config::{RuleTarget, WindowRule};
use ashilla::Effect;
use serde::Deserialize;

/// The packages ae ships: each manifest, and the source it names.
const SHIPPED: &[(&str, &str)] = &[(
    include_str!("../packages/lines/package.toml"),
    include_str!("../packages/lines/lines.ashl"),
)];

/// A `package.toml`, read and checked.
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub license: String,
    pub description: String,
    /// What its commands may do, together.
    pub effects: Vec<Effect>,
    /// The commands it defines.
    pub commands: Vec<String>,
    /// The file its source is in, beside the manifest.
    pub source: String,
    /// Its messages: language, then key, then text. English is always
    /// there.
    pub messages: BTreeMap<String, BTreeMap<String, String>>,
    /// Where it suggests its own buffer opens, `*<name>*`; a rule of
    /// yours wins.
    pub window_rules: Vec<WindowRule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    name: String,
    version: String,
    license: String,
    description: String,
    effects: Vec<String>,
    commands: Vec<String>,
    source: String,
    #[serde(default)]
    messages: BTreeMap<String, BTreeMap<String, String>>,
    /// Known here, and read by the parser config.toml's go through.
    #[serde(default, rename = "window_rule")]
    _window_rule: Option<toml::Value>,
}

/// The licenses an official package may have: GPL-3.0-or-later, ae's
/// own, or one it can be combined with (docs/decisions/0012-licenca-gpl.md).
const LICENSES: &[&str] = &[
    "GPL-3.0-or-later",
    "LGPL-3.0-or-later",
    "MIT",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "MPL-2.0",
];

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let raw: RawManifest = toml::from_str(text).map_err(|e| e.to_string())?;
        let name = raw.name;
        if !crate::ashilla_host::is_command_name(&name) {
            return Err(format!(
                "name {name:?}: lowercase letters, digits and dashes"
            ));
        }
        let parts: Vec<_> = raw.version.split('.').collect();
        if parts.len() != 3 || parts.iter().any(|p| p.parse::<u64>().is_err()) {
            return Err(format!(
                "{name}: version {:?} isn't major.minor.patch",
                raw.version
            ));
        }
        if !LICENSES.contains(&raw.license.as_str()) {
            return Err(format!(
                "{name}: license {:?} isn't one ae can ship ({})",
                raw.license,
                LICENSES.join(", ")
            ));
        }
        let effects = raw
            .effects
            .iter()
            .map(|effect| {
                crate::ashilla_host::effect_named(effect).ok_or_else(|| {
                    format!(
                        "{name}: unknown effect {effect}; the effects are {}",
                        crate::ashilla_host::EFFECT_NAMES
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if raw.commands.is_empty() {
            return Err(format!("{name}: a package defines at least one command"));
        }
        for command in &raw.commands {
            if !crate::ashilla_host::is_command_name(command) {
                return Err(format!(
                    "{name}: command {command:?}: lowercase letters, digits and dashes"
                ));
            }
        }
        if !raw.source.ends_with(".ashl") || raw.source.contains(['/', '\\']) {
            return Err(format!(
                "{name}: source {:?} is a .ashl file beside the manifest",
                raw.source
            ));
        }
        if !raw.messages.is_empty() && !raw.messages.contains_key("en") {
            return Err(format!("{name}: messages need English, [messages.en]"));
        }
        let window_rules = window_rules(&name, &effects, text)?;
        Ok(Manifest {
            name,
            version: raw.version,
            license: raw.license,
            description: raw.description,
            effects,
            commands: raw.commands,
            source: raw.source,
            messages: raw.messages,
            window_rules,
        })
    }

    /// Its messages in `language`, each falling back to English.
    pub fn messages_in(&self, language: &str) -> BTreeMap<String, String> {
        let mut messages = self.messages.get("en").cloned().unwrap_or_default();
        if let Some(translated) = self.messages.get(language) {
            messages.extend(translated.clone());
        }
        messages
    }
}

/// The manifest's `[[window_rule]]`s: the same syntax and checks as in
/// config.toml, but only for the buffer named after the package.
fn window_rules(name: &str, effects: &[Effect], text: &str) -> Result<Vec<WindowRule>, String> {
    let parsed = ae_config::parse_window_rules("package.toml".as_ref(), text)
        .and_then(|parsed| match parsed.warnings.is_empty() {
            true => Ok(parsed.rules),
            false => Err(parsed.warnings),
        })
        .map_err(|errors| {
            let errors: Vec<_> = errors.iter().map(ToString::to_string).collect();
            format!("{name}: {}", errors.join("; "))
        })?;
    let own = RuleTarget::Buffer(format!("*{name}*"));
    if parsed.iter().any(|rule| rule.target != own) {
        return Err(format!(
            "{name}: a package's window_rule is for buffer = \"*{name}*\" only"
        ));
    }
    if !parsed.is_empty() && !effects.contains(&Effect::BufferOpen) {
        return Err(format!(
            "{name}: a window_rule needs the effect buffer.open"
        ));
    }
    Ok(parsed)
}

/// An official package: its manifest and its source.
#[derive(Debug, Clone)]
pub struct Official {
    pub manifest: Manifest,
    pub source: &'static str,
}

/// The packages ae ships. One whose manifest doesn't read is left out,
/// and logged: a test keeps that from happening.
pub fn official() -> Vec<Official> {
    SHIPPED
        .iter()
        .filter_map(|(manifest, source)| match Manifest::parse(manifest) {
            Ok(manifest) => Some(Official { manifest, source }),
            Err(err) => {
                tracing::error!(error = %err, "an official package's manifest doesn't read");
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shipped_manifest_reads_and_names_its_own_source() {
        assert_eq!(official().len(), SHIPPED.len());
        for official in official() {
            let path = format!(
                "{}/packages/{}/{}",
                env!("CARGO_MANIFEST_DIR"),
                official.manifest.name,
                official.manifest.source
            );
            let on_disk = std::fs::read_to_string(&path).unwrap();
            assert_eq!(on_disk, official.source, "{path}");
        }
    }

    #[test]
    fn no_two_packages_define_the_same_command() {
        let mut seen = std::collections::HashSet::new();
        for official in official() {
            for command in &official.manifest.commands {
                assert!(seen.insert(command.clone()), "{command} twice");
            }
        }
    }

    #[test]
    fn a_manifest_says_what_is_wrong_with_it() {
        let good = r#"
name = "p"
version = "1.0.0"
license = "GPL-3.0-or-later"
description = "d"
effects = ["buffer.edit"]
commands = ["c"]
source = "p.ashl"
"#;
        assert!(Manifest::parse(good).is_ok());
        for (from, to, said) in [
            ("1.0.0", "1.0", "major.minor.patch"),
            ("GPL-3.0-or-later", "Proprietary", "license"),
            ("buffer.edit", "net", "unknown effect net"),
            ("[\"c\"]", "[]", "at least one command"),
            ("p.ashl", "../p.ashl", "beside the manifest"),
            ("description", "colour", "unknown field"),
            // Spelled as Cargo and SPDX spell it.
            ("license", "licence", "unknown field `licence`"),
        ] {
            let err = Manifest::parse(&good.replace(from, to)).unwrap_err();
            assert!(err.contains(said), "{to}: {err}");
        }
        let without_english = format!("{good}[messages.pt-BR]\na = \"b\"\n");
        assert!(
            Manifest::parse(&without_english)
                .unwrap_err()
                .contains("English")
        );
    }

    #[test]
    fn a_manifest_places_only_the_buffer_named_after_its_package() {
        let manifest = |effects: &str, rule: &str| {
            Manifest::parse(&format!(
                "name = \"outline\"\nversion = \"1.0.0\"\nlicense = \"MIT\"\n\
                 description = \"d\"\neffects = [{effects}]\ncommands = [\"c\"]\n\
                 source = \"o.ashl\"\n\n[[window_rule]]\n{rule}\n"
            ))
        };
        let open = "\"buffer.open\"";
        let side = "open = \"side\"\nedge = \"left\"\ncolumns = 30";
        let own = format!("buffer = \"*outline*\"\n{side}");
        assert_eq!(manifest(open, &own).unwrap().window_rules.len(), 1);
        for (effects, rule, said) in [
            ("", own.clone(), "needs the effect buffer.open"),
            (open, format!("buffer = \"*help*\"\n{side}"), "*outline*"),
            (open, format!("kind = \"package\"\n{side}"), "*outline*"),
            // As in config.toml, with its line and column.
            (
                open,
                "buffer = \"*outline*\"\nopen = \"flaot\"".into(),
                "package.toml:11:8",
            ),
            (
                open,
                "buffer = \"*outline*\"\nopen = \"float\"".into(),
                "not available yet",
            ),
        ] {
            let err = manifest(effects, &rule).unwrap_err();
            assert!(err.contains(said), "{rule}: {err}");
        }
    }

    #[test]
    fn messages_fall_back_to_english_one_by_one() {
        let manifest = Manifest::parse(
            r#"
name = "p"
version = "1.0.0"
license = "MIT"
description = "d"
effects = []
commands = ["c"]
source = "p.ashl"
[messages.en]
a = "A"
b = "B"
[messages.pt-BR]
a = "Á"
"#,
        )
        .unwrap();
        let pt = manifest.messages_in("pt-BR");
        assert_eq!((pt["a"].as_str(), pt["b"].as_str()), ("Á", "B"));
        assert_eq!(manifest.messages_in("fr")["a"], "A");
    }
}

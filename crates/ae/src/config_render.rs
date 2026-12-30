//! Renders `ae_config::ConfigError`/warnings through the interface
//! catalog (docs/decisions/0016-i18n.md §2) instead of their own
//! English-only `Display` — shared by `ae --check-config`
//! (`crate::check_config`), `main()`'s startup message and
//! `App::reload_config_if_relevant`'s live-reload message, so a
//! pt-BR user sees the same translated text everywhere a config
//! error can show up, not just at `--check-config`.

/// Renders one [`ae_config::ConfigError`] through the interface
/// catalog instead of its own English-only `Display` — same
/// "file:line:column: message" shape, with the message itself, and
/// the suggestion if any, coming from `catalog_key()`/`catalog_args()`
/// instead.
pub(crate) fn render_config_error(
    catalog: &ae_translations::Catalog,
    error: &ae_config::ConfigError,
) -> String {
    use std::fmt::Write as _;
    let mut rendered = error.file.display().to_string();
    if let (Some(line), Some(column)) = (error.line, error.column) {
        let _ = write!(rendered, ":{line}:{column}");
    }
    let _ = write!(rendered, ": {}", config_message(catalog, error));
    rendered
}

/// The name of a kind of error in `--json`, from its catalog key.
pub(crate) fn kind_of(catalog_key: &str) -> String {
    match catalog_key.strip_prefix("keymap-error-") {
        Some(kind) => format!("keymap-{kind}"),
        None => catalog_key.replacen("config-error-", "", 1),
    }
}

/// [`render_config_error`], for `--json` (docs/json.md).
pub(crate) fn config_error_json(
    catalog: &ae_translations::Catalog,
    error: &ae_config::ConfigError,
) -> serde_json::Value {
    serde_json::json!({
        "file": error.file.display().to_string(),
        "line": error.line,
        "column": error.column,
        "kind": kind_of(error.catalog_key()),
        "message": config_message(catalog, error),
        "suggestion": error.suggestion,
    })
}

/// What the error is, on one line, without where it is.
pub(crate) fn config_message(
    catalog: &ae_translations::Catalog,
    error: &ae_config::ConfigError,
) -> String {
    let args = ae_translations::args_from(error.catalog_args());
    let mut message = catalog.get_args(error.catalog_key(), Some(&args));
    if let Some(suggestion) = &error.suggestion {
        let args = ae_translations::args_from(vec![("name", suggestion.clone().into())]);
        message.push(' ');
        message.push_str(&catalog.get_args("config-error-suggestion", Some(&args)));
    }
    message.trim_end().replace('\n', ", ")
}

/// [`render_config_error`], one per line — the translated equivalent
/// of [`ae_config::format_errors_for_log`].
pub(crate) fn render_config_errors(
    catalog: &ae_translations::Catalog,
    errors: &[ae_config::ConfigError],
) -> String {
    errors
        .iter()
        .map(|error| render_config_error(catalog, error))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_config_error_translates_the_catalog_key_and_appends_the_suggestion() {
        let (catalog, warnings) = crate::load_catalog(Some("en"), None);
        assert!(warnings.is_empty());

        let error = ae_config::ConfigError::at(
            "config.toml",
            3,
            5,
            ae_config::ConfigErrorKind::UnknownKey {
                key: "tabwidth".to_string(),
            },
        )
        .with_suggestion("tab_width");
        let rendered = render_config_error(&catalog, &error);

        assert!(
            rendered.starts_with("config.toml:3:5: "),
            "missing file:line:column prefix: {rendered:?}"
        );
        assert!(
            rendered.contains("unknown key: tabwidth"),
            "missing translated message: {rendered:?}"
        );
        assert!(
            rendered.contains("did you mean tab_width?"),
            "missing translated suggestion: {rendered:?}"
        );
    }

    #[test]
    fn render_config_error_delegates_a_wrapped_keymap_error_to_its_own_catalog_key() {
        let (catalog, _) = crate::load_catalog(Some("en"), None);
        let error = ae_config::ConfigError::new(
            "keymap.toml",
            ae_config::ConfigErrorKind::Keymap(ae_keys::KeymapError::UnknownAction(
                "voar".to_string(),
            )),
        );
        let rendered = render_config_error(&catalog, &error);
        assert!(
            rendered.contains("unknown keymap action: voar"),
            "{rendered:?}"
        );
    }

    /// With a pt-BR catalog, the same `ConfigError` renders in
    /// Portuguese — the whole point of going through the catalog
    /// instead of `Display` (docs/decisions/0016-i18n.md §2).
    #[test]
    fn render_config_error_with_a_pt_br_catalog_renders_in_portuguese() {
        let (catalog, warnings) = crate::load_catalog(Some("pt-BR"), None);
        assert!(warnings.is_empty());

        let error = ae_config::ConfigError::at(
            "config.toml",
            3,
            5,
            ae_config::ConfigErrorKind::UnknownKey {
                key: "tabwidth".to_string(),
            },
        )
        .with_suggestion("tab_width");
        let rendered = render_config_error(&catalog, &error);

        assert!(
            rendered.contains("chave desconhecida: tabwidth"),
            "missing portuguese message: {rendered:?}"
        );
        assert!(
            rendered.contains("você quis dizer tab_width?"),
            "missing portuguese suggestion: {rendered:?}"
        );
    }
}

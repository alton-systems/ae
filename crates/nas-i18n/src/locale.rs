//! System-locale to shipped-catalog resolution —
//! `docs/decisions/0016-i18n.md`.

/// Resolves which catalog to load: an explicit `language` from
/// `config.toml` wins if it names a language we ship (or something
/// close enough to one); otherwise the system locale
/// (`$LANG`/`$LC_MESSAGES`, read by the caller); otherwise English.
/// Never fails — an unrecognized or empty value at either step just
/// falls through to the next one, same tolerant rule as a missing
/// catalog key (`Catalog::get`).
pub fn resolve_language(config_language: Option<&str>, env_value: Option<&str>) -> &'static str {
    config_language
        .and_then(match_supported)
        .or_else(|| env_value.and_then(match_supported))
        .unwrap_or("en")
}

/// A POSIX locale value (`pt_BR.UTF-8`, `pt_PT`, `C`, ...) or a
/// `config.toml` value (`pt-BR`, `en`) mapped to one of the catalogs
/// we actually ship. `pt_PT`/bare `pt` map to `pt-BR` — the closest
/// Portuguese catalog that exists, not a dedicated `pt-PT` one.
fn match_supported(raw: &str) -> Option<&'static str> {
    let raw = raw.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("c") || raw.eq_ignore_ascii_case("posix") {
        return None;
    }
    let without_modifier = raw.split('@').next().unwrap_or(raw);
    let without_encoding = without_modifier
        .split('.')
        .next()
        .unwrap_or(without_modifier);
    let normalized = without_encoding.replace('-', "_");
    let language = normalized
        .split('_')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match language.as_str() {
        "en" => Some("en"),
        "pt" => Some("pt-BR"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_language;

    #[test]
    fn pt_br_utf8_resolves_to_pt_br() {
        assert_eq!(resolve_language(None, Some("pt_BR.UTF-8")), "pt-BR");
    }

    #[test]
    fn c_and_posix_resolve_to_en() {
        assert_eq!(resolve_language(None, Some("C")), "en");
        assert_eq!(resolve_language(None, Some("POSIX")), "en");
    }

    #[test]
    fn pt_pt_resolves_to_closest_shipped_pt_br() {
        assert_eq!(resolve_language(None, Some("pt_PT")), "pt-BR");
    }

    #[test]
    fn bare_pt_resolves_to_pt_br() {
        assert_eq!(resolve_language(None, Some("pt")), "pt-BR");
    }

    #[test]
    fn unsupported_language_resolves_to_en() {
        assert_eq!(resolve_language(None, Some("fr_FR.UTF-8")), "en");
    }

    #[test]
    fn no_value_anywhere_resolves_to_en() {
        assert_eq!(resolve_language(None, None), "en");
    }

    #[test]
    fn config_language_wins_over_env() {
        assert_eq!(
            resolve_language(Some("pt-BR"), Some("en_US.UTF-8")),
            "pt-BR"
        );
    }

    #[test]
    fn unsupported_config_language_falls_back_to_env() {
        assert_eq!(resolve_language(Some("fr"), Some("pt_BR.UTF-8")), "pt-BR");
    }

    #[test]
    fn empty_env_value_falls_back_to_en() {
        assert_eq!(resolve_language(None, Some("")), "en");
    }
}

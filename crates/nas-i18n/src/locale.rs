//! System-locale to shipped-catalog resolution —
//! `docs/decisions/0016-i18n.md`.

/// Resolves which catalog to load: an explicit `language` from
/// `config.toml` wins if it names a language we ship (or something
/// close enough to one); otherwise the system locale (`env_value`,
/// which the caller gets from [`env_language`]); otherwise English.
/// Never fails — an unrecognized or empty value at either step just
/// falls through to the next one, same tolerant rule as a missing
/// catalog key (`Catalog::get`).
pub fn resolve_language(config_language: Option<&str>, env_value: Option<&str>) -> &'static str {
    config_language
        .and_then(match_supported)
        .or_else(|| env_value.and_then(match_supported))
        .unwrap_or("en")
}

/// POSIX precedence for the locale environment variables: `LC_ALL`,
/// then `LC_MESSAGES`, then `LANG` — `LC_ALL` always overrides the
/// other two when a program consults it at all, and `LC_MESSAGES`
/// is the one that's specifically about message text, ahead of the
/// general-purpose `LANG`. An empty value is the same as unset: it
/// falls through to the next variable instead of winning (a shell
/// that exports `LC_ALL=` to mean "no override" is common enough
/// that silently treating it as "use the empty catalog" would be a
/// real footgun).
pub fn env_language<'a>(
    lc_all: Option<&'a str>,
    lc_messages: Option<&'a str>,
    lang: Option<&'a str>,
) -> Option<&'a str> {
    [lc_all, lc_messages, lang]
        .into_iter()
        .flatten()
        .find(|value| !value.is_empty())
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
    use super::{env_language, resolve_language};

    #[test]
    fn lc_all_wins_over_lc_messages_and_lang() {
        assert_eq!(
            env_language(
                Some("pt_BR.UTF-8"),
                Some("en_US.UTF-8"),
                Some("fr_FR.UTF-8")
            ),
            Some("pt_BR.UTF-8")
        );
    }

    #[test]
    fn empty_lc_all_falls_through_to_lc_messages() {
        assert_eq!(
            env_language(Some(""), Some("pt_BR.UTF-8"), Some("en_US.UTF-8")),
            Some("pt_BR.UTF-8")
        );
    }

    #[test]
    fn empty_lc_all_and_lc_messages_falls_through_to_lang() {
        assert_eq!(
            env_language(Some(""), Some(""), Some("en_US.UTF-8")),
            Some("en_US.UTF-8")
        );
    }

    #[test]
    fn none_or_empty_everywhere_resolves_to_none() {
        assert_eq!(env_language(None, Some(""), None), None);
        assert_eq!(env_language(None, None, None), None);
    }

    #[test]
    fn lc_messages_wins_over_lang_when_lc_all_is_unset() {
        assert_eq!(
            env_language(None, Some("pt_BR.UTF-8"), Some("en_US.UTF-8")),
            Some("pt_BR.UTF-8")
        );
    }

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

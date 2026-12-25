//! Lê e valida um `config.toml` (de usuário ou de projeto) — ADR
//! 0007 §3/§4: toda chave e todo valor são checados contra
//! `crate::spec::OPTIONS` antes de qualquer coisa ser aplicada;
//! `.ae/config.toml` (projeto) recusa qualquer opção que não seja
//! `project_allowed`.

use std::collections::HashMap;
use std::path::Path;

use toml_edit::ImDocument;

use crate::error::{ConfigError, ConfigErrorKind, line_col, not_toml};
use crate::spec;
use crate::suggest;
use crate::value::OptionValue;
use crate::window_rules::WINDOW_RULE;

/// `is_project`: `true` pra `.ae/config.toml` — recusa qualquer
/// opção que não seja `project_allowed` (ADR 0007 §4), em vez de
/// ignorá-la em silêncio.
///
/// Usa `ImDocument`, não `DocumentMut`: só o documento imutável
/// preserva o `span()` (byte-offset) de cada chave/valor — virar
/// `DocumentMut` (editável) descarta os spans de propósito, já que
/// editar invalidaria a maioria deles. Aqui só lemos, nunca editamos,
/// então o imutável é o certo, e é o único que dá linha/coluna de
/// verdade pro erro (ADR 0007 §3).
pub(crate) fn parse_config_toml(
    file: &Path,
    source: &str,
    is_project: bool,
) -> Result<HashMap<String, OptionValue>, Vec<ConfigError>> {
    let doc: ImDocument<String> = source
        .parse()
        .map_err(|error| vec![not_toml(file, source, &error)])?;

    let mut errors = Vec::new();
    let mut values = HashMap::new();
    let mut known_names = spec::names();
    known_names.push(WINDOW_RULE);

    for (key, item) in doc.iter() {
        let key_span = doc.get_key_value(key).and_then(|(k, _)| k.span());
        let (line, column) = key_span
            .map(|span| line_col(source, span.start))
            .unwrap_or((1, 1));

        // Not a value of its own: `window_rules::parse_window_rules`
        // reads it. Never a project's (ADR 0007 §4).
        if key == WINDOW_RULE {
            if is_project {
                errors.push(ConfigError::at(
                    file,
                    line,
                    column,
                    ConfigErrorKind::ProjectOnlyOption {
                        key: key.to_string(),
                    },
                ));
            }
            continue;
        }

        let Some(option) = spec::find(key) else {
            let mut error = ConfigError::at(
                file,
                line,
                column,
                ConfigErrorKind::UnknownKey {
                    key: key.to_string(),
                },
            );
            if let Some(suggestion) = suggest::closest(key, &known_names) {
                error = error.with_suggestion(suggestion);
            }
            errors.push(error);
            continue;
        };

        if is_project && !option.project_allowed {
            errors.push(ConfigError::at(
                file,
                line,
                column,
                ConfigErrorKind::ProjectOnlyOption {
                    key: key.to_string(),
                },
            ));
            continue;
        }

        match option.parse(item) {
            Ok(value) => {
                values.insert(key.to_string(), value);
            }
            Err(problem) => {
                let (vline, vcolumn) = item
                    .span()
                    .map(|span| line_col(source, span.start))
                    .unwrap_or((line, column));
                errors.push(ConfigError::at(
                    file,
                    vline,
                    vcolumn,
                    ConfigErrorKind::Option {
                        key: key.to_string(),
                        problem,
                    },
                ));
            }
        }
    }

    if errors.is_empty() {
        Ok(values)
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::OptionProblem;
    use std::path::PathBuf;

    fn file() -> PathBuf {
        PathBuf::from("config.toml")
    }

    #[test]
    fn aceita_as_opcoes_validas() {
        let values =
            parse_config_toml(&file(), "tab_width = 2\nindent_with_spaces = true\n", false)
                .expect("deveria validar");
        assert_eq!(values.get("tab_width"), Some(&OptionValue::Int(2)));
        assert_eq!(
            values.get("indent_with_spaces"),
            Some(&OptionValue::Bool(true))
        );
    }

    #[test]
    fn aceita_os_tres_valores_de_wrap() {
        for value in ["auto", "on", "off"] {
            let values = parse_config_toml(&file(), &format!("wrap = \"{value}\"\n"), false)
                .unwrap_or_else(|errors| panic!("wrap = {value:?} deveria validar: {errors:?}"));
            assert_eq!(
                values.get("wrap"),
                Some(&OptionValue::Str(value.to_string()))
            );
        }
    }

    #[test]
    fn aceita_os_idiomas_suportados() {
        for value in ae_translations::supported_languages() {
            let values = parse_config_toml(&file(), &format!("language = \"{value}\"\n"), false)
                .unwrap_or_else(|errors| {
                    panic!("language = {value:?} deveria validar: {errors:?}")
                });
            assert_eq!(
                values.get("language"),
                Some(&OptionValue::Str(value.to_string()))
            );
        }
    }

    #[test]
    fn idioma_desconhecido_e_erro() {
        let errors = parse_config_toml(&file(), "language = \"fr\"\n", false).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(matches!(
            &*errors[0].kind,
            ConfigErrorKind::Option {
                problem: OptionProblem::UnknownLanguage { value },
                ..
            } if value == "fr"
        ));
    }

    #[test]
    fn wrap_com_valor_desconhecido_e_erro() {
        let errors = parse_config_toml(&file(), "wrap = \"sempre\"\n", false).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(matches!(
            &*errors[0].kind,
            ConfigErrorKind::Option {
                problem: OptionProblem::UnknownWrapValue { value },
                ..
            } if value == "sempre"
        ));
    }

    #[test]
    fn chave_desconhecida_sugere_a_mais_parecida() {
        let errors = parse_config_toml(&file(), "tabwidth = 2\n", false).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].line, Some(1));
        assert_eq!(errors[0].suggestion.as_deref(), Some("tab_width"));
    }

    #[test]
    fn valor_invalido_aponta_linha_e_coluna_certas() {
        let errors =
            parse_config_toml(&file(), "line_numbers = true\ntab_width = 99\n", false).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].line, Some(2));
    }

    #[test]
    fn opcao_proibida_no_projeto_e_recusada() {
        let errors = parse_config_toml(&file(), "line_numbers = false\n", true).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(matches!(
            &*errors[0].kind,
            ConfigErrorKind::ProjectOnlyOption { key } if key == "line_numbers"
        ));
    }

    #[test]
    fn a_project_never_sets_window_rules() {
        let source = "[[window_rule]]\nbuffer = \"*help*\"\nopen = \"below\"\n";
        assert!(parse_config_toml(&file(), source, false).is_ok());
        let errors = parse_config_toml(&file(), source, true).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(matches!(
            &*errors[0].kind,
            ConfigErrorKind::ProjectOnlyOption { key } if key == "window_rule"
        ));
    }

    #[test]
    fn opcao_permitida_no_projeto_passa() {
        let values = parse_config_toml(&file(), "tab_width = 2\n", true).expect("deveria validar");
        assert_eq!(values.get("tab_width"), Some(&OptionValue::Int(2)));
    }

    #[test]
    fn toml_malformado_reporta_posicao() {
        let errors = parse_config_toml(&file(), "tab_width = [\n", false).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].line.is_some());
    }

    #[test]
    fn a_key_with_no_value_says_so() {
        for source in [
            "a = 1\ntab_width =\n",
            "a = 1\ntab_width = # x\n",
            "a = 1\ntab_width =",
        ] {
            let errors = parse_config_toml(&file(), source, false).unwrap_err();
            assert!(
                matches!(*errors[0].kind, ConfigErrorKind::MissingValue),
                "{source:?}"
            );
            assert_eq!(errors[0].line, Some(2), "{source:?}");
        }
        for source in ["tab_width = [\n", "tab_width = x\n", "tab_width\n"] {
            let errors = parse_config_toml(&file(), source, false).unwrap_err();
            let is_other = matches!(*errors[0].kind, ConfigErrorKind::InvalidToml { .. });
            assert!(is_other, "{source:?}");
        }
    }

    #[test]
    fn coleta_todos_os_erros_de_uma_vez() {
        let errors = parse_config_toml(&file(), "tabwidth = 2\nline_numbers = \"sim\"\n", false)
            .unwrap_err();
        assert_eq!(errors.len(), 2);
    }
}

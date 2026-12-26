//! Orquestra as duas camadas de dados (ADR 0007 §1/§2): lê e valida
//! `config.toml`/`keymap.toml` do usuário e `.ae/config.toml` do
//! projeto. Cada camada é validada **por inteiro e separadamente**
//! (§3, "camadas isoladas"): um erro no projeto nunca descarta a
//! configuração do usuário — só a camada de projeto é ignorada,
//! com o erro devolvido em `Loaded::warnings`. Um erro na camada do
//! usuário (ou no keymap), por outro lado, continua fatal — essa é
//! a única camada de verdade que a abertura normal do ae tem, e
//! continuar com metade dela aplicada seria pior que ficar no
//! padrão embutido.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ae_keys::Keymap;

use crate::config::Config;
use crate::error::{ConfigError, ConfigErrorKind};
use crate::theme::Theme;
use crate::value::OptionValue;
use crate::window_rules::ParsedRules;
use crate::{keymap_layer, paths, theme, toml_parse, window_rules};

/// O que uma carga completa produz, depois de validar tudo.
#[derive(Debug)]
pub struct Loaded {
    pub config: Config,
    /// The key system's keymap with the user's `keymap.toml` on top.
    /// `None` when [`load`] got no base to put it on.
    pub keymap: Option<Keymap>,
    pub theme: Theme,
    /// Entradas não-fatais: erros de uma camada **isolada** (hoje só
    /// `.ae/config.toml`, projeto — se ele falhar, a carga inteira
    /// ainda é `Ok`, com o padrão e o usuário aplicados) e avisos
    /// consultivos (ex.: `theme.toml` usando uma cor reservada de
    /// estado, docs/decisions/0010-destaque-de-sintaxe.md §4) — pra
    /// quem chama mostrar na echo area sem deixar de abrir.
    pub warnings: Vec<ConfigError>,
    /// Os caminhos efetivamente usados (existentes ou não) — pra
    /// `ae` saber quais arquivos, se salvos, devem disparar um
    /// recarregamento (ADR 0007, Parte 2, "Recarregar").
    pub user_config_path: Option<PathBuf>,
    pub user_keymap_path: Option<PathBuf>,
    pub user_theme_path: Option<PathBuf>,
    pub project_config_path: Option<PathBuf>,
}

/// Carrega as camadas de dados. `user_dir` é
/// `<config_home>/ae/` ([`crate::user_config_dir`]) — recebido como
/// parâmetro, não resolvido por conta própria aqui, pra esta função
/// continuar testável sem depender de variável de ambiente alguma
/// (mesma separação que `ae_history::ProjectId::discover` versus
/// `ae_history::state_home` já faz). `project_root` é a raiz já
/// identificada pelo chamador (ADR 0005 §6); `None` quando não há
/// projeto — e então não há camada de projeto nenhuma. Caminhos que
/// não existem simplesmente não contribuem nenhum valor — não é erro
/// não ter `config.toml`/`keymap.toml` (ADR 0007, "sem arquivos de
/// configuração, o comportamento continua idêntico ao de hoje").
///
/// Só a camada de usuário (`config.toml`/`keymap.toml`) é fatal —
/// `Err` quando ela (ou o keymap) tiver um erro, mantendo quem chama
/// na última configuração válida. A camada de projeto nunca é fatal:
/// um erro nela vai pra `Loaded::warnings`, e o resto (padrão +
/// usuário) é aplicado normalmente.
///
/// `base_keymap` is the key system's keymap file, which the user's
/// `keymap.toml` goes on top of. With `None` (the emergency keys are in
/// use) that file isn't read: it is written against a key system that
/// isn't there.
pub fn load(
    user_dir: Option<&Path>,
    project_root: Option<&Path>,
    base_keymap: Option<&str>,
) -> Result<Loaded, Vec<ConfigError>> {
    let mut fatal_errors = Vec::new();
    let mut values: HashMap<String, OptionValue> = HashMap::new();

    let user_config_path = user_dir.map(|dir| dir.join("config.toml"));
    let user_keymap_path = user_dir.map(|dir| dir.join("keymap.toml"));
    let user_theme_path = user_dir.map(|dir| dir.join("theme.toml"));

    let mut window_rules = ParsedRules::default();
    if let Some(path) = &user_config_path
        && let Some(source) = read_if_exists(path, &mut fatal_errors)
    {
        let options = toml_parse::parse_config_toml(path, &source, false);
        let rules = window_rules::parse_window_rules(path, &source);
        match (options, rules) {
            (Ok(parsed), Ok(rules)) => {
                values.extend(parsed);
                window_rules = rules;
            }
            (Err(mut errors), Ok(_)) | (Ok(_), Err(mut errors)) => {
                fatal_errors.append(&mut errors);
            }
            (Err(mut errors), Err(rule_errors)) => {
                // A file that isn't TOML fails both ways, with the one
                // error.
                let not_toml = |error: &ConfigError| {
                    matches!(
                        *error.kind,
                        ConfigErrorKind::InvalidToml { .. } | ConfigErrorKind::MissingValue
                    )
                };
                errors.extend(rule_errors.into_iter().filter(|error| !not_toml(error)));
                errors.sort_by_key(|error| (error.line, error.column));
                fatal_errors.append(&mut errors);
            }
        }
    }

    let user_keymap_source = user_keymap_path
        .as_ref()
        .filter(|_| base_keymap.is_some())
        .and_then(|path| read_if_exists(path, &mut fatal_errors));
    let user_theme_source = user_theme_path
        .as_ref()
        .and_then(|path| read_if_exists(path, &mut fatal_errors));

    // Camada de projeto: isolada de propósito (ADR 0007 §3/§4) — os
    // erros dela vão pra um balde próprio, nunca pra `fatal_errors`,
    // e só os valores dela (nunca os do usuário) somem se ela falhar.
    let mut warnings = window_rules.warnings;
    let project_config_path = project_root.map(paths::project_config_path);
    if let Some(path) = &project_config_path
        && let Some(source) = read_if_exists(path, &mut warnings)
    {
        match toml_parse::parse_config_toml(path, &source, true) {
            Ok(parsed) => values.extend(parsed),
            Err(mut parse_errors) => warnings.append(&mut parse_errors),
        }
    }

    let keymap_file = user_keymap_path
        .clone()
        .unwrap_or_else(|| Path::new("keymap.toml").to_path_buf());
    let keymap = base_keymap.and_then(|base| {
        match keymap_layer::load_keymap(&keymap_file, base, user_keymap_source.as_deref()) {
            Ok((keymap, keymap_warnings)) => {
                warnings.extend(keymap_warnings);
                Some(keymap)
            }
            Err(err) => {
                fatal_errors.push(err);
                None
            }
        }
    });

    let mut config = Config::from_values(&values);
    let theme_file = user_theme_path
        .clone()
        .unwrap_or_else(|| Path::new("theme.toml").to_path_buf());
    let theme = match theme::load_theme(&theme_file, config.theme, user_theme_source.as_deref()) {
        Ok((theme, theme_warnings)) => {
            warnings.extend(theme_warnings);
            Some(theme)
        }
        Err(err) => {
            fatal_errors.push(err);
            None
        }
    };

    if !fatal_errors.is_empty() {
        return Err(fatal_errors);
    }

    config.window_rules = window_rules.rules;

    Ok(Loaded {
        config,
        keymap,
        theme: theme.expect("sem erros fatais, o tema deveria ter carregado"),
        warnings,
        user_config_path,
        user_keymap_path,
        user_theme_path,
        project_config_path,
    })
}

/// `record_prompts` alone, for `ae hook`, which runs at each prompt and
/// needs nothing else. A `config.toml` with an error may say no and not
/// be understood, so then nothing is recorded.
pub fn records_prompts(user_dir: Option<&Path>) -> bool {
    let Some(path) = user_dir.map(|dir| dir.join("config.toml")) else {
        return Config::default().record_prompts;
    };
    let mut errors = Vec::new();
    let source = read_if_exists(&path, &mut errors).unwrap_or_default();
    let options = toml_parse::parse_config_toml(&path, &source, false);
    let options = options.ok().filter(|_| errors.is_empty());
    options.is_some_and(|options| Config::from_values(&options).record_prompts)
}

/// Lê `path` se existir; um erro de E/S real (sem permissão, etc. —
/// não "não existe") entra em `errors` e devolve `None`, pra não
/// fingir que o arquivo simplesmente não estava lá.
fn read_if_exists(path: &Path, errors: &mut Vec<ConfigError>) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(source) => Some(source),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            errors.push(ConfigError::new(
                path,
                ConfigErrorKind::ReadFailed {
                    details: err.to_string(),
                },
            ));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ae_keys::Layout;
    use std::fs;

    fn load_zigen(
        user_dir: Option<&Path>,
        project_root: Option<&Path>,
    ) -> Result<Loaded, Vec<ConfigError>> {
        load(user_dir, project_root, Some(zigen::KEYMAP))
    }

    #[test]
    fn without_a_base_keymap_the_users_one_is_not_read_but_the_rest_is() {
        let user_dir = tempfile::tempdir().unwrap();
        fs::write(user_dir.path().join("config.toml"), "tab_width = 2\n").unwrap();
        fs::write(user_dir.path().join("keymap.toml"), "not a keymap").unwrap();
        assert!(load_zigen(Some(user_dir.path()), None).is_err());

        let loaded = load(Some(user_dir.path()), None, None).expect("should load");
        assert_eq!(loaded.config.tab_width, 2);
        assert_eq!(loaded.keymap, None);
    }

    #[test]
    fn sem_nenhum_arquivo_e_o_padrao() {
        let loaded = load_zigen(None, None).expect("deveria carregar");
        assert_eq!(loaded.config, Config::default());
        assert_eq!(
            loaded.keymap,
            Some(Keymap::from_toml_str(zigen::KEYMAP).unwrap())
        );
        assert!(loaded.warnings.is_empty());
    }

    #[test]
    fn usuario_sobrescreve_o_padrao_e_projeto_sobrescreve_o_usuario() {
        let user_dir = tempfile::tempdir().unwrap();
        fs::write(user_dir.path().join("config.toml"), "tab_width = 2\n").unwrap();

        let project = tempfile::tempdir().unwrap();
        let project_ae_dir = project.path().join(".ae");
        fs::create_dir_all(&project_ae_dir).unwrap();
        fs::write(project_ae_dir.join("config.toml"), "tab_width = 8\n").unwrap();

        // só o usuário: vale o do usuário.
        let loaded = load_zigen(Some(user_dir.path()), None).expect("deveria carregar");
        assert_eq!(loaded.config.tab_width, 2);

        // usuário + projeto: o projeto vence.
        let loaded =
            load_zigen(Some(user_dir.path()), Some(project.path())).expect("deveria carregar");
        assert_eq!(loaded.config.tab_width, 8);
    }

    #[test]
    fn arquivo_de_usuario_invalido_nao_aplica_nada_e_devolve_os_erros() {
        let user_dir = tempfile::tempdir().unwrap();
        fs::write(user_dir.path().join("config.toml"), "tab_width = 999\n").unwrap();

        let errors = load_zigen(Some(user_dir.path()), None).expect_err("deveria recusar");
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn window_rules_load_with_the_options_and_their_errors_come_in_order() {
        let user_dir = tempfile::tempdir().unwrap();
        let path = user_dir.path().join("config.toml");
        let rule = "[[window_rule]]\nbuffer = \"*help*\"\nopen = \"below\"\n";
        fs::write(&path, format!("tab_width = 2\n\n{rule}\n{rule}")).unwrap();
        let loaded = load_zigen(Some(user_dir.path()), None).unwrap();
        assert_eq!(loaded.config.tab_width, 2);
        assert_eq!(loaded.config.window_rules.len(), 2);
        assert_eq!(loaded.warnings.len(), 1, "the second never matches");
        assert_eq!(loaded.warnings[0].line, Some(7));

        fs::write(&path, format!("tab_width = 99\n\n{rule}size = 5\n")).unwrap();
        let errors = load_zigen(Some(user_dir.path()), None).unwrap_err();
        let lines: Vec<_> = errors.iter().map(|error| error.line).collect();
        assert_eq!(lines, vec![Some(1), Some(6)]);

        fs::write(&path, "[[window_rule]\n").unwrap();
        let errors = load_zigen(Some(user_dir.path()), None).unwrap_err();
        assert_eq!(errors.len(), 1, "one error, not one for each reading");
    }

    #[test]
    fn ausencia_de_arquivos_nao_e_erro() {
        let user_dir = tempfile::tempdir().unwrap();
        // nem `config.toml` nem `keymap.toml` existem dentro de
        // `user_dir` — nada a ler.
        let loaded = load_zigen(Some(user_dir.path()), None).expect("ausência não deveria falhar");
        assert_eq!(loaded.config, Config::default());
    }

    #[test]
    fn projeto_invalido_nao_descarta_a_configuracao_do_usuario() {
        let user_dir = tempfile::tempdir().unwrap();
        fs::write(
            user_dir.path().join("config.toml"),
            "keyboard_layout = \"qwerty-abnt\"\n",
        )
        .unwrap();

        let project = tempfile::tempdir().unwrap();
        let project_ae_dir = project.path().join(".ae");
        fs::create_dir_all(&project_ae_dir).unwrap();
        // "keyboard_layout" não vale em `.ae/config.toml` — opção
        // proibida, mas só essa camada deveria ser descartada.
        fs::write(
            project_ae_dir.join("config.toml"),
            "keyboard_layout = \"qwerty\"\n",
        )
        .unwrap();

        let loaded = load_zigen(Some(user_dir.path()), Some(project.path()))
            .expect("projeto inválido não deveria impedir a carga");

        assert_eq!(loaded.config.keyboard_layout, Layout::QwertyAbnt);
        assert_eq!(loaded.warnings.len(), 1);
        assert!(matches!(
            &*loaded.warnings[0].kind,
            ConfigErrorKind::ProjectOnlyOption { key } if key == "keyboard_layout"
        ));
    }
}

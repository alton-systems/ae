//! Aplica o `keymap.toml` do usuário por cima de
//! `nas_keys::DEFAULT_TOML` — ADR 0007 §1: "aplicado por cima do
//! default.toml, só com as diferenças". Não existe `keymap.toml` de
//! projeto (ADR 0007 §4) — este módulo só lida com a camada de
//! usuário.

use std::path::Path;

use nas_keys::Keymap;

use crate::error::{ConfigError, ConfigErrorKind};

/// Remove um atalho que o padrão declarava: `chave = false`, em
/// qualquer tabela de binding (`[visual]`, `[system]`,
/// `[prefixes.*]`, `[system_prefixes.*]`) — documentado em
/// `docs/config.md`.
fn is_removal(value: &toml::Value) -> bool {
    matches!(value, toml::Value::Boolean(false))
}

/// Nome antigo de ação → nome novo (docs/decisions/0013-linha-de-
/// comando.md) — os dois continuam resolvendo em
/// `nas_keys::parse_action`; isto é só pro aviso de
/// `legacy_action_warnings`, nada que afete o keymap resolvido.
const LEGACY_ACTION_NAMES: &[(&str, &str)] = &[
    ("prompt-goto-line", "goto-line"),
    ("prompt-search", "search"),
];

/// Warns (never errors) when the *user's* `keymap.toml` still has a
/// `[commands]` table — since ADR 0016 §2, each command's description
/// stopped living in the keymap and moved to the interface catalog
/// (`~/.config/nas/i18n/<lang>.ftl`); the table, if it exists, is
/// simply ignored when building the resolved keymap (no effect, no
/// error) — this warning only says that it no longer does anything.
fn legacy_commands_table_warning(file: &Path, user_value: &toml::Value) -> Option<ConfigError> {
    let has_commands_table = matches!(
        user_value.get("commands"),
        Some(toml::Value::Table(table)) if !table.is_empty()
    );
    has_commands_table.then(|| ConfigError::new(file, ConfigErrorKind::CommandsTableLeftover))
}

/// Warns (never errors) when the user's `keymap.toml` still has a
/// `[system_prefixes]` table: the `Ctrl+t` prefix is gone and the
/// history keys moved to `[prefixes.time]` (`@`). The table is ignored
/// when building the keymap; this only says so.
fn legacy_system_prefixes_warning(file: &Path, user_value: &toml::Value) -> Option<ConfigError> {
    let has_table = matches!(
        user_value.get("system_prefixes"),
        Some(toml::Value::Table(table)) if !table.is_empty()
    );
    has_table.then(|| ConfigError::new(file, ConfigErrorKind::SystemPrefixesTableLeftover))
}

/// Avisa (nunca erro) quando o `keymap.toml` do *usuário* ainda usa
/// um nome antigo de ação — varre todo valor-folha de `user_value`
/// (antes do merge com o padrão, que não usa mais o nome antigo)
/// procurando uma string igual a uma das duas chaves de
/// `LEGACY_ACTION_NAMES`. Um nome que aparece em mais de uma tecla
/// gera um aviso só.
fn legacy_action_warnings(file: &Path, user_value: &toml::Value) -> Vec<ConfigError> {
    let mut found = Vec::new();
    collect_legacy_names(user_value, &mut found);
    found.sort_unstable();
    found.dedup();

    found
        .into_iter()
        .map(|old| {
            let new = LEGACY_ACTION_NAMES
                .iter()
                .find(|(candidate, _)| *candidate == old)
                .map(|(_, new)| *new)
                .expect("old só vem de LEGACY_ACTION_NAMES");
            ConfigError::new(
                file,
                ConfigErrorKind::RenamedAction {
                    old: old.to_string(),
                    new: new.to_string(),
                },
            )
        })
        .collect()
}

fn collect_legacy_names<'a>(value: &'a toml::Value, found: &mut Vec<&'a str>) {
    match value {
        toml::Value::String(s) if LEGACY_ACTION_NAMES.iter().any(|(old, _)| old == s) => {
            found.push(s.as_str());
        }
        toml::Value::Table(table) => {
            for v in table.values() {
                collect_legacy_names(v, found);
            }
        }
        toml::Value::Array(items) => {
            for v in items {
                collect_legacy_names(v, found);
            }
        }
        _ => {}
    }
}

/// Sem `keymap.toml` de usuário, o keymap é exatamente o padrão —
/// `None` é o caso comum (a maioria não tem o arquivo). O segundo
/// elemento do retorno são os avisos de nome antigo (acima) — nunca
/// fatais, mesma forma que `theme::load_theme`.
pub(crate) fn load_keymap(
    file: &Path,
    user_source: Option<&str>,
) -> Result<(Keymap, Vec<ConfigError>), ConfigError> {
    let Some(user_source) = user_source else {
        return Ok((Keymap::default_keymap(), Vec::new()));
    };

    let default_value: toml::Value = toml::from_str(nas_keys::DEFAULT_TOML)
        .expect("keymap/default.toml embutido deveria ser válido");
    let user_value: toml::Value = toml::from_str(user_source).map_err(|err| {
        ConfigError::new(
            file,
            ConfigErrorKind::InvalidToml {
                details: err.to_string(),
            },
        )
    })?;
    let mut warnings = legacy_action_warnings(file, &user_value);
    warnings.extend(legacy_commands_table_warning(file, &user_value));
    warnings.extend(legacy_system_prefixes_warning(file, &user_value));

    let merged = merge_root(default_value, user_value);
    let merged_source = toml::to_string(&merged).map_err(|err| {
        ConfigError::new(
            file,
            ConfigErrorKind::InternalMergeError {
                details: err.to_string(),
            },
        )
    })?;

    let keymap = Keymap::from_toml_str(&merged_source)
        .map_err(|err| ConfigError::new(file, ConfigErrorKind::Keymap(err)))?;
    Ok((keymap, warnings))
}

/// Mescla a raiz do keymap — conhece as seções de
/// `default.toml`/`docs/keys.md` por nome, pra saber até que
/// profundidade mesclar tabela por tabela antes de parar e
/// substituir por inteiro (ver `merge_bindings`). Não é um merge
/// genérico de qualquer árvore TOML — um keymap tem uma forma fixa.
fn merge_root(base: toml::Value, over: toml::Value) -> toml::Value {
    let (mut base, over) = match (base, over) {
        (toml::Value::Table(base), toml::Value::Table(over)) => (base, over),
        (_, over) => return over,
    };

    for (section, over_value) in over {
        let merged = match section.as_str() {
            // Tabelas de grupos nomeados (`prefixes.go`,
            // `objects.word`, `system_prefixes.tempo`) — mais um
            // nível antes de chegar numa tecla de verdade.
            "prefixes" | "objects" | "system_prefixes" => match base.remove(&section) {
                Some(existing) => merge_group_of_groups(existing, over_value),
                None => over_value,
            },
            // `[insert]`/`[visual]`/`[system]` — key straight to a
            // leaf value. A `[commands]` table left by an old
            // keymap.toml falls in here too, but the result is
            // discarded: `RawKeymap` no longer has a `commands` field
            // to read it into (ADR 0016 §2) — `legacy_commands_table_warning`,
            // above, is what warns that it no longer does anything.
            _ => match base.remove(&section) {
                Some(existing) => merge_bindings(existing, over_value),
                None => over_value,
            },
        };
        base.insert(section, merged);
    }
    toml::Value::Table(base)
}

/// Uma tabela de grupos nomeados — `[prefixes]` (`go`, `leader`),
/// `[objects]` (`word`, `paragraph`, `whole`), `[system_prefixes]`
/// (`tempo`). Cada grupo, por sua vez, é uma tabela de tecla →
/// valor-folha, mesclada por [`merge_bindings`].
fn merge_group_of_groups(base: toml::Value, over: toml::Value) -> toml::Value {
    let (mut base, over) = match (base, over) {
        (toml::Value::Table(base), toml::Value::Table(over)) => (base, over),
        (_, over) => return over,
    };
    for (group, over_value) in over {
        let merged = match base.remove(&group) {
            Some(existing) => merge_bindings(existing, over_value),
            None => over_value,
        };
        base.insert(group, merged);
    }
    toml::Value::Table(base)
}

/// Uma tabela de tecla → valor-folha (um atalho: `"move-right"`,
/// `{ prefix = "go" }`, `{ verb = "delete" }`, `{ action = ...,
/// destructive = ... }`). **Cada valor é substituído por inteiro, nunca
/// mesclado campo a campo** — um atalho não é um objeto aberto pra
/// combinar com outro; `g = { verb = "delete" }` por cima de
/// `g = { prefix = "go" }` apaga o `prefix` e fica só com o `verb`,
/// nunca os dois juntos. Uma chave cujo valor em `over` é `false` é
/// **removida** de `base`, em vez de inserida — é como um atalho do
/// padrão deixa de existir (ver `docs/config.md`).
fn merge_bindings(base: toml::Value, over: toml::Value) -> toml::Value {
    let (mut base, over) = match (base, over) {
        (toml::Value::Table(base), toml::Value::Table(over)) => (base, over),
        (_, over) => return over,
    };
    for (key, value) in over {
        if is_removal(&value) {
            base.remove(&key);
            continue;
        }
        base.insert(key, value);
    }
    toml::Value::Table(base)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nas_keys::{Action, Binding, Key, KeyCode};
    use std::path::PathBuf;

    fn file() -> PathBuf {
        PathBuf::from("keymap.toml")
    }

    #[test]
    fn sem_arquivo_de_usuario_e_exatamente_o_padrao() {
        let (keymap, warnings) = load_keymap(&file(), None).expect("deveria carregar");
        assert_eq!(keymap, Keymap::default_keymap());
        assert!(warnings.is_empty());
    }

    #[test]
    fn sobrescreve_um_atalho_existente() {
        let (keymap, _) =
            load_keymap(&file(), Some("[visual]\nj = \"move-right\"\n")).expect("deveria carregar");
        assert_eq!(
            keymap.visual.get(&Key::char('j')),
            Some(&Binding::Action(Action::MoveRight))
        );
    }

    #[test]
    fn remove_um_atalho_do_padrao_com_false() {
        let padrao = Keymap::default_keymap();
        assert!(padrao.visual.contains_key(&Key::char('j')));

        let (keymap, _) =
            load_keymap(&file(), Some("[visual]\nj = false\n")).expect("deveria carregar");
        assert!(!keymap.visual.contains_key(&Key::char('j')));
        // o resto do padrão continua intacto.
        assert!(keymap.visual.contains_key(&Key::char('k')));
    }

    #[test]
    fn rebinds_a_universal_alt_binding_to_a_different_key() {
        // docs/decisions/0015-windows.md, amendment 2026-12-12:
        // [universal] merges like [visual]/[system] — a user
        // keymap.toml can rebind close-window off Alt+f.
        let padrao = Keymap::default_keymap();
        assert_eq!(
            padrao.universal.get(&Key::with_alt(KeyCode::Char('Q'))),
            Some(&Binding::Action(Action::CloseWindow))
        );

        let (keymap, _) = load_keymap(&file(), Some("[universal]\n\"M-z\" = \"close-window\"\n"))
            .expect("deveria carregar");
        assert_eq!(
            keymap.universal.get(&Key::alt_char('z')),
            Some(&Binding::Action(Action::CloseWindow))
        );
        // the rest of the default stays intact.
        assert_eq!(
            keymap.universal.get(&Key::alt_char('s')),
            Some(&Binding::Action(Action::OnlyWindow))
        );
    }

    #[test]
    fn replace_tables_merge_like_any_other_and_reject_misplaced_actions() {
        // docs/decisions/0017-search-and-replace.md §1: the replace
        // prompt's keys are remappable per key, like [resize].
        let (keymap, _) = load_keymap(
            &file(),
            Some("[replace]\n\"M-x\" = false\n\"M-r\" = \"replace-toggle-regex\"\n"),
        )
        .expect("should load");
        assert!(!keymap.replace.contains_key(&Key::alt_char('x')));
        assert_eq!(
            keymap.replace.get(&Key::alt_char('r')),
            Some(&nas_keys::ReplaceAction::ToggleRegex)
        );
        assert_eq!(
            keymap.replace.get(&Key::alt_char('w')),
            Some(&nas_keys::ReplaceAction::ToggleWholeWord),
            "the rest of the default stays"
        );

        let err = load_keymap(
            &file(),
            Some("[replace_step]\nx = \"replace-toggle-regex\"\n"),
        )
        .unwrap_err();
        assert!(matches!(&*err.kind, ConfigErrorKind::Keymap(_)));
    }

    #[test]
    fn remove_e_sobrescreve_ao_mesmo_tempo() {
        let (keymap, _) = load_keymap(&file(), Some("[visual]\nj = false\nz = \"move-right\"\n"))
            .expect("deveria carregar");
        assert!(!keymap.visual.contains_key(&Key::char('j')));
        assert_eq!(
            keymap.visual.get(&Key::char('z')),
            Some(&Binding::Action(Action::MoveRight))
        );
    }

    #[test]
    fn comando_inexistente_no_keymap_e_recusado() {
        let err = load_keymap(&file(), Some("[visual]\nj = \"voar\"\n")).unwrap_err();
        assert_eq!(err.file, file());
    }

    #[test]
    fn nome_antigo_de_acao_gera_aviso_mas_nao_erro() {
        let (_, warnings) = load_keymap(&file(), Some("[visual]\nl = \"prompt-goto-line\"\n"))
            .expect("nome antigo continua resolvendo");
        assert_eq!(warnings.len(), 1);
        assert!(matches!(
            &*warnings[0].kind,
            ConfigErrorKind::RenamedAction { new, .. } if new == "goto-line"
        ));

        let (_, warnings) =
            load_keymap(&file(), Some("[visual]\nl = \"goto-line\"\n")).expect("deveria carregar");
        assert!(warnings.is_empty());
    }

    #[test]
    fn leftover_system_prefixes_table_warns_but_never_errors() {
        let (keymap, warnings) = load_keymap(
            &file(),
            Some("[system_prefixes.tempo]\nn = \"checkpoint-new\"\n"),
        )
        .expect("a leftover [system_prefixes] shouldn't block loading");
        assert_eq!(warnings.len(), 1);
        assert!(matches!(
            *warnings[0].kind,
            ConfigErrorKind::SystemPrefixesTableLeftover
        ));
        assert_eq!(keymap, Keymap::default_keymap());
    }

    #[test]
    fn leftover_commands_table_in_keymap_toml_warns_but_never_errors() {
        // ADR 0016 §2: [commands] left the keymap — a table left
        // behind by an old keymap.toml is ignored when building the
        // keymap (the "j" shortcut still points at the default), and
        // only warns, never fails.
        let (keymap, warnings) = load_keymap(
            &file(),
            Some("[commands]\nmove-left = \"caractere anterior\"\n"),
        )
        .expect("a leftover [commands] shouldn't block loading");
        assert_eq!(warnings.len(), 1);
        assert!(matches!(
            *warnings[0].kind,
            ConfigErrorKind::CommandsTableLeftover
        ));
        assert_eq!(keymap, Keymap::default_keymap());

        let (_, warnings) =
            load_keymap(&file(), Some("[visual]\nj = \"move-right\"\n")).expect("should load");
        assert!(
            warnings.is_empty(),
            "no [commands] in the user's keymap.toml, so no warning at all"
        );

        let (_, warnings) = load_keymap(&file(), Some("[commands]\n")).expect("should load");
        assert!(
            warnings.is_empty(),
            "an empty [commands] isn't really a \"leftover\" table"
        );
    }

    #[test]
    fn comando_sem_atalho_depois_de_remover_a_unica_tecla_continua_na_paleta() {
        // "[prefixes.time] z = false" — exatamente como um
        // usuário removeria a única tecla de "history-delete" em
        // keymap.toml (ADR/docs/config.md). A paleta de comandos
        // (nas-term) ainda deveria listar o comando, sem atalho, e
        // conseguir executá-lo direto (ver `CatalogEntry::target`).
        let (keymap, _) =
            load_keymap(&file(), Some("[prefixes.time]\nz = false\n")).expect("deveria carregar");

        let mut machine = nas_keys::Machine::new();
        machine.set_keymap(keymap);
        let catalog = machine.command_catalog(&nas_i18n::Catalog::load("en", None).0);

        let entry = catalog
            .iter()
            .find(|entry| entry.name == "history-delete")
            .expect("history-delete deveria continuar no catálogo da paleta");
        assert!(entry.keys.is_empty(), "o único atalho foi removido");
        assert_eq!(
            entry.target,
            Some(nas_keys::CommandTarget::System(
                nas_keys::SystemAction::HistoryDelete
            )),
            "mesmo sem tecla, a paleta deveria saber executá-lo direto"
        );
    }

    #[test]
    fn remove_dentro_de_um_prefixo_aninhado() {
        let (keymap, _) =
            load_keymap(&file(), Some("[prefixes.go]\ng = false\n")).expect("deveria carregar");
        let go = keymap.prefixes.get("go").expect("prefixo go");
        assert!(!go.contains_key(&Key::char('g')));
    }

    #[test]
    fn atalho_e_substituido_por_inteiro_nunca_mesclado_campo_a_campo() {
        // No padrão, "g" é { prefix = "go" }. O usuário redefine
        // como { verb = "delete" } — deveria virar só o verbo, sem
        // nenhum traço do "prefix" original sobrevivendo junto.
        let padrao = Keymap::default_keymap();
        assert_eq!(
            padrao.visual.get(&Key::char('g')),
            Some(&Binding::Prefix("go".to_string()))
        );

        let (keymap, _) = load_keymap(&file(), Some("[visual]\ng = { verb = \"delete\" }\n"))
            .expect("deveria carregar");
        assert_eq!(
            keymap.visual.get(&Key::char('g')),
            Some(&Binding::Verb(nas_keys::Verb::Delete))
        );
    }
}

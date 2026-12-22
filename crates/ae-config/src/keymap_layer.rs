//! Applies the user's `keymap.toml` on top of the key system's own
//! keymap, passed in by the caller — only the differences, ADR 0007 §1.
//! There is no project `keymap.toml` (ADR 0007 §4): this module only
//! handles the user's layer.

use std::path::Path;

use ae_keys::Keymap;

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
/// `ae_keys::parse_action`; isto é só pro aviso de
/// `legacy_action_warnings`, nada que afete o keymap resolvido.
const LEGACY_ACTION_NAMES: &[(&str, &str)] = &[
    ("prompt-goto-line", "goto-line"),
    ("prompt-search", "search"),
];

/// Warns (never errors) when the *user's* `keymap.toml` still has a
/// `[commands]` table — since ADR 0016 §2, each command's description
/// stopped living in the keymap and moved to the interface catalog
/// (`~/.config/ae/i18n/<lang>.ftl`); the table, if it exists, is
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

/// Warns (never errors) when the user's `keymap.toml` still has a
/// `[resize]` table: the mode it was for is gone. Ignored, as above.
fn legacy_resize_warning(file: &Path, user_value: &toml::Value) -> Option<ConfigError> {
    let has_table = matches!(
        user_value.get("resize"),
        Some(toml::Value::Table(table)) if !table.is_empty()
    );
    has_table.then(|| ConfigError::new(file, ConfigErrorKind::ResizeTableLeftover))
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

/// The key system's `[former-names]` and `[changed-meaning]`
/// (crates/zigen/SPEC.md §5.15), applied to the user's keymap before it
/// is merged. A binding to a former name binds the command's name now,
/// with one warning for each name, naming the new one. A binding to a
/// name in `[changed-meaning]` can't say which command it meant: it is
/// left out, that binding alone, with a message. Both tables are the
/// key system's data: nothing here knows a command's name.
fn former_names(file: &Path, base: &toml::Value, user: &mut toml::Value) -> Vec<ConfigError> {
    let names = |table: &str| -> Vec<(String, String)> {
        base.get(table)
            .and_then(toml::Value::as_table)
            .into_iter()
            .flatten()
            .filter_map(|(old, new)| Some((old.clone(), new.as_str()?.to_string())))
            .collect()
    };
    let renames = Renames {
        former: names("former-names"),
        changed: names("changed-meaning"),
    };
    let mut renamed = Vec::new();
    let mut left_out = Vec::new();
    if let toml::Value::Table(sections) = user {
        for (section, value) in sections.iter_mut() {
            if section == "former-names" || section == "changed-meaning" {
                continue;
            }
            if let toml::Value::Table(table) = value {
                renames.apply(table, section, &mut renamed, &mut left_out);
            }
        }
    }
    renamed.sort();
    renamed.dedup();
    let renamed = renamed
        .into_iter()
        .map(|(old, new)| ConfigError::new(file, ConfigErrorKind::RenamedAction { old, new }));
    let left_out = left_out.into_iter().map(|(key, name, was)| {
        ConfigError::new(file, ConfigErrorKind::ChangedMeaning { key, name, was })
    });
    renamed.chain(left_out).collect()
}

struct Renames {
    former: Vec<(String, String)>,
    changed: Vec<(String, String)>,
}

impl Renames {
    /// Rewrites former names in a table of bindings (or of groups of
    /// them, as `[prefixes]`), and leaves out bindings to a changed
    /// name. A binding is a command's name, or a table with an
    /// `action`; any other table is a group, walked in turn.
    fn apply(
        &self,
        table: &mut toml::map::Map<String, toml::Value>,
        path: &str,
        renamed: &mut Vec<(String, String)>,
        left_out: &mut Vec<(String, String, String)>,
    ) {
        let mut drop = Vec::new();
        for (key, value) in table.iter_mut() {
            let name = match value {
                toml::Value::String(name) => name,
                toml::Value::Table(inner) => match inner.get_mut("action") {
                    Some(toml::Value::String(name)) => name,
                    Some(_) => continue,
                    None => {
                        self.apply(inner, &format!("{path}.{key}"), renamed, left_out);
                        continue;
                    }
                },
                _ => continue,
            };
            if let Some((_, was)) = self.changed.iter().find(|(changed, _)| changed == name) {
                left_out.push((format!("[{path}] {key}"), name.clone(), was.clone()));
                drop.push(key.clone());
            } else if let Some((old, new)) = self.former.iter().find(|(old, _)| old == name) {
                renamed.push((old.clone(), new.clone()));
                *name = new.clone();
            }
        }
        for key in drop {
            table.remove(&key);
        }
    }
}

/// `base` is the key system's keymap file. With no user `keymap.toml`
/// (`user_source` is `None`, the common case) the result is exactly
/// that. The second element holds the old-name warnings (above), never
/// fatal, the same shape as `theme::load_theme`.
pub(crate) fn load_keymap(
    file: &Path,
    base: &str,
    user_source: Option<&str>,
) -> Result<(Keymap, Vec<ConfigError>), ConfigError> {
    let parse_keymap = |source: &str| {
        Keymap::from_toml_str(source)
            .map_err(|err| ConfigError::new(file, ConfigErrorKind::Keymap(err)))
    };
    let parse_toml = |source: &str| {
        toml::from_str::<toml::Value>(source).map_err(|err| {
            ConfigError::new(
                file,
                ConfigErrorKind::InvalidToml {
                    details: err.to_string(),
                },
            )
        })
    };
    let Some(user_source) = user_source else {
        return Ok((parse_keymap(base)?, Vec::new()));
    };

    let default_value = parse_toml(base)?;
    let mut user_value = parse_toml(user_source)?;
    let mut warnings = legacy_action_warnings(file, &user_value);
    warnings.extend(former_names(file, &default_value, &mut user_value));
    warnings.extend(legacy_commands_table_warning(file, &user_value));
    warnings.extend(legacy_system_prefixes_warning(file, &user_value));
    warnings.extend(legacy_resize_warning(file, &user_value));

    let merged = merge_root(default_value, user_value);
    let merged_source = toml::to_string(&merged).map_err(|err| {
        ConfigError::new(
            file,
            ConfigErrorKind::InternalMergeError {
                details: err.to_string(),
            },
        )
    })?;

    Ok((parse_keymap(&merged_source)?, warnings))
}

/// Merges the root of the keymap. It knows a keymap's sections by name,
/// to tell how deep to merge table by table before stopping and
/// replacing whole values (see `merge_bindings`). Not a generic merge of
/// any TOML tree: a keymap has a fixed shape.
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
    use ae_keys::{Action, Binding, Key};
    use std::path::PathBuf;

    fn file() -> PathBuf {
        PathBuf::from("keymap.toml")
    }

    fn zigen_keymap() -> Keymap {
        Keymap::from_toml_str(zigen::KEYMAP).expect("zigen's keymap is valid")
    }

    /// The user's layer over zigen, as ae loads it.
    fn load_zigen(user_source: Option<&str>) -> Result<(Keymap, Vec<ConfigError>), ConfigError> {
        load_keymap(&file(), zigen::KEYMAP, user_source)
    }

    #[test]
    fn sem_arquivo_de_usuario_e_exatamente_o_padrao() {
        let (keymap, warnings) = load_zigen(None).expect("deveria carregar");
        assert_eq!(keymap, zigen_keymap());
        assert!(warnings.is_empty());
    }

    #[test]
    fn sobrescreve_um_atalho_existente() {
        let (keymap, _) =
            load_zigen(Some("[visual]\nj = \"move-right\"\n")).expect("deveria carregar");
        assert_eq!(
            keymap.visual.get(&Key::char('j')),
            Some(&Binding::Action(Action::MoveRight))
        );
    }

    #[test]
    fn remove_um_atalho_do_padrao_com_false() {
        let padrao = zigen_keymap();
        assert!(padrao.visual.contains_key(&Key::char('j')));

        let (keymap, _) = load_zigen(Some("[visual]\nj = false\n")).expect("deveria carregar");
        assert!(!keymap.visual.contains_key(&Key::char('j')));
        // o resto do padrão continua intacto.
        assert!(keymap.visual.contains_key(&Key::char('k')));
    }

    #[test]
    fn rebinds_a_universal_alt_binding_to_a_different_key() {
        // docs/decisions/0015-windows.md, amendment 2026-12-12:
        // [universal] merges like [visual]/[system] — a user
        // keymap.toml can give close-window an Alt key of its own.
        let padrao = zigen_keymap();
        assert_eq!(
            padrao.universal.get(&Key::alt_char('b')),
            Some(&Binding::Action(Action::SwitchBuffer))
        );

        let (keymap, _) = load_zigen(Some("[universal]\n\"M-z\" = \"close-window\"\n"))
            .expect("deveria carregar");
        assert_eq!(
            keymap.universal.get(&Key::alt_char('z')),
            Some(&Binding::Action(Action::CloseWindow))
        );
        // the rest of the default stays intact.
        assert_eq!(
            keymap.universal.get(&Key::alt_char('b')),
            Some(&Binding::Action(Action::SwitchBuffer))
        );
    }

    #[test]
    fn replace_tables_merge_like_any_other_and_reject_misplaced_actions() {
        // docs/decisions/0017-search-and-replace.md §1: the replace
        // prompt's keys are remappable per key, like [visual].
        let (keymap, _) = load_zigen(Some(
            "[replace]\n\"M-r\" = false\n\"M-x\" = \"replace-toggle-regex\"\n",
        ))
        .expect("should load");
        assert!(!keymap.replace.contains_key(&Key::alt_char('r')));
        assert_eq!(
            keymap.replace.get(&Key::alt_char('x')),
            Some(&ae_keys::ReplaceAction::ToggleRegex)
        );
        assert_eq!(
            keymap.replace.get(&Key::alt_char('w')),
            Some(&ae_keys::ReplaceAction::ToggleWholeWord),
            "the rest of the default stays"
        );

        let err = load_zigen(Some("[replace_step]\nx = \"replace-toggle-regex\"\n")).unwrap_err();
        assert!(matches!(&*err.kind, ConfigErrorKind::Keymap(_)));
    }

    #[test]
    fn remove_e_sobrescreve_ao_mesmo_tempo() {
        let (keymap, _) = load_zigen(Some("[visual]\nj = false\nz = \"move-right\"\n"))
            .expect("deveria carregar");
        assert!(!keymap.visual.contains_key(&Key::char('j')));
        assert_eq!(
            keymap.visual.get(&Key::char('z')),
            Some(&Binding::Action(Action::MoveRight))
        );
    }

    #[test]
    fn comando_inexistente_no_keymap_e_recusado() {
        let err = load_zigen(Some("[visual]\nj = \"voar\"\n")).unwrap_err();
        assert_eq!(err.file, file());
    }

    #[test]
    fn nome_antigo_de_acao_gera_aviso_mas_nao_erro() {
        let (_, warnings) = load_zigen(Some("[visual]\nl = \"prompt-goto-line\"\n"))
            .expect("nome antigo continua resolvendo");
        assert_eq!(warnings.len(), 1);
        assert!(matches!(
            &*warnings[0].kind,
            ConfigErrorKind::RenamedAction { new, .. } if new == "goto-line"
        ));

        let (_, warnings) =
            load_zigen(Some("[visual]\nl = \"goto-line\"\n")).expect("deveria carregar");
        assert!(warnings.is_empty());
    }

    /// The keymap `user_source` makes over zigen's, read with no
    /// `[changed-meaning]`: what a binding written with today's names
    /// gives.
    fn with_todays_names(user_source: &str) -> Keymap {
        let base =
            zigen::KEYMAP.replace("[changed-meaning]\nswitch-buffer = \"list-buffers\"\n", "");
        assert_ne!(
            base,
            zigen::KEYMAP,
            "the table is where this test expects it"
        );
        load_keymap(&file(), &base, Some(user_source)).unwrap().0
    }

    #[test]
    fn a_former_name_keeps_working_and_says_the_new_one_once() {
        let (keymap, warnings) = load_zigen(Some(
            "[visual]\nz = \"previous-buffer\"\nZ = \"previous-buffer\"\n\
             [prefixes.list]\nx = \"open-command-palette\"\n\
             [universal]\n\"M-n\" = { action = \"message-history\" }\n",
        ))
        .expect("former names don't refuse the file");
        assert_eq!(
            keymap,
            with_todays_names(
                "[visual]\nz = \"switch-buffer\"\nZ = \"switch-buffer\"\n\
                 [prefixes.list]\nx = \"list-commands\"\n\
                 [universal]\n\"M-n\" = { action = \"list-messages\" }\n"
            )
        );
        let said: Vec<_> = warnings
            .iter()
            .map(|w| match &*w.kind {
                ConfigErrorKind::RenamedAction { old, new } => format!("{old} -> {new}"),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            said,
            [
                "message-history -> list-messages",
                "open-command-palette -> list-commands",
                "previous-buffer -> switch-buffer",
            ],
            "one for each name, however many keys use it"
        );
    }

    #[test]
    fn the_old_switch_buffer_is_left_out_and_the_rest_applies() {
        let (keymap, warnings) = load_zigen(Some(
            "[visual]\nz = \"switch-buffer\"\ny = \"move-left\"\n\
             [prefixes.list]\nB = { action = \"switch-buffer\" }\n\
             [aliases]\nsb = \"switch-buffer\"\nw = \"save\"\n",
        ))
        .expect("one binding doesn't refuse the file");
        assert_eq!(
            keymap,
            with_todays_names("[visual]\ny = \"move-left\"\n[aliases]\nw = \"save\"\n")
        );
        let said: Vec<_> = warnings
            .iter()
            .map(|w| match &*w.kind {
                ConfigErrorKind::ChangedMeaning { key, name, was } => {
                    format!("{key}: {name} was {was}")
                }
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(said.len(), 3);
        for expected in [
            "[visual] z: switch-buffer was list-buffers",
            "[prefixes.list] B: switch-buffer was list-buffers",
            "[aliases] sb: switch-buffer was list-buffers",
        ] {
            assert!(said.contains(&expected.to_string()), "{said:?}");
        }
    }

    #[test]
    fn leftover_system_prefixes_table_warns_but_never_errors() {
        let (keymap, warnings) =
            load_zigen(Some("[system_prefixes.tempo]\nn = \"checkpoint-new\"\n"))
                .expect("a leftover [system_prefixes] shouldn't block loading");
        assert_eq!(warnings.len(), 1);
        assert!(matches!(
            *warnings[0].kind,
            ConfigErrorKind::SystemPrefixesTableLeftover
        ));
        assert_eq!(keymap, zigen_keymap());
    }

    #[test]
    fn leftover_commands_table_in_keymap_toml_warns_but_never_errors() {
        // ADR 0016 §2: [commands] left the keymap — a table left
        // behind by an old keymap.toml is ignored when building the
        // keymap (the "j" shortcut still points at the default), and
        // only warns, never fails.
        let (keymap, warnings) =
            load_zigen(Some("[commands]\nmove-left = \"caractere anterior\"\n"))
                .expect("a leftover [commands] shouldn't block loading");
        assert_eq!(warnings.len(), 1);
        assert!(matches!(
            *warnings[0].kind,
            ConfigErrorKind::CommandsTableLeftover
        ));
        assert_eq!(keymap, zigen_keymap());

        let (_, warnings) =
            load_zigen(Some("[visual]\nj = \"move-right\"\n")).expect("should load");
        assert!(
            warnings.is_empty(),
            "no [commands] in the user's keymap.toml, so no warning at all"
        );

        let (_, warnings) = load_zigen(Some("[commands]\n")).expect("should load");
        assert!(
            warnings.is_empty(),
            "an empty [commands] isn't really a \"leftover\" table"
        );
    }

    #[test]
    fn a_leftover_resize_table_warns_but_never_errors() {
        let (keymap, warnings) =
            load_zigen(Some("[resize]\nj = \"resize-shrink-width\"\n")).expect("should load");
        assert_eq!(warnings.len(), 1);
        assert!(matches!(
            *warnings[0].kind,
            ConfigErrorKind::ResizeTableLeftover
        ));
        assert_eq!(keymap, zigen_keymap());
    }

    #[test]
    fn comando_sem_atalho_depois_de_remover_a_unica_tecla_continua_na_paleta() {
        // "[prefixes.time] z = false" — exatamente como um
        // usuário removeria a única tecla de "history-delete" em
        // keymap.toml (ADR/docs/config.md). A paleta de comandos
        // (ae) ainda deveria listar o comando, sem atalho, e
        // conseguir executá-lo direto (ver `CatalogEntry::target`).
        let (keymap, _) =
            load_zigen(Some("[prefixes.time]\nz = false\n")).expect("deveria carregar");

        let zigen = ae_keys::KeySystem::load(ae_keys::KeySystemFiles {
            keymap: zigen::KEYMAP,
            groups: zigen::GROUPS,
            radicals: zigen::RADICALS,
            manual: zigen::SPEC,
        });
        let mut machine = ae_keys::Machine::new(&zigen, ae_keys::Layout::Qwerty);
        machine.set_keymap(keymap);
        let catalog = machine.command_catalog(&ae_translations::Catalog::load("en", None).0);

        let entry = catalog
            .iter()
            .find(|entry| entry.name == "history-delete")
            .expect("history-delete deveria continuar no catálogo da paleta");
        assert!(entry.keys.is_empty(), "o único atalho foi removido");
        assert_eq!(
            entry.target,
            Some(ae_keys::CommandTarget::System(
                ae_keys::SystemAction::HistoryDelete
            )),
            "mesmo sem tecla, a paleta deveria saber executá-lo direto"
        );
    }

    #[test]
    fn remove_dentro_de_um_prefixo_aninhado() {
        let (keymap, _) = load_zigen(Some("[prefixes.go]\ng = false\n")).expect("deveria carregar");
        let go = keymap.prefixes.get("go").expect("prefixo go");
        assert!(!go.contains_key(&Key::char('g')));
    }

    #[test]
    fn atalho_e_substituido_por_inteiro_nunca_mesclado_campo_a_campo() {
        // No padrão, "g" é { prefix = "go" }. O usuário redefine
        // como { verb = "delete" } — deveria virar só o verbo, sem
        // nenhum traço do "prefix" original sobrevivendo junto.
        let padrao = zigen_keymap();
        assert_eq!(
            padrao.visual.get(&Key::char('g')),
            Some(&Binding::Prefix("go".to_string()))
        );

        let (keymap, _) =
            load_zigen(Some("[visual]\ng = { verb = \"delete\" }\n")).expect("deveria carregar");
        assert_eq!(
            keymap.visual.get(&Key::char('g')),
            Some(&Binding::Verb(ae_keys::Verb::Delete))
        );
    }
}

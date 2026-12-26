//! A tabela única de opções de `config.toml` — nome, padrão e se
//! vale no projeto, tudo num lugar só (ADR 0007, Parte 2, "cada
//! opção declara, numa tabela única..."). Adicionar uma opção nova é
//! adicionar uma linha aqui — nunca espalhar `match`es por outros
//! módulos, mesmo princípio de dados declarativos que `ae-keys` já
//! segue pro keymap (ADR 0003).
//!
//! As três opções abaixo (além de `keyboard_layout`, que já existe
//! via `AE_KEYBOARD_LAYOUT`) tornam configurável um comportamento
//! que o ae **já tem**, hoje, com um valor fixo — nunca uma
//! funcionalidade nova: `Tab` já insere algo (hoje sempre um
//! caractere de tabulação); `indent_with_spaces`/`tab_width` só
//! parametrizam o quê. A régua de linha já aparece sempre;
//! `line_numbers` só deixa desligar.

use crate::config::AutoSwitch;
use crate::error::OptionProblem;
use crate::theme::ThemeName;
use crate::value::OptionValue;
use toml_edit::Item;

/// Uma opção de `config.toml`: nome, valor padrão (o que o ae já
/// faz sem nenhum arquivo), se `.ae/config.toml` (projeto) pode
/// defini-la, e como validar/converter o item TOML bruto.
pub(crate) struct OptionSpec {
    pub name: &'static str,
    pub default: OptionValue,
    pub project_allowed: bool,
    pub group: OptionGroup,
    pub kind: OptionKind,
}

/// Where an option goes in the config screen (docs/config.md, "The
/// config screen"), which shows the groups in the table's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionGroup {
    Editor,
    Screen,
    Agents,
    Keyboard,
}

/// What an option takes: what is checked when it is read, and how the
/// config screen changes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptionKind {
    Switch,
    Choice(Choice),
    /// A whole number, both ends included.
    Number {
        min: i64,
        max: i64,
        unit: Unit,
    },
    List,
}

/// One of a few names.
#[derive(Debug, Clone)]
pub struct Choice {
    pub values: Vec<&'static str>,
    unknown: fn(String) -> OptionProblem,
}

impl PartialEq for Choice {
    fn eq(&self, other: &Self) -> bool {
        self.values == other.values
    }
}

impl Eq for Choice {}

/// What a number counts, for showing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    None,
    Seconds,
    Percent,
}

fn number(min: i64, max: i64, unit: Unit) -> OptionKind {
    OptionKind::Number { min, max, unit }
}

fn choice(values: Vec<&'static str>, unknown: fn(String) -> OptionProblem) -> OptionKind {
    OptionKind::Choice(Choice { values, unknown })
}

impl OptionKind {
    /// Whether an option of this kind can be `value`.
    pub fn check(&self, value: &OptionValue) -> Result<(), OptionProblem> {
        match (self, value) {
            (OptionKind::Switch, OptionValue::Bool(_)) => Ok(()),
            (OptionKind::Switch, _) => Err(OptionProblem::ExpectedBool),
            (OptionKind::List, OptionValue::List(_)) => Ok(()),
            (OptionKind::List, _) => Err(OptionProblem::ExpectedStringList),
            (OptionKind::Number { min, max, .. }, OptionValue::Int(value)) => {
                let (value, min, max) = (*value, *min, *max);
                if (min..=max).contains(&value) {
                    Ok(())
                } else {
                    Err(OptionProblem::IntOutOfRange { value, min, max })
                }
            }
            (OptionKind::Number { .. }, _) => Err(OptionProblem::ExpectedInt),
            (OptionKind::Choice(choice), OptionValue::Str(value)) => {
                if choice.values.contains(&value.as_str()) {
                    Ok(())
                } else {
                    Err((choice.unknown)(value.clone()))
                }
            }
            (OptionKind::Choice(_), _) => Err(OptionProblem::ExpectedString),
        }
    }
}

impl OptionSpec {
    /// The value of a TOML item, checked.
    pub(crate) fn parse(&self, item: &Item) -> Result<OptionValue, OptionProblem> {
        let wrong_type = match &self.kind {
            OptionKind::Switch => OptionProblem::ExpectedBool,
            OptionKind::Number { .. } => OptionProblem::ExpectedInt,
            OptionKind::Choice(_) => OptionProblem::ExpectedString,
            OptionKind::List => OptionProblem::ExpectedStringList,
        };
        let value = OptionValue::of(item).ok_or(wrong_type)?;
        self.kind.check(&value)?;
        Ok(value)
    }
}

/// A tabela única — uma função, não uma `const`, porque o valor
/// padrão de `keyboard_layout` precisa de uma `String` alocada (TOML
/// não distingue `&'static str` de `String`; `OptionValue` só tem um
/// jeito de guardar texto). O custo de montar isto de novo a cada
/// chamada é irrelevante — configuração carrega uma vez na abertura
/// do ae, nunca em laço.
pub(crate) fn options() -> Vec<OptionSpec> {
    vec![
        OptionSpec {
            name: "tab_width",
            default: OptionValue::Int(4),
            project_allowed: true,
            group: OptionGroup::Editor,
            kind: number(1, 16, Unit::None),
        },
        OptionSpec {
            name: "indent_with_spaces",
            default: OptionValue::Bool(false),
            project_allowed: true,
            group: OptionGroup::Editor,
            kind: OptionKind::Switch,
        },
        // Quebra de linha visual (docs/decisions/0011-quebra-de-linha.md)
        // — mesma razão de `syntax`/`line_numbers`: como o texto aparece
        // pra quem está editando, não uma convenção do projeto.
        OptionSpec {
            name: "wrap",
            default: OptionValue::Str("auto".to_string()),
            project_allowed: false,
            group: OptionGroup::Editor,
            kind: choice(AutoSwitch::NAMES.to_vec(), |value| {
                OptionProblem::UnknownWrapValue { value }
            }),
        },
        OptionSpec {
            name: "line_numbers",
            default: OptionValue::Bool(true),
            project_allowed: false,
            group: OptionGroup::Editor,
            kind: OptionKind::Switch,
        },
        // Destaque de sintaxe (docs/decisions/0010-destaque-de-sintaxe.md)
        // — sobre quem está editando, não sobre o projeto, mesma razão de
        // `line_numbers`: por isso `project_allowed: false`.
        OptionSpec {
            name: "syntax",
            default: OptionValue::Bool(true),
            project_allowed: false,
            group: OptionGroup::Editor,
            kind: OptionKind::Switch,
        },
        // The built-in theme `theme.toml` goes over (docs/fossa.md, "The
        // code") — about whoever is looking at the screen, not the
        // project.
        OptionSpec {
            name: "theme",
            default: OptionValue::Str("fossa".to_string()),
            project_allowed: false,
            group: OptionGroup::Screen,
            kind: choice(ThemeName::NAMES.to_vec(), |value| {
                OptionProblem::UnknownTheme { value }
            }),
        },
        // Dim inactive windows' text/syntax/gutter so the active one
        // is obvious with several on screen (docs/decisions/0015-
        // windows.md, active-window-style amendment) — about how the
        // editor looks to whoever's using it, not the project, same
        // reason as `syntax`/`wrap`. The inactive status line's own
        // dark bar stays regardless of this option.
        OptionSpec {
            name: "dim_inactive_windows",
            default: OptionValue::Bool(true),
            project_allowed: false,
            group: OptionGroup::Screen,
            kind: OptionKind::Switch,
        },
        // How the line under each window is drawn (docs/fossa.md, "The
        // modeline") — about the terminal and whoever is looking at it,
        // not the project.
        OptionSpec {
            name: "modeline_arrow",
            default: OptionValue::Str("auto".to_string()),
            project_allowed: false,
            group: OptionGroup::Screen,
            kind: choice(AutoSwitch::NAMES.to_vec(), |value| {
                OptionProblem::UnknownWrapValue { value }
            }),
        },
        OptionSpec {
            name: "spinner",
            default: OptionValue::Bool(true),
            project_allowed: false,
            group: OptionGroup::Screen,
            kind: OptionKind::Switch,
        },
        // The start screen drawn over the empty buffer when ae opens
        // with no file (docs/keys.md, "Start screen") — about whoever
        // is using the editor, not the project.
        OptionSpec {
            name: "start_screen",
            default: OptionValue::Bool(true),
            project_allowed: false,
            group: OptionGroup::Screen,
            kind: OptionKind::Switch,
        },
        // *scratch* from startup, as in Emacs — about whoever is using
        // the editor, not the project.
        OptionSpec {
            name: "scratch_at_start",
            default: OptionValue::Bool(true),
            project_allowed: false,
            group: OptionGroup::Screen,
            kind: OptionKind::Switch,
        },
        // The size of a floating window, in percent of the windows'
        // area (docs/decisions/
        // 0026-placement-notifications-scratchpad.md §4) — about
        // whoever is using the editor, not the project.
        OptionSpec {
            name: "scratchpad_width",
            default: OptionValue::Int(60),
            project_allowed: false,
            group: OptionGroup::Screen,
            kind: number(20, 100, Unit::Percent),
        },
        OptionSpec {
            name: "scratchpad_height",
            default: OptionValue::Int(60),
            project_allowed: false,
            group: OptionGroup::Screen,
            kind: number(20, 100, Unit::Percent),
        },
        // Whether the history keeps what you ask of an agent
        // (docs/observacao.md) — yours to say, not a project's.
        OptionSpec {
            name: "record_prompts",
            default: OptionValue::Bool(true),
            project_allowed: false,
            group: OptionGroup::Agents,
            kind: OptionKind::Switch,
        },
        OptionSpec {
            name: "desktop_notifications",
            default: OptionValue::Str("auto".to_string()),
            project_allowed: false,
            group: OptionGroup::Agents,
            kind: choice(AutoSwitch::NAMES.to_vec(), |value| {
                OptionProblem::UnknownWrapValue { value }
            }),
        },
        // Notifications (docs/decisions/
        // 0026-placement-notifications-scratchpad.md §3) — about
        // whoever is using the editor, not the project.
        OptionSpec {
            name: "notification_seconds",
            default: OptionValue::Int(5),
            project_allowed: false,
            group: OptionGroup::Agents,
            kind: number(1, 60, Unit::Seconds),
        },
        OptionSpec {
            name: "notification_allow",
            default: OptionValue::List(Vec::new()),
            project_allowed: false,
            group: OptionGroup::Agents,
            kind: OptionKind::List,
        },
        OptionSpec {
            name: "keyboard_layout",
            default: OptionValue::Str("qwerty".to_string()),
            project_allowed: false,
            group: OptionGroup::Keyboard,
            kind: choice(ae_keys::Layout::names(), |value| {
                OptionProblem::UnknownKeyboardLayout { value }
            }),
        },
        // Qual catálogo de interface usar (docs/decisions/0016-i18n.md)
        // — sobre quem está editando, não sobre o projeto, mesma razão
        // de `wrap`/`syntax`. Vazio por padrão: "nenhuma escolha
        // explícita", pra que `ae_translations::resolve_language` ainda tente
        // o locale do sistema antes de cair pro inglês (`Config::
        // language` documenta isso).
        OptionSpec {
            name: "language",
            default: OptionValue::Str(String::new()),
            project_allowed: false,
            group: OptionGroup::Keyboard,
            kind: choice(ae_translations::supported_languages(), |value| {
                OptionProblem::UnknownLanguage { value }
            }),
        },
    ]
}

pub(crate) fn names() -> Vec<&'static str> {
    options().iter().map(|spec| spec.name).collect()
}

pub(crate) fn find(name: &str) -> Option<OptionSpec> {
    options().into_iter().find(|spec| spec.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_default_is_a_value_its_option_takes() {
        for option in options() {
            // "" is no choice at all (`Config::language`).
            if option.name != "language" {
                let checked = option.kind.check(&option.default);
                assert!(checked.is_ok(), "{}: {checked:?}", option.name);
            }
        }
    }

    #[test]
    fn the_options_of_a_group_are_together() {
        let mut groups: Vec<OptionGroup> = options().iter().map(|option| option.group).collect();
        groups.dedup();
        let once = groups.len();
        groups.sort_by_key(|group| *group as usize);
        groups.dedup();
        assert_eq!(groups.len(), once);
    }

    #[test]
    fn every_name_a_choice_offers_is_one_the_config_knows() {
        for name in ae_keys::Layout::names() {
            assert!(ae_keys::Layout::from_name(name).is_some());
        }
        for name in ThemeName::NAMES {
            assert!(ThemeName::from_name(name).is_some());
        }
        for name in AutoSwitch::NAMES {
            assert!(AutoSwitch::from_name(name).is_some());
        }
    }
}

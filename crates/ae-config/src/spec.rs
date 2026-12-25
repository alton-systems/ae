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

use crate::error::OptionProblem;
use crate::value::OptionValue;
use toml_edit::Item;

/// Uma opção de `config.toml`: nome, valor padrão (o que o ae já
/// faz sem nenhum arquivo), se `.ae/config.toml` (projeto) pode
/// defini-la, e como validar/converter o item TOML bruto.
pub(crate) struct OptionSpec {
    pub name: &'static str,
    pub default: OptionValue,
    pub project_allowed: bool,
    pub parse: fn(&Item) -> Result<OptionValue, OptionProblem>,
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
            name: "keyboard_layout",
            default: OptionValue::Str("qwerty".to_string()),
            project_allowed: false,
            parse: parse_keyboard_layout,
        },
        OptionSpec {
            name: "tab_width",
            default: OptionValue::Int(4),
            project_allowed: true,
            parse: parse_tab_width,
        },
        OptionSpec {
            name: "indent_with_spaces",
            default: OptionValue::Bool(false),
            project_allowed: true,
            parse: parse_bool,
        },
        OptionSpec {
            name: "line_numbers",
            default: OptionValue::Bool(true),
            project_allowed: false,
            parse: parse_bool,
        },
        // Destaque de sintaxe (docs/decisions/0010-destaque-de-sintaxe.md)
        // — sobre quem está editando, não sobre o projeto, mesma razão de
        // `line_numbers`: por isso `project_allowed: false`.
        OptionSpec {
            name: "syntax",
            default: OptionValue::Bool(true),
            project_allowed: false,
            parse: parse_bool,
        },
        // Quebra de linha visual (docs/decisions/0011-quebra-de-linha.md)
        // — mesma razão de `syntax`/`line_numbers`: como o texto aparece
        // pra quem está editando, não uma convenção do projeto.
        OptionSpec {
            name: "wrap",
            default: OptionValue::Str("auto".to_string()),
            project_allowed: false,
            parse: parse_auto_switch,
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
            parse: parse_language,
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
            parse: parse_bool,
        },
        // The start screen drawn over the empty buffer when ae opens
        // with no file (docs/keys.md, "Start screen") — about whoever
        // is using the editor, not the project.
        OptionSpec {
            name: "start_screen",
            default: OptionValue::Bool(true),
            project_allowed: false,
            parse: parse_bool,
        },
        // *scratch* from startup, as in Emacs — about whoever is using
        // the editor, not the project.
        OptionSpec {
            name: "scratch_at_start",
            default: OptionValue::Bool(true),
            project_allowed: false,
            parse: parse_bool,
        },
        // Notifications (docs/decisions/
        // 0026-placement-notifications-scratchpad.md §3) — about
        // whoever is using the editor, not the project.
        OptionSpec {
            name: "notification_seconds",
            default: OptionValue::Int(5),
            project_allowed: false,
            parse: parse_notification_seconds,
        },
        OptionSpec {
            name: "notification_allow",
            default: OptionValue::List(Vec::new()),
            project_allowed: false,
            parse: parse_string_list,
        },
        OptionSpec {
            name: "desktop_notifications",
            default: OptionValue::Str("auto".to_string()),
            project_allowed: false,
            parse: parse_auto_switch,
        },
        // How the line under each window is drawn (docs/fossa.md, "The
        // modeline") — about the terminal and whoever is looking at it,
        // not the project.
        OptionSpec {
            name: "modeline_arrow",
            default: OptionValue::Str("auto".to_string()),
            project_allowed: false,
            parse: parse_auto_switch,
        },
        OptionSpec {
            name: "spinner",
            default: OptionValue::Bool(true),
            project_allowed: false,
            parse: parse_bool,
        },
        // Whether the history keeps what you ask of an agent
        // (docs/observacao.md) — yours to say, not a project's.
        OptionSpec {
            name: "record_prompts",
            default: OptionValue::Bool(true),
            project_allowed: false,
            parse: parse_bool,
        },
        // The size of a floating window, in percent of the windows'
        // area (docs/decisions/
        // 0026-placement-notifications-scratchpad.md §4) — about
        // whoever is using the editor, not the project.
        OptionSpec {
            name: "scratchpad_width",
            default: OptionValue::Int(60),
            project_allowed: false,
            parse: parse_floating_size,
        },
        OptionSpec {
            name: "scratchpad_height",
            default: OptionValue::Int(60),
            project_allowed: false,
            parse: parse_floating_size,
        },
    ]
}

pub(crate) fn names() -> Vec<&'static str> {
    options().iter().map(|spec| spec.name).collect()
}

pub(crate) fn find(name: &str) -> Option<OptionSpec> {
    options().into_iter().find(|spec| spec.name == name)
}

fn parse_bool(item: &Item) -> Result<OptionValue, OptionProblem> {
    item.as_bool()
        .map(OptionValue::Bool)
        .ok_or(OptionProblem::ExpectedBool)
}

fn parse_string_list(item: &Item) -> Result<OptionValue, OptionProblem> {
    let strings = item.as_array().and_then(|array| {
        array
            .iter()
            .map(|value| value.as_str().map(str::to_string))
            .collect::<Option<Vec<String>>>()
    });
    strings
        .map(OptionValue::List)
        .ok_or(OptionProblem::ExpectedStringList)
}

fn parse_int(item: &Item, min: i64, max: i64) -> Result<OptionValue, OptionProblem> {
    let value = item.as_integer().ok_or(OptionProblem::ExpectedInt)?;
    if !(min..=max).contains(&value) {
        return Err(OptionProblem::IntOutOfRange { value, min, max });
    }
    Ok(OptionValue::Int(value))
}

fn parse_tab_width(item: &Item) -> Result<OptionValue, OptionProblem> {
    parse_int(item, 1, 16)
}

fn parse_notification_seconds(item: &Item) -> Result<OptionValue, OptionProblem> {
    parse_int(item, 1, 60)
}

fn parse_floating_size(item: &Item) -> Result<OptionValue, OptionProblem> {
    parse_int(item, 20, 100)
}

fn parse_keyboard_layout(item: &Item) -> Result<OptionValue, OptionProblem> {
    let value = item.as_str().ok_or(OptionProblem::ExpectedString)?;
    if ae_keys::Layout::from_name(value).is_none() {
        return Err(OptionProblem::UnknownKeyboardLayout {
            value: value.to_string(),
        });
    }
    Ok(OptionValue::Str(value.to_string()))
}

fn parse_auto_switch(item: &Item) -> Result<OptionValue, OptionProblem> {
    let value = item.as_str().ok_or(OptionProblem::ExpectedString)?;
    if crate::config::AutoSwitch::from_name(value).is_none() {
        return Err(OptionProblem::UnknownWrapValue {
            value: value.to_string(),
        });
    }
    Ok(OptionValue::Str(value.to_string()))
}

fn parse_language(item: &Item) -> Result<OptionValue, OptionProblem> {
    let value = item.as_str().ok_or(OptionProblem::ExpectedString)?;
    if !ae_translations::supported_languages().contains(&value) {
        return Err(OptionProblem::UnknownLanguage {
            value: value.to_string(),
        });
    }
    Ok(OptionValue::Str(value.to_string()))
}

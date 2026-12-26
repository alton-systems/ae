use std::fmt;
use std::path::{Path, PathBuf};

/// Um erro de configuração, sempre com onde ele aconteceu — nunca só
/// "chave inválida" sem dizer em qual arquivo e onde (ADR 0007 §3).
#[derive(Debug)]
pub struct ConfigError {
    pub file: PathBuf,
    /// 1-indexada; `None` quando o erro não é sobre uma posição
    /// específica no arquivo (ex.: o arquivo inteiro não é TOML
    /// válido e o parser não localizou onde).
    pub line: Option<usize>,
    pub column: Option<usize>,
    /// Boxed so `Result<_, ConfigError>` stays small — `ConfigErrorKind`
    /// (bigger since it wraps `ae_keys::KeymapError`) would otherwise
    /// make every one of this crate's `Result`s pay for the rare
    /// biggest variant (`clippy::result_large_err`).
    pub kind: Box<ConfigErrorKind>,
    /// Um nome parecido, quando a chave desconhecida lembra uma
    /// válida — ver `crate::suggest`.
    pub suggestion: Option<String>,
}

impl ConfigError {
    /// A warning to tell only the first time, and the name ae
    /// remembers it under: the user who read it once needs it no more,
    /// and the binding it is about is right.
    pub fn told_once(&self) -> Option<&'static str> {
        match *self.kind {
            ConfigErrorKind::SwitchBufferNow => Some("switch-buffer-now"),
            _ => None,
        }
    }

    pub fn new(file: impl Into<PathBuf>, kind: ConfigErrorKind) -> Self {
        ConfigError {
            file: file.into(),
            line: None,
            column: None,
            kind: Box::new(kind),
            suggestion: None,
        }
    }

    pub fn at(file: impl Into<PathBuf>, line: usize, column: usize, kind: ConfigErrorKind) -> Self {
        ConfigError {
            file: file.into(),
            line: Some(line),
            column: Some(column),
            kind: Box::new(kind),
            suggestion: None,
        }
    }

    pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self {
        self.suggestion = Some(suggestion.into());
        self
    }

    /// The interface catalog key for this error
    /// (docs/decisions/0016-i18n.md §2) — paired with
    /// [`ConfigError::catalog_args`] by whichever call site renders
    /// this to a human (`ae --check-config`), instead of
    /// [`ConfigError`]'s own English-only `Display`. A suggestion
    /// (`self.suggestion`), if any, isn't part of this — it's its own
    /// `config-error-suggestion` key, appended separately, since it
    /// can accompany any kind.
    pub fn catalog_key(&self) -> &'static str {
        self.kind.catalog_key()
    }

    /// The Fluent placeables [`ConfigError::catalog_key`]'s message
    /// needs.
    pub fn catalog_args(&self) -> Vec<(&'static str, ae_translations::FluentValue<'static>)> {
        self.kind.catalog_args()
    }
}

/// English-only, for `tracing` logs and test assertions — never shown
/// to a user directly (docs/decisions/0016-i18n.md §2). A human-
/// facing render goes through [`ConfigError::catalog_key`]/
/// [`ConfigError::catalog_args`] instead.
impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.file.display())?;
        if let (Some(line), Some(column)) = (self.line, self.column) {
            write!(f, ":{line}:{column}")?;
        }
        write!(f, ": {}", self.kind)?;
        if let Some(suggestion) = &self.suggestion {
            write!(f, " (did you mean {suggestion:?}?)")?;
        }
        Ok(())
    }
}

impl std::error::Error for ConfigError {}

/// O que deu errado — nunca só uma `String` livre (ADR
/// docs/decisions/0016-i18n.md §2/§5): cada variante tem sua própria
/// chave de catálogo (`catalog_key`), pra que `ae --check-config`
/// mostre isto traduzido em vez do inglês de `Display`.
#[derive(Debug)]
pub enum ConfigErrorKind {
    /// Um arquivo (`config.toml`, `theme.toml`, ou o `keymap.toml` do
    /// usuário antes de mesclar com o padrão) não é TOML válido —
    /// `details` é o texto do erro do parser (`toml`/`toml_edit`), já
    /// em inglês.
    InvalidToml { details: String },
    /// The commonest of those: a key with nothing after its `=`, which
    /// the parser describes as a string it didn't find.
    MissingValue,
    /// `config.toml`: uma chave que `crate::spec::OPTIONS` não
    /// conhece — `crate::suggest` pode anexar um `ConfigError::suggestion`
    /// à parte.
    UnknownKey { key: String },
    /// `config.toml`: uma opção válida, mas que só vale na camada do
    /// usuário, usada em `.ae/config.toml` (projeto) — ADR 0007 §4.
    ProjectOnlyOption { key: String },
    /// `config.toml`: o valor de `key` não passou na validação da
    /// própria opção (`crate::spec::OptionSpec::parse`) —
    /// `problem` é o motivo, comum a mais de uma opção (ex.:
    /// `OptionProblem::ExpectedBool` vale pra `indent_with_spaces`,
    /// `line_numbers` e `syntax`), então só quem já sabe a chave
    /// (`toml_parse::parse_config_toml`) consegue completá-la aqui.
    Option { key: String, problem: OptionProblem },
    /// A `[[window_rule]]` that isn't right, or, as a warning, one that
    /// can never match (`crate::window_rules`).
    WindowRule(WindowRuleProblem),
    /// Falha de E/S real lendo um arquivo que existe (sem permissão,
    /// etc.) — nunca "o arquivo não existe", que não é erro
    /// (`crate::loader::read_if_exists`).
    ReadFailed { details: String },
    /// Falha interna montando o keymap mesclado de volta em texto —
    /// não deveria acontecer na prática; existe só porque
    /// `toml::to_string` devolve `Result`.
    InternalMergeError { details: String },
    /// O `keymap.toml` mesclado não é um keymap válido —
    /// `ae_keys::KeymapError` já tem sua própria `catalog_key`/
    /// `catalog_args` (docs/decisions/0016-i18n.md §2); esta variante
    /// só repassa, nunca duplica as chaves.
    Keymap(ae_keys::KeymapError),
    /// `keymap.toml` do usuário ainda tem uma tabela `[commands]`
    /// (ADR 0016 §2) — ignorada ao montar o keymap, nunca erro; só um
    /// aviso (`crate::keymap_layer::legacy_commands_table_warning`).
    CommandsTableLeftover,
    /// The user's `keymap.toml` still has a `[system_prefixes]` table
    /// (the old `Ctrl+t` prefix): ignored, never an error — the history
    /// keys moved to `[prefixes.time]`, `@`
    /// (`crate::keymap_layer::legacy_system_prefixes_warning`).
    SystemPrefixesTableLeftover,
    /// The user's `keymap.toml` still has a `[resize]` table: ignored,
    /// never an error — the resize mode is gone, `# +`/`# -` resize
    /// (`crate::keymap_layer::legacy_resize_warning`).
    ResizeTableLeftover,
    /// `keymap.toml` do usuário ainda usa um nome antigo de ação
    /// (docs/decisions/0013-linha-de-comando.md) — aviso, nunca erro
    /// (`crate::keymap_layer::legacy_action_warnings`).
    RenamedAction { old: String, new: String },
    /// The user's `keymap.toml` binds `switch-buffer`, which was the
    /// buffer list and is now `Alt+b`'s command: it takes the new
    /// meaning. A warning, never an error, and told only once
    /// ([`ConfigError::told_once`]).
    SwitchBufferNow,
    /// `theme.toml`: a raiz do documento não é uma tabela.
    ExpectedTableAtRoot,
    /// `theme.toml`: um escopo que `crate::theme::SCOPE_KEYS` não
    /// conhece.
    UnknownThemeScope { scope: String },
    /// `theme.toml`: o valor de um escopo não é uma tabela de estilo.
    ExpectedStyleTable { scope: String },
    /// `theme.toml`: um campo de estilo que não é `fg`/`bold`/
    /// `italic`/`underline`.
    UnknownStyleField { scope: String, field: String },
    /// `theme.toml`: `<scope>.fg` não é um texto.
    ExpectedColorText { scope: String, field: String },
    /// `theme.toml`: `<scope>.<field>` (`bold`/`italic`/`underline`)
    /// não é um booleano.
    ExpectedStyleBool { scope: String, field: String },
    /// `theme.toml`: `<scope>.<field>` (`fg`/`bg`) isn't `"#RRGGBB"`.
    InvalidHexColor {
        scope: String,
        field: String,
        value: String,
    },
    /// `theme.toml`: um escopo usa uma das cores reservadas pra
    /// estado (ADR 0010 §4) — aviso, nunca erro
    /// (`crate::theme::load_theme`).
    ReservedColor { scope: String, hex: String },
}

impl ConfigErrorKind {
    pub fn catalog_key(&self) -> &'static str {
        match self {
            ConfigErrorKind::InvalidToml { .. } => "config-error-invalid-toml",
            ConfigErrorKind::MissingValue => "config-error-missing-value",
            ConfigErrorKind::UnknownKey { .. } => "config-error-unknown-key",
            ConfigErrorKind::ProjectOnlyOption { .. } => "config-error-project-only-option",
            ConfigErrorKind::Option { problem, .. } => problem.catalog_key(),
            ConfigErrorKind::WindowRule(problem) => problem.catalog_key(),
            ConfigErrorKind::ReadFailed { .. } => "config-error-read-failed",
            ConfigErrorKind::InternalMergeError { .. } => "config-error-internal-merge-error",
            ConfigErrorKind::Keymap(err) => err.catalog_key(),
            ConfigErrorKind::CommandsTableLeftover => "config-error-commands-table-leftover",
            ConfigErrorKind::SystemPrefixesTableLeftover => {
                "config-error-system-prefixes-table-leftover"
            }
            ConfigErrorKind::ResizeTableLeftover => "config-error-resize-table-leftover",
            ConfigErrorKind::RenamedAction { .. } => "config-error-renamed-action",
            ConfigErrorKind::SwitchBufferNow => "config-error-switch-buffer-now",
            ConfigErrorKind::ExpectedTableAtRoot => "config-error-expected-table-at-root",
            ConfigErrorKind::UnknownThemeScope { .. } => "config-error-unknown-theme-scope",
            ConfigErrorKind::ExpectedStyleTable { .. } => "config-error-expected-style-table",
            ConfigErrorKind::UnknownStyleField { .. } => "config-error-unknown-style-field",
            ConfigErrorKind::ExpectedColorText { .. } => "config-error-expected-color-text",
            ConfigErrorKind::ExpectedStyleBool { .. } => "config-error-expected-style-bool",
            ConfigErrorKind::InvalidHexColor { .. } => "config-error-invalid-hex-color",
            ConfigErrorKind::ReservedColor { .. } => "config-error-reserved-color",
        }
    }

    pub fn catalog_args(&self) -> Vec<(&'static str, ae_translations::FluentValue<'static>)> {
        match self {
            ConfigErrorKind::InvalidToml { details } => vec![("details", details.clone().into())],
            ConfigErrorKind::MissingValue => vec![],
            ConfigErrorKind::UnknownKey { key } => vec![("key", key.clone().into())],
            ConfigErrorKind::ProjectOnlyOption { key } => vec![("key", key.clone().into())],
            ConfigErrorKind::Option { key, problem } => {
                let mut args = vec![("key", key.clone().into())];
                args.extend(problem.catalog_args());
                args
            }
            ConfigErrorKind::WindowRule(problem) => problem.catalog_args(),
            ConfigErrorKind::ReadFailed { details } => vec![("details", details.clone().into())],
            ConfigErrorKind::InternalMergeError { details } => {
                vec![("details", details.clone().into())]
            }
            ConfigErrorKind::Keymap(err) => err.catalog_args(),
            ConfigErrorKind::CommandsTableLeftover => vec![],
            ConfigErrorKind::SystemPrefixesTableLeftover => vec![],
            ConfigErrorKind::ResizeTableLeftover => vec![],
            ConfigErrorKind::RenamedAction { old, new } => {
                vec![("old", old.clone().into()), ("new", new.clone().into())]
            }
            ConfigErrorKind::SwitchBufferNow => vec![],
            ConfigErrorKind::ExpectedTableAtRoot => vec![],
            ConfigErrorKind::UnknownThemeScope { scope } => vec![("scope", scope.clone().into())],
            ConfigErrorKind::ExpectedStyleTable { scope } => vec![("scope", scope.clone().into())],
            ConfigErrorKind::UnknownStyleField { scope, field } => vec![
                ("scope", scope.clone().into()),
                ("field", field.clone().into()),
            ],
            ConfigErrorKind::ExpectedColorText { scope, field } => vec![
                ("scope", scope.clone().into()),
                ("field", field.clone().into()),
            ],
            ConfigErrorKind::ExpectedStyleBool { scope, field } => vec![
                ("scope", scope.clone().into()),
                ("field", field.clone().into()),
            ],
            ConfigErrorKind::InvalidHexColor {
                scope,
                field,
                value,
            } => vec![
                ("scope", scope.clone().into()),
                ("field", field.clone().into()),
                ("value", value.clone().into()),
            ],
            ConfigErrorKind::ReservedColor { scope, hex } => {
                vec![("scope", scope.clone().into()), ("hex", hex.clone().into())]
            }
        }
    }
}

impl fmt::Display for ConfigErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigErrorKind::InvalidToml { details } => write!(f, "invalid TOML: {details}"),
            ConfigErrorKind::MissingValue => write!(f, "expected a value after ="),
            ConfigErrorKind::UnknownKey { key } => write!(f, "unknown key: {key:?}"),
            ConfigErrorKind::ProjectOnlyOption { key } => write!(
                f,
                "option {key:?} is only valid in the user configuration, not in the project"
            ),
            ConfigErrorKind::Option { key, problem } => write!(f, "{key}: {problem}"),
            ConfigErrorKind::WindowRule(problem) => write!(f, "{problem}"),
            ConfigErrorKind::ReadFailed { details } => write!(f, "couldn't read: {details}"),
            ConfigErrorKind::InternalMergeError { details } => {
                write!(f, "internal error combining the keymap: {details}")
            }
            ConfigErrorKind::Keymap(err) => write!(f, "{err}"),
            ConfigErrorKind::CommandsTableLeftover => write!(
                f,
                "[commands] is no longer read from here — command descriptions now come \
                 from ~/.config/ae/i18n/<lang>.ftl (docs/decisions/0016-i18n.md)"
            ),
            ConfigErrorKind::SystemPrefixesTableLeftover => write!(
                f,
                "[system_prefixes] is no longer read — the history keys moved from Ctrl+t \
                 to [prefixes.time], opened by \"@\""
            ),
            ConfigErrorKind::ResizeTableLeftover => write!(
                f,
                "[resize] is no longer read — the resize mode is gone; \"# +\" and \
                 \"# -\" resize a window"
            ),
            ConfigErrorKind::RenamedAction { old, new } => {
                write!(f, "old name {old:?}, use {new:?}")
            }
            ConfigErrorKind::SwitchBufferNow => write!(
                f,
                "switch-buffer now switches to the previous buffer; the list is list-buffers"
            ),
            ConfigErrorKind::ExpectedTableAtRoot => write!(f, "expected a table at the root"),
            ConfigErrorKind::UnknownThemeScope { scope } => write!(
                f,
                "unknown theme scope: {scope:?} (see docs/decisions/0010-destaque-de-sintaxe.md)"
            ),
            ConfigErrorKind::ExpectedStyleTable { scope } => {
                write!(
                    f,
                    "{scope}: expected a style table (fg/bold/italic/underline/reverse)"
                )
            }
            ConfigErrorKind::UnknownStyleField { scope, field } => write!(
                f,
                "{scope}.{field}: unknown style field (use fg, bg, bold, italic, underline or reverse)"
            ),
            ConfigErrorKind::ExpectedColorText { scope, field } => {
                write!(f, "{scope}.{field}: expected a string")
            }
            ConfigErrorKind::ExpectedStyleBool { scope, field } => {
                write!(f, "{scope}.{field}: expected a boolean")
            }
            ConfigErrorKind::InvalidHexColor {
                scope,
                field,
                value,
            } => write!(
                f,
                "{scope}.{field}: expected a color in \"#RRGGBB\" format, got {value:?}"
            ),
            ConfigErrorKind::ReservedColor { scope, hex } => write!(
                f,
                "theme scope {scope:?} uses a color reserved for state (#{hex}) — see \
                 docs/decisions/0010-destaque-de-sintaxe.md §4"
            ),
        }
    }
}

/// O que deu errado com o valor de uma opção *específica* de
/// `config.toml` — sem saber qual opção: `crate::spec`'s `parse`
/// functions validam mais de uma opção cada (`parse_bool` vale pra
/// `indent_with_spaces`/`line_numbers`/`syntax`), então não sabem a
/// chave sozinhas. `ConfigErrorKind::Option` é quem completa isso,
/// uma vez que `toml_parse::parse_config_toml` já sabe qual chave
/// estava sendo validada.
#[derive(Debug)]
pub enum OptionProblem {
    ExpectedBool,
    ExpectedInt,
    IntOutOfRange { value: i64, min: i64, max: i64 },
    ExpectedString,
    ExpectedStringList,
    UnknownKeyboardLayout { value: String },
    UnknownWrapValue { value: String },
    UnknownLanguage { value: String },
    UnknownTheme { value: String },
}

impl OptionProblem {
    pub fn catalog_key(&self) -> &'static str {
        match self {
            OptionProblem::ExpectedBool => "config-error-expected-bool",
            OptionProblem::ExpectedInt => "config-error-expected-int",
            OptionProblem::IntOutOfRange { .. } => "config-error-int-out-of-range",
            OptionProblem::ExpectedString => "config-error-expected-string",
            OptionProblem::ExpectedStringList => "config-error-expected-string-list",
            OptionProblem::UnknownKeyboardLayout { .. } => "config-error-unknown-keyboard-layout",
            OptionProblem::UnknownWrapValue { .. } => "config-error-unknown-wrap-value",
            OptionProblem::UnknownLanguage { .. } => "config-error-unknown-language",
            OptionProblem::UnknownTheme { .. } => "config-error-unknown-theme",
        }
    }

    pub fn catalog_args(&self) -> Vec<(&'static str, ae_translations::FluentValue<'static>)> {
        match self {
            OptionProblem::ExpectedBool => vec![],
            OptionProblem::ExpectedInt => vec![],
            OptionProblem::IntOutOfRange { value, min, max } => vec![
                ("value", (*value).into()),
                ("min", (*min).into()),
                ("max", (*max).into()),
            ],
            OptionProblem::ExpectedString | OptionProblem::ExpectedStringList => vec![],
            OptionProblem::UnknownKeyboardLayout { value } => {
                vec![("value", value.clone().into())]
            }
            OptionProblem::UnknownWrapValue { value } | OptionProblem::UnknownTheme { value } => {
                vec![("value", value.clone().into())]
            }
            OptionProblem::UnknownLanguage { value } => vec![
                ("value", value.clone().into()),
                ("supported", supported_languages_list().into()),
            ],
        }
    }
}

impl fmt::Display for OptionProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OptionProblem::ExpectedBool => write!(f, "expected a boolean (true or false)"),
            OptionProblem::ExpectedInt => write!(f, "expected an integer"),
            OptionProblem::IntOutOfRange { value, min, max } => {
                write!(f, "expected a number between {min} and {max}, got {value}")
            }
            OptionProblem::ExpectedString => write!(f, "expected a string"),
            OptionProblem::ExpectedStringList => write!(f, "expected a list of strings"),
            OptionProblem::UnknownKeyboardLayout { value } => write!(
                f,
                "unknown keyboard layout {value:?} — use \"qwerty\" or \"qwerty-abnt\""
            ),
            OptionProblem::UnknownWrapValue { value } => write!(
                f,
                "unknown value {value:?} — use \"auto\", \"on\" or \"off\""
            ),
            OptionProblem::UnknownTheme { value } => write!(
                f,
                "unknown theme {value:?} — use \"fossa\" or \"fossa-matrix\""
            ),
            OptionProblem::UnknownLanguage { value } => {
                write!(
                    f,
                    "unknown language {value:?} — use {}",
                    supported_languages_list()
                )
            }
        }
    }
}

/// What is wrong with a `[[window_rule]]`
/// (docs/decisions/0026-placement-notifications-scratchpad.md §2,
/// "Validation"). A field of the wrong type or out of range is an
/// [`OptionProblem`] instead, as for any option.
#[derive(Debug)]
pub enum WindowRuleProblem {
    /// `window_rule` isn't an array of tables.
    ExpectedTables,
    UnknownField {
        field: String,
    },
    UnknownValue {
        field: String,
        value: String,
        known: String,
    },
    /// `buffer` isn't a special buffer's name, `*name*`.
    BufferName {
        value: String,
    },
    BufferAndKind,
    NoBufferOrKind,
    MissingOpen,
    /// `open = "side"` without `edge`.
    MissingEdge,
    /// A field that this `open` does nothing with.
    UnusedField {
        field: String,
        open: String,
    },
    ReviewInScratchpad,
    /// The rule on `line` already takes these buffers. A warning.
    NeverMatches {
        line: usize,
    },
}

impl WindowRuleProblem {
    pub fn catalog_key(&self) -> &'static str {
        match self {
            WindowRuleProblem::ExpectedTables => "config-error-window-rule-expected-tables",
            WindowRuleProblem::UnknownField { .. } => "config-error-window-rule-unknown-field",
            WindowRuleProblem::UnknownValue { .. } => "config-error-window-rule-unknown-value",
            WindowRuleProblem::BufferName { .. } => "config-error-window-rule-buffer-name",
            WindowRuleProblem::BufferAndKind => "config-error-window-rule-buffer-and-kind",
            WindowRuleProblem::NoBufferOrKind => "config-error-window-rule-no-buffer-or-kind",
            WindowRuleProblem::MissingOpen => "config-error-window-rule-missing-open",
            WindowRuleProblem::MissingEdge => "config-error-window-rule-missing-edge",
            WindowRuleProblem::UnusedField { .. } => "config-error-window-rule-unused-field",
            WindowRuleProblem::ReviewInScratchpad => {
                "config-error-window-rule-review-in-scratchpad"
            }
            WindowRuleProblem::NeverMatches { .. } => "config-error-window-rule-never-matches",
        }
    }

    pub fn catalog_args(&self) -> Vec<(&'static str, ae_translations::FluentValue<'static>)> {
        match self {
            WindowRuleProblem::UnknownField { field } => vec![("field", field.clone().into())],
            WindowRuleProblem::UnknownValue {
                field,
                value,
                known,
            } => vec![
                ("field", field.clone().into()),
                ("value", value.clone().into()),
                ("known", known.clone().into()),
            ],
            WindowRuleProblem::BufferName { value } => vec![("value", value.clone().into())],
            WindowRuleProblem::UnusedField { field, open } => vec![
                ("field", field.clone().into()),
                ("open", open.clone().into()),
            ],
            WindowRuleProblem::NeverMatches { line } => vec![("line", line.to_string().into())],
            WindowRuleProblem::ExpectedTables
            | WindowRuleProblem::BufferAndKind
            | WindowRuleProblem::NoBufferOrKind
            | WindowRuleProblem::MissingOpen
            | WindowRuleProblem::MissingEdge
            | WindowRuleProblem::ReviewInScratchpad => vec![],
        }
    }
}

impl fmt::Display for WindowRuleProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WindowRuleProblem::ExpectedTables => {
                write!(
                    f,
                    "window_rule: expected tables, each under [[window_rule]]"
                )
            }
            WindowRuleProblem::UnknownField { field } => {
                write!(f, "window_rule: unknown field {field:?}")
            }
            WindowRuleProblem::UnknownValue {
                field,
                value,
                known,
            } => write!(
                f,
                "window_rule.{field}: unknown value {value:?}; use one of {known}"
            ),
            WindowRuleProblem::BufferName { value } => write!(
                f,
                "window_rule.buffer: {value:?} isn't a buffer ae or a package opens; \
                 write its name as shown"
            ),
            WindowRuleProblem::BufferAndKind => {
                write!(f, "window_rule: buffer and kind together; use one")
            }
            WindowRuleProblem::NoBufferOrKind => write!(f, "window_rule: missing buffer or kind"),
            WindowRuleProblem::MissingOpen => write!(f, "window_rule: missing open"),
            WindowRuleProblem::MissingEdge => {
                write!(f, "window_rule: open = \"side\" needs edge")
            }
            WindowRuleProblem::UnusedField { field, open } => {
                write!(f, "window_rule: open = {open:?} has no use for {field}")
            }
            WindowRuleProblem::ReviewInScratchpad => {
                write!(f, "window_rule: the review can't go to the scratchpad")
            }
            WindowRuleProblem::NeverMatches { line } => write!(
                f,
                "window_rule: this rule never matches; the one on line {line} takes its buffers"
            ),
        }
    }
}

/// `"en" or "pt-BR"` — built from `ae_translations::supported_languages()`
/// itself, never hardcoded, so a third shipped catalog doesn't need
/// this text updated by hand.
fn supported_languages_list() -> String {
    ae_translations::supported_languages()
        .iter()
        .map(|name| format!("{name:?}"))
        .collect::<Vec<_>>()
        .join(" or ")
}

/// Formats a list of errors, one per line, using each one's
/// English-only `Display` — for `tracing` logs and test assertions
/// only (docs/decisions/0016-i18n.md §2). Anything shown to a human
/// (the echo area, `ae --check-config`) goes through
/// `catalog_key()`/`catalog_args()` instead — see
/// `ae::config_render`.
pub fn format_errors_for_log(errors: &[ConfigError]) -> String {
    errors
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Converte um offset de byte em `source` pra linha/coluna
/// 1-indexadas — `toml_edit` dá spans em bytes; echo area e terminal
/// querem linha/coluna.
/// Why `source`, a file called `file`, isn't TOML.
pub(crate) fn not_toml(file: &Path, source: &str, error: &toml_edit::TomlError) -> ConfigError {
    let at = error.span().map(|span| span.start);
    let (line, column) = at.map_or((1, 1), |at| line_col(source, at));
    let is_missing = at.and_then(|at| source.split_at_checked(at));
    let is_missing = is_missing.is_some_and(|(before, after)| {
        let rest = after.lines().next().unwrap_or_default().trim_start();
        (rest.is_empty() || rest.starts_with('#'))
            && before.trim_end_matches([' ', '\t']).ends_with('=')
    });
    let kind = if is_missing {
        ConfigErrorKind::MissingValue
    } else {
        let details = error.message().to_string();
        ConfigErrorKind::InvalidToml { details }
    };
    ConfigError::at(file, line, column, kind)
}

pub(crate) fn line_col(source: &str, byte_offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut column = 1;
    for (i, ch) in source.char_indices() {
        if i >= byte_offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    (line, column)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn english_catalog() -> ae_translations::Catalog {
        ae_translations::Catalog::load("en", None).0
    }

    /// Exhaustive error coverage (docs/decisions/0016-i18n.md §5):
    /// one sample per `ConfigErrorKind` variant, each resolving to a
    /// real key in `en.ftl`. The inner exhaustive match (no `_` arm)
    /// is the guard — a new variant fails to compile here until it's
    /// added to `samples` and given a key in the catalog.
    #[test]
    fn every_config_error_kind_variant_resolves_to_a_key_in_english() {
        let samples: Vec<ConfigErrorKind> = vec![
            ConfigErrorKind::InvalidToml {
                details: "x".to_string(),
            },
            ConfigErrorKind::MissingValue,
            ConfigErrorKind::UnknownKey {
                key: "x".to_string(),
            },
            ConfigErrorKind::ProjectOnlyOption {
                key: "x".to_string(),
            },
            ConfigErrorKind::Option {
                key: "x".to_string(),
                problem: OptionProblem::ExpectedBool,
            },
            ConfigErrorKind::WindowRule(WindowRuleProblem::MissingOpen),
            ConfigErrorKind::ReadFailed {
                details: "x".to_string(),
            },
            ConfigErrorKind::InternalMergeError {
                details: "x".to_string(),
            },
            ConfigErrorKind::Keymap(ae_keys::KeymapError::InvalidKey("x".to_string())),
            ConfigErrorKind::CommandsTableLeftover,
            ConfigErrorKind::SystemPrefixesTableLeftover,
            ConfigErrorKind::ResizeTableLeftover,
            ConfigErrorKind::RenamedAction {
                old: "x".to_string(),
                new: "y".to_string(),
            },
            ConfigErrorKind::SwitchBufferNow,
            ConfigErrorKind::ExpectedTableAtRoot,
            ConfigErrorKind::UnknownThemeScope {
                scope: "x".to_string(),
            },
            ConfigErrorKind::ExpectedStyleTable {
                scope: "x".to_string(),
            },
            ConfigErrorKind::UnknownStyleField {
                scope: "x".to_string(),
                field: "y".to_string(),
            },
            ConfigErrorKind::ExpectedColorText {
                scope: "x".to_string(),
                field: "fg".to_string(),
            },
            ConfigErrorKind::ExpectedStyleBool {
                scope: "x".to_string(),
                field: "y".to_string(),
            },
            ConfigErrorKind::InvalidHexColor {
                scope: "x".to_string(),
                field: "fg".to_string(),
                value: "y".to_string(),
            },
            ConfigErrorKind::ReservedColor {
                scope: "x".to_string(),
                hex: "y".to_string(),
            },
        ];
        fn exhaustive(kind: &ConfigErrorKind) {
            match kind {
                ConfigErrorKind::InvalidToml { .. }
                | ConfigErrorKind::MissingValue
                | ConfigErrorKind::UnknownKey { .. }
                | ConfigErrorKind::ProjectOnlyOption { .. }
                | ConfigErrorKind::Option { .. }
                | ConfigErrorKind::WindowRule(_)
                | ConfigErrorKind::ReadFailed { .. }
                | ConfigErrorKind::InternalMergeError { .. }
                | ConfigErrorKind::Keymap(_)
                | ConfigErrorKind::CommandsTableLeftover
                | ConfigErrorKind::SystemPrefixesTableLeftover
                | ConfigErrorKind::ResizeTableLeftover
                | ConfigErrorKind::RenamedAction { .. }
                | ConfigErrorKind::SwitchBufferNow
                | ConfigErrorKind::ExpectedTableAtRoot
                | ConfigErrorKind::UnknownThemeScope { .. }
                | ConfigErrorKind::ExpectedStyleTable { .. }
                | ConfigErrorKind::UnknownStyleField { .. }
                | ConfigErrorKind::ExpectedColorText { .. }
                | ConfigErrorKind::ExpectedStyleBool { .. }
                | ConfigErrorKind::InvalidHexColor { .. }
                | ConfigErrorKind::ReservedColor { .. } => {}
            }
        }

        let catalog = english_catalog();
        for kind in &samples {
            exhaustive(kind);
            let key = kind.catalog_key();
            assert_ne!(
                catalog.get(key),
                key,
                "missing english catalog entry for {key:?}"
            );
        }
    }

    /// Same idea as the test above, for `OptionProblem` — wrapped in
    /// `ConfigErrorKind::Option` once `toml_parse` knows which key
    /// failed, but with its own catalog key regardless.
    #[test]
    fn every_option_problem_variant_resolves_to_a_key_in_english() {
        let samples: Vec<OptionProblem> = vec![
            OptionProblem::ExpectedBool,
            OptionProblem::ExpectedInt,
            OptionProblem::IntOutOfRange {
                value: 99,
                min: 1,
                max: 16,
            },
            OptionProblem::ExpectedString,
            OptionProblem::ExpectedStringList,
            OptionProblem::UnknownKeyboardLayout {
                value: "x".to_string(),
            },
            OptionProblem::UnknownWrapValue {
                value: "x".to_string(),
            },
            OptionProblem::UnknownLanguage {
                value: "x".to_string(),
            },
            OptionProblem::UnknownTheme {
                value: "x".to_string(),
            },
        ];
        fn exhaustive(problem: &OptionProblem) {
            match problem {
                OptionProblem::ExpectedBool
                | OptionProblem::ExpectedInt
                | OptionProblem::IntOutOfRange { .. }
                | OptionProblem::ExpectedString
                | OptionProblem::ExpectedStringList
                | OptionProblem::UnknownKeyboardLayout { .. }
                | OptionProblem::UnknownWrapValue { .. }
                | OptionProblem::UnknownLanguage { .. }
                | OptionProblem::UnknownTheme { .. } => {}
            }
        }

        let catalog = english_catalog();
        for problem in &samples {
            exhaustive(problem);
            let key = problem.catalog_key();
            assert_ne!(
                catalog.get(key),
                key,
                "missing english catalog entry for {key:?}"
            );
        }
    }

    #[test]
    fn every_window_rule_problem_resolves_to_a_key_in_both_catalogs() {
        let x = || "x".to_string();
        let samples = vec![
            WindowRuleProblem::ExpectedTables,
            WindowRuleProblem::UnknownField { field: x() },
            WindowRuleProblem::UnknownValue {
                field: x(),
                value: x(),
                known: x(),
            },
            WindowRuleProblem::BufferName { value: x() },
            WindowRuleProblem::BufferAndKind,
            WindowRuleProblem::NoBufferOrKind,
            WindowRuleProblem::MissingOpen,
            WindowRuleProblem::MissingEdge,
            WindowRuleProblem::UnusedField {
                field: x(),
                open: x(),
            },
            WindowRuleProblem::ReviewInScratchpad,
            WindowRuleProblem::NeverMatches { line: 1 },
        ];
        fn exhaustive(problem: &WindowRuleProblem) {
            match problem {
                WindowRuleProblem::ExpectedTables
                | WindowRuleProblem::UnknownField { .. }
                | WindowRuleProblem::UnknownValue { .. }
                | WindowRuleProblem::BufferName { .. }
                | WindowRuleProblem::BufferAndKind
                | WindowRuleProblem::NoBufferOrKind
                | WindowRuleProblem::MissingOpen
                | WindowRuleProblem::MissingEdge
                | WindowRuleProblem::UnusedField { .. }
                | WindowRuleProblem::ReviewInScratchpad
                | WindowRuleProblem::NeverMatches { .. } => {}
            }
        }
        let english = english_catalog();
        let portuguese = ae_translations::Catalog::load("pt-BR", None).0;
        for problem in &samples {
            exhaustive(problem);
            let args = ae_translations::args_from(problem.catalog_args());
            let texts = [&english, &portuguese]
                .map(|catalog| catalog.get_args(problem.catalog_key(), Some(&args)));
            assert_ne!(texts[0], problem.catalog_key());
            assert_ne!(texts[0], texts[1], "{problem:?} isn't translated");
        }
    }
}

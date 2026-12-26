//! Configuração em camadas — docs/decisions/0007-configuracao-em-camadas.md.
//! Camada 1 (dados, TOML) só: `config.toml` (opções de comportamento,
//! este módulo) e `keymap.toml` (atalhos, `crate::keymap_layer`),
//! lidos e validados num lugar só, nunca espalhados por `ae`.

mod config;
mod error;
pub mod fossa;
mod keymap_layer;
mod loader;
mod options;
mod paths;
mod spec;
mod suggest;
mod theme;
mod toml_parse;
mod value;
mod window_rules;

pub use config::{AutoSwitch, Config};
pub use error::{
    ConfigError, ConfigErrorKind, OptionProblem, WindowRuleProblem, format_errors_for_log,
};
pub use loader::{Loaded, load, records_prompts};
pub use options::{ConfigOption, Placed, Written, config_options, set_option};
pub use paths::{config_home, project_config_path, user_config_dir};
pub use spec::{Choice, OptionGroup, OptionKind, Unit};
pub use theme::{RESERVED_STATE_COLORS, STATE_SCOPES, Style, Theme, ThemeName};
pub use value::OptionValue;
pub use window_rules::{
    BufferKind, Edge, FloatSize, ParsedRules, RulePlace, RuleTarget, SplitSide, WindowRule,
    builtin_window_rules, parse_window_rules,
};

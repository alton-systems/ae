use std::collections::HashMap;

use ae_keys::Layout;

use crate::spec;
use crate::theme::ThemeName;
use crate::value::OptionValue;
use crate::window_rules::WindowRule;

/// The value of an option that is on, off, or decided by ae: what
/// `Auto` looks at is each option's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoSwitch {
    Auto,
    On,
    Off,
}

impl AutoSwitch {
    pub(crate) const NAMES: [&str; 3] = ["auto", "on", "off"];

    pub(crate) fn from_name(name: &str) -> Option<AutoSwitch> {
        match name {
            "auto" => Some(AutoSwitch::Auto),
            "on" => Some(AutoSwitch::On),
            "off" => Some(AutoSwitch::Off),
            _ => None,
        }
    }
}

/// A configuração resolvida — o que sobra depois de ler, validar e
/// sobrepor as camadas (padrão < usuário < projeto, ADR 0007 §2).
/// `Default` é exatamente o comportamento do ae sem nenhum arquivo
/// de configuração — nunca muda silenciosamente depois que uma opção
/// é adicionada à tabela única (ADR 0007 §3, "sem arquivos,
/// comportamento idêntico ao de hoje"), porque vem do mesmo `default`
/// que `crate::spec::OPTIONS` já declara pra cada opção.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub keyboard_layout: Layout,
    pub tab_width: usize,
    pub indent_with_spaces: bool,
    pub line_numbers: bool,
    /// Destaque de sintaxe (docs/decisions/0010-destaque-de-sintaxe.md)
    /// — `ae_syntax::Highlighter::new` recebe isto como `enabled`.
    pub syntax: bool,
    /// Quebra de linha visual (docs/decisions/0011-quebra-de-linha.md)
    /// — `Auto` decide pela extensão do arquivo (ligada em `.md`/`.txt`,
    /// desligada no resto, `ae` quem sabe as extensões); `On`/`Off`
    /// forçam um dos dois lados, em qualquer arquivo. Uma tecla no
    /// próprio buffer (`toggle-wrap`, §4 da ADR) ainda pode ligar/
    /// desligar por cima disto, só pra sessão atual.
    pub wrap: AutoSwitch,
    /// O catálogo de interface escolhido explicitamente em
    /// `config.toml` (docs/decisions/0016-i18n.md), sempre um dos
    /// nomes de `ae_translations::supported_languages()` — `parse_language`
    /// já validou isso. `None` quando a opção não aparece em nenhuma
    /// camada: `ae_translations::resolve_language` ainda tenta o locale do
    /// sistema (`$LANG`/`$LC_MESSAGES`) antes de cair pro inglês —
    /// diferente de `keyboard_layout`, que já resolve pro padrão
    /// embutido aqui mesmo, `language` precisa chegar a quem lê
    /// variável de ambiente pra decidir.
    pub language: Option<String>,
    /// The built-in theme, which `theme.toml` goes over.
    pub theme: ThemeName,
    /// Inactive windows render their text, syntax colors and gutter
    /// dimmed (docs/decisions/0015-windows.md, active-window-style
    /// amendment) — `ae` reads this in `ui::draw`. The
    /// inactive status line's own dark bar does not depend on this
    /// option.
    pub dim_inactive_windows: bool,
    /// Whether ae shows the start screen when it opens with no file
    /// (docs/keys.md, "Start screen") — read once, in `ae`'s
    /// `main`.
    pub start_screen: bool,
    /// Whether `*scratch*` exists from startup, as in Emacs
    /// (crates/zigen/SPEC.md §5.17) — read once, in `ae`'s `main`.
    pub scratch_at_start: bool,
    /// How long an info notification stays, in seconds
    /// (docs/decisions/0026-placement-notifications-scratchpad.md §3).
    pub notification_seconds: u64,
    /// The sources that get through `do-not-disturb`.
    pub notification_allow: Vec<String>,
    /// Whether notifications go to the desktop while the terminal is
    /// out of focus. `Auto`: in Kitty.
    pub desktop_notifications: AutoSwitch,
    /// Whether the modeline's blocks end in an arrow, a Powerline glyph
    /// the font must have. `Auto`: in Kitty, which draws it itself.
    pub modeline_arrow: AutoSwitch,
    /// Whether the modeline moves while an agent works.
    pub spinner: bool,
    /// Whether `ae hook` keeps the text of what you ask an agent, in the
    /// project's local history. It reads this itself:
    /// [`crate::records_prompts`].
    pub record_prompts: bool,
    /// The size a floating window opens with, in percent of the
    /// windows' area (docs/decisions/
    /// 0026-placement-notifications-scratchpad.md §4).
    pub scratchpad_width: u8,
    pub scratchpad_height: u8,
    /// Your `[[window_rule]]`s, in the order you wrote them
    /// (docs/decisions/0026-placement-notifications-scratchpad.md §2).
    /// They go before [`crate::builtin_window_rules`].
    pub window_rules: Vec<WindowRule>,
}

impl Default for Config {
    fn default() -> Self {
        Config::from_values(&HashMap::new())
    }
}

impl Config {
    /// Monta a configuração a partir do mapa resolvido (nome →
    /// valor) que `crate::loader` produz depois de aplicar as
    /// camadas — qualquer opção ausente do mapa cai no `default` que
    /// `crate::spec::OPTIONS` declara pra ela.
    pub(crate) fn from_values(values: &HashMap<String, OptionValue>) -> Self {
        let get = |name: &str| -> OptionValue {
            values.get(name).cloned().unwrap_or_else(|| {
                spec::find(name)
                    .expect("opção declarada em OPTIONS")
                    .default
                    .clone()
            })
        };

        let keyboard_layout = get("keyboard_layout")
            .as_str()
            .and_then(Layout::from_name)
            .unwrap_or(Layout::Qwerty);
        let tab_width = get("tab_width").as_int().unwrap_or(4) as usize;
        let indent_with_spaces = get("indent_with_spaces").as_bool().unwrap_or(false);
        let line_numbers = get("line_numbers").as_bool().unwrap_or(true);
        let syntax = get("syntax").as_bool().unwrap_or(true);
        let auto_switch = |name: &str| {
            get(name)
                .as_str()
                .and_then(AutoSwitch::from_name)
                .unwrap_or(AutoSwitch::Auto)
        };
        let wrap = auto_switch("wrap");
        let desktop_notifications = auto_switch("desktop_notifications");
        let language = get("language")
            .as_str()
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let dim_inactive_windows = get("dim_inactive_windows").as_bool().unwrap_or(true);
        let start_screen = get("start_screen").as_bool().unwrap_or(true);
        let scratch_at_start = get("scratch_at_start").as_bool().unwrap_or(true);

        let notification_seconds = get("notification_seconds").as_int().unwrap_or(5) as u64;

        let notification_allow = get("notification_allow")
            .as_list()
            .unwrap_or_default()
            .to_vec();

        let percent = |name: &str| get(name).as_int().unwrap_or(60) as u8;

        Config {
            keyboard_layout,
            tab_width,
            indent_with_spaces,
            line_numbers,
            syntax,
            wrap,
            language,
            theme: get("theme")
                .as_str()
                .and_then(ThemeName::from_name)
                .unwrap_or_default(),
            dim_inactive_windows,
            start_screen,
            scratch_at_start,
            notification_seconds,
            notification_allow,
            desktop_notifications,
            modeline_arrow: auto_switch("modeline_arrow"),
            spinner: get("spinner").as_bool().unwrap_or(true),
            record_prompts: get("record_prompts").as_bool().unwrap_or(true),
            scratchpad_width: percent("scratchpad_width"),
            scratchpad_height: percent("scratchpad_height"),
            window_rules: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padrao_sem_nenhum_arquivo_e_wrap_auto() {
        assert_eq!(Config::default().wrap, AutoSwitch::Auto);
    }

    #[test]
    fn from_values_resolve_on_e_off() {
        let mut values = HashMap::new();
        values.insert("wrap".to_string(), OptionValue::Str("on".to_string()));
        assert_eq!(Config::from_values(&values).wrap, AutoSwitch::On);

        values.insert("wrap".to_string(), OptionValue::Str("off".to_string()));
        assert_eq!(Config::from_values(&values).wrap, AutoSwitch::Off);
    }

    #[test]
    fn language_e_none_por_padrao() {
        assert_eq!(Config::default().language, None);
    }

    #[test]
    fn language_explicito_fica_some() {
        let mut values = HashMap::new();
        values.insert(
            "language".to_string(),
            OptionValue::Str("pt-BR".to_string()),
        );
        assert_eq!(
            Config::from_values(&values).language,
            Some("pt-BR".to_string())
        );
    }
}

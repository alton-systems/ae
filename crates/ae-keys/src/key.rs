//! Uma tecla neutra, independente de terminal — ae-keys não depende de
//! crossterm nem de nenhuma outra coisa de interface, para ser testável
//! sem abrir um terminal de verdade.
//!
//! Teclas com Ctrl (Ctrl+S, Ctrl+Q, ...) não fazem parte do vocabulário do
//! nas-keys — o nas-map.el real não usa `C-` em lugar nenhum, só `M-` (em
//! `M-SPC` e nos atalhos de janela). Atalhos com Ctrl são decisão do ae
//! (ae), tratados antes de chegar à máquina de estados.

use std::fmt;
use std::str::FromStr;

/// Uma tecla, com o modificador Alt (`M-` no Emacs) marcado separadamente.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub code: KeyCode,
    pub alt: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyCode {
    Char(char),
    Enter,
    /// Shift+Enter, where the terminal tells it from Enter (the Kitty
    /// keyboard protocol). A table that doesn't bind it sees a plain
    /// Enter (`Machine::handle_key`).
    ShiftEnter,
    Escape,
    Backspace,
    Delete,
    Tab,
    /// Shift+Tab — what terminals report as "back tab". Only the
    /// replace prompt binds it (`[replace]`, previous field,
    /// docs/decisions/0017-search-and-replace.md §1).
    BackTab,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    /// A function key, `<f1>` to `<f12>`.
    Function(u8),
}

impl Key {
    pub const fn new(code: KeyCode) -> Self {
        Key { code, alt: false }
    }

    pub const fn with_alt(code: KeyCode) -> Self {
        Key { code, alt: true }
    }

    pub const fn char(c: char) -> Self {
        Key::new(KeyCode::Char(c))
    }

    pub const fn alt_char(c: char) -> Self {
        Key::with_alt(KeyCode::Char(c))
    }

    pub const fn enter() -> Self {
        Key::new(KeyCode::Enter)
    }

    pub const fn escape() -> Self {
        Key::new(KeyCode::Escape)
    }

    pub const fn backspace() -> Self {
        Key::new(KeyCode::Backspace)
    }
}

/// Erro ao interpretar uma string de tecla do keymap (ex.: `"M-SPC"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseKeyError(pub String);

impl fmt::Display for ParseKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "tecla inválida no keymap: {:?}", self.0)
    }
}

impl std::error::Error for ParseKeyError {}

impl FromStr for Key {
    type Err = ParseKeyError;

    /// O inverso de `Display`: `"j"`, `"SPC"`, `"M-SPC"`, `"<left>"`, etc.
    /// — o mesmo vocabulário de `nas-map.el`/`nas-layout.el`, usado pelo
    /// keymap em TOML.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let (alt, rest) = match s.strip_prefix("M-") {
            Some(rest) => (true, rest),
            None => (false, s),
        };
        let code = match rest {
            "SPC" => KeyCode::Char(' '),
            "RET" => KeyCode::Enter,
            "S-RET" => KeyCode::ShiftEnter,
            "ESC" => KeyCode::Escape,
            "DEL" => KeyCode::Backspace,
            "TAB" => KeyCode::Tab,
            "<backtab>" => KeyCode::BackTab,
            "<delete>" => KeyCode::Delete,
            "<left>" => KeyCode::Left,
            "<right>" => KeyCode::Right,
            "<up>" => KeyCode::Up,
            "<down>" => KeyCode::Down,
            "<pageup>" => KeyCode::PageUp,
            "<pagedown>" => KeyCode::PageDown,
            _ => {
                let mut chars = rest.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => KeyCode::Char(c),
                    _ => match function_key(rest) {
                        Some(number) => KeyCode::Function(number),
                        None => return Err(ParseKeyError(s.to_string())),
                    },
                }
            }
        };
        Ok(Key { code, alt })
    }
}

/// How a key reads on screen, the one style for every place that shows
/// one (list rows, their footers, the which-key hints, the answers of
/// `?`): lowercase readable names, `space`, `enter`, `esc`, `tab`,
/// `shift+tab`, `pgdn`, arrows as `←↑→↓`. `ctrl` says whether it takes
/// Ctrl, which isn't part of a [`Key`]. `Display` is the keymap's own
/// spelling (`SPC`, `<backtab>`), for the TOML files, never for this.
pub fn key_label(key: Key, ctrl: bool) -> String {
    let name = match key.code {
        KeyCode::Char(' ') => "space".to_string(),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Enter => "enter".to_string(),
        KeyCode::ShiftEnter => "shift+enter".to_string(),
        KeyCode::Escape => "esc".to_string(),
        KeyCode::Backspace => "backspace".to_string(),
        KeyCode::Delete => "del".to_string(),
        KeyCode::Tab => "tab".to_string(),
        KeyCode::BackTab => "shift+tab".to_string(),
        KeyCode::Left => "←".to_string(),
        KeyCode::Right => "→".to_string(),
        KeyCode::Up => "↑".to_string(),
        KeyCode::Down => "↓".to_string(),
        KeyCode::PageUp => "pgup".to_string(),
        KeyCode::PageDown => "pgdn".to_string(),
        KeyCode::Function(n) => format!("f{n}"),
    };
    let alt = if key.alt { "alt+" } else { "" };
    let ctrl = if ctrl { "ctrl+" } else { "" };
    format!("{ctrl}{alt}{name}")
}

/// A sequence of keys pressed one after the other, each by
/// [`key_label`]; `ctrl` says whether the first one takes Ctrl.
pub fn keys_label(keys: &[Key], ctrl: bool) -> String {
    keys.iter()
        .enumerate()
        .map(|(i, key)| key_label(*key, i == 0 && ctrl))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The number in `<f1>` ... `<f12>`.
fn function_key(spec: &str) -> Option<u8> {
    let number = spec.strip_prefix("<f")?.strip_suffix('>')?.parse().ok()?;
    (1..=12).contains(&number).then_some(number)
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.alt {
            write!(f, "M-")?;
        }
        match self.code {
            KeyCode::Char(' ') => write!(f, "SPC"),
            KeyCode::Char(c) => write!(f, "{c}"),
            KeyCode::Enter => write!(f, "RET"),
            KeyCode::ShiftEnter => write!(f, "S-RET"),
            KeyCode::Escape => write!(f, "ESC"),
            KeyCode::Backspace => write!(f, "DEL"),
            KeyCode::Delete => write!(f, "<delete>"),
            KeyCode::Tab => write!(f, "TAB"),
            KeyCode::BackTab => write!(f, "<backtab>"),
            KeyCode::Left => write!(f, "<left>"),
            KeyCode::Right => write!(f, "<right>"),
            KeyCode::Up => write!(f, "<up>"),
            KeyCode::Down => write!(f, "<down>"),
            KeyCode::PageUp => write!(f, "<pageup>"),
            KeyCode::PageDown => write!(f, "<pagedown>"),
            KeyCode::Function(n) => write!(f, "<f{n}>"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_reads_as_its_lowercase_name() {
        let label = |spec: &str| key_label(spec.parse().unwrap(), false);
        assert_eq!(label("SPC"), "space");
        assert_eq!(label("RET"), "enter");
        assert_eq!(label("S-RET"), "shift+enter");
        assert_eq!(label("ESC"), "esc");
        assert_eq!(label("TAB"), "tab");
        assert_eq!(label("<backtab>"), "shift+tab");
        assert_eq!(label("<pagedown>"), "pgdn");
        assert_eq!(label("<pageup>"), "pgup");
        assert_eq!(label("<f1>"), "f1");
        assert_eq!(label("M-#"), "alt+#");
        assert_eq!(label("Q"), "Q");
        assert_eq!(key_label(Key::char('s'), true), "ctrl+s");
    }

    #[test]
    fn a_sequence_puts_ctrl_on_its_first_key_only() {
        let keys = [Key::char('s'), Key::char(' ')];
        assert_eq!(keys_label(&keys, true), "ctrl+s space");
        assert_eq!(keys_label(&keys, false), "s space");
    }
}

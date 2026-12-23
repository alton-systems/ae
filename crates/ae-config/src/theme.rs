//! `theme.toml` — mapa escopo → estilo
//! (docs/decisions/0010-destaque-de-sintaxe.md). Camada só de usuário,
//! como `keymap.toml` (ADR 0007 §1/§4): não existe `theme.toml` de
//! projeto — aparência é de quem edita, não do código. Aplicado por
//! **campo**, por cima do tema embutido "console"
//! ([`DEFAULT_THEME_TOML`]): `[comment]\nfg = "#112233"` troca só a
//! cor, mantém o itálico que o padrão já declarava pra aquele escopo.

use std::collections::HashMap;
use std::path::Path;

use crate::error::{ConfigError, ConfigErrorKind};

/// As três cores reservadas pra estado — IA, falta revisar,
/// alarme/negação (ADR 0010 §4). O tema padrão nunca as usa (teste
/// `tema_padrao_nunca_usa_cor_reservada`, abaixo); um tema de usuário
/// pode, mas `--check-config` e a abertura normal avisam (aviso,
/// nunca erro — `load_theme` devolve isto em `warnings`, nunca em
/// `Err`).
pub const RESERVED_STATE_COLORS: [(u8, u8, u8); 3] = [
    (0x6E, 0xA8, 0xFF), // azul — IA
    (0xF2, 0xB7, 0x05), // amarelo — falta revisar
    (0xFF, 0x6B, 0x5E), // vermelho — alarme/negação
];

/// Os escopos que um `theme.toml` pode declarar — `"text"` (texto
/// normal, função/variável/resto) mais um por [`ae_syntax::Scope`]
/// (este crate não depende de `ae-syntax`, então a lista é
/// duplicada aqui; `ae`, que depende dos dois, é quem garante
/// que elas combinam — ver o teste de integração lá).
///
/// `ui.*` scopes style interface elements drawn over the text, not
/// syntax: `ui.replace.new` is the replacement text the replace
/// preview inserts, `ui.replace.current` the match the prompt is on
/// (docs/decisions/0017-search-and-replace.md §4); `ui.selection` is
/// the primary selection, `ui.selection.secondary` every other
/// selection and `ui.cursor.secondary` every other cursor
/// (docs/decisions/0018-multiple-selections.md §5). In `theme.toml`
/// they're written as quoted keys (`["ui.replace.new"]`), since a bare
/// dotted key would be a nested TOML table.
///
/// `ui.list*`, `ui.cursor` and `ui.backdrop` are the floating box the
/// lists open in (crates/zigen/SPEC.md §5.15). [`STATE_SCOPES`] show a
/// state, so they are where the reserved colours belong.
const SCOPE_KEYS: &[&str] = &[
    "text",
    "comment",
    "keyword",
    "string",
    "number",
    "constant",
    "type",
    "heading",
    "code",
    "link",
    "ui.replace.new",
    "ui.replace.current",
    "ui.selection",
    "ui.selection.secondary",
    "ui.cursor.secondary",
    "ui.cursor",
    "ui.backdrop",
    "ui.list",
    "ui.list.border",
    "ui.list.title",
    "ui.list.dim",
    "ui.list.key",
    "ui.list.selected",
    "ui.state.ai",
    "ui.state.alarm",
    "ui.diff.added",
    "ui.diff.ai",
    "ui.diff.removed",
    "ui.notice",
    "ui.notice.ai",
    "ui.notice.alarm",
];

/// The scopes that stand for a state, the AI's or an alarm: a reserved
/// colour there is what it is for, and doesn't warn.
pub const STATE_SCOPES: &[&str] = &[
    "ui.state.ai",
    "ui.state.alarm",
    "ui.diff.ai",
    "ui.diff.removed",
    "ui.notice",
    "ui.notice.ai",
    "ui.notice.alarm",
];

/// O tema embutido "console" (item 3 do roadmap da etapa) — único
/// tema de verdade hoje; um `theme.toml` de usuário só sobrescreve os
/// campos que quiser, escopo por escopo.
pub const DEFAULT_THEME_TOML: &str = r##"
[text]
fg = "#C9CDD2"

[comment]
fg = "#7A828E"
italic = true

[keyword]
fg = "#E6E8EB"
bold = true

[string]
fg = "#C9BFAE"

[number]
fg = "#B7C0CA"

[constant]
fg = "#B7C0CA"

[type]
fg = "#D6D9DD"

[heading]
bold = true

[code]
fg = "#C9BFAE"

[link]
underline = true

["ui.replace.new"]
fg = "#A3C9A0"
bold = true

["ui.replace.current"]
reverse = true

["ui.selection"]
reverse = true

# The selection's own colour (the reversed text, #C9CDD2) blended about
# 30% toward the editor background (#1E232A): muted, so the primary
# stands out. Not underline: that means a link, and diagnostics later.
["ui.selection.secondary"]
bg = "#51565C"

["ui.cursor.secondary"]
reverse = true

# The accent of the lists: the prompt's », the selected row's ▌ and the
# letters that match the filter.
["ui.cursor"]
fg = "#E8772E"
bold = true

# The text behind an open list: the same characters, quieter.
["ui.backdrop"]
fg = "#2F353D"

["ui.list"]
fg = "#C9CDD2"

["ui.list.border"]
fg = "#5D6672"

["ui.list.title"]
fg = "#E6E8EB"
bold = true

["ui.list.dim"]
fg = "#7D8692"

["ui.list.key"]
fg = "#E6E8EB"
bold = true

["ui.list.selected"]
fg = "#E6E8EB"
bg = "#1C2330"

["ui.state.ai"]
fg = "#6EA8FF"

["ui.state.alarm"]
fg = "#FF6B5E"

["ui.diff.added"]
fg = "#C9CDD2"
bg = "#1A1F26"

["ui.diff.ai"]
fg = "#6EA8FF"
bg = "#0F1A2B"

["ui.diff.removed"]
fg = "#FF6B5E"
bg = "#241416"

["ui.notice"]
fg = "#7D8692"

["ui.notice.ai"]
fg = "#6EA8FF"

["ui.notice.alarm"]
fg = "#F2B705"
"##;

/// O estilo de um escopo — qualquer campo ausente de um
/// `theme.toml` do usuário herda o que o padrão embutido já tinha
/// pra aquele escopo (merge por campo, não por escopo inteiro).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    pub fg: Option<(u8, u8, u8)>,
    /// Background — so far only `ui.selection.secondary` sets one
    /// (docs/decisions/0018-multiple-selections.md §5).
    pub bg: Option<(u8, u8, u8)>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// Swap foreground and background — how `ui.replace.current`
    /// marks the current match without picking a background color
    /// that might clash with the terminal's.
    pub reverse: bool,
}

/// O tema resolvido — padrão embutido com o `theme.toml` do usuário
/// (se houver) aplicado por cima, campo a campo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    styles: HashMap<String, Style>,
}

impl Theme {
    /// O estilo do escopo `key` — a chave que `ae_syntax::Scope::key`
    /// devolve, ou `"text"` pro texto normal. `Style::default()`
    /// (nenhum destaque) se o tema não declarar nada pra ele.
    pub fn style(&self, key: &str) -> Style {
        self.styles.get(key).copied().unwrap_or_default()
    }
}

impl Theme {
    /// The default theme with `source`, a `theme.toml`, laid over it;
    /// warnings are dropped. For a theme that isn't read from disk.
    pub fn over_default(source: &str) -> Result<Theme, ConfigError> {
        load_theme(Path::new("theme.toml"), Some(source)).map(|(theme, _)| theme)
    }
}

impl Default for Theme {
    fn default() -> Self {
        load_theme(Path::new("theme.toml"), None)
            .expect("DEFAULT_THEME_TOML embutido deveria ser válido")
            .0
    }
}

/// Carrega o tema: [`DEFAULT_THEME_TOML`] com `user_source` (se
/// houver) aplicado por cima, campo a campo. `file` é só pra apontar
/// erros/avisos — nunca lido aqui (quem chama já leu, como em
/// `crate::loader`).
pub(crate) fn load_theme(
    file: &Path,
    user_source: Option<&str>,
) -> Result<(Theme, Vec<ConfigError>), ConfigError> {
    let mut styles = parse_theme_toml(file, DEFAULT_THEME_TOML, &HashMap::new())
        .expect("DEFAULT_THEME_TOML embutido deveria ser válido");

    if let Some(user_source) = user_source {
        // `&styles` (o padrão) é a base de cada escopo: um campo que
        // o usuário não redeclarar continua o do padrão, não
        // `Style::default()` — ver `parse_theme_toml`.
        for (key, style) in parse_theme_toml(file, user_source, &styles)? {
            styles.insert(key, style);
        }
    }

    let mut warnings = Vec::new();
    for (key, style) in &styles {
        if STATE_SCOPES.contains(&key.as_str()) {
            continue;
        }
        for color in [style.fg, style.bg].into_iter().flatten() {
            if !RESERVED_STATE_COLORS.contains(&color) {
                continue;
            }
            warnings.push(ConfigError::new(
                file,
                ConfigErrorKind::ReservedColor {
                    scope: key.clone(),
                    hex: format!("{:02X}{:02X}{:02X}", color.0, color.1, color.2),
                },
            ));
        }
    }

    Ok((Theme { styles }, warnings))
}

/// `base`: o estilo de cada escopo antes deste arquivo — a camada
/// anterior (ADR 0007 §2). Um campo que `source` não declarar pra um
/// escopo herda o de `base`, nunca `Style::default()`; um escopo que
/// `source` nem menciona não entra no mapa devolvido (`load_theme` só
/// sobrescreve o que `source` de fato tocou).
fn parse_theme_toml(
    file: &Path,
    source: &str,
    base: &HashMap<String, Style>,
) -> Result<HashMap<String, Style>, ConfigError> {
    let value: toml::Value = toml::from_str(source).map_err(|err| {
        ConfigError::new(
            file,
            ConfigErrorKind::InvalidToml {
                details: err.to_string(),
            },
        )
    })?;
    let table = value
        .as_table()
        .ok_or_else(|| ConfigError::new(file, ConfigErrorKind::ExpectedTableAtRoot))?;

    let mut styles = HashMap::new();
    for (scope, scope_value) in table {
        if !SCOPE_KEYS.contains(&scope.as_str()) {
            return Err(ConfigError::new(
                file,
                ConfigErrorKind::UnknownThemeScope {
                    scope: scope.clone(),
                },
            ));
        }
        let fields = scope_value.as_table().ok_or_else(|| {
            ConfigError::new(
                file,
                ConfigErrorKind::ExpectedStyleTable {
                    scope: scope.clone(),
                },
            )
        })?;

        let mut style = base.get(scope).copied().unwrap_or_default();
        for (field, field_value) in fields {
            match field.as_str() {
                "fg" | "bg" => {
                    let text = field_value.as_str().ok_or_else(|| {
                        ConfigError::new(
                            file,
                            ConfigErrorKind::ExpectedColorText {
                                scope: scope.clone(),
                                field: field.clone(),
                            },
                        )
                    })?;
                    let color = Some(parse_hex_color(file, scope, field, text)?);
                    if field == "fg" {
                        style.fg = color;
                    } else {
                        style.bg = color;
                    }
                }
                "bold" => style.bold = as_bool(file, scope, "bold", field_value)?,
                "italic" => style.italic = as_bool(file, scope, "italic", field_value)?,
                "underline" => style.underline = as_bool(file, scope, "underline", field_value)?,
                "reverse" => style.reverse = as_bool(file, scope, "reverse", field_value)?,
                other => {
                    return Err(ConfigError::new(
                        file,
                        ConfigErrorKind::UnknownStyleField {
                            scope: scope.clone(),
                            field: other.to_string(),
                        },
                    ));
                }
            }
        }
        styles.insert(scope.clone(), style);
    }
    Ok(styles)
}

fn as_bool(
    file: &Path,
    scope: &str,
    field: &str,
    value: &toml::Value,
) -> Result<bool, ConfigError> {
    value.as_bool().ok_or_else(|| {
        ConfigError::new(
            file,
            ConfigErrorKind::ExpectedStyleBool {
                scope: scope.to_string(),
                field: field.to_string(),
            },
        )
    })
}

fn parse_hex_color(
    file: &Path,
    scope: &str,
    field: &str,
    text: &str,
) -> Result<(u8, u8, u8), ConfigError> {
    let invalid = || {
        ConfigError::new(
            file,
            ConfigErrorKind::InvalidHexColor {
                scope: scope.to_string(),
                field: field.to_string(),
                value: text.to_string(),
            },
        )
    };
    let hex = text.strip_prefix('#').ok_or_else(invalid)?;
    if hex.len() != 6 {
        return Err(invalid());
    }
    let byte = |slice: &str| u8::from_str_radix(slice, 16).map_err(|_| invalid());
    Ok((byte(&hex[0..2])?, byte(&hex[2..4])?, byte(&hex[4..6])?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_scopes_default_to_reverse_and_a_muted_background() {
        let theme = Theme::default();
        assert!(theme.style("ui.selection").reverse);
        assert_eq!(
            theme.style("ui.selection.secondary").bg,
            Some((0x51, 0x56, 0x5C))
        );
        assert!(!theme.style("ui.selection.secondary").underline);
        assert!(theme.style("ui.cursor.secondary").reverse);
    }

    #[test]
    fn a_user_theme_can_set_a_background() {
        let (theme, warnings) = load_theme(
            Path::new("theme.toml"),
            Some("[\"ui.selection.secondary\"]\nbg = \"#333333\"\n"),
        )
        .unwrap();
        assert!(warnings.is_empty());
        assert_eq!(
            theme.style("ui.selection.secondary").bg,
            Some((0x33, 0x33, 0x33))
        );
    }

    fn file() -> &'static Path {
        Path::new("theme.toml")
    }

    #[test]
    fn tema_padrao_nunca_usa_cor_reservada() {
        let (theme, warnings) = load_theme(file(), None).expect("padrão deveria carregar");
        assert!(warnings.is_empty());
        for key in SCOPE_KEYS.iter().filter(|key| !STATE_SCOPES.contains(key)) {
            let style = theme.style(key);
            if let Some(fg) = style.fg {
                assert!(
                    !RESERVED_STATE_COLORS.contains(&fg),
                    "escopo {key:?} do tema padrão usa uma cor reservada de estado"
                );
            }
        }
    }

    #[test]
    fn tema_padrao_tem_os_valores_do_item_3_do_roadmap() {
        let theme = Theme::default();
        assert_eq!(
            theme.style("comment"),
            Style {
                fg: Some((0x7A, 0x82, 0x8E)),
                italic: true,
                ..Style::default()
            }
        );
        assert_eq!(
            theme.style("keyword"),
            Style {
                fg: Some((0xE6, 0xE8, 0xEB)),
                bold: true,
                ..Style::default()
            }
        );
        assert_eq!(
            theme.style("text"),
            Style {
                fg: Some((0xC9, 0xCD, 0xD2)),
                ..Style::default()
            }
        );
        assert_eq!(
            theme.style("link"),
            Style {
                underline: true,
                ..Style::default()
            }
        );
        // Escopo sem destaque nenhum (função, variável, "o resto") —
        // nenhum escopo do item 3 cobre isto de propósito.
        assert_eq!(theme.style("function"), Style::default());
    }

    #[test]
    fn usuario_sobrescreve_so_o_campo_que_declarar() {
        let (theme, warnings) =
            load_theme(file(), Some("[comment]\nfg = \"#112233\"\n")).expect("deveria carregar");
        assert!(warnings.is_empty());
        let comment = theme.style("comment");
        assert_eq!(comment.fg, Some((0x11, 0x22, 0x33)));
        // `italic` não foi redeclarado — continua o do padrão.
        assert!(comment.italic);
    }

    #[test]
    fn usuario_pode_usar_cor_reservada_mas_gera_aviso() {
        let (theme, warnings) =
            load_theme(file(), Some("[comment]\nfg = \"#6EA8FF\"\n")).expect("deveria carregar");
        assert_eq!(theme.style("comment").fg, Some((0x6E, 0xA8, 0xFF)));
        assert_eq!(warnings.len(), 1);
        assert!(matches!(
            &*warnings[0].kind,
            ConfigErrorKind::ReservedColor { scope, .. } if scope == "comment"
        ));
    }

    #[test]
    fn replace_preview_scopes_have_a_default_and_take_quoted_keys() {
        let theme = Theme::default();
        assert!(theme.style("ui.replace.new").fg.is_some());
        assert!(theme.style("ui.replace.current").reverse);

        let (theme, warnings) = load_theme(
            file(),
            Some("[\"ui.replace.current\"]\nreverse = false\nunderline = true\n"),
        )
        .expect("quoted ui scope should load");
        assert!(warnings.is_empty());
        let current = theme.style("ui.replace.current");
        assert!(!current.reverse);
        assert!(current.underline);
    }

    #[test]
    fn a_state_scope_takes_a_reserved_colour_without_warning() {
        let theme = Theme::default();
        assert_eq!(theme.style("ui.state.ai").fg, Some((0x6E, 0xA8, 0xFF)));
        let (_, warnings) =
            load_theme(file(), Some("[\"ui.state.alarm\"]\nfg = \"#F2B705\"\n")).unwrap();
        assert!(warnings.is_empty());
        let (_, warnings) = load_theme(file(), Some("[\"ui.list\"]\nfg = \"#F2B705\"\n")).unwrap();
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn escopo_desconhecido_e_erro_fatal() {
        let err = load_theme(file(), Some("[funcao]\nfg = \"#112233\"\n")).unwrap_err();
        assert!(matches!(
            &*err.kind,
            ConfigErrorKind::UnknownThemeScope { scope } if scope == "funcao"
        ));
    }

    #[test]
    fn campo_desconhecido_e_erro_fatal() {
        let err = load_theme(file(), Some("[comment]\nbackground = \"#112233\"\n")).unwrap_err();
        assert!(matches!(
            &*err.kind,
            ConfigErrorKind::UnknownStyleField { field, .. } if field == "background"
        ));
    }

    #[test]
    fn cor_em_formato_invalido_e_erro_fatal() {
        let err = load_theme(file(), Some("[comment]\nfg = \"vermelho\"\n")).unwrap_err();
        assert!(matches!(
            &*err.kind,
            ConfigErrorKind::InvalidHexColor { .. }
        ));
    }
}

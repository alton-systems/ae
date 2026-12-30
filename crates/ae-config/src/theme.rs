//! `theme.toml` — mapa escopo → estilo
//! (docs/decisions/0010-destaque-de-sintaxe.md). Camada só de usuário,
//! como `keymap.toml` (ADR 0007 §1/§4): não existe `theme.toml` de
//! projeto — aparência é de quem edita, não do código. Aplicado por
//! **campo**, por cima do tema embutido "fossa"
//! ([`DEFAULT_THEME_TOML`]): `[comment]\nfg = "#112233"` troca só a
//! cor, mantém o itálico que o padrão já declarava pra aquele escopo.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::{ConfigError, ConfigErrorKind};
use crate::fossa::{self, Rgb};

/// The colours reserved for a state: an agent, another person, added or
/// ok, an error, something that needs you (ADR 0010 §4, amended by
/// docs/decisions/0027-fossa.md). The default theme's syntax never uses
/// them (`the_default_syntax_uses_no_reserved_colour`, below); a user's
/// theme may, with a warning and never an error (`load_theme` returns it
/// in `warnings`).
pub const RESERVED_STATE_COLORS: [Rgb; 5] = [
    fossa::AGENT,
    fossa::OTHER,
    fossa::LIVE,
    fossa::ERROR,
    fossa::ATTENTION,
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
/// lists open in (crates/zigen/SPEC.md §5.15): its bar on top is
/// `ui.list.bar`, the lines around it `ui.list.frame`. [`STATE_SCOPES`] show a
/// state, so they are where the reserved colours belong. `ui.author.*`
/// say who wrote something, and `ui.modeline*` are the line under each
/// window (docs/fossa.md). `ui.label` is a hint's words, and whatever
/// stands beside what matters.
const SCOPE_KEYS: &[&str] = &[
    "text",
    "comment",
    "keyword",
    "string",
    "number",
    "constant",
    "type",
    "definition",
    "punctuation",
    "operator",
    "builtin",
    "heading",
    "code",
    "link",
    "ui.replace.new",
    "ui.replace.current",
    "ui.selection",
    "ui.selection.secondary",
    "ui.cursor.secondary",
    "ui.cursor",
    "ui.cursor.line",
    "ui.margin",
    "ui.margin.current",
    "ui.backdrop",
    "ui.list",
    "ui.list.border",
    "ui.list.frame",
    "ui.list.bar",
    "ui.list.title",
    "ui.list.dim",
    "ui.list.key",
    "ui.list.selected",
    "ui.label",
    "ui.modeline",
    "ui.modeline.inactive",
    "ui.modeline.mode",
    "ui.modeline.chip",
    "ui.modeline.agent",
    "ui.modeline.error",
    "ui.state.ok",
    "ui.state.ai",
    "ui.state.error",
    "ui.state.attention",
    "ui.diff.added",
    "ui.diff.ai",
    "ui.diff.removed",
    "ui.notice",
    "ui.notice.ai",
    "ui.notice.alarm",
    "ui.notice.error",
    "ui.author.you",
    "ui.author.agent",
    "ui.author.other",
    "ui.author.external",
];

/// A scope's old name: `ui.state.alarm` was errors and destructive
/// commands until fossa split what "alarm" meant. A theme that still
/// has it keeps working.
const RENAMED_SCOPES: &[(&str, &str)] = &[("ui.state.alarm", "ui.state.error")];

/// The scopes that stand for a state or an author: a reserved colour
/// there is what it is for, and doesn't warn.
pub const STATE_SCOPES: &[&str] = &[
    "ui.replace.new",
    "ui.modeline.agent",
    "ui.modeline.error",
    "ui.state.ok",
    "ui.state.ai",
    "ui.state.error",
    "ui.state.attention",
    "ui.diff.added",
    "ui.diff.ai",
    "ui.diff.removed",
    "ui.notice",
    "ui.notice.ai",
    "ui.notice.alarm",
    "ui.notice.error",
    "ui.author.you",
    "ui.author.agent",
    "ui.author.other",
    "ui.author.external",
];

/// The built-in theme, "fossa": the palette of docs/fossa.md. Each
/// `ui.*` scope has its role's colour, and code the logo's aqua scale
/// for its structure and blue-greys for the rest. A user's
/// `theme.toml` overrides the fields it wants, scope by scope.
/// The theme before it is contrib/themes/console.toml.
pub const DEFAULT_THEME_TOML: &str = r##"
[text]
fg = "#D6E4EA"

# its own: dim is under 4.5:1 on the cursor's line
[comment]
fg = "#7A8995"
italic = true

[keyword]
fg = "#5EEAD4"
bold = true

[definition]
fg = "#E6FFFA"
bold = true

[constant]
fg = "#CCFBF1"
bold = true

[number]
fg = "#CCFBF1"
bold = true

[type]
fg = "#A7F3E4"

[string]
fg = "#8FCFC5"

# muted
[punctuation]
fg = "#8A9BA6"

# muted
[operator]
fg = "#8A9BA6"

# muted
[builtin]
fg = "#8A9BA6"

[heading]
bold = true

[code]
fg = "#8FCFC5"

[link]
underline = true

# live
["ui.replace.new"]
fg = "#86EFAC"
bold = true

# fg on match: comments and punctuation aren't readable on it
["ui.replace.current"]
fg = "#D6E4EA"
bg = "#134E4A"

# fg on region, as on match
["ui.selection"]
fg = "#D6E4EA"
bg = "#23384A"

# fg on region, darker, so the primary stands out. Not underline: that means a
# link, and diagnostics later.
["ui.selection.secondary"]
fg = "#D6E4EA"
bg = "#192A38"

# bg on accent: a cursor that isn't the terminal's own
["ui.cursor.secondary"]
fg = "#0A0F14"
bg = "#2DD4BF"

# accent: the filter's ›, the letters that match it and the "=" line's >
["ui.cursor"]
fg = "#2DD4BF"
bold = true

# line: the text behind an open list, the same characters, quieter
["ui.backdrop"]
fg = "#26323C"

# line, drawn faint under the whole line
["ui.cursor.line"]
fg = "#26323C"

# dim
["ui.margin"]
fg = "#71808B"

# fg
["ui.margin.current"]
fg = "#D6E4EA"
bold = true

# fg on panel
["ui.list"]
fg = "#D6E4EA"
bg = "#0F1419"

# line
["ui.list.border"]
fg = "#26323C"

# accent: the open list has the focus
["ui.list.frame"]
fg = "#2DD4BF"

# bg on accent
["ui.list.bar"]
fg = "#0A0F14"
bg = "#2DD4BF"
bold = true

# fg
["ui.list.title"]
fg = "#D6E4EA"
bold = true

# dim
["ui.list.dim"]
fg = "#71808B"

# fg
["ui.list.key"]
fg = "#D6E4EA"
bold = true

# bg on selected
["ui.list.selected"]
fg = "#0A0F14"
bg = "#F5C26B"

# muted
["ui.label"]
fg = "#8A9BA6"

# fg on panel
["ui.modeline"]
fg = "#D6E4EA"
bg = "#0F1419"

# dim on panel
["ui.modeline.inactive"]
fg = "#71808B"
bg = "#0F1419"

# bg on accent
["ui.modeline.mode"]
fg = "#0A0F14"
bg = "#2DD4BF"
bold = true

# chip: only the background, each thing on it has its own colour
["ui.modeline.chip"]
bg = "#1A2229"

# bg on agent: it asks for permission
["ui.modeline.agent"]
fg = "#0A0F14"
bg = "#D49A4A"
bold = true

# bg on error: it stopped on an error
["ui.modeline.error"]
fg = "#0A0F14"
bg = "#EF4444"
bold = true

# live
["ui.state.ok"]
fg = "#86EFAC"

# agent
["ui.state.ai"]
fg = "#D49A4A"

# error
["ui.state.error"]
fg = "#EF4444"

# attention
["ui.state.attention"]
fg = "#A78BFA"

# live
["ui.diff.added"]
fg = "#86EFAC"

# agent
["ui.diff.ai"]
fg = "#D49A4A"

# error
["ui.diff.removed"]
fg = "#EF4444"

# muted
["ui.notice"]
fg = "#8A9BA6"

# agent
["ui.notice.ai"]
fg = "#D49A4A"

# attention
["ui.notice.alarm"]
fg = "#A78BFA"

# error
["ui.notice.error"]
fg = "#EF4444"

# accent
["ui.author.you"]
fg = "#2DD4BF"

# agent
["ui.author.agent"]
fg = "#D49A4A"

# other
["ui.author.other"]
fg = "#6EA8FF"

# muted
["ui.author.external"]
fg = "#8A9BA6"
"##;

/// "fossa-matrix", laid over [`DEFAULT_THEME_TOML`]: the code all in
/// aqua, and the interface the same but for the line numbers. Its
/// background, `#060B0D`, is the terminal's to set.
const MATRIX_THEME_TOML: &str = r##"
[text]
fg = "#B6E8E0"

[comment]
fg = "#3F8F86"

[string]
fg = "#99F6E4"

[code]
fg = "#99F6E4"

[punctuation]
fg = "#4FB3A6"

[operator]
fg = "#4FB3A6"

[builtin]
fg = "#4FB3A6"

["ui.margin"]
fg = "#3F8F86"
"##;

/// A theme that comes with ae: the option `theme`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThemeName {
    #[default]
    Fossa,
    FossaMatrix,
}

impl ThemeName {
    pub const NAMES: [&str; 2] = ["fossa", "fossa-matrix"];

    pub fn from_name(name: &str) -> Option<ThemeName> {
        match name {
            "fossa" => Some(ThemeName::Fossa),
            "fossa-matrix" => Some(ThemeName::FossaMatrix),
            _ => None,
        }
    }

    fn styles(self) -> BTreeMap<String, Style> {
        let file = Path::new("theme.toml");
        let mut styles = parse_theme_toml(file, DEFAULT_THEME_TOML, &BTreeMap::new())
            .expect("the built-in theme is valid");
        if self == ThemeName::FossaMatrix {
            let matrix = parse_theme_toml(file, MATRIX_THEME_TOML, &styles);
            styles.extend(matrix.expect("the built-in theme is valid"));
        }
        styles
    }
}

/// O estilo de um escopo — qualquer campo ausente de um
/// `theme.toml` do usuário herda o que o padrão embutido já tinha
/// pra aquele escopo (merge por campo, não por escopo inteiro).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    pub fg: Option<(u8, u8, u8)>,
    /// Background; `None` keeps the terminal's.
    pub bg: Option<(u8, u8, u8)>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// Swap foreground and background.
    pub reverse: bool,
}

/// O tema resolvido — padrão embutido com o `theme.toml` do usuário
/// (se houver) aplicado por cima, campo a campo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    styles: BTreeMap<String, Style>,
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
        load_theme(Path::new("theme.toml"), ThemeName::Fossa, Some(source)).map(|(theme, _)| theme)
    }

    /// The theme `name` as it comes, with no `theme.toml` over it.
    pub fn built_in(name: ThemeName) -> Theme {
        Theme {
            styles: name.styles(),
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Theme::built_in(ThemeName::Fossa)
    }
}

/// Carrega o tema: o embutido `name` com `user_source` (se
/// houver) aplicado por cima, campo a campo. `file` é só pra apontar
/// erros/avisos — nunca lido aqui (quem chama já leu, como em
/// `crate::loader`).
pub(crate) fn load_theme(
    file: &Path,
    name: ThemeName,
    user_source: Option<&str>,
) -> Result<(Theme, Vec<ConfigError>), ConfigError> {
    let mut styles = name.styles();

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
    base: &BTreeMap<String, Style>,
) -> Result<BTreeMap<String, Style>, ConfigError> {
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

    let mut styles = BTreeMap::new();
    for (written, scope_value) in table {
        let scope = &RENAMED_SCOPES
            .iter()
            .find(|(old, _)| old == written)
            .map_or_else(|| written.clone(), |(_, new)| new.to_string());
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

        // A renamed scope's two names are one: `styles` first.
        let mut style = styles
            .get(scope)
            .or_else(|| base.get(scope))
            .copied()
            .unwrap_or_default();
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
                    // "none": the terminal's own, where the layer
                    // below sets a colour.
                    let color = match text {
                        "none" => None,
                        _ => Some(parse_hex_color(file, scope, field, text)?),
                    };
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
    fn selections_are_a_background_and_never_underlined() {
        let theme = Theme::default();
        assert_eq!(theme.style("ui.selection").bg, Some(fossa::REGION));
        let secondary = theme.style("ui.selection.secondary");
        assert!(!secondary.underline);
        let bg = secondary.bg.unwrap();
        assert!(fossa::luminance(bg) < fossa::luminance(fossa::REGION));
        assert!(fossa::luminance(bg) > fossa::luminance(fossa::PANEL));
    }

    #[test]
    fn a_user_theme_can_set_a_background() {
        let (theme, warnings) = load_theme(
            Path::new("theme.toml"),
            ThemeName::Fossa,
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

    const BUILT_IN: [ThemeName; 2] = [ThemeName::Fossa, ThemeName::FossaMatrix];
    /// What the terminal has under fossa-matrix.
    const MATRIX_BG: Rgb = (0x06, 0x0B, 0x0D);

    fn code_scopes() -> impl Iterator<Item = &'static str> {
        let scopes = SCOPE_KEYS.iter().copied();
        scopes.filter(|key| !key.starts_with("ui."))
    }

    #[test]
    fn every_name_of_a_theme_is_a_theme() {
        assert_eq!(
            ThemeName::NAMES.map(ThemeName::from_name),
            BUILT_IN.map(Some)
        );
    }

    #[test]
    fn no_built_in_theme_uses_a_reserved_colour_for_anything_else() {
        for name in BUILT_IN {
            let (_, warnings) = load_theme(file(), name, None).expect("it loads");
            assert!(warnings.is_empty(), "{name:?}: {warnings:?}");
        }
    }

    /// The accent is the cursor's, the focus's and yours, and the other
    /// roles say something too: of them all, code has only the greys.
    #[test]
    fn code_never_has_a_roles_colour() {
        let roles = [
            fossa::ACCENT,
            fossa::TEAL_DARK,
            fossa::SELECTED,
            fossa::AGENT,
            fossa::OTHER,
            fossa::LIVE,
            fossa::ERROR,
            fossa::ATTENTION,
        ];
        for name in BUILT_IN {
            let theme = Theme::built_in(name);
            for key in code_scopes() {
                let style = theme.style(key);
                assert_eq!(style.bg, None, "{name:?}, {key}");
                assert!(
                    !style.fg.is_some_and(|fg| roles.contains(&fg)),
                    "{name:?}, {key}"
                );
            }
        }
    }

    /// The faint background under the cursor's line, as `ae` draws it.
    fn cursor_line(theme: &Theme, under: Rgb) -> Rgb {
        let line = theme.style("ui.cursor.line").fg.expect("it has a colour");
        fossa::blend(line, under, fossa::CURSOR_LINE_TINT)
    }

    /// In a search match and in marked text the background's own `fg`
    /// goes over the token's (`styled_line`, in `ae`).
    #[test]
    fn every_token_is_readable_on_every_background_it_is_drawn_on() {
        for name in BUILT_IN {
            let theme = Theme::built_in(name);
            let text = theme.style("text").fg.expect("the text has a colour");
            for key in code_scopes().chain(["ui.margin", "ui.margin.current", "ui.label"]) {
                let token = theme.style(key).fg.unwrap_or(text);
                for (under, background) in [
                    ("bg", fossa::BG),
                    ("matrix's bg", MATRIX_BG),
                    ("the cursor's line", cursor_line(&theme, fossa::BG)),
                    (
                        "the cursor's line, matrix's",
                        cursor_line(&theme, MATRIX_BG),
                    ),
                ] {
                    // There the number is in `ui.margin.current`, and
                    // the rest that is quiet in `ui.label`.
                    if key == "ui.margin" && under.starts_with("the cursor") {
                        continue;
                    }
                    let ratio = fossa::contrast(token, background);
                    assert!(ratio >= 4.5, "{name:?}, {key} on {under}: {ratio:.2}");
                }
                for over in [
                    "ui.replace.current",
                    "ui.selection",
                    "ui.selection.secondary",
                ] {
                    let over_style = theme.style(over);
                    let background = over_style.bg.expect("it is a background");
                    let drawn = over_style.fg.unwrap_or(token);
                    let ratio = fossa::contrast(drawn, background);
                    assert!(ratio >= 4.5, "{name:?}, {key} in {over}: {ratio:.2}");
                }
            }
        }
        // Why they have a `fg` of their own.
        for quiet in [fossa::DIM, fossa::MUTED] {
            assert!(fossa::contrast(quiet, fossa::MATCH) < 4.5);
            assert!(fossa::contrast(quiet, fossa::REGION) < 4.5);
        }
    }

    #[test]
    fn matrix_is_fossa_but_for_the_code_and_the_line_numbers() {
        let fossa = Theme::default();
        let matrix = Theme::built_in(ThemeName::FossaMatrix);
        for key in SCOPE_KEYS.iter().filter(|key| key.starts_with("ui.")) {
            let same = fossa.style(key) == matrix.style(key);
            assert_eq!(same, *key != "ui.margin", "{key}");
        }
        // Only the colour changes, never the weight.
        for key in code_scopes() {
            let fg = matrix.style(key).fg;
            assert_eq!(
                Style {
                    fg,
                    ..fossa.style(key)
                },
                matrix.style(key),
                "{key}"
            );
        }
    }

    #[test]
    fn a_users_theme_goes_over_the_one_chosen() {
        let source = "[string]\nfg = \"#112233\"\n";
        let (theme, _) = load_theme(file(), ThemeName::FossaMatrix, Some(source)).unwrap();
        assert_eq!(theme.style("string").fg, Some((0x11, 0x22, 0x33)));
        assert_eq!(theme.style("text").fg, Some((0xB6, 0xE8, 0xE0)));
    }

    /// The scheme's slots for code are the default theme's colours.
    #[test]
    fn the_exports_follow_the_default_theme() {
        let theme = Theme::default();
        let hex = |(r, g, b): Rgb| format!("{r:02x}{g:02x}{b:02x}");
        let code = |key: &str| hex(theme.style(key).fg.expect("it has a colour"));
        let base16 = include_str!("../../../contrib/themes/fossa/base16-fossa.yaml");
        for (slot, colour) in [
            ("base00", hex(fossa::BG)),
            ("base02", hex(fossa::LINE)),
            ("base03", code("comment")),
            ("base04", code("punctuation")),
            ("base05", code("text")),
            ("base09", code("constant")),
            ("base0A", code("type")),
            ("base0B", code("string")),
            ("base0C", code("string")),
            ("base0D", code("definition")),
            ("base0E", code("keyword")),
        ] {
            assert!(base16.contains(&format!("{slot}: \"{colour}\"")), "{slot}");
        }
        let kitty = include_str!("../../../contrib/themes/fossa/kitty.conf");
        let setting = |name: &str| {
            let mut lines = kitty.lines().filter_map(|line| line.split_once(' '));
            let value = lines
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.trim());
            value.unwrap_or_else(|| panic!("no {name}")).to_string()
        };
        for (name, colour) in [
            ("background", hex(fossa::BG)),
            ("foreground", code("text")),
            ("selection_background", hex(fossa::REGION)),
            ("selection_foreground", hex(fossa::FG)),
            ("color8", code("comment")),
            ("color15", code("definition")),
        ] {
            assert_eq!(setting(name), format!("#{colour}"), "{name}");
        }
    }

    #[test]
    fn every_interface_colour_is_a_role() {
        let roles = [
            fossa::BG,
            fossa::PANEL,
            fossa::CHIP,
            fossa::LINE,
            fossa::FG,
            fossa::MUTED,
            fossa::DIM,
            fossa::ACCENT,
            fossa::SELECTED,
            fossa::AGENT,
            fossa::OTHER,
            fossa::LIVE,
            fossa::ERROR,
            fossa::ATTENTION,
            fossa::REGION,
            fossa::MATCH,
        ];
        let theme = Theme::default();
        for key in SCOPE_KEYS.iter().filter(|key| key.starts_with("ui.")) {
            let style = theme.style(key);
            assert_ne!(style, Style::default(), "{key} has no style");
            // The one shade of its own: a darker region.
            if *key == "ui.selection.secondary" {
                continue;
            }
            for colour in [style.fg, style.bg].into_iter().flatten() {
                assert!(roles.contains(&colour), "{key}");
            }
            assert_eq!(
                style.bg == Some(fossa::SELECTED),
                *key == "ui.list.selected"
            );
        }
    }

    #[test]
    fn the_default_styles_what_ponto_says() {
        let theme = Theme::default();
        let fg = |r, g, b| Style {
            fg: Some((r, g, b)),
            ..Style::default()
        };
        let text = fg(0xD6, 0xE4, 0xEA);
        assert_eq!(theme.style("text"), text);
        let keyword = Style {
            bold: true,
            ..fg(0x5E, 0xEA, 0xD4)
        };
        assert_eq!(theme.style("keyword"), keyword);
        let comment = Style {
            italic: true,
            ..fg(0x7A, 0x89, 0x95)
        };
        assert_eq!(theme.style("comment"), comment);
        assert_eq!(theme.style("punctuation"), fg(0x8A, 0x9B, 0xA6));
        let link = Style {
            underline: true,
            ..Style::default()
        };
        assert_eq!(theme.style("link"), link);
        // No scope: functions, variables, the rest.
        assert_eq!(theme.style("function"), Style::default());
    }

    /// console over fossa is the theme ae had: nothing of fossa's
    /// shows through.
    #[test]
    fn console_leaves_nothing_of_fossa() {
        let source = include_str!("../../../contrib/themes/console.toml");
        for name in BUILT_IN {
            let (theme, warnings) = load_theme(file(), name, Some(source)).unwrap();
            assert!(warnings.is_empty(), "{warnings:?}");
            let alone = parse_theme_toml(file(), source, &BTreeMap::new()).unwrap();
            for key in SCOPE_KEYS {
                assert_eq!(Some(&theme.style(key)), alone.get(*key), "{name:?}, {key}");
            }
        }
    }

    #[test]
    fn a_renamed_scope_still_works_and_the_new_name_wins() {
        let old = "[\"ui.state.alarm\"]\nfg = \"#112233\"\nbold = true\n";
        let (theme, warnings) = load_theme(file(), ThemeName::Fossa, Some(old)).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(theme.style("ui.state.error").fg, Some((0x11, 0x22, 0x33)));

        let both = format!("{old}[\"ui.state.error\"]\nfg = \"#445566\"\n");
        let (theme, _) = load_theme(file(), ThemeName::Fossa, Some(&both)).unwrap();
        let error = theme.style("ui.state.error");
        assert_eq!(error.fg, Some((0x44, 0x55, 0x66)));
        assert!(error.bold);
    }

    #[test]
    fn none_is_the_terminals_own_colour() {
        let source = "[\"ui.list\"]\nbg = \"none\"\n";
        let (theme, _) = load_theme(file(), ThemeName::Fossa, Some(source)).unwrap();
        assert_eq!(theme.style("ui.list").bg, None);
        assert_eq!(theme.style("ui.list").fg, Some(fossa::FG));
    }

    #[test]
    fn usuario_sobrescreve_so_o_campo_que_declarar() {
        let (theme, warnings) = load_theme(
            file(),
            ThemeName::Fossa,
            Some("[comment]\nfg = \"#112233\"\n"),
        )
        .expect("deveria carregar");
        assert!(warnings.is_empty());
        let comment = theme.style("comment");
        assert_eq!(comment.fg, Some((0x11, 0x22, 0x33)));
        // `italic` não foi redeclarado — continua o do padrão.
        assert!(comment.italic);
    }

    #[test]
    fn usuario_pode_usar_cor_reservada_mas_gera_aviso() {
        let (theme, warnings) = load_theme(
            file(),
            ThemeName::Fossa,
            Some("[comment]\nfg = \"#6EA8FF\"\n"),
        )
        .expect("deveria carregar");
        assert_eq!(theme.style("comment").fg, Some((0x6E, 0xA8, 0xFF)));
        assert_eq!(warnings.len(), 1);
        assert!(matches!(
            &*warnings[0].kind,
            ConfigErrorKind::ReservedColor { scope, .. } if scope == "comment"
        ));
    }

    #[test]
    fn warnings_come_in_the_order_of_the_scopes_names() {
        let scopes = ["comment", "keyword", "number", "string", "type"];
        let source: String = scopes
            .iter()
            .rev()
            .map(|scope| format!("[{scope}]\nfg = \"#6EA8FF\"\n"))
            .collect();
        let (_, warnings) = load_theme(file(), ThemeName::Fossa, Some(&source)).unwrap();
        let warned: Vec<&str> = warnings
            .iter()
            .map(|warning| match &*warning.kind {
                ConfigErrorKind::ReservedColor { scope, .. } => scope.as_str(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(warned, scopes);
    }

    #[test]
    fn replace_preview_scopes_have_a_default_and_take_quoted_keys() {
        let theme = Theme::default();
        assert!(theme.style("ui.replace.new").fg.is_some());
        assert_eq!(theme.style("ui.replace.current").bg, Some(fossa::MATCH));

        let (theme, warnings) = load_theme(
            file(),
            ThemeName::Fossa,
            Some("[\"ui.replace.current\"]\nreverse = true\nunderline = true\n"),
        )
        .expect("quoted ui scope should load");
        assert!(warnings.is_empty());
        let current = theme.style("ui.replace.current");
        assert!(current.reverse);
        assert!(current.underline);
    }

    #[test]
    fn a_state_scope_takes_a_reserved_colour_without_warning() {
        let theme = Theme::default();
        assert_eq!(theme.style("ui.state.ai").fg, Some(fossa::AGENT));
        let (_, warnings) = load_theme(
            file(),
            ThemeName::Fossa,
            Some("[\"ui.state.error\"]\nfg = \"#A78BFA\"\n"),
        )
        .unwrap();
        assert!(warnings.is_empty());
        let (_, warnings) = load_theme(
            file(),
            ThemeName::Fossa,
            Some("[\"ui.list\"]\nfg = \"#A78BFA\"\n"),
        )
        .unwrap();
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn escopo_desconhecido_e_erro_fatal() {
        let err = load_theme(
            file(),
            ThemeName::Fossa,
            Some("[funcao]\nfg = \"#112233\"\n"),
        )
        .unwrap_err();
        assert!(matches!(
            &*err.kind,
            ConfigErrorKind::UnknownThemeScope { scope } if scope == "funcao"
        ));
    }

    #[test]
    fn campo_desconhecido_e_erro_fatal() {
        let err = load_theme(
            file(),
            ThemeName::Fossa,
            Some("[comment]\nbackground = \"#112233\"\n"),
        )
        .unwrap_err();
        assert!(matches!(
            &*err.kind,
            ConfigErrorKind::UnknownStyleField { field, .. } if field == "background"
        ));
    }

    #[test]
    fn cor_em_formato_invalido_e_erro_fatal() {
        let err = load_theme(
            file(),
            ThemeName::Fossa,
            Some("[comment]\nfg = \"vermelho\"\n"),
        )
        .unwrap_err();
        assert!(matches!(
            &*err.kind,
            ConfigErrorKind::InvalidHexColor { .. }
        ));
    }
}

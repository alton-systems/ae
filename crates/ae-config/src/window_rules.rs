//! Where a buffer that a command opens goes
//! (docs/decisions/0026-placement-notifications-scratchpad.md §2): the
//! rules, and the built-in ones. `ae` asks them for a place and makes
//! the window; nothing here knows about windows.
//!
//! The rules are `[[window_rule]]` tables. [`parse_window_rules`] reads
//! and checks them wherever they come from: your `config.toml` (at
//! startup, on reload and for `ae --check-config`) and the built-in
//! `window-rules.toml`.

use std::path::Path;
use std::sync::LazyLock;

use toml_edit::{ImDocument, Item, TableLike};

use crate::error::{
    ConfigError, ConfigErrorKind, OptionProblem, WindowRuleProblem, line_col, not_toml,
};
use crate::suggest;

/// The key the rules are under.
pub(crate) const WINDOW_RULE: &str = "window_rule";

/// What a special buffer is, for a rule's `kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BufferKind {
    /// `*review*`.
    Review,
    /// What ae says that needs more than the echo area: `*messages*`,
    /// `*ashilla*`, `*answer*`.
    Output,
    /// A page ae writes: `*intro*`, `*help*`, `*sponsor*`, `*config*`.
    Page,
    /// A file a command opens beside its page: `config.toml`.
    File,
    /// `*scratch*`.
    Scratch,
    /// A buffer a package opened.
    Package,
}

/// The buffers ae itself opens, by their names as shown.
const AE_BUFFERS: &[(&str, BufferKind)] = &[
    ("*review*", BufferKind::Review),
    ("*messages*", BufferKind::Output),
    ("*ashilla*", BufferKind::Output),
    ("*answer*", BufferKind::Output),
    ("*intro*", BufferKind::Page),
    ("*help*", BufferKind::Page),
    ("*sponsor*", BufferKind::Page),
    ("*config*", BufferKind::Page),
    ("config.toml", BufferKind::File),
    ("*scratch*", BufferKind::Scratch),
];

impl BufferKind {
    /// The kind of the special buffer shown as `name`: any that isn't
    /// one of ae's own is a package's.
    pub fn of(name: &str) -> BufferKind {
        AE_BUFFERS
            .iter()
            .find(|(known, _)| *known == name)
            .map_or(BufferKind::Package, |(_, kind)| *kind)
    }

    const NAMES: &[(&str, BufferKind)] = &[
        ("review", BufferKind::Review),
        ("output", BufferKind::Output),
        ("page", BufferKind::Page),
        ("file", BufferKind::File),
        ("scratch", BufferKind::Scratch),
        ("package", BufferKind::Package),
    ];
}

/// Which buffers a rule is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleTarget {
    /// One buffer, by its name as shown: `*review*`.
    Buffer(String),
    /// Every buffer of a kind.
    Kind(BufferKind),
}

/// The side of the window it splits that a new window goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitSide {
    Right,
    Left,
    Below,
    Above,
}

/// The edge of the screen a side column is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
}

/// Where a rule opens a buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulePlace {
    /// In the active window.
    Here,
    /// In a split of the active window.
    Split {
        side: SplitSide,
        /// The new window's share of the one it splits, in percent.
        size: u8,
        /// Rules with the same name use the same window.
        share: Option<String>,
    },
    /// In a column of its own on the screen's edge, outside the splits.
    Side { edge: Edge, columns: u16 },
    /// Over the others, until it closes.
    Float(FloatSize),
    /// In the scratchpad, shown.
    Scratchpad(FloatSize),
}

/// A floating window's size, in percent of the windows' area. `None`:
/// the options `scratchpad_width` and `scratchpad_height`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FloatSize {
    pub width: Option<u8>,
    pub height: Option<u8>,
}

/// One rule: these buffers open there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowRule {
    pub target: RuleTarget,
    pub place: RulePlace,
    /// Whether opening the buffer goes to its window.
    pub focus: bool,
}

impl WindowRule {
    /// Whether this rule is about the buffer shown as `name`, of `kind`.
    pub fn matches(&self, name: &str, kind: BufferKind) -> bool {
        match &self.target {
            RuleTarget::Buffer(buffer) => buffer == name,
            RuleTarget::Kind(wanted) => *wanted == kind,
        }
    }
}

/// The rules ae comes with, after yours. A test reads the file, so it
/// always parses.
pub fn builtin_window_rules() -> &'static [WindowRule] {
    static RULES: LazyLock<Vec<WindowRule>> = LazyLock::new(|| {
        parse_window_rules(Path::new("window-rules.toml"), BUILTIN)
            .map(|parsed| parsed.rules)
            .unwrap_or_default()
    });
    &RULES
}

const BUILTIN: &str = include_str!("../window-rules.toml");

/// What [`parse_window_rules`] read.
#[derive(Debug, Default)]
pub struct ParsedRules {
    pub rules: Vec<WindowRule>,
    /// Rules that can never match.
    pub warnings: Vec<ConfigError>,
}

const FIELDS: &[&str] = &[
    "buffer", "kind", "open", "size", "edge", "columns", "width", "height", "share", "focus",
];

/// What `open` may say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Open {
    Here,
    Split(SplitSide),
    Side,
    Float,
    Scratchpad,
}

const OPENS: &[(&str, Open)] = &[
    ("here", Open::Here),
    ("right", Open::Split(SplitSide::Right)),
    ("left", Open::Split(SplitSide::Left)),
    ("below", Open::Split(SplitSide::Below)),
    ("above", Open::Split(SplitSide::Above)),
    ("side", Open::Side),
    ("float", Open::Float),
    ("scratchpad", Open::Scratchpad),
];

const EDGES: &[(&str, Edge)] = &[("left", Edge::Left), ("right", Edge::Right)];

impl Open {
    /// Whether a rule that opens here has a use for `field`.
    fn uses(self, field: &str) -> bool {
        match field {
            "size" | "share" => matches!(self, Open::Split(_)),
            "edge" | "columns" => self == Open::Side,
            "width" | "height" => matches!(self, Open::Float | Open::Scratchpad),
            // The others always go there.
            "focus" => matches!(self, Open::Split(_) | Open::Side),
            _ => true,
        }
    }
}

/// Reads the `[[window_rule]]` tables of `source`, a file called
/// `file`, whatever else is in it. Every error it finds, each with its
/// line and column.
pub fn parse_window_rules(file: &Path, source: &str) -> Result<ParsedRules, Vec<ConfigError>> {
    let doc: ImDocument<String> = source
        .parse()
        .map_err(|error| vec![not_toml(file, source, &error)])?;
    let Some((key, item)) = doc.get_key_value(WINDOW_RULE) else {
        return Ok(ParsedRules::default());
    };
    let start = |span: Option<std::ops::Range<usize>>| span.map_or(0, |span| span.start);

    let Some(tables) = rule_tables(item) else {
        let at = Reader { file, source };
        let problem = WindowRuleProblem::ExpectedTables;
        return Err(vec![at.rule_error(start(key.span()), problem)]);
    };

    let mut errors = Vec::new();
    let mut parsed = ParsedRules::default();
    // Each rule read so far, with the line it starts on.
    let mut before: Vec<(RuleTarget, usize)> = Vec::new();
    for (table, span) in tables {
        let at = Reader { file, source };
        let header = start(span);
        match at.rule(table, header) {
            Ok(rule) => {
                if let Some(line) = taken_before(&before, &rule.target) {
                    let problem = WindowRuleProblem::NeverMatches { line };
                    parsed.warnings.push(at.rule_error(header, problem));
                }
                before.push((rule.target.clone(), line_col(source, header).0));
                parsed.rules.push(rule);
            }
            Err(mut found) => errors.append(&mut found),
        }
    }
    if errors.is_empty() {
        Ok(parsed)
    } else {
        Err(errors)
    }
}

type RuleTable<'a> = (&'a dyn TableLike, Option<std::ops::Range<usize>>);

/// The rules' tables, written `[[window_rule]]` or, which is the same
/// in TOML, as an array of inline tables.
fn rule_tables(item: &Item) -> Option<Vec<RuleTable<'_>>> {
    if let Some(tables) = item.as_array_of_tables() {
        return Some(
            tables
                .iter()
                .map(|table| (table as &dyn TableLike, table.span()))
                .collect(),
        );
    }
    item.as_array()?
        .iter()
        .map(|value| {
            let table = value.as_inline_table()?;
            Some((table as &dyn TableLike, table.span()))
        })
        .collect()
}

/// The line of the rule that leaves nothing for one about `target`, if
/// the rules `before` it already take every buffer it could match.
fn taken_before(before: &[(RuleTarget, usize)], target: &RuleTarget) -> Option<usize> {
    let line_of = |wanted: &RuleTarget| {
        before
            .iter()
            .find(|(target, _)| target == wanted)
            .map(|(_, line)| *line)
    };
    if let Some(line) = line_of(target) {
        return Some(line);
    }
    match target {
        RuleTarget::Buffer(name) => line_of(&RuleTarget::Kind(BufferKind::of(name))),
        // No list of names covers a kind a package can add to.
        RuleTarget::Kind(BufferKind::Package) => None,
        RuleTarget::Kind(kind) => AE_BUFFERS
            .iter()
            .filter(|(_, of)| of == kind)
            .map(|(name, _)| line_of(&RuleTarget::Buffer(name.to_string())))
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .max(),
    }
}

/// Reads one file's rules, knowing where each thing in it is.
#[derive(Clone, Copy)]
struct Reader<'a> {
    file: &'a Path,
    source: &'a str,
}

impl Reader<'_> {
    fn error(self, offset: usize, kind: ConfigErrorKind) -> ConfigError {
        let (line, column) = line_col(self.source, offset);
        ConfigError::at(self.file, line, column, kind)
    }

    fn rule_error(self, offset: usize, problem: WindowRuleProblem) -> ConfigError {
        self.error(offset, ConfigErrorKind::WindowRule(problem))
    }

    /// One rule, or everything wrong with it.
    fn rule(self, table: &dyn TableLike, header: usize) -> Result<WindowRule, Vec<ConfigError>> {
        let mut errors = Vec::new();
        for (field, _) in table.iter() {
            if !FIELDS.contains(&field) {
                let field = field.to_string();
                let suggestion = suggest::closest(&field, FIELDS);
                let mut error = self.rule_error(
                    key_start(table, &field).unwrap_or(header),
                    WindowRuleProblem::UnknownField { field },
                );
                error.suggestion = suggestion.map(str::to_string);
                errors.push(error);
            }
        }

        let target = self.target(table, header, &mut errors);
        let open = match table.get("open") {
            Some(item) => self.one_of("open", item, header, OPENS, &mut errors),
            None => {
                errors.push(self.rule_error(header, WindowRuleProblem::MissingOpen));
                None
            }
        };
        if let Some(open) = open {
            for field in FIELDS.iter().filter(|field| !open.uses(field)) {
                if let Some(offset) = key_start(table, field) {
                    let problem = WindowRuleProblem::UnusedField {
                        field: field.to_string(),
                        open: name_of(OPENS, open).to_string(),
                    };
                    errors.push(self.rule_error(offset, problem));
                }
            }
        }
        // A field this `open` has no use for has its error already.
        let field = |name: &'static str| {
            table
                .get(name)
                .filter(|_| open.is_none_or(|open| open.uses(name)))
                .map(|item| (name, item))
        };

        let size = self.number(field("size"), 10, 90, header, &mut errors);
        let columns = self.number(field("columns"), 10, 200, header, &mut errors);
        let mut percent = |name| self.number(field(name), 20, 100, header, &mut errors);
        let floating = FloatSize {
            width: percent("width").map(|width| width as u8),
            height: percent("height").map(|height| height as u8),
        };
        let edge = field("edge")
            .and_then(|(name, item)| self.one_of(name, item, header, EDGES, &mut errors));
        let share = field("share")
            .and_then(|(name, item)| self.text(name, item, header, &mut errors))
            .map(str::to_string);
        let focus = field("focus").and_then(|(name, item)| {
            let focus = item.as_bool();
            if focus.is_none() {
                errors.push(self.option_error(name, item, header, OptionProblem::ExpectedBool));
            }
            focus
        });

        let place = match open {
            Some(Open::Here) => Some(RulePlace::Here),
            Some(Open::Split(side)) => Some(RulePlace::Split {
                side,
                size: size.unwrap_or(50) as u8,
                share,
            }),
            Some(Open::Side) => {
                if table.get("edge").is_none() {
                    errors.push(self.rule_error(header, WindowRuleProblem::MissingEdge));
                }
                edge.map(|edge| RulePlace::Side {
                    edge,
                    columns: columns.unwrap_or(40) as u16,
                })
            }
            Some(Open::Float) => Some(RulePlace::Float(floating)),
            Some(Open::Scratchpad) => {
                // Hiding the review would leave its session undecided.
                let review = [
                    RuleTarget::Buffer("*review*".to_string()),
                    RuleTarget::Kind(BufferKind::Review),
                ];
                if target.as_ref().is_some_and(|t| review.contains(t)) {
                    let offset = table.get("open").map_or(header, |i| item_start(i, header));
                    errors.push(self.rule_error(offset, WindowRuleProblem::ReviewInScratchpad));
                }
                Some(RulePlace::Scratchpad(floating))
            }
            None => None,
        };
        match (target, place) {
            (Some(target), Some(place)) if errors.is_empty() => Ok(WindowRule {
                target,
                place,
                focus: focus.unwrap_or(true),
            }),
            _ => Err(errors),
        }
    }

    /// `buffer` or `kind`: exactly one of them.
    fn target(
        self,
        table: &dyn TableLike,
        header: usize,
        errors: &mut Vec<ConfigError>,
    ) -> Option<RuleTarget> {
        match (table.get("buffer"), table.get("kind")) {
            (Some(item), None) => {
                let name = self.text("buffer", item, header, errors)?;
                let bare = name.trim_matches('*');
                let is_file = AE_BUFFERS.contains(&(name, BufferKind::File));
                if !is_file && (bare.is_empty() || name != format!("*{bare}*")) {
                    let problem = WindowRuleProblem::BufferName {
                        value: name.to_string(),
                    };
                    let mut error = self.rule_error(item_start(item, header), problem);
                    if !bare.is_empty() {
                        error = error.with_suggestion(format!("*{bare}*"));
                    }
                    errors.push(error);
                    return None;
                }
                Some(RuleTarget::Buffer(name.to_string()))
            }
            (None, Some(item)) => self
                .one_of("kind", item, header, BufferKind::NAMES, errors)
                .map(RuleTarget::Kind),
            (Some(_), Some(_)) => {
                let offset = key_start(table, "kind").unwrap_or(header);
                errors.push(self.rule_error(offset, WindowRuleProblem::BufferAndKind));
                None
            }
            (None, None) => {
                errors.push(self.rule_error(header, WindowRuleProblem::NoBufferOrKind));
                None
            }
        }
    }

    /// A problem any option of `config.toml` can have, about a rule's
    /// field.
    fn option_error(
        self,
        field: &str,
        item: &Item,
        header: usize,
        problem: OptionProblem,
    ) -> ConfigError {
        let key = format!("{WINDOW_RULE}.{field}");
        self.error(
            item_start(item, header),
            ConfigErrorKind::Option { key, problem },
        )
    }

    fn text<'i>(
        self,
        field: &str,
        item: &'i Item,
        header: usize,
        errors: &mut Vec<ConfigError>,
    ) -> Option<&'i str> {
        let text = item.as_str();
        if text.is_none() {
            errors.push(self.option_error(field, item, header, OptionProblem::ExpectedString));
        }
        text
    }

    fn number(
        self,
        field: Option<(&str, &Item)>,
        min: i64,
        max: i64,
        header: usize,
        errors: &mut Vec<ConfigError>,
    ) -> Option<i64> {
        let (name, item) = field?;
        let problem = match item.as_integer() {
            Some(value) if (min..=max).contains(&value) => return Some(value),
            Some(value) => OptionProblem::IntOutOfRange { value, min, max },
            None => OptionProblem::ExpectedInt,
        };
        errors.push(self.option_error(name, item, header, problem));
        None
    }

    /// The one of `known` that `field` names.
    fn one_of<T: Copy>(
        self,
        field: &str,
        item: &Item,
        header: usize,
        known: &[(&'static str, T)],
        errors: &mut Vec<ConfigError>,
    ) -> Option<T> {
        let value = self.text(field, item, header, errors)?;
        if let Some((_, found)) = known.iter().find(|(name, _)| *name == value) {
            return Some(*found);
        }
        let names: Vec<&str> = known.iter().map(|(name, _)| *name).collect();
        let problem = WindowRuleProblem::UnknownValue {
            field: field.to_string(),
            value: value.to_string(),
            known: names.join(", "),
        };
        let mut error = self.rule_error(item_start(item, header), problem);
        error.suggestion = suggest::closest(value, &names).map(str::to_string);
        errors.push(error);
        None
    }
}

fn name_of<T: PartialEq>(known: &[(&'static str, T)], wanted: T) -> &'static str {
    known
        .iter()
        .find(|(_, value)| *value == wanted)
        .map_or("", |(name, _)| *name)
}

fn key_start(table: &dyn TableLike, field: &str) -> Option<usize> {
    let (key, _) = table.get_key_value(field)?;
    key.span().map(|span| span.start)
}

fn item_start(item: &Item, header: usize) -> usize {
    item.span().map_or(header, |span| span.start)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> Result<ParsedRules, Vec<ConfigError>> {
        parse_window_rules(Path::new("config.toml"), source)
    }

    /// The rules of `source`, which must have no error and no warning.
    fn rules(source: &str) -> Vec<WindowRule> {
        let parsed = parse(source).expect("valid rules");
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        parsed.rules
    }

    /// Each error of `source` as its log text.
    fn errors(source: &str) -> Vec<String> {
        let errors = parse(source).expect_err("invalid rules");
        errors.iter().map(ToString::to_string).collect()
    }

    fn buffer(name: &str) -> RuleTarget {
        RuleTarget::Buffer(name.to_string())
    }

    #[test]
    fn every_field_is_read() {
        let rules = rules(
            r#"
tab_width = 2

[[window_rule]]
buffer = "*review*"
open = "below"
size = 40
share = "bottom"
focus = false

[[window_rule]]
buffer = "*help*"
open = "side"
edge = "right"
columns = 72

[[window_rule]]
kind = "package"
open = "here"
"#,
        );
        assert_eq!(
            rules,
            vec![
                WindowRule {
                    target: buffer("*review*"),
                    place: RulePlace::Split {
                        side: SplitSide::Below,
                        size: 40,
                        share: Some("bottom".to_string()),
                    },
                    focus: false,
                },
                WindowRule {
                    target: buffer("*help*"),
                    place: RulePlace::Side {
                        edge: Edge::Right,
                        columns: 72,
                    },
                    focus: true,
                },
                WindowRule {
                    target: RuleTarget::Kind(BufferKind::Package),
                    place: RulePlace::Here,
                    focus: true,
                },
            ]
        );
    }

    #[test]
    fn every_place_and_kind_is_known_and_the_defaults_are_the_adrs() {
        for (name, side) in [
            ("right", SplitSide::Right),
            ("left", SplitSide::Left),
            ("below", SplitSide::Below),
            ("above", SplitSide::Above),
        ] {
            for (kind_name, kind) in BufferKind::NAMES {
                let source =
                    format!("[[window_rule]]\nkind = \"{kind_name}\"\nopen = \"{name}\"\n");
                assert_eq!(
                    rules(&source),
                    vec![WindowRule {
                        target: RuleTarget::Kind(*kind),
                        place: RulePlace::Split {
                            side,
                            size: 50,
                            share: None
                        },
                        focus: true,
                    }]
                );
            }
        }
        let side = rules(r#"window_rule = [{ kind = "page", open = "side", edge = "left" }]"#);
        assert_eq!(
            side[0].place,
            RulePlace::Side {
                edge: Edge::Left,
                columns: 40
            }
        );
    }

    #[test]
    fn each_mistake_is_an_error_with_its_line_and_column() {
        // The rule, one field a line from line 2 on, and what is said.
        for (fields, said) in [
            (
                r#"buffer = "*help*"; open = "here"; sise = 3"#,
                r#":4:1: window_rule: unknown field "sise" (did you mean "size"?)"#,
            ),
            (
                r#"buffer = "*help*"; open = "sidewise""#,
                r#":3:8: window_rule.open: unknown value "sidewise""#,
            ),
            (
                r#"buffer = "*help*"; open = "rigt""#,
                r#"(did you mean "right"?)"#,
            ),
            (
                r#"kind = "pages"; open = "here""#,
                r#":2:8: window_rule.kind: unknown value "pages""#,
            ),
            (
                r#"buffer = "*help*"; open = "side"; edge = "top""#,
                r#":4:8: window_rule.edge: unknown value "top""#,
            ),
            (
                r#"buffer = "help"; open = "here""#,
                r#":2:10: window_rule.buffer: "help" isn't a buffer"#,
            ),
            (
                r#"buffer = "help"; open = "here""#,
                r#"(did you mean "*help*"?)"#,
            ),
            (
                r#"buffer = "*help*"; kind = "page"; open = "here""#,
                ":3:1: window_rule: buffer and kind together; use one",
            ),
            (
                r#"open = "here""#,
                ":1:1: window_rule: missing buffer or kind",
            ),
            (r#"buffer = "*help*""#, ":1:1: window_rule: missing open"),
            (
                r#"buffer = "*help*"; open = "side""#,
                r#":1:1: window_rule: open = "side" needs edge"#,
            ),
            (
                r#"buffer = "*help*"; open = "here"; size = 30"#,
                r#":4:1: window_rule: open = "here" has no use for size"#,
            ),
            (
                r#"buffer = "*help*"; open = "here"; focus = true"#,
                r#":4:1: window_rule: open = "here" has no use for focus"#,
            ),
            (
                r#"buffer = "*help*"; open = "below"; columns = 30"#,
                r#":4:1: window_rule: open = "below" has no use for columns"#,
            ),
            (
                r#"buffer = "*help*"; open = "side"; edge = "left"; share = "x""#,
                r#":5:1: window_rule: open = "side" has no use for share"#,
            ),
            (
                r#"buffer = "*help*"; open = "below"; size = 9"#,
                ":4:8: window_rule.size: expected a number between 10 and 90, got 9",
            ),
            (
                r#"buffer = "*help*"; open = "below"; size = 91"#,
                "between 10 and 90, got 91",
            ),
            (
                r#"buffer = "*help*"; open = "side"; edge = "left"; columns = 201"#,
                ":5:11: window_rule.columns: expected a number between 10 and 200, got 201",
            ),
            (
                r#"buffer = "*help*"; open = "below"; size = "30""#,
                ":4:8: window_rule.size: expected an integer",
            ),
            (
                r#"buffer = "*help*"; open = "below"; share = 1"#,
                ":4:9: window_rule.share: expected a string",
            ),
            (
                r#"buffer = "*help*"; open = "below"; focus = "no""#,
                ":4:9: window_rule.focus: expected a boolean",
            ),
            (
                r#"buffer = 3; open = "here""#,
                ":2:10: window_rule.buffer: expected a string",
            ),
            (
                r#"buffer = "*help*"; open = "float"; width = 19"#,
                ":4:9: window_rule.width: expected a number between 20 and 100, got 19",
            ),
            (
                r#"buffer = "*help*"; open = "scratchpad"; height = 101"#,
                ":4:10: window_rule.height: expected a number between 20 and 100, got 101",
            ),
            (
                r#"buffer = "*help*"; open = "float"; size = 30"#,
                r#":4:1: window_rule: open = "float" has no use for size"#,
            ),
            (
                r#"buffer = "*help*"; open = "scratchpad"; focus = false"#,
                r#":4:1: window_rule: open = "scratchpad" has no use for focus"#,
            ),
            (
                r#"buffer = "*review*"; open = "scratchpad""#,
                ":3:8: window_rule: the review can't go to the scratchpad",
            ),
            (
                r#"kind = "review"; open = "scratchpad""#,
                ":3:8: window_rule: the review can't go to the scratchpad",
            ),
        ] {
            let source = format!("[[window_rule]]\n{}\n", fields.replace("; ", "\n"));
            let found = errors(&source);
            assert_eq!(found.len(), 1, "{fields}: {found:?}");
            assert!(found[0].contains(said), "{fields}: {}", found[0]);
        }
    }

    #[test]
    fn a_floating_place_has_a_size_of_its_own_or_none() {
        let places: Vec<RulePlace> = rules(
            r#"
[[window_rule]]
buffer = "*review*"
open = "float"
width = 70
height = 50

[[window_rule]]
buffer = "*help*"
open = "scratchpad"
height = 100
"#,
        )
        .into_iter()
        .map(|rule| rule.place)
        .collect();
        let size = |width, height| FloatSize { width, height };
        assert_eq!(
            places,
            [
                RulePlace::Float(size(Some(70), Some(50))),
                RulePlace::Scratchpad(size(None, Some(100))),
            ]
        );
    }

    #[test]
    fn every_mistake_is_told_at_once() {
        let found = errors(
            r#"
[[window_rule]]
open = "side"
columns = 3

[[window_rule]]
kind = "x"
"#,
        );
        assert_eq!(found.len(), 5, "{found:#?}");
    }

    #[test]
    fn rules_that_arent_tables_are_an_error() {
        for source in ["window_rule = 3\n", "[window_rule]\nopen = \"here\"\n"] {
            let found = errors(source);
            assert!(found[0].contains("[[window_rule]]"), "{found:?}");
        }
    }

    #[test]
    fn a_rule_an_earlier_one_leaves_nothing_for_is_a_warning() {
        // The targets in order, and the line of the rule that hides the
        // last one; each rule takes three lines.
        for (targets, hidden_by) in [
            (
                vec![r#"buffer = "*help*""#, r#"buffer = "*help*""#],
                Some(1),
            ),
            (vec![r#"kind = "page""#, r#"buffer = "*help*""#], Some(1)),
            (
                vec![r#"kind = "package""#, r#"buffer = "*notes*""#],
                Some(1),
            ),
            (
                vec![r#"buffer = "*review*""#, r#"kind = "review""#],
                Some(1),
            ),
            (
                vec![
                    r#"buffer = "*messages*""#,
                    r#"buffer = "*ashilla*""#,
                    r#"buffer = "*answer*""#,
                    r#"kind = "output""#,
                ],
                Some(7),
            ),
            (vec![r#"buffer = "*help*""#, r#"kind = "page""#], None),
            (vec![r#"buffer = "*notes*""#, r#"kind = "package""#], None),
            (vec![r#"kind = "output""#, r#"buffer = "*help*""#], None),
        ] {
            let source: String = targets
                .iter()
                .map(|target| format!("[[window_rule]]\n{target}\nopen = \"here\"\n"))
                .collect();
            let parsed = parse(&source).expect("a warning isn't an error");
            assert_eq!(parsed.rules.len(), targets.len());
            let lines: Vec<_> = parsed
                .warnings
                .iter()
                .map(|warning| match &*warning.kind {
                    ConfigErrorKind::WindowRule(WindowRuleProblem::NeverMatches { line }) => {
                        assert_eq!(warning.line, Some(3 * (targets.len() - 1) + 1));
                        *line
                    }
                    other => panic!("unexpected {other:?}"),
                })
                .collect();
            assert_eq!(lines, Vec::from_iter(hidden_by), "{targets:?}");
        }
    }

    #[test]
    fn the_built_in_rules_read_through_the_same_parser() {
        let parsed = parse(BUILTIN).expect("the built-in rules are valid");
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(parsed.rules, builtin_window_rules());
        assert_eq!(
            parsed.rules[0],
            WindowRule {
                target: buffer("*review*"),
                place: RulePlace::Split {
                    side: SplitSide::Right,
                    size: 50,
                    share: None
                },
                focus: true,
            }
        );
    }
}

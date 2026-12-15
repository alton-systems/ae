//! The search-and-replace engine (docs/decisions/0017-search-and-replace.md).
//!
//! One query type ([`ReplaceQuery`]) shared by every way into a
//! replace — the `Space r` prompt and the `>replace` command line in
//! `ae`, and the `replace` tool in `ae-commands` — so all of them
//! agree on what matches and what each match becomes. Literal and
//! regex searches go through the same engine (a literal pattern is just
//! an escaped regex), matched straight over the rope by `regex-cursor`
//! (re-exported by `helix-stdx`), without copying the text into a
//! `String`.
//!
//! Like `document`, this module touches helix types (`helix_core`,
//! `helix_stdx`); the rest of nas only sees the types defined here and
//! the [`crate::Document`] methods built on them
//! (`find_replacements`/`apply_replacements`).

use std::fmt;
use std::ops::Range;

use helix_core::RopeSlice;
use helix_stdx::rope::{Config as SyntaxConfig, Regex, RegexBuilder, RopeSliceExt};

/// Upper bound on the compiled size of a search regex (NFA), so a
/// pathological pattern is rejected as invalid instead of eating
/// memory — docs/decisions/0017-search-and-replace.md §9.
const REGEX_SIZE_LIMIT: usize = 10 * (1 << 20);

/// How letter case is matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaseMode {
    /// Case-insensitive unless the pattern has an uppercase letter
    /// (escaped regex characters such as `\S` don't count).
    #[default]
    Smart,
    Sensitive,
    Insensitive,
}

/// What to search for and what to put in its place.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReplaceQuery {
    pub pattern: String,
    pub replacement: String,
    /// `false`: `pattern` and `replacement` are taken literally.
    /// `true`: `pattern` is a regex, and `replacement` may reference
    /// capture groups (`$1`, `${name}`, `$$`) and use `\n`/`\t`.
    pub regex: bool,
    pub case: CaseMode,
    /// Only matches that don't continue a word on either side — see
    /// [`at_word_boundaries`].
    pub whole_word: bool,
}

/// Why a [`ReplaceQuery`] can't be used. `Display` is English-only,
/// for logs and the MCP tool's error text; anything shown to a person
/// in the editor goes through [`ReplaceError::catalog_key`] instead
/// (docs/decisions/0016-i18n.md §2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplaceError {
    EmptyPattern,
    /// The regex didn't compile; the detail is the regex parser's own
    /// short message (English, not translated).
    InvalidRegex(String),
    /// The replacement references a capture group the pattern doesn't
    /// have (`$3` with two groups, `${name}` with no such name).
    UnknownGroup(String),
}

impl fmt::Display for ReplaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReplaceError::EmptyPattern => write!(f, "the search pattern is empty"),
            ReplaceError::InvalidRegex(detail) => write!(f, "invalid regex: {detail}"),
            ReplaceError::UnknownGroup(group) => {
                write!(
                    f,
                    "the replacement uses capture group {group:?}, which the pattern doesn't have"
                )
            }
        }
    }
}

impl std::error::Error for ReplaceError {}

impl ReplaceError {
    /// The interface catalog key for this error
    /// (docs/decisions/0016-i18n.md §2), paired with
    /// [`ReplaceError::catalog_args`].
    pub fn catalog_key(&self) -> &'static str {
        match self {
            ReplaceError::EmptyPattern => "replace-error-empty-pattern",
            ReplaceError::InvalidRegex(_) => "replace-error-invalid-regex",
            ReplaceError::UnknownGroup(_) => "replace-error-unknown-group",
        }
    }

    /// The Fluent placeables [`ReplaceError::catalog_key`]'s message
    /// needs.
    pub fn catalog_args(&self) -> Vec<(&'static str, ae_translations::FluentValue<'static>)> {
        match self {
            ReplaceError::EmptyPattern => vec![],
            ReplaceError::InvalidRegex(detail) => vec![("detail", detail.clone().into())],
            ReplaceError::UnknownGroup(group) => vec![("group", group.clone().into())],
        }
    }
}

impl ReplaceQuery {
    /// A literal, smart-case, not-whole-word query — the defaults.
    pub fn literal(pattern: impl Into<String>, replacement: impl Into<String>) -> Self {
        Self {
            pattern: pattern.into(),
            replacement: replacement.into(),
            ..Self::default()
        }
    }

    /// Whether this query matches case-sensitively, with
    /// [`CaseMode::Smart`] resolved against the pattern.
    pub fn is_case_sensitive(&self) -> bool {
        match self.case {
            CaseMode::Sensitive => true,
            CaseMode::Insensitive => false,
            CaseMode::Smart => has_uppercase(&self.pattern, self.regex),
        }
    }

    /// Compiles the pattern and parses the replacement. Everything that
    /// can be wrong with a query is caught here, once, so finding and
    /// applying never fail afterward.
    pub fn compile(&self) -> Result<CompiledQuery, ReplaceError> {
        if self.pattern.is_empty() {
            return Err(ReplaceError::EmptyPattern);
        }
        let source = if self.regex {
            self.pattern.clone()
        } else {
            helix_core::regex::escape(&self.pattern)
        };
        let regex = RegexBuilder::new()
            .syntax(
                SyntaxConfig::new()
                    .case_insensitive(!self.is_case_sensitive())
                    .multi_line(true)
                    .crlf(true),
            )
            .configure(Regex::config().nfa_size_limit(Some(REGEX_SIZE_LIMIT)))
            .build(&source)
            .map_err(|err| {
                // The regex parser's own one-line reason ("unclosed
                // group"), not its multi-line report with a caret under
                // the pattern, which doesn't fit in the echo area.
                let full = match err.syntax_error() {
                    Some(syntax) => syntax.to_string(),
                    None => err.to_string(),
                };
                ReplaceError::InvalidRegex(last_line(&full))
            })?;
        let template = if self.regex {
            Template::parse(&self.replacement, &regex)?
        } else {
            Template(vec![Piece::Literal(self.replacement.clone())])
        };
        Ok(CompiledQuery {
            regex,
            template,
            whole_word: self.whole_word,
        })
    }
}

/// A [`ReplaceQuery`] ready to run: the compiled regex and the parsed
/// replacement.
#[derive(Debug)]
pub struct CompiledQuery {
    regex: Regex,
    template: Template,
    whole_word: bool,
}

/// One match and the text that will take its place, in characters
/// over the document as it is now (nothing applied yet).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replacement {
    pub from: usize,
    pub to: usize,
    pub text: String,
}

/// Every match found (up to a limit), in document order, never
/// overlapping.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Replacements {
    pub items: Vec<Replacement>,
    /// `true` when the search stopped at the limit — there are more
    /// matches than `items` holds.
    pub truncated: bool,
}

/// Finds the matches of `query` inside `scope` (characters) of `text`,
/// at most `limit` of them, each with its replacement already expanded
/// (`line_ending` is what `\n` in a regex replacement becomes).
/// Look-around assertions (`^`, `$`, `\b`) see the whole text, not just
/// the scope, so `^` doesn't match mid-line at the start of a
/// selection.
pub(crate) fn find(
    text: RopeSlice,
    query: &CompiledQuery,
    scope: Range<usize>,
    limit: usize,
    line_ending: &str,
) -> Replacements {
    let mut found = Replacements::default();
    let input = text.regex_input_at(scope);
    for captures in query.regex.captures_iter(input) {
        let Some(span) = captures.get_match() else {
            continue;
        };
        let from = text.byte_to_char(span.start());
        let to = text.byte_to_char(span.end());
        if query.whole_word && !at_word_boundaries(text, from, to) {
            continue;
        }
        if found.items.len() == limit {
            found.truncated = true;
            break;
        }
        let replacement = query.template.expand(line_ending, |group| {
            captures
                .get_group(group)
                .map(|span| text.byte_slice(span.start..span.end).to_string())
        });
        found.items.push(Replacement {
            from,
            to,
            text: replacement,
        });
    }
    found
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The whole-word rule (docs/decisions/0017-search-and-replace.md §2):
/// a match whose first character is a word character must not be
/// preceded by one, and a match whose last character is a word
/// character must not be followed by one. An edge that is itself
/// punctuation or space needs no boundary — so whole-word `-foo`
/// still matches in `x-foo`, the same as `\b` would only be checked
/// where it means something. Empty matches always pass.
fn at_word_boundaries(text: RopeSlice, from: usize, to: usize) -> bool {
    if from == to {
        return true;
    }
    let before_ok =
        !is_word_char(text.char(from)) || from == 0 || !is_word_char(text.char(from - 1));
    let after_ok =
        !is_word_char(text.char(to - 1)) || to == text.len_chars() || !is_word_char(text.char(to));
    before_ok && after_ok
}

/// Smart case: does `pattern` contain an uppercase letter that stands
/// for itself? In a regex, the character right after a `\` is an
/// escape, not a letter to match (`\S`, `\W`, `\B`), and so is the
/// property name in `\p{Lu}`/`\P{Lu}`.
fn has_uppercase(pattern: &str, regex: bool) -> bool {
    if !regex {
        return pattern.chars().any(char::is_uppercase);
    }
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some('p' | 'P') = chars.next()
                && chars.peek() == Some(&'{')
            {
                for c in chars.by_ref() {
                    if c == '}' {
                        break;
                    }
                }
            }
            continue;
        }
        if c.is_uppercase() {
            return true;
        }
    }
    false
}

/// The last line of a regex error report, without its `error: `
/// prefix.
fn last_line(report: &str) -> String {
    let last = report.lines().last().unwrap_or(report).trim();
    last.strip_prefix("error: ").unwrap_or(last).to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Literal(String),
    Group(usize),
    Newline,
}

/// A parsed regex replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Template(Vec<Piece>);

impl Template {
    /// Parses a regex replacement, the same syntax as the `regex`
    /// crate's `Captures::expand` plus two escapes:
    ///
    /// - `$$` is a literal `$`;
    /// - `$name` / `$1` take the longest run of `[A-Za-z0-9_]` as the
    ///   group (so `$1a` is the group named `1a` — write `${1}a`);
    /// - `${name}` / `${1}` delimit the group explicitly;
    /// - `$` followed by anything else is a literal `$`;
    /// - `\n` is a line break (the document's own line ending), `\t` a
    ///   tab, `\\` a backslash; any other `\x` is kept as-is.
    ///
    /// A group the regex doesn't have is an error, never silently empty.
    fn parse(replacement: &str, regex: &Regex) -> Result<Template, ReplaceError> {
        let mut pieces = Vec::new();
        let mut literal = String::new();
        let mut chars = replacement.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '$' => {
                    let name = match chars.peek() {
                        Some('$') => {
                            chars.next();
                            literal.push('$');
                            continue;
                        }
                        Some('{') => {
                            let mut lookahead = chars.clone();
                            lookahead.next();
                            let mut name = String::new();
                            let mut closed = false;
                            for c in lookahead.by_ref() {
                                if c == '}' {
                                    closed = true;
                                    break;
                                }
                                name.push(c);
                            }
                            if !closed {
                                literal.push('$');
                                continue;
                            }
                            chars = lookahead;
                            name
                        }
                        _ => {
                            let mut name = String::new();
                            while let Some(&c) = chars.peek() {
                                if c.is_ascii_alphanumeric() || c == '_' {
                                    name.push(c);
                                    chars.next();
                                } else {
                                    break;
                                }
                            }
                            if name.is_empty() {
                                literal.push('$');
                                continue;
                            }
                            name
                        }
                    };
                    let group = resolve_group(regex, &name)
                        .ok_or_else(|| ReplaceError::UnknownGroup(name.clone()))?;
                    if !literal.is_empty() {
                        pieces.push(Piece::Literal(std::mem::take(&mut literal)));
                    }
                    pieces.push(Piece::Group(group));
                }
                '\\' => match chars.peek() {
                    Some('n') => {
                        chars.next();
                        if !literal.is_empty() {
                            pieces.push(Piece::Literal(std::mem::take(&mut literal)));
                        }
                        pieces.push(Piece::Newline);
                    }
                    Some('t') => {
                        chars.next();
                        literal.push('\t');
                    }
                    Some('\\') => {
                        chars.next();
                        literal.push('\\');
                    }
                    _ => literal.push('\\'),
                },
                c => literal.push(c),
            }
        }
        if !literal.is_empty() {
            pieces.push(Piece::Literal(literal));
        }
        Ok(Template(pieces))
    }

    fn expand(&self, line_ending: &str, mut group: impl FnMut(usize) -> Option<String>) -> String {
        let mut out = String::new();
        for piece in &self.0 {
            match piece {
                Piece::Literal(text) => out.push_str(text),
                Piece::Newline => out.push_str(line_ending),
                // A group that exists but didn't take part in this
                // match (`(a)|b` matching "b") is empty, like the
                // `regex` crate.
                Piece::Group(index) => out.push_str(&group(*index).unwrap_or_default()),
            }
        }
        out
    }
}

/// A group number (`1`) or name (`word`) to its index, if the regex
/// has it. Group 0 is the whole match.
fn resolve_group(regex: &Regex, name: &str) -> Option<usize> {
    if let Ok(index) = name.parse::<usize>() {
        return (index < regex.captures_len()).then_some(index);
    }
    regex
        .group_info()
        .all_names()
        .find(|(_, _, group_name)| *group_name == Some(name))
        .map(|(_, index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_core::Rope;

    fn run(text: &str, query: &ReplaceQuery) -> Vec<(usize, usize, String)> {
        run_in(text, query, 0..text.chars().count())
    }

    fn run_in(
        text: &str,
        query: &ReplaceQuery,
        scope: Range<usize>,
    ) -> Vec<(usize, usize, String)> {
        let rope = Rope::from(text);
        let compiled = query.compile().expect("query should compile");
        find(rope.slice(..), &compiled, scope, usize::MAX, "\n")
            .items
            .into_iter()
            .map(|r| (r.from, r.to, r.text))
            .collect()
    }

    fn regex(pattern: &str, replacement: &str) -> ReplaceQuery {
        ReplaceQuery {
            regex: true,
            ..ReplaceQuery::literal(pattern, replacement)
        }
    }

    #[test]
    fn literal_query_escapes_regex_metacharacters() {
        let found = run("a.b axb a.b", &ReplaceQuery::literal("a.b", "$1"));
        assert_eq!(
            found,
            vec![(0, 3, "$1".to_string()), (8, 11, "$1".to_string())]
        );
    }

    #[test]
    fn smart_case_lowercase_pattern_ignores_case() {
        let found = run("foo Foo FOO", &ReplaceQuery::literal("foo", "x"));
        assert_eq!(found.len(), 3);
    }

    #[test]
    fn smart_case_uppercase_pattern_is_sensitive() {
        let found = run("foo Foo FOO", &ReplaceQuery::literal("Foo", "x"));
        assert_eq!(found, vec![(4, 7, "x".to_string())]);
    }

    #[test]
    fn smart_case_ignores_escaped_letters_in_regex() {
        assert!(!regex(r"\S+\W\p{Lu}", "").is_case_sensitive());
        assert!(regex(r"\sFoo", "").is_case_sensitive());
        // Literal mode has no escapes: a backslash is just a character.
        assert!(ReplaceQuery::literal(r"\S", "").is_case_sensitive());
    }

    #[test]
    fn explicit_case_modes_override_smart_case() {
        let sensitive = ReplaceQuery {
            case: CaseMode::Sensitive,
            ..ReplaceQuery::literal("foo", "x")
        };
        assert_eq!(run("foo Foo", &sensitive).len(), 1);
        let insensitive = ReplaceQuery {
            case: CaseMode::Insensitive,
            ..ReplaceQuery::literal("FOO", "x")
        };
        assert_eq!(run("foo Foo", &insensitive).len(), 2);
    }

    #[test]
    fn whole_word_skips_matches_inside_words() {
        let query = ReplaceQuery {
            whole_word: true,
            ..ReplaceQuery::literal("cat", "dog")
        };
        let found = run("cat concat cats cat_ (cat) cat", &query);
        let starts: Vec<usize> = found.iter().map(|f| f.0).collect();
        assert_eq!(starts, vec![0, 22, 27]);
    }

    #[test]
    fn whole_word_treats_unicode_letters_as_word_characters() {
        let query = ReplaceQuery {
            whole_word: true,
            ..ReplaceQuery::literal("ação", "x")
        };
        assert_eq!(run("ação reação ação", &query).len(), 2);
    }

    #[test]
    fn whole_word_needs_no_boundary_at_a_punctuation_edge() {
        let query = ReplaceQuery {
            whole_word: true,
            ..ReplaceQuery::literal("-foo", "x")
        };
        assert_eq!(run("x-foo -foox", &query), vec![(1, 5, "x".to_string())]);
    }

    #[test]
    fn regex_replacement_expands_numbered_and_named_groups() {
        let found = run(
            "let a = 1;",
            &regex(r"let (?P<name>\w+) = (\d+)", "const ${name}: i32 = $2 $$"),
        );
        assert_eq!(found, vec![(0, 9, "const a: i32 = 1 $".to_string())]);
    }

    #[test]
    fn regex_replacement_escapes_newline_and_tab() {
        let found = run("a,b", &regex(",", r"\n\t\\"));
        assert_eq!(found, vec![(1, 2, "\n\t\\".to_string())]);
    }

    #[test]
    fn newline_escape_uses_the_given_line_ending() {
        let rope = Rope::from("a,b");
        let compiled = regex(",", r"\n").compile().unwrap();
        let found = find(rope.slice(..), &compiled, 0..3, usize::MAX, "\r\n");
        assert_eq!(found.items[0].text, "\r\n");
    }

    #[test]
    fn group_reference_takes_the_longest_name() {
        // `$1a` is the group named "1a" (like the regex crate), which
        // doesn't exist; `${1}a` is group 1 followed by "a".
        assert_eq!(
            regex("(x)", "$1a").compile().unwrap_err(),
            ReplaceError::UnknownGroup("1a".to_string())
        );
        assert_eq!(run("x", &regex("(x)", "${1}a"))[0].2, "xa");
    }

    #[test]
    fn unknown_group_is_an_error() {
        assert_eq!(
            regex("(a)(b)", "$3").compile().unwrap_err(),
            ReplaceError::UnknownGroup("3".to_string())
        );
        assert_eq!(
            regex("(a)", "${nope}").compile().unwrap_err(),
            ReplaceError::UnknownGroup("nope".to_string())
        );
    }

    #[test]
    fn lone_dollar_and_unclosed_brace_are_literal() {
        assert_eq!(run("a", &regex("a", "$ ${x"))[0].2, "$ ${x");
    }

    #[test]
    fn group_that_did_not_participate_expands_to_empty() {
        assert_eq!(run("b", &regex("(a)|b", "[$1]"))[0].2, "[]");
    }

    #[test]
    fn invalid_regex_is_an_error_with_a_short_reason() {
        let err = regex("(foo", "").compile().unwrap_err();
        let ReplaceError::InvalidRegex(detail) = err else {
            panic!("expected InvalidRegex, got {err:?}");
        };
        assert!(!detail.is_empty());
        assert!(
            !detail.contains('\n'),
            "detail should be one line: {detail:?}"
        );
    }

    #[test]
    fn empty_pattern_is_an_error() {
        assert_eq!(
            ReplaceQuery::literal("", "x").compile().unwrap_err(),
            ReplaceError::EmptyPattern
        );
    }

    #[test]
    fn empty_matches_advance_instead_of_looping() {
        let found = run("ab\ncd\n", &regex("^", "> "));
        let starts: Vec<usize> = found.iter().map(|f| f.0).collect();
        assert_eq!(starts, vec![0, 3, 6]);
    }

    #[test]
    fn regex_can_match_across_lines() {
        let found = run("a\nb\n", &regex(r"a\nb", "ab"));
        assert_eq!(found, vec![(0, 3, "ab".to_string())]);
    }

    #[test]
    fn dollar_anchor_matches_before_crlf() {
        let found = run("ab\r\ncd\r\n", &regex("b$", "B"));
        assert_eq!(found, vec![(1, 2, "B".to_string())]);
    }

    #[test]
    fn scope_limits_matches_and_keeps_anchors_on_the_whole_text() {
        // Scope starts mid-line: `^` must not match at its start.
        let found = run_in("xa xa\nxa", &regex("^x", "y"), 3..8);
        assert_eq!(found, vec![(6, 7, "y".to_string())]);
        let found = run_in("foo foo foo", &ReplaceQuery::literal("foo", "x"), 2..9);
        assert_eq!(found, vec![(4, 7, "x".to_string())]);
    }

    #[test]
    fn limit_truncates_and_says_so() {
        let rope = Rope::from("a a a a");
        let compiled = ReplaceQuery::literal("a", "b").compile().unwrap();
        let found = find(rope.slice(..), &compiled, 0..7, 2, "\n");
        assert_eq!(found.items.len(), 2);
        assert!(found.truncated);
        let found = find(rope.slice(..), &compiled, 0..7, 4, "\n");
        assert!(!found.truncated);
    }

    #[test]
    fn character_offsets_account_for_multibyte_text() {
        let found = run("ção foo", &ReplaceQuery::literal("foo", "x"));
        assert_eq!(found, vec![(4, 7, "x".to_string())]);
    }

    fn english_catalog() -> ae_translations::Catalog {
        ae_translations::Catalog::load("en", None).0
    }

    /// Exhaustive error coverage (docs/decisions/0016-i18n.md §5): the
    /// `match` with no `_` arm fails to compile the day a variant is
    /// added without a sample here.
    #[test]
    fn every_replace_error_variant_resolves_to_a_key_in_english() {
        let samples = [
            ReplaceError::EmptyPattern,
            ReplaceError::InvalidRegex("unclosed group".to_string()),
            ReplaceError::UnknownGroup("3".to_string()),
        ];
        fn exhaustive(err: &ReplaceError) {
            match err {
                ReplaceError::EmptyPattern
                | ReplaceError::InvalidRegex(_)
                | ReplaceError::UnknownGroup(_) => {}
            }
        }
        let catalog = english_catalog();
        for err in &samples {
            exhaustive(err);
            let key = err.catalog_key();
            let args = ae_translations::args_from(err.catalog_args());
            let text = catalog.get_args(key, Some(&args));
            assert_ne!(text, key, "missing english catalog entry for {key:?}");
            assert!(!text.contains("{$"), "unfilled placeable in {text:?}");
        }
    }
}

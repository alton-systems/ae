//! The options as the config screen needs them (docs/config.md, "The
//! config screen"): each with what it takes and where its value comes
//! from, and a change written into `config.toml` leaving the rest of the
//! file as it is.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

use toml_edit::{Array, DocumentMut, ImDocument, Item, Value};

use crate::error::{ConfigError, line_col};
use crate::spec::{self, OptionGroup, OptionKind};
use crate::toml_parse::parse_config_toml;
use crate::value::OptionValue;

/// A value one of the files gives an option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub value: OptionValue,
    /// The line its key is on, from 1.
    pub line: usize,
}

/// One option: what it takes, and what each layer says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigOption {
    pub name: &'static str,
    pub group: OptionGroup,
    pub kind: OptionKind,
    pub default: OptionValue,
    /// What your `config.toml` says.
    pub user: Option<Placed>,
    /// What the project's `.ae/config.toml` says, which wins.
    pub project: Option<Placed>,
}

impl ConfigOption {
    pub fn value(&self) -> &OptionValue {
        let placed = self.project.as_ref().or(self.user.as_ref());
        placed.map_or(&self.default, |placed| &placed.value)
    }

    pub fn is_default(&self) -> bool {
        *self.value() == self.default
    }
}

/// Every option there is, in the order the config screen shows them,
/// with what the text of your `config.toml` and of the project's says.
/// As when ae loads them, a project's file with an error counts for
/// nothing, and one in yours is an error here.
pub fn config_options(user: &str, project: &str) -> Result<Vec<ConfigOption>, Vec<ConfigError>> {
    let mut user = placed(user, false)?;
    let mut project = placed(project, true).unwrap_or_default();
    Ok(spec::options()
        .into_iter()
        .map(|option| ConfigOption {
            name: option.name,
            group: option.group,
            kind: option.kind,
            default: option.default,
            user: user.remove(option.name),
            project: project.remove(option.name),
        })
        .collect())
}

/// What one file says, by the option's name.
fn placed(source: &str, is_project: bool) -> Result<HashMap<String, Placed>, Vec<ConfigError>> {
    let values = parse_config_toml(Path::new("config.toml"), source, is_project)?;
    let doc = source.parse::<ImDocument<String>>().ok();
    let line = |name: &str| {
        let start = key_span(doc.as_ref()?, name)?.start;
        Some(line_col(source, start).0)
    };
    Ok(values
        .into_iter()
        .filter_map(|(name, value)| {
            let line = line(&name)?;
            Some((name, Placed { value, line }))
        })
        .collect())
}

/// A file with one option changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    /// What goes in place of the bytes `from..to` of the text it was.
    pub from: usize,
    pub to: usize,
    pub text: String,
    /// The line of the option's key, from 1, in the new text.
    pub line: usize,
}

impl Written {
    /// The whole new text, of the one it was made from.
    pub fn apply(&self, source: &str) -> String {
        format!(
            "{}{}{}",
            &source[..self.from],
            self.text,
            &source[self.to..]
        )
    }
}

/// Writes `name = value` into `source`, your `config.toml`: in place of
/// the value it has, or after the last option. `None` if `source` isn't
/// TOML.
///
/// `toml_edit` reads the file and writes the value, but only the value's
/// own text is replaced: its rendering of a whole document drops every
/// `\r`, and so would change every line of a file that has them.
pub fn set_option(source: &str, name: &str, value: &OptionValue) -> Option<Written> {
    let doc = source.parse::<ImDocument<String>>().ok()?;
    let newline = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    if let Some(item) = doc.get(name) {
        let span = item.span()?;
        let mut text = value.to_toml();
        // A list keeps the lines and comments between its elements.
        if let OptionValue::List(wanted) = value {
            let mut doc: DocumentMut = source.parse().ok()?;
            if let Some(array) = doc.get_mut(name).and_then(Item::as_array_mut) {
                change_list(array, wanted);
                array.decor_mut().clear();
                text = array.to_string().replace('\n', newline);
            }
        }
        return Some(Written {
            from: span.start,
            to: span.end,
            text,
            line: line_col(source, key_span(&doc, name)?.start).0,
        });
    }

    let line = format!("{name} = {}{newline}", value.to_toml());
    let (at, text) = match last_option_end(&doc) {
        Some(end) => match source[end..].find('\n') {
            Some(rest) => (end + rest + 1, line),
            None => (source.len(), format!("{newline}{line}")),
        },
        None => match first_table(&doc) {
            // Before what is written right above the table: it's about it.
            Some(table) => (above(source, table), format!("{line}{newline}")),
            None if source.is_empty() || source.ends_with('\n') => (source.len(), line),
            None => (source.len(), format!("{newline}{line}")),
        },
    };
    let blank = text.len() - text.trim_start().len();
    let before = format!("{}{}", &source[..at], &text[..blank]);
    Some(Written {
        from: at,
        to: at,
        text,
        line: line_col(&before, before.len()).0,
    })
}

impl OptionValue {
    /// The value as TOML writes it.
    pub fn to_toml(&self) -> String {
        let value: Value = match self {
            OptionValue::Bool(value) => (*value).into(),
            OptionValue::Int(value) => (*value).into(),
            OptionValue::Str(value) => value.as_str().into(),
            OptionValue::List(values) => values.iter().collect::<Array>().into(),
        };
        value.to_string()
    }
}

fn key_span(doc: &ImDocument<String>, name: &str) -> Option<Range<usize>> {
    doc.get_key_value(name)?.0.span()
}

/// Where the last value outside every table ends.
fn last_option_end(doc: &ImDocument<String>) -> Option<usize> {
    let values = doc.iter().filter(|(_, item)| item.is_value());
    values.filter_map(|(_, item)| Some(item.span()?.end)).max()
}

/// Where the first table starts.
fn first_table(doc: &ImDocument<String>) -> Option<usize> {
    let starts = doc.iter().filter_map(|(_, item)| match item {
        Item::ArrayOfTables(tables) => tables.iter().next()?.span(),
        Item::Table(table) => table.span(),
        _ => None,
    });
    starts.map(|span| span.start).min()
}

/// The start of the comment that ends on the line before `at`, or of
/// `at`'s own line.
fn above(source: &str, at: usize) -> usize {
    let line_start = |at: usize| source[..at].rfind('\n').map_or(0, |end| end + 1);
    let mut start = line_start(at);
    while start > 0 {
        let previous = line_start(start - 1);
        if !source[previous..start].trim_start().starts_with('#') {
            break;
        }
        start = previous;
    }
    start
}

/// Makes `array` hold `wanted`: what isn't in it goes, with the comments
/// about it, and what is new goes to the end, on a line of its own if
/// the others have theirs.
fn change_list(array: &mut Array, wanted: &[String]) {
    let is_wanted = |value: &Value| {
        let value = value.as_str().unwrap_or_default();
        wanted.iter().any(|wanted| wanted == value)
    };
    for index in (0..array.len()).rev() {
        if array.get(index).is_some_and(|value| !is_wanted(value)) {
            remove(array, index);
        }
    }
    for value in wanted {
        let has = array.iter().any(|had| had.as_str() == Some(value.as_str()));
        if !has {
            push(array, value);
        }
    }
}

fn prefix(value: &Value) -> String {
    let text = value.decor().prefix().and_then(|raw| raw.as_str());
    text.unwrap_or_default().to_string()
}

/// What is between the last element and the closing bracket.
fn tail(array: &Array) -> String {
    let last = array.iter().last();
    let suffix = last.and_then(|value| value.decor().suffix()?.as_str());
    let trailing = array.trailing().as_str().unwrap_or_default();
    format!("{}{trailing}", suffix.unwrap_or_default())
}

fn set_tail(array: &mut Array, tail: &str) {
    if let Some(index) = array.len().checked_sub(1)
        && let Some(last) = array.get_mut(index)
    {
        last.decor_mut().set_suffix("");
    }
    array.set_trailing(tail);
}

/// What follows an element on its own line, and the rest: a comment
/// after an element comes, for TOML, before the next one.
fn split_line(text: &str) -> (&str, &str) {
    text.split_at(text.find('\n').unwrap_or(0))
}

fn remove(array: &mut Array, index: usize) {
    let had_tail = tail(array);
    let is_last = index + 1 == array.len();
    let own = prefix(&array.remove(index));
    let (about_previous, _) = split_line(&own);
    let after = |next: &str| match next.contains('\n') {
        true => format!("{about_previous}{}", split_line(next).1),
        false if is_last => next.to_string(),
        false => own.clone(),
    };
    if is_last {
        set_tail(array, &after(&had_tail));
        array.set_trailing_comma(!array.is_empty() && array.trailing_comma());
    } else if let Some(next) = array.get_mut(index) {
        let prefix = after(&prefix(next));
        next.decor_mut().set_prefix(prefix);
    }
}

fn push(array: &mut Array, value: &str) {
    let had_tail = tail(array);
    let new = Value::from(value);
    let (before, end) = match had_tail.rfind('\n') {
        Some(at) => {
            let last = array.iter().last().map(prefix).unwrap_or_default();
            let indent = last.rfind('\n').map_or("  ", |at| &last[at + 1..]);
            let about_last = had_tail[..at].trim_end_matches('\r');
            (
                format!("{about_last}\n{indent}"),
                had_tail[at..].to_string(),
            )
        }
        None if array.is_empty() => (String::new(), String::new()),
        None => (" ".to_string(), had_tail.clone()),
    };
    set_tail(array, "");
    array.push_formatted(new.decorated(before, ""));
    set_tail(array, &end);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(value: i64) -> OptionValue {
        OptionValue::Int(value)
    }

    fn list(values: &[&str]) -> OptionValue {
        OptionValue::List(values.iter().map(|value| value.to_string()).collect())
    }

    /// `source` with the option set, checked: it reads back as `value`,
    /// on the line it says.
    fn set(source: &str, name: &str, value: OptionValue) -> String {
        let written = set_option(source, name, &value).expect("TOML");
        let text = written.apply(source);
        let options = config_options(&text, "")
            .unwrap_or_else(|errors| panic!("{text:?} has errors: {errors:?}"));
        let option = options.iter().find(|option| option.name == name).unwrap();
        let line = written.line;
        assert_eq!(option.user, Some(Placed { value, line }), "in {text:?}");
        text
    }

    #[test]
    fn a_comment_at_the_end_of_the_line_stays() {
        let source = "# mine\ntab_width = 4   # four, as in ae\nwrap = \"on\"\n";
        assert_eq!(
            set(source, "tab_width", int(2)),
            "# mine\ntab_width = 2   # four, as in ae\nwrap = \"on\"\n"
        );
    }

    #[test]
    fn an_inline_table_stays_as_it_is() {
        let rules = "window_rule = [ {buffer=\"*help*\",  open = \"below\"} ] # mine\n";
        assert_eq!(
            set(&format!("tab_width=4\n{rules}"), "tab_width", int(2)),
            format!("tab_width=2\n{rules}")
        );
        assert_eq!(
            set(rules, "tab_width", int(2)),
            format!("{rules}tab_width = 2\n")
        );
    }

    #[test]
    fn a_quoted_key_stays_quoted() {
        assert_eq!(
            set("\"tab_width\" = 4\n", "tab_width", int(2)),
            "\"tab_width\" = 2\n"
        );
        assert_eq!(
            set("'tab_width' = 4\n", "tab_width", int(2)),
            "'tab_width' = 2\n"
        );
    }

    #[test]
    fn crlf_line_endings_stay() {
        let source = "tab_width = 4 # a\r\n\r\n[[window_rule]]\r\nbuffer = \"*help*\"\r\nopen = \"below\"\r\n";
        assert_eq!(
            set(source, "tab_width", int(2)),
            source.replace("= 4", "= 2")
        );
        assert_eq!(
            set(source, "spinner", OptionValue::Bool(false)),
            source.replacen("# a\r\n", "# a\r\nspinner = false\r\n", 1)
        );
        let array = "notification_allow = [\r\n  \"a\", # x\r\n]\r\n";
        assert_eq!(
            set(array, "notification_allow", list(&["a", "b"])),
            "notification_allow = [\r\n  \"a\", # x\r\n  \"b\",\r\n]\r\n"
        );
    }

    #[test]
    fn a_new_key_goes_before_the_tables() {
        let rule = "[[window_rule]]\nbuffer = \"*help*\"\nopen = \"below\"\n";
        assert_eq!(
            set(
                &format!("wrap = \"on\" # x\n\n# about help\n{rule}"),
                "tab_width",
                int(2)
            ),
            format!("wrap = \"on\" # x\ntab_width = 2\n\n# about help\n{rule}")
        );
        // With only the table, at the end of the file.
        assert_eq!(
            set(
                &format!("# my config\n\n# about help\n{rule}"),
                "tab_width",
                int(2)
            ),
            format!("# my config\n\ntab_width = 2\n\n# about help\n{rule}")
        );
        assert_eq!(
            set(rule, "tab_width", int(2)),
            format!("tab_width = 2\n\n{rule}")
        );
    }

    #[test]
    fn a_new_key_in_a_file_with_no_tables_goes_last() {
        assert_eq!(set("", "tab_width", int(2)), "tab_width = 2\n");
        assert_eq!(
            set("# mine\n", "tab_width", int(2)),
            "# mine\ntab_width = 2\n"
        );
        assert_eq!(
            set("# mine", "tab_width", int(2)),
            "# mine\ntab_width = 2\n"
        );
        assert_eq!(
            set("wrap = \"on\"", "tab_width", int(2)),
            "wrap = \"on\"\ntab_width = 2\n"
        );
    }

    #[test]
    fn a_multi_line_array_keeps_its_lines_and_comments() {
        let source = "notification_allow = [\n  \"a\", # first\n  # the second\n  \"b\", # second\n] # who\n";
        let with = |values: &[&str]| set(source, "notification_allow", list(values));
        assert_eq!(
            with(&["a", "b", "c"]),
            source.replace("# second\n", "# second\n  \"c\",\n")
        );
        assert_eq!(
            with(&["a"]),
            "notification_allow = [\n  \"a\", # first\n] # who\n"
        );
        assert_eq!(
            with(&["b"]),
            "notification_allow = [\n  # the second\n  \"b\", # second\n] # who\n"
        );
        assert_eq!(with(&[]), "notification_allow = [\n] # who\n");
        assert_eq!(
            set(
                "notification_allow = [\n    \"a\" # x\n]\n",
                "notification_allow",
                list(&["a", "b"])
            ),
            "notification_allow = [\n    \"a\", # x\n    \"b\"\n]\n"
        );
    }

    #[test]
    fn a_one_line_array_stays_on_its_line() {
        let source = "notification_allow = [ \"a\", 'b' ] # who\n";
        let with = |values: &[&str]| set(source, "notification_allow", list(values));
        assert_eq!(with(&["a", "b", "c"]), source.replace("'b'", "'b', \"c\""));
        assert_eq!(with(&["b"]), source.replace("\"a\", ", ""));
        assert_eq!(with(&["a"]), source.replace(", 'b'", ""));
        assert_eq!(
            set(
                "notification_allow = []\n",
                "notification_allow",
                list(&["a", "b"])
            ),
            "notification_allow = [\"a\", \"b\"]\n"
        );
    }

    #[test]
    fn the_line_a_value_comes_from_is_the_winning_layers() {
        let user = "\n# x\ntab_width = 2\nwrap = \"auto\"\n";
        let options = config_options(user, "tab_width = 8\n").unwrap();
        let find = |name| options.iter().find(|option| option.name == name).unwrap();
        let width = find("tab_width");
        assert_eq!(*width.value(), int(8));
        assert_eq!(width.user.as_ref().unwrap().line, 3);
        assert_eq!(width.project.as_ref().unwrap().line, 1);
        assert!(find("wrap").is_default());
        assert_eq!(find("spinner").user, None);
        // A project's file with an error counts for nothing.
        let options = config_options(user, "tab_width = 8\nspinner = false\n").unwrap();
        assert!(options.iter().all(|option| option.project.is_none()));
        assert!(config_options("tab_width = 99\n", "").is_err());
    }
}

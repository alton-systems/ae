//! The search-and-replace prompt and its live preview
//! (docs/decisions/0017-search-and-replace.md §1/§4/§8/§9) — state
//! only. Keys are resolved through the `[replace]`/`[replace_step]`
//! keymap tables in `app.rs`, drawing is `ui.rs`; the matching itself
//! is `ae_text`'s engine. Nothing here ever edits a document: the
//! preview is a list of ranges and texts that `ui.rs` draws over the
//! text, and the one transaction that applies it happens in `app.rs`.

use std::time::{Duration, Instant};

use ae_text::{CaseMode, Cursors, Document, ReplaceError, ReplaceQuery, Replacement};
use serde::{Deserialize, Serialize};

use crate::window::WindowId;

/// How many matches the preview keeps (§9): enough for "3 of 12" to be
/// exact in any normal file; past it the count reads "10000+". Replacing
/// all searches again without the cap.
pub const PREVIEW_LIMIT: usize = 10_000;

/// Above this size the preview is recomputed only after the keys stop
/// for [`DEBOUNCE_DELAY`], instead of on every key (§9).
pub const DEBOUNCE_BYTES: usize = 1_000_000;
pub const DEBOUNCE_DELAY: Duration = Duration::from_millis(50);

/// How many past queries the per-project history keeps.
pub const HISTORY_LIMIT: usize = 50;

/// The live preview of one query over one buffer, shared by the
/// `Space r` prompt and by `>replace` while its argument is typed.
pub struct ReplacePreview {
    pub query: ReplaceQuery,
    /// `false` while only the search is being typed: matches are just
    /// highlighted, nothing is shown as removed or inserted yet (§4).
    pub show_replacement: bool,
    /// The selections when the preview opened, in characters, sorted
    /// and disjoint — one search per range, so a match never crosses
    /// an edge (docs/decisions/0018-multiple-selections.md §6). `None`
    /// means the whole buffer (§3).
    pub scopes: Option<Vec<(usize, usize)>>,
    /// The window the preview was opened in; only that window draws it.
    pub window: WindowId,
    /// The cursors as they were before the preview — every selection —
    /// restored by `Esc`, and what a pattern prompt (`| f`, `| Enter`,
    /// `| U`) works from.
    pub origin: Cursors,
    pub matches: Vec<Replacement>,
    pub truncated: bool,
    pub error: Option<ReplaceError>,
    /// Index into `matches` of the match the prompt is on.
    pub current: Option<usize>,
    /// The confirm step's decisions, one per match (`Some(true)`
    /// accept, `Some(false)` skip) — `None` outside the step.
    pub decisions: Option<Vec<Option<bool>>>,
    limit: usize,
    computed: Option<(ReplaceQuery, u64)>,
    pending_since: Option<Instant>,
}

impl ReplacePreview {
    pub fn new(scopes: Option<Vec<(usize, usize)>>, window: WindowId, origin: Cursors) -> Self {
        ReplacePreview {
            query: ReplaceQuery::default(),
            show_replacement: false,
            scopes,
            window,
            origin,
            matches: Vec::new(),
            truncated: false,
            error: None,
            current: None,
            decisions: None,
            limit: PREVIEW_LIMIT,
            computed: None,
            pending_since: None,
        }
    }

    /// Takes a new query. The matches are recomputed right away on a
    /// small document, or marked pending on a large one (`poll` does
    /// it once the keys stop). An unchanged query costs nothing.
    pub fn set_query(&mut self, query: ReplaceQuery, document: &Document, now: Instant) {
        if query == self.query && !self.is_stale(document) {
            return;
        }
        self.query = query;
        self.decisions = None;
        self.limit = PREVIEW_LIMIT;
        if document.len_bytes() > DEBOUNCE_BYTES {
            self.pending_since = Some(now);
        } else {
            self.recompute(document);
        }
    }

    /// Whether the matches no longer describe `document` as it is now
    /// (the query changed, or the buffer did — an external reload).
    pub fn is_stale(&self, document: &Document) -> bool {
        self.computed.as_ref() != Some(&(self.query.clone(), document.revision()))
    }

    pub fn is_pending(&self) -> bool {
        self.pending_since.is_some()
    }

    /// Recomputes when a debounced query has waited long enough, or
    /// when the buffer changed under the preview. Returns whether it
    /// did.
    pub fn poll(&mut self, document: &Document, now: Instant) -> bool {
        let waited = self
            .pending_since
            .is_some_and(|since| now.duration_since(since) >= DEBOUNCE_DELAY);
        let changed_underneath = self.pending_since.is_none() && self.is_stale(document);
        if waited || changed_underneath {
            self.recompute(document);
            return true;
        }
        false
    }

    /// Searches again for the current query, now. An empty search is
    /// not an error here — it just has no matches yet.
    pub fn recompute(&mut self, document: &Document) {
        self.pending_since = None;
        self.decisions = None;
        self.computed = Some((self.query.clone(), document.revision()));
        self.matches.clear();
        self.truncated = false;
        self.error = None;
        self.current = None;
        if self.query.pattern.is_empty() {
            return;
        }
        match self.query.compile() {
            Ok(compiled) => {
                let found =
                    document.find_replacements_in(&compiled, self.scopes.as_deref(), self.limit);
                self.matches = found.items;
                self.truncated = found.truncated;
                self.current = self.first_at_or_after(self.origin.primary_ref().position);
            }
            Err(err) => self.error = Some(err),
        }
    }

    /// Every match, with no cap — what replace-all applies (§9: the
    /// preview's cap never limits what gets replaced).
    pub fn all_matches(&self, document: &Document) -> Result<Vec<Replacement>, ReplaceError> {
        let compiled = self.query.compile()?;
        Ok(document
            .find_replacements_in(&compiled, self.scopes.as_deref(), usize::MAX)
            .items)
    }

    /// The first match at or after `position`, wrapping to the first
    /// one — where the count starts and the confirm step begins (§1/§4).
    fn first_at_or_after(&self, position: usize) -> Option<usize> {
        if self.matches.is_empty() {
            return None;
        }
        Some(
            self.matches
                .iter()
                .position(|m| m.from >= position)
                .unwrap_or(0),
        )
    }

    /// Where the current match starts — the cursor goes there while
    /// the preview is open, so the window scrolls to it.
    pub fn current_position(&self) -> Option<usize> {
        self.current.map(|index| self.matches[index].from)
    }

    /// Enters the confirm step: searches again without the cap, so the
    /// step sees every match, and starts with nothing decided. `kept`
    /// (decisions from an earlier visit to the step, for this exact
    /// query and buffer revision) is resumed instead when given.
    pub fn enter_step(&mut self, document: &Document, kept: Option<Vec<Option<bool>>>) {
        if self.limit != usize::MAX || self.is_stale(document) || self.pending_since.is_some() {
            self.limit = usize::MAX;
            self.recompute(document);
        }
        let fresh = vec![None; self.matches.len()];
        self.decisions = Some(match kept {
            Some(kept) if kept.len() == self.matches.len() => kept,
            _ => fresh,
        });
        self.current =
            self.first_undecided_from(self.first_at_or_after(self.origin.primary_ref().position));
    }

    /// Leaves the confirm step, handing back its decisions so that
    /// coming back to it with the same query resumes them.
    pub fn leave_step(&mut self) -> Option<Vec<Option<bool>>> {
        self.decisions.take()
    }

    /// Marks the current match and moves to the next undecided one.
    /// Returns `true` when nothing is left undecided — time to apply.
    pub fn decide(&mut self, accept: bool) -> bool {
        let (Some(decisions), Some(current)) = (&mut self.decisions, self.current) else {
            return true;
        };
        decisions[current] = Some(accept);
        self.current = self.first_undecided_from(Some(current));
        self.current.is_none()
    }

    /// Decides every undecided match the same way.
    pub fn decide_rest(&mut self, accept: bool) {
        if let Some(decisions) = &mut self.decisions {
            for decision in decisions.iter_mut().filter(|d| d.is_none()) {
                *decision = Some(accept);
            }
        }
        self.current = None;
    }

    /// Moves to the next (`forward`) or previous match, decided or
    /// not, wrapping around.
    pub fn move_current(&mut self, forward: bool) {
        let len = self.matches.len();
        if len == 0 {
            return;
        }
        let current = self.current.unwrap_or(0);
        self.current = Some(if forward {
            (current + 1) % len
        } else {
            (current + len - 1) % len
        });
    }

    /// The first undecided match starting at `start` (inclusive) and
    /// going forward, wrapping around.
    fn first_undecided_from(&self, start: Option<usize>) -> Option<usize> {
        let decisions = self.decisions.as_ref()?;
        let len = decisions.len();
        let start = start?;
        (0..len)
            .map(|offset| (start + offset) % len)
            .find(|&index| decisions[index].is_none())
    }

    /// The matches accepted in the confirm step, in document order.
    pub fn accepted(&self) -> Vec<Replacement> {
        let Some(decisions) = &self.decisions else {
            return Vec::new();
        };
        self.matches
            .iter()
            .zip(decisions)
            .filter(|(_, decision)| **decision == Some(true))
            .map(|(m, _)| m.clone())
            .collect()
    }

    /// How many matches were accepted and skipped so far.
    pub fn tally(&self) -> (usize, usize) {
        let Some(decisions) = &self.decisions else {
            return (0, 0);
        };
        let accepted = decisions.iter().filter(|d| **d == Some(true)).count();
        let skipped = decisions.iter().filter(|d| **d == Some(false)).count();
        (accepted, skipped)
    }

    /// What to draw over the characters `from..to` of the document —
    /// the matches touching that range, found by binary search (§9:
    /// only the visible ones are looked at).
    pub fn marks_in(&self, from: usize, to: usize) -> Vec<PreviewMark> {
        let start = self.matches.partition_point(|m| m.to < from);
        self.matches[start..]
            .iter()
            .enumerate()
            .take_while(|(_, m)| m.from <= to)
            .map(|(offset, m)| {
                let index = start + offset;
                let decision = self
                    .decisions
                    .as_ref()
                    .and_then(|decisions| decisions[index]);
                let kind = if !self.show_replacement {
                    MarkKind::Highlight
                } else {
                    match decision {
                        None => MarkKind::Pending,
                        Some(true) => MarkKind::Accepted,
                        Some(false) => MarkKind::Skipped,
                    }
                };
                PreviewMark {
                    from: m.from,
                    to: m.to,
                    text: m.text.clone(),
                    kind,
                    current: self.current == Some(index),
                }
            })
            .collect()
    }
}

/// How the replace status reads — a count, a warning (no matches) or
/// an error (an invalid pattern or `>replace` expression) — so `ui.rs`
/// can color it (§4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaceTone {
    Count,
    Warning,
    Error,
}

/// How one match is drawn (§4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    /// Only the search is typed yet: the match is highlighted, nothing
    /// else.
    Highlight,
    /// Old text struck through and dim, new text right after it.
    Pending,
    /// Confirm step, accepted: only the new text.
    Accepted,
    /// Confirm step, skipped: only the old text, as it is.
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewMark {
    pub from: usize,
    pub to: usize,
    pub text: String,
    pub kind: MarkKind,
    pub current: bool,
}

/// Which of the prompt's two fields has the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplaceField {
    Search,
    Replacement,
}

/// What the prompt is for. `Space r` replaces; the three pattern
/// prompts of the selections prefix (docs/decisions/
/// 0018-multiple-selections.md §2) show only the search field, with the
/// same options, history and live highlight, and turn the matches into
/// selections or filter the selections by them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptPurpose {
    Replace,
    /// `| f`: every match becomes a selection.
    SelectMatches,
    /// `| Enter`: keep the selections containing a match.
    KeepMatching,
    /// `| U`: remove the selections containing a match.
    RemoveMatching,
}

/// The `Space r` prompt: two fields and three options (§1/§2). The
/// preview it drives is [`ReplacePreview`], held next to it in `App`.
pub struct ReplacePrompt {
    pub purpose: PromptPurpose,
    pub search: String,
    pub replacement: String,
    pub field: ReplaceField,
    pub regex: bool,
    pub case: CaseMode,
    pub whole_word: bool,
    /// Decisions kept when `Tab` leaves the confirm step, with the
    /// query and buffer revision they were made for — resumed only if
    /// both are still the same (§1).
    pub kept_step: Option<(ReplaceQuery, u64, Vec<Option<bool>>)>,
    /// Position in the replace history while `Up`/`Down` browse it.
    pub history_cursor: Option<usize>,
}

impl ReplacePrompt {
    pub fn new() -> Self {
        Self::for_purpose(PromptPurpose::Replace)
    }

    pub fn for_purpose(purpose: PromptPurpose) -> Self {
        ReplacePrompt {
            purpose,
            search: String::new(),
            replacement: String::new(),
            field: ReplaceField::Search,
            regex: false,
            case: CaseMode::Smart,
            whole_word: false,
            kept_step: None,
            history_cursor: None,
        }
    }

    pub fn query(&self) -> ReplaceQuery {
        ReplaceQuery {
            pattern: self.search.clone(),
            replacement: self.replacement.clone(),
            regex: self.regex,
            case: self.case,
            whole_word: self.whole_word,
        }
    }

    /// Before the replacement field has been reached or typed into,
    /// the preview only highlights (§4).
    pub fn shows_replacement(&self) -> bool {
        self.purpose == PromptPurpose::Replace
            && (self.field == ReplaceField::Replacement || !self.replacement.is_empty())
    }

    /// Whether this prompt has the replacement field at all.
    pub fn replaces(&self) -> bool {
        self.purpose == PromptPurpose::Replace
    }

    pub fn focused_mut(&mut self) -> &mut String {
        match self.field {
            ReplaceField::Search => &mut self.search,
            ReplaceField::Replacement => &mut self.replacement,
        }
    }

    /// A pattern prompt has only the search field: nothing to switch.
    pub fn switch_field(&mut self) {
        if !self.replaces() {
            return;
        }
        self.field = match self.field {
            ReplaceField::Search => ReplaceField::Replacement,
            ReplaceField::Replacement => ReplaceField::Search,
        };
    }

    pub fn load(&mut self, entry: &HistoryEntry) {
        self.search = entry.pattern.clone();
        self.replacement = entry.replacement.clone();
        self.regex = entry.regex;
        self.case = entry.case.into();
        self.whole_word = entry.whole_word;
    }
}

/// Smart → sensitive → insensitive → smart (`Alt+c`, §2).
pub fn next_case(case: CaseMode) -> CaseMode {
    match case {
        CaseMode::Smart => CaseMode::Sensitive,
        CaseMode::Sensitive => CaseMode::Insensitive,
        CaseMode::Insensitive => CaseMode::Smart,
    }
}

/// One past query, as `replace_history.json` stores it (per project,
/// next to `command_line_history.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub pattern: String,
    pub replacement: String,
    #[serde(default)]
    pub regex: bool,
    #[serde(default)]
    pub case: HistoryCase,
    #[serde(default)]
    pub whole_word: bool,
}

impl From<&ReplaceQuery> for HistoryEntry {
    fn from(query: &ReplaceQuery) -> Self {
        HistoryEntry {
            pattern: query.pattern.clone(),
            replacement: query.replacement.clone(),
            regex: query.regex,
            case: query.case.into(),
            whole_word: query.whole_word,
        }
    }
}

/// `CaseMode` as stored on disk — its own type so the file format
/// doesn't depend on `ae-text` deriving serde.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryCase {
    #[default]
    Smart,
    Sensitive,
    Insensitive,
}

impl From<CaseMode> for HistoryCase {
    fn from(case: CaseMode) -> Self {
        match case {
            CaseMode::Smart => HistoryCase::Smart,
            CaseMode::Sensitive => HistoryCase::Sensitive,
            CaseMode::Insensitive => HistoryCase::Insensitive,
        }
    }
}

impl From<HistoryCase> for CaseMode {
    fn from(case: HistoryCase) -> Self {
        match case {
            HistoryCase::Smart => CaseMode::Smart,
            HistoryCase::Sensitive => CaseMode::Sensitive,
            HistoryCase::Insensitive => CaseMode::Insensitive,
        }
    }
}

/// A parsed `>replace` argument (§8): the query, and whether the
/// replacement part has been started (the second delimiter typed) —
/// until then the preview only highlights, like the prompt's search
/// field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SedExpression {
    pub query: ReplaceQuery,
    pub has_replacement: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SedError {
    /// The first character can't be a delimiter (a letter, a digit,
    /// a space or a backslash).
    BadDelimiter,
    UnknownFlag(char),
}

impl SedError {
    pub fn catalog_key(&self) -> &'static str {
        match self {
            SedError::BadDelimiter => "replace-sed-bad-delimiter",
            SedError::UnknownFlag(_) => "replace-sed-unknown-flag",
        }
    }

    pub fn catalog_args(&self) -> Vec<(&'static str, ae_translations::FluentValue<'static>)> {
        match self {
            SedError::BadDelimiter => Vec::new(),
            SedError::UnknownFlag(flag) => vec![("flag", flag.to_string().into())],
        }
    }
}

/// Parses `>replace`'s one argument, `/pattern/replacement/flags`
/// (§8): any delimiter (the first character), a backslash escapes it,
/// any other `\x` is kept as written (so regex escapes and `\n` in the
/// replacement survive); flags `r` regex, `c` sensitive, `i`
/// insensitive (neither: smart), `w` whole word. The closing delimiter
/// and the flags are optional. `Ok(None)` for an empty argument — the
/// caller opens the `Space r` prompt instead.
pub fn parse_sed(input: &str) -> Result<Option<SedExpression>, SedError> {
    let input = input.trim_start();
    let mut chars = input.chars();
    let Some(delimiter) = chars.next() else {
        return Ok(None);
    };
    if delimiter.is_alphanumeric() || delimiter.is_whitespace() || delimiter == '\\' {
        return Err(SedError::BadDelimiter);
    }

    let mut parts = vec![String::new()];
    while let Some(c) = chars.next() {
        if parts.len() == 3 {
            parts[2].push(c);
            continue;
        }
        let part = parts.last_mut().expect("parts is never empty");
        if c == '\\' {
            match chars.next() {
                Some(next) if next == delimiter => part.push(next),
                Some(next) => {
                    part.push('\\');
                    part.push(next);
                }
                None => part.push('\\'),
            }
        } else if c == delimiter {
            parts.push(String::new());
        } else {
            part.push(c);
        }
    }

    let mut query = ReplaceQuery {
        pattern: parts[0].clone(),
        replacement: parts.get(1).cloned().unwrap_or_default(),
        ..ReplaceQuery::default()
    };
    for flag in parts.get(2).map(String::as_str).unwrap_or("").chars() {
        match flag {
            'r' => query.regex = true,
            'c' => query.case = CaseMode::Sensitive,
            'i' => query.case = CaseMode::Insensitive,
            'w' => query.whole_word = true,
            other => return Err(SedError::UnknownFlag(other)),
        }
    }
    Ok(Some(SedExpression {
        query,
        has_replacement: parts.len() >= 2,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ae_history::clock;
    use ae_text::Cursor;

    fn doc(text: &str) -> Document {
        let mut document = Document::empty();
        let mut cursor = Cursor::at_start();
        for c in text.chars() {
            document.insert_char(&mut cursor, c);
        }
        document
    }

    fn preview_for(document: &Document, pattern: &str, replacement: &str) -> ReplacePreview {
        let mut preview = ReplacePreview::new(None, WindowId(0), Cursors::default());
        preview.show_replacement = true;
        preview.set_query(
            ReplaceQuery::literal(pattern, replacement),
            document,
            clock::now(),
        );
        preview
    }

    #[test]
    fn sed_form_splits_on_any_delimiter_and_reads_flags() {
        let expr = parse_sed("/foo/bar/rw").unwrap().unwrap();
        assert_eq!(expr.query.pattern, "foo");
        assert_eq!(expr.query.replacement, "bar");
        assert!(expr.query.regex);
        assert!(expr.query.whole_word);
        assert_eq!(expr.query.case, CaseMode::Smart);
        assert!(expr.has_replacement);

        let expr = parse_sed("#a/b#c/d#i").unwrap().unwrap();
        assert_eq!(expr.query.pattern, "a/b");
        assert_eq!(expr.query.replacement, "c/d");
        assert_eq!(expr.query.case, CaseMode::Insensitive);
    }

    #[test]
    fn sed_form_escapes_the_delimiter_and_keeps_other_escapes() {
        let expr = parse_sed(r"/a\/b\d/x\ny/").unwrap().unwrap();
        assert_eq!(expr.query.pattern, r"a/b\d");
        assert_eq!(expr.query.replacement, r"x\ny");
    }

    #[test]
    fn sed_form_without_the_replacement_part_only_highlights() {
        let expr = parse_sed("/foo").unwrap().unwrap();
        assert_eq!(expr.query.pattern, "foo");
        assert!(!expr.has_replacement);
        let expr = parse_sed("/foo/").unwrap().unwrap();
        assert!(expr.has_replacement);
        assert_eq!(expr.query.replacement, "");
    }

    #[test]
    fn sed_form_errors_and_empty_input() {
        assert_eq!(parse_sed(""), Ok(None));
        assert_eq!(parse_sed("   "), Ok(None));
        assert_eq!(parse_sed("foo/bar/"), Err(SedError::BadDelimiter));
        assert_eq!(parse_sed("/a/b/x"), Err(SedError::UnknownFlag('x')));
        assert_eq!(
            parse_sed("/a/b/c").unwrap().unwrap().query.case,
            CaseMode::Sensitive
        );
    }

    #[test]
    fn every_sed_error_resolves_to_a_key_in_english() {
        let catalog = ae_translations::Catalog::load("en", None).0;
        for err in [SedError::BadDelimiter, SedError::UnknownFlag('x')] {
            let text = catalog.get_args(
                err.catalog_key(),
                Some(&ae_translations::args_from(err.catalog_args())),
            );
            assert_ne!(text, err.catalog_key());
        }
    }

    #[test]
    fn preview_counts_from_the_cursor_and_wraps() {
        let document = doc("foo bar foo bar foo");
        let mut preview = ReplacePreview::new(
            None,
            WindowId(0),
            Cursors::single(Cursor {
                position: 5,
                selection_anchor: None,
            }),
        );
        preview.set_query(ReplaceQuery::literal("foo", "x"), &document, clock::now());
        assert_eq!(preview.matches.len(), 3);
        assert_eq!(preview.current, Some(1));
        assert_eq!(preview.current_position(), Some(8));
    }

    #[test]
    fn empty_search_has_no_matches_and_no_error() {
        let document = doc("foo");
        let preview = preview_for(&document, "", "x");
        assert!(preview.matches.is_empty());
        assert_eq!(preview.error, None);
    }

    #[test]
    fn invalid_regex_is_an_error_never_a_panic() {
        let document = doc("foo");
        let mut preview = ReplacePreview::new(None, WindowId(0), Cursors::default());
        let query = ReplaceQuery {
            pattern: "(".to_string(),
            regex: true,
            ..ReplaceQuery::default()
        };
        preview.set_query(query, &document, clock::now());
        assert!(matches!(preview.error, Some(ReplaceError::InvalidRegex(_))));
        assert!(preview.matches.is_empty());
    }

    #[test]
    fn preview_caps_at_the_limit_and_says_so() {
        let text = "a".repeat(PREVIEW_LIMIT + 5);
        let document = doc(&text);
        let preview = preview_for(&document, "a", "b");
        assert_eq!(preview.matches.len(), PREVIEW_LIMIT);
        assert!(preview.truncated);
        assert_eq!(
            preview.all_matches(&document).unwrap().len(),
            PREVIEW_LIMIT + 5
        );
    }

    #[test]
    fn large_documents_wait_for_the_keys_to_stop() {
        let text = "x".repeat(DEBOUNCE_BYTES + 1);
        let document = doc(&text);
        let mut preview = ReplacePreview::new(None, WindowId(0), Cursors::default());
        let start = clock::now();
        preview.set_query(ReplaceQuery::literal("x", "y"), &document, start);
        assert!(preview.is_pending());
        assert!(preview.matches.is_empty());
        assert!(!preview.poll(&document, start + Duration::from_millis(10)));
        assert!(preview.poll(&document, start + DEBOUNCE_DELAY));
        assert!(!preview.is_pending());
        assert_eq!(preview.matches.len(), PREVIEW_LIMIT);
    }

    #[test]
    fn a_buffer_change_under_the_preview_is_noticed() {
        let mut document = doc("foo");
        let mut preview = preview_for(&document, "foo", "x");
        assert_eq!(preview.matches.len(), 1);
        let mut cursor = Cursor::at_start();
        document.move_to_buffer_end(&mut cursor);
        document.insert_char(&mut cursor, ' ');
        for c in "foo".chars() {
            document.insert_char(&mut cursor, c);
        }
        assert!(preview.is_stale(&document));
        assert!(preview.poll(&document, clock::now()));
        assert_eq!(preview.matches.len(), 2);
    }

    #[test]
    fn step_decisions_walk_the_undecided_matches_and_wrap() {
        let document = doc("a a a a");
        let mut preview = ReplacePreview::new(
            None,
            WindowId(0),
            Cursors::single(Cursor {
                position: 3,
                selection_anchor: None,
            }),
        );
        preview.show_replacement = true;
        preview.set_query(ReplaceQuery::literal("a", "b"), &document, clock::now());
        preview.enter_step(&document, None);
        assert_eq!(preview.current, Some(2));
        assert!(!preview.decide(true)); // 2 accepted, on to 3
        assert_eq!(preview.current, Some(3));
        assert!(!preview.decide(false)); // 3 skipped, wraps to 0
        assert_eq!(preview.current, Some(0));
        preview.move_current(false); // to 3, already decided
        assert_eq!(preview.current, Some(3));
        assert!(!preview.decide(true)); // 3 now accepted, next undecided is 0
        assert_eq!(preview.current, Some(0));
        preview.decide_rest(false);
        assert_eq!(preview.tally(), (2, 2));
        let accepted: Vec<usize> = preview.accepted().iter().map(|m| m.from).collect();
        assert_eq!(accepted, vec![4, 6]);
    }

    #[test]
    fn marks_cover_only_the_requested_range_and_follow_decisions() {
        let document = doc("foo\nbar foo\nfoo");
        let mut preview = preview_for(&document, "foo", "x");
        let marks = preview.marks_in(4, 11);
        assert_eq!(marks.len(), 1);
        assert_eq!((marks[0].from, marks[0].to), (8, 11));
        assert_eq!(marks[0].kind, MarkKind::Pending);

        preview.enter_step(&document, None);
        preview.decide(true);
        let marks = preview.marks_in(0, 20);
        assert_eq!(marks[0].kind, MarkKind::Accepted);
        assert!(marks[1].current);

        preview.show_replacement = false;
        assert!(
            preview
                .marks_in(0, 20)
                .iter()
                .all(|m| m.kind == MarkKind::Highlight)
        );
    }

    #[test]
    fn history_entries_round_trip_and_accept_older_files() {
        let entry = HistoryEntry {
            pattern: "a".into(),
            replacement: "b".into(),
            regex: true,
            case: HistoryCase::Insensitive,
            whole_word: false,
        };
        let json = serde_json::to_string(&entry).unwrap();
        assert_eq!(serde_json::from_str::<HistoryEntry>(&json).unwrap(), entry);
        let minimal: HistoryEntry =
            serde_json::from_str(r#"{"pattern":"a","replacement":"b"}"#).unwrap();
        assert_eq!(minimal.case, HistoryCase::Smart);
    }
}

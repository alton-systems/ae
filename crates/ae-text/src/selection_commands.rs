//! The commands that build a selection set out of the text — matches of
//! a pattern, every occurrence, one selection per line — and the ones
//! that filter a set by a pattern
//! (docs/decisions/0018-multiple-selections.md §2, PR 2). Pure: each
//! returns the new set, or why there is none, and changes nothing; the
//! caller puts the set on its window.

use crate::cursors::Cursors;
use crate::document::{Cursor, Document};
use crate::replace::{CaseMode, CompiledQuery, ReplaceQuery, Replacements};

/// The most selections a command may create (ADR 0018 §7, the cap ADR
/// 0017 §9 already uses for a preview). Past it a command is refused,
/// changing nothing — never cut short.
pub const MAX_SELECTIONS: usize = 10_000;

/// Why a selection command made no new set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionRefusal {
    /// It would make more than the limit it was given.
    TooMany,
    /// The pattern matched nothing in scope.
    NoMatch,
    /// Filtering would leave no selection.
    NoneLeft,
    /// The command works on selections, and there are none.
    NoSelections,
    /// No selection and no word under the primary cursor.
    NoWord,
}

impl Document {
    /// [`Document::find_replacements`] over several scopes, one search
    /// per range — so a match never crosses a range's edge — in
    /// document order, at most `limit` in all. `None` searches the
    /// whole document. `scopes` must be sorted and disjoint, as a
    /// selection set's ranges are.
    pub fn find_replacements_in(
        &self,
        query: &CompiledQuery,
        scopes: Option<&[(usize, usize)]>,
        limit: usize,
    ) -> Replacements {
        let Some(scopes) = scopes else {
            return self.find_replacements(query, None, limit);
        };
        let mut all = Replacements::default();
        for &scope in scopes {
            let found = self.find_replacements(query, Some(scope), limit - all.items.len());
            all.items.extend(found.items);
            if found.truncated {
                all.truncated = true;
                break;
            }
        }
        all
    }

    /// `| f`: every match of `query` inside the selections — over the
    /// whole document when there are none — becomes a selection. Empty
    /// matches are left out. The primary is the first match at or after
    /// the old primary's start.
    pub fn select_matches(
        &self,
        cursors: &Cursors,
        query: &CompiledQuery,
        limit: usize,
    ) -> Result<Cursors, SelectionRefusal> {
        let scopes = selection_scopes(cursors);
        let found = self.find_replacements_in(query, scopes.as_deref(), limit.saturating_add(1));
        let matches: Vec<(usize, usize)> = found
            .items
            .iter()
            .filter(|m| m.from < m.to)
            .map(|m| (m.from, m.to))
            .collect();
        if found.truncated || matches.len() > limit {
            return Err(SelectionRefusal::TooMany);
        }
        if matches.is_empty() {
            return Err(SelectionRefusal::NoMatch);
        }
        let start = bounds(cursors.primary_ref()).0;
        let primary = matches.iter().position(|m| m.0 >= start).unwrap_or(0);
        Ok(Cursors::from_ranges(
            matches
                .into_iter()
                .map(|(from, to)| selection(from, to))
                .collect(),
            primary,
        ))
    }

    /// `| Enter` (`keep`) / `| ! Enter` (`!keep`): the selections that contain
    /// a match of `query` are kept (or removed). Refused when there are
    /// no selections, or when none would be left. The primary stays if
    /// it is kept; otherwise the next kept selection after it (the last
    /// one, if none follows) takes over.
    pub fn filter_selections(
        &self,
        cursors: &Cursors,
        query: &CompiledQuery,
        keep: bool,
    ) -> Result<Cursors, SelectionRefusal> {
        if !cursors.has_selection() {
            return Err(SelectionRefusal::NoSelections);
        }
        let old_primary = cursors.primary_index();
        let mut kept = Vec::new();
        let mut primary = None;
        for (index, range) in cursors.ranges().iter().enumerate() {
            let matched = !self
                .find_replacements(query, Some(bounds(range)), 1)
                .items
                .is_empty();
            if matched != keep {
                continue;
            }
            if primary.is_none() && index >= old_primary {
                primary = Some(kept.len());
            }
            kept.push(*range);
        }
        if kept.is_empty() {
            return Err(SelectionRefusal::NoneLeft);
        }
        let primary = primary.unwrap_or(kept.len() - 1);
        Ok(Cursors::from_ranges(kept, primary))
    }

    /// `| a`: every occurrence of the primary's text — its selection,
    /// or the word under it — as a selection, matched exactly (case
    /// included) and as a whole word when the text is one, like `| Tab`.
    /// The primary stays on its own occurrence.
    pub fn select_all_occurrences(
        &self,
        cursors: &Cursors,
        limit: usize,
    ) -> Result<Cursors, SelectionRefusal> {
        let primary = cursors.primary_ref();
        let (from, to) = match self.selection_range(primary) {
            Some((from, to)) if from < to => (from, to),
            _ => self
                .word_at(primary.position)
                .ok_or(SelectionRefusal::NoWord)?,
        };
        let query = ReplaceQuery {
            pattern: self.text_in(from, to),
            replacement: String::new(),
            regex: false,
            case: CaseMode::Sensitive,
            whole_word: self.is_whole_word(from, to),
        }
        .compile()
        .map_err(|_| SelectionRefusal::NoMatch)?;
        let found = self.find_replacements(&query, None, limit.saturating_add(1));
        if found.truncated || found.items.len() > limit {
            return Err(SelectionRefusal::TooMany);
        }
        let primary = found.items.iter().position(|m| m.from == from).unwrap_or(0);
        Ok(Cursors::from_ranges(
            found
                .items
                .iter()
                .map(|m| selection(m.from, m.to))
                .collect(),
            primary,
        ))
    }

    /// `| !`: what the selections leave out becomes the selections.
    /// Refused when there are none, or when they cover everything. The
    /// primary is the first piece after the old primary (the last one,
    /// if none follows).
    pub fn invert_selections(
        &self,
        cursors: &Cursors,
        limit: usize,
    ) -> Result<Cursors, SelectionRefusal> {
        if !cursors.has_selection() {
            return Err(SelectionRefusal::NoSelections);
        }
        let mut pieces = Vec::new();
        let mut covered = 0;
        for (from, to) in cursors.ranges().iter().map(bounds) {
            if from == to {
                continue;
            }
            if covered < from {
                pieces.push(selection(covered, from));
            }
            covered = to;
        }
        if covered < self.len_chars() {
            pieces.push(selection(covered, self.len_chars()));
        }
        if pieces.is_empty() {
            return Err(SelectionRefusal::NoneLeft);
        }
        if pieces.len() > limit {
            return Err(SelectionRefusal::TooMany);
        }
        let after = bounds(cursors.primary_ref()).1;
        let primary = pieces
            .iter()
            .position(|piece| bounds(piece).0 >= after)
            .unwrap_or(pieces.len() - 1);
        Ok(Cursors::from_ranges(pieces, primary))
    }

    /// `| /`: each selection split into one selection per line it
    /// covers, line endings left out, keeping its direction. Lines a
    /// selection only crosses with nothing on them (an empty line, the
    /// line ending it stops right after) give no selection; a selection
    /// that would give none stays as it is. The primary is the piece
    /// holding the old primary's head.
    pub fn split_selections_into_lines(
        &self,
        cursors: &Cursors,
        limit: usize,
    ) -> Result<Cursors, SelectionRefusal> {
        if !cursors.has_selection() {
            return Err(SelectionRefusal::NoSelections);
        }
        let mut pieces = Vec::new();
        let mut primary = 0;
        for (index, range) in cursors.ranges().iter().enumerate() {
            let (from, to) = bounds(range);
            let backward = range.position < range.selection_anchor.unwrap_or(range.position);
            let first_piece = pieces.len();
            if from < to {
                for line in self.char_to_line(from)..=self.char_to_line(to) {
                    let line_start = self.line_start_offset(line);
                    let line_end = line_start + self.line(line).chars().count();
                    let (start, end) = (from.max(line_start), to.min(line_end));
                    if start >= end {
                        continue;
                    }
                    if pieces.len() == limit {
                        return Err(SelectionRefusal::TooMany);
                    }
                    pieces.push(if backward {
                        Cursor {
                            position: start,
                            selection_anchor: Some(end),
                        }
                    } else {
                        selection(start, end)
                    });
                }
            }
            if pieces.len() == first_piece {
                if pieces.len() == limit {
                    return Err(SelectionRefusal::TooMany);
                }
                pieces.push(*range);
            }
            if index == cursors.primary_index() {
                let head = range.position;
                primary = (first_piece..pieces.len())
                    .find(|&piece| {
                        let (start, end) = bounds(&pieces[piece]);
                        start <= head && head <= end
                    })
                    .unwrap_or(pieces.len() - 1);
            }
        }
        Ok(Cursors::from_ranges(pieces, primary))
    }
}

/// The ranges a pattern command searches: the selections, or `None`
/// (the whole document) when there are none.
fn selection_scopes(cursors: &Cursors) -> Option<Vec<(usize, usize)>> {
    cursors
        .has_selection()
        .then(|| cursors.ranges().iter().map(bounds).collect())
}

/// Start and end of a range (a plain cursor is empty, at its head).
fn bounds(range: &Cursor) -> (usize, usize) {
    match range.selection_anchor {
        Some(anchor) => (anchor.min(range.position), anchor.max(range.position)),
        None => (range.position, range.position),
    }
}

/// A forward selection from `from` to `to`.
fn selection(from: usize, to: usize) -> Cursor {
    Cursor {
        position: to,
        selection_anchor: Some(from),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Document {
        let mut document = Document::empty();
        document.replace_all(&mut Cursor::at_start(), text);
        document
    }

    fn query(pattern: &str, regex: bool) -> CompiledQuery {
        ReplaceQuery {
            pattern: pattern.to_string(),
            replacement: String::new(),
            regex,
            case: CaseMode::Sensitive,
            whole_word: false,
        }
        .compile()
        .unwrap()
    }

    fn texts(document: &Document, cursors: &Cursors) -> Vec<String> {
        cursors
            .ranges()
            .iter()
            .map(|range| {
                let (from, to) = bounds(range);
                document.text_in(from, to)
            })
            .collect()
    }

    fn sel(from: usize, to: usize) -> Cursor {
        selection(from, to)
    }

    #[test]
    fn matches_in_several_scopes_never_cross_an_edge() {
        let document = doc("abab");
        // "ba" spans the edge between the two scopes: not a match.
        let found = document.find_replacements_in(&query("ba", false), Some(&[(0, 2), (2, 4)]), 10);
        assert!(found.items.is_empty());
        let found = document.find_replacements_in(&query("ab", false), Some(&[(0, 2), (2, 4)]), 1);
        assert_eq!(found.items.len(), 1);
        assert!(found.truncated);
    }

    #[test]
    fn select_matches_searches_inside_the_selections_or_everywhere() {
        let document = doc("a1 b22\nc333 a4");
        let everywhere = Cursors::single(Cursor::default());
        let all = document
            .select_matches(&everywhere, &query(r"\d+", true), MAX_SELECTIONS)
            .unwrap();
        assert_eq!(texts(&document, &all), vec!["1", "22", "333", "4"]);

        let first_line = Cursors::single(sel(0, 6));
        let inside = document
            .select_matches(&first_line, &query(r"\d+", true), MAX_SELECTIONS)
            .unwrap();
        assert_eq!(texts(&document, &inside), vec!["1", "22"]);
        assert_eq!(inside.primary_index(), 0);
    }

    #[test]
    fn select_matches_leaves_out_empty_matches_and_refuses_past_the_limit() {
        let document = doc("aaa b");
        let cursors = Cursors::single(Cursor::default());
        let found = document
            .select_matches(&cursors, &query("a*", true), MAX_SELECTIONS)
            .unwrap();
        assert_eq!(texts(&document, &found), vec!["aaa"]);
        assert_eq!(
            document.select_matches(&cursors, &query("a", false), 2),
            Err(SelectionRefusal::TooMany)
        );
        assert_eq!(
            document.select_matches(&cursors, &query("z", false), 2),
            Err(SelectionRefusal::NoMatch)
        );
    }

    #[test]
    fn keep_and_remove_filter_by_a_match_inside_each_selection() {
        let document = doc("foo bar baz");
        let cursors = Cursors::from_ranges(vec![sel(0, 3), sel(4, 7), sel(8, 11)], 1);
        let kept = document
            .filter_selections(&cursors, &query("ba", false), true)
            .unwrap();
        assert_eq!(texts(&document, &kept), vec!["bar", "baz"]);
        assert_eq!(kept.primary_index(), 0, "the primary, bar, stays");
        let removed = document
            .filter_selections(&cursors, &query("ba", false), false)
            .unwrap();
        assert_eq!(texts(&document, &removed), vec!["foo"]);
        assert_eq!(
            document.filter_selections(&cursors, &query("o|a", true), false),
            Err(SelectionRefusal::NoneLeft)
        );
        assert_eq!(
            document.filter_selections(
                &Cursors::single(Cursor::default()),
                &query("a", false),
                true
            ),
            Err(SelectionRefusal::NoSelections)
        );
    }

    #[test]
    fn select_all_occurrences_of_the_word_or_the_selection() {
        let document = doc("let x = x + xs; x");
        let on_x = Cursors::single(Cursor {
            position: 8,
            selection_anchor: None,
        });
        let all = document
            .select_all_occurrences(&on_x, MAX_SELECTIONS)
            .unwrap();
        assert_eq!(all.len(), 3, "whole word: xs is left out");
        assert_eq!(bounds(all.primary_ref()), (8, 9));

        let on_space = Cursors::single(Cursor {
            position: 3,
            selection_anchor: Some(3),
        });
        assert!(
            document
                .select_all_occurrences(&on_space, MAX_SELECTIONS)
                .is_ok()
        );
        let nothing = doc("  ");
        assert_eq!(
            nothing.select_all_occurrences(&Cursors::single(Cursor::default()), MAX_SELECTIONS),
            Err(SelectionRefusal::NoWord)
        );
        assert_eq!(
            document.select_all_occurrences(&on_x, 2),
            Err(SelectionRefusal::TooMany)
        );
    }

    #[test]
    fn split_gives_one_selection_per_line_without_line_endings() {
        let document = doc("ab\n\ncd\nef");
        // From "b" to the "e" line's start: b, (empty line skipped), cd.
        let cursors = Cursors::single(sel(1, 7));
        let split = document
            .split_selections_into_lines(&cursors, MAX_SELECTIONS)
            .unwrap();
        assert_eq!(texts(&document, &split), vec!["b", "cd"]);
        assert_eq!(split.primary_index(), 1, "the head was on the last line");

        let backward = Cursors::single(Cursor {
            position: 0,
            selection_anchor: Some(6),
        });
        let split = document
            .split_selections_into_lines(&backward, MAX_SELECTIONS)
            .unwrap();
        assert!(
            split
                .ranges()
                .iter()
                .all(|r| r.position < r.selection_anchor.unwrap())
        );
        assert_eq!(split.primary_index(), 0);

        assert_eq!(
            document.split_selections_into_lines(&Cursors::from_ranges(vec![sel(0, 9)], 0), 2),
            Err(SelectionRefusal::TooMany)
        );
        assert_eq!(
            document.split_selections_into_lines(&Cursors::single(Cursor::default()), 10),
            Err(SelectionRefusal::NoSelections)
        );
    }

    #[test]
    fn invert_selects_what_was_left_out() {
        let mut doc = Document::empty();
        doc.replace_all(&mut Cursor::at_start(), "aXbbYc");
        let cursors = Cursors::from_ranges(vec![selection(1, 2), selection(4, 5)], 0);
        let inverted = doc.invert_selections(&cursors, 10).unwrap();
        assert_eq!(doc.selected_texts(&inverted), ["a", "bb", "c"]);
        assert_eq!(inverted.primary_index(), 1, "the piece after the primary");
        let back = doc.invert_selections(&inverted, 10).unwrap();
        assert_eq!(doc.selected_texts(&back), ["X", "Y"]);
        assert_eq!(
            doc.invert_selections(&cursors, 2),
            Err(SelectionRefusal::TooMany)
        );
        let all = Cursors::single(selection(0, 6));
        assert_eq!(
            doc.invert_selections(&all, 10),
            Err(SelectionRefusal::NoneLeft)
        );
        let none = Cursors::single(Cursor::at_start());
        assert_eq!(
            doc.invert_selections(&none, 10),
            Err(SelectionRefusal::NoSelections)
        );
    }
}

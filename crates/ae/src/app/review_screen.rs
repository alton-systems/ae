//! What the review's window shows (`review_view` draws it): the hunks in
//! a list, and the selected one. The selection is the window's cursor in
//! the review's buffer, which has every hunk as a diff
//! (`render_review_buffer`): moving through a long hunk is moving the
//! cursor, as in any text.

use ae_history::{ReviewDecision, format_short_timestamp};

use super::*;
use crate::margin::Who;

/// The checkpoint a review compares with.
#[derive(Debug, Clone)]
pub(super) struct Since {
    author: Author,
    /// What the checkpoint is called, when it isn't an agent's session.
    name: Option<String>,
    at: u64,
}

impl Since {
    pub(super) fn of(
        catalog: &ae_translations::Catalog,
        checkpoint: &CheckpointManifest,
        all: &[CheckpointManifest],
    ) -> Self {
        let by_agent = matches!(checkpoint.author, Author::Ai { .. });
        Since {
            author: checkpoint.author.clone(),
            name: (!by_agent).then(|| checkpoint_label(catalog, checkpoint, all)),
            at: checkpoint.created_at,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowState {
    ToReview,
    Accepted,
    Rejected,
}

/// A hunk in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRow {
    /// "file:line".
    pub place: String,
    /// What ae knows to say about it: of a replace, what it replaced.
    pub about: Option<String>,
    pub who: Who,
    pub state: RowState,
    pub added: usize,
    pub removed: usize,
    /// A group's hunks are decided together, so they are selected
    /// together.
    pub selected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffSign {
    Same,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub sign: DiffSign,
    /// In the file as it is now; a removed line's, as it was.
    pub number: usize,
    pub text: String,
}

/// The selected hunk.
#[derive(Debug, Clone)]
pub struct ReviewedHunk {
    pub file: String,
    /// `None` when the file itself was removed.
    pub line: Option<usize>,
    pub authors: String,
    pub who: Who,
    pub when: Option<String>,
    pub lines: Vec<DiffLine>,
}

/// Where the review's cursor is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewCursor {
    /// On this row of the list.
    Row(usize),
    /// On this line of the hunk, at this column of the diff, its sign
    /// being column 0.
    Line(usize, usize),
}

#[derive(Debug, Clone)]
pub struct ReviewScreen {
    /// The session, or the checkpoint's name.
    pub since: String,
    /// From the checkpoint to the last edit.
    pub time: String,
    pub agent: Option<String>,
    pub rows: Vec<ReviewRow>,
    pub files: usize,
    pub hunk: Option<ReviewedHunk>,
    pub cursor: Option<ReviewCursor>,
    /// Said when nothing is left to decide.
    pub done: Option<String>,
}

impl App {
    /// The review as its window shows it; `None` with no review open.
    pub fn review_screen(&self) -> Option<ReviewScreen> {
        let session = self.review.as_ref()?;
        let selected = self.current_review_hunk();
        let members = selected.map_or(Vec::new(), |at| review_group_members(&session.hunks, at));

        let mut rows: Vec<(&ReviewHunk, ReviewRow)> = Vec::new();
        let mut cursor_row = None;
        for (index, hunk) in session.hunks.iter().enumerate() {
            if selected == Some(index) {
                cursor_row = Some(rows.len());
            }
            // One marked rejected is back: it was undone in the file.
            let state = match hunk.decision {
                Some(ReviewDecision::Accepted) => RowState::Accepted,
                Some(ReviewDecision::Rejected) | None => RowState::ToReview,
            };
            rows.push((hunk, self.review_row(hunk, state, members.contains(&index))));
        }
        for hunk in &session.undone {
            let listed = |(other, _): &(&ReviewHunk, ReviewRow)| {
                other.hash == hunk.hash && other.file == hunk.file
            };
            if rows.iter().any(listed) {
                continue;
            }
            // Where it was: files by name, and in one by line. A group's
            // hunks are all together, where its first is.
            let place = |hunk: &ReviewHunk| (hunk.file.clone(), hunk.before_start_line);
            let at = rows
                .iter()
                .position(|(other, _)| place(other) > place(hunk))
                .unwrap_or(rows.len());
            if let Some(row) = cursor_row.as_mut().filter(|row| **row >= at) {
                *row += 1;
            }
            rows.insert(at, (hunk, self.review_row(hunk, RowState::Rejected, false)));
        }

        let now = ae_history::now_unix();
        let at = |ts: u64| format_short_timestamp(ts, now);
        let last = rows.iter().filter_map(|(hunk, _)| hunk.when).max();
        let (first, last) = (at(session.since.at), at(last.unwrap_or(session.since.at)));
        let (since, agent) = match (&session.since.author, &session.since.name) {
            (Author::Ai { agent, session }, _) => (
                tr!(self.catalog, "author-session", "session" => short_session(session)),
                Some(agent.clone()),
            ),
            (_, name) => (name.clone().unwrap_or_default(), None),
        };
        let files: HashSet<&str> = rows.iter().map(|(hunk, _)| hunk.file.as_str()).collect();
        Some(ReviewScreen {
            since,
            time: if first == last {
                first
            } else {
                format!("{first}–{last}")
            },
            agent,
            files: files.len(),
            hunk: selected.map(|at| self.reviewed_hunk(&session.hunks[at], now)),
            cursor: selected.zip(cursor_row).map(|(at, row)| {
                self.review_cursor(session, &session.hunks[at])
                    .unwrap_or(ReviewCursor::Row(row))
            }),
            done: review_done(&self.catalog, &session.hunks, session.decided_counts()),
            rows: rows.into_iter().map(|(_, row)| row).collect(),
        })
    }

    fn review_row(&self, hunk: &ReviewHunk, state: RowState, selected: bool) -> ReviewRow {
        let file = self.review_file_name(&hunk.file);
        let (place, about) = if hunk.removed_file {
            let removed = tr!(self.catalog, "review-removed-file");
            (file, Some(removed))
        } else {
            let group = hunk.group.as_ref();
            let about = group.map(|group| review_group_about(&self.catalog, &group.summary));
            (format!("{file}:{}", hunk.after_start_line), about)
        };
        ReviewRow {
            place,
            about,
            who: Who::first_of(&hunk.authors),
            state,
            added: hunk.after.lines().count(),
            removed: hunk.before.lines().count(),
            selected,
        }
    }

    fn reviewed_hunk(&self, hunk: &ReviewHunk, now: u64) -> ReviewedHunk {
        let line = |sign: DiffSign, number: usize, text: &str| DiffLine {
            sign,
            number,
            text: text.to_string(),
        };
        let (before, after) = (hunk.before_start_line, hunk.after_start_line);
        let context = &hunk.context;
        let added = hunk.after.lines().count();
        let first = after.saturating_sub(context.before.len());
        let numbered = |lines: &[String], first: usize| -> Vec<DiffLine> {
            let numbers = first..;
            lines
                .iter()
                .zip(numbers)
                .map(|(text, number)| line(DiffSign::Same, number, text))
                .collect()
        };
        let mut lines = numbered(&context.before, first);
        let removed = hunk.before.lines().zip(before..);
        lines.extend(removed.map(|(text, number)| line(DiffSign::Removed, number, text)));
        let new = hunk.after.lines().zip(after..);
        lines.extend(new.map(|(text, number)| line(DiffSign::Added, number, text)));
        lines.extend(numbered(&context.after, after + added));
        let authors = if hunk.authors.is_empty() {
            tr!(self.catalog, "author-unknown")
        } else {
            let names = hunk.authors.iter();
            let names: Vec<_> = names.map(|a| short_author(&self.catalog, a)).collect();
            names.join(" + ")
        };
        ReviewedHunk {
            file: self.review_file_name(&hunk.file),
            line: (!hunk.removed_file).then_some(after),
            authors,
            who: Who::first_of(&hunk.authors),
            when: hunk.when.map(|when| format_short_timestamp(when, now)),
            lines,
        }
    }

    /// Where the cursor is in `hunk`'s diff; `None` on its header.
    fn review_cursor(&self, session: &ReviewSession, hunk: &ReviewHunk) -> Option<ReviewCursor> {
        let document = &self.buffers[session.buffer_index].document;
        let cursor = self.cursor_for_window(session.window_id);
        let line = document.cursor_position(cursor).line;
        if line <= hunk.header_line || line > hunk.body_end_line {
            return None;
        }
        let start = document.line_start_offset(line);
        let column = document.visual_width_between(start, cursor.position);
        let row = hunk.context.before.len() + line - hunk.header_line - 1;
        Some(ReviewCursor::Line(row, column))
    }
}

//! The margin (docs/fossa.md, "The margin"): what each line's marks are,
//! from the text, what the last commit has, and the journal. Drawing it
//! is `ui`'s; keeping it up to date, `app::authorship`'s.

use std::collections::BTreeMap;
use std::time::Duration;

use ae_config::Theme;
use ae_history::{Author, JournalEntry, WroteAt, who_changed};

/// Who wrote something, as the margin tells people apart. In the order
/// they need a review: of several, the first gives the colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Who {
    Agent,
    /// Something outside ae, a plugin, or nobody ae knows.
    External,
    /// Another person. Nothing in ae's data tells one yet.
    Other,
    You,
}

impl Who {
    pub fn of(author: &Author) -> Self {
        match author {
            Author::User => Who::You,
            Author::Ai { .. } => Who::Agent,
            Author::Extension { .. } | Author::External => Who::External,
        }
    }

    /// Of several authors, the one that most needs a review. Nobody
    /// known is external.
    pub fn first_of(authors: &[Author]) -> Self {
        authors.iter().map(Who::of).min().unwrap_or(Who::External)
    }

    pub fn scope(self) -> &'static str {
        match self {
            Who::Agent => "ui.author.agent",
            Who::External => "ui.author.external",
            Who::Other => "ui.author.other",
            Who::You => "ui.author.you",
        }
    }

    /// `name` as an author line says it: ◆ means an agent, so nobody
    /// else has it.
    pub fn signed(self, name: &str) -> String {
        match self {
            Who::Agent => format!("◆ {name}"),
            Who::External | Who::Other | Who::You => name.to_string(),
        }
    }
}

/// What a line is, compared with the last commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Added or changed.
    Changed(Who),
    /// The same, and what was before it is gone.
    DeletedBefore(Who),
}

/// What the marker column can show, the first one winning. Notes (◆) and
/// diagnostics (E) go after `Review`, in this order, when ae has them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Marker {
    /// To review, and who it is from.
    Review(Who),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineMarks {
    pub marker: Option<Marker>,
    pub change: Option<Change>,
    /// Who changed it and when, of a [`Change::Changed`] line whose
    /// author is known.
    pub wrote: Option<(Author, u64)>,
}

impl LineMarks {
    fn mark(&mut self, marker: Marker) {
        self.marker = Some(self.marker.map_or(marker, |had| had.min(marker)));
    }
}

/// The marks of each line that has any, by line, from 0.
pub type Marks = BTreeMap<usize, LineMarks>;

/// How the marks are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shapes {
    /// The colour says who.
    Coloured,
    /// Colours don't tell the authors apart, so the character does.
    Plain,
}

impl Shapes {
    /// `Plain` with no colours, or with a theme where you, an agent and
    /// another person aren't three colours, as console.
    pub fn of(theme: &Theme, no_colour: bool) -> Self {
        let [agent, other, you] =
            [Who::Agent, Who::Other, Who::You].map(|who| theme.style(who.scope()).fg);
        let told_apart = agent != other && agent != you && other != you;
        if no_colour || !told_apart {
            Shapes::Plain
        } else {
            Shapes::Coloured
        }
    }

    pub fn marker(self, marker: Marker) -> &'static str {
        match (self, marker) {
            (Shapes::Coloured, Marker::Review(_)) => "●",
            (Shapes::Plain, Marker::Review(_)) => "*",
        }
    }

    pub fn change(self, change: Change) -> &'static str {
        match (self, change) {
            (_, Change::DeletedBefore(_)) => "▔",
            (Shapes::Coloured, Change::Changed(Who::External)) => "┆",
            (Shapes::Coloured, Change::Changed(_)) => "▌",
            (Shapes::Plain, Change::Changed(who)) => match who {
                Who::You => "|",
                Who::Agent => ":",
                Who::External => ".",
                Who::Other => "/",
            },
        }
    }
}

/// Whether ae should do without colours: `NO_COLOR` (no-color.org), or a
/// terminal that has none.
pub fn no_colour() -> bool {
    let is_set = std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());
    is_set || std::env::var("TERM").is_ok_and(|term| is_colourless(&term))
}

fn is_colourless(term: &str) -> bool {
    term == "dumb" || term.starts_with("vt1") || term.starts_with("vt2") || term.ends_with("-m")
}

/// The longest a comparison may take before it settles for bigger hunks.
const LONGEST: Duration = Duration::from_millis(50);
/// A hunk longer than this isn't compared word by word.
const MAX_WORDS_LEN: usize = 50_000;

/// Where each line of `text` starts, in characters, and where the last
/// one ends.
fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        at += line.chars().count();
        starts.push(at);
    }
    starts
}

/// What [`since_commit`] works out for a line, from 0.
struct Changed {
    line: usize,
    /// What of the line is new, in characters; a range of no length is a
    /// place where something was taken out.
    new: Vec<(usize, usize)>,
    /// Where the journal has the line: itself, unless it was added from
    /// another place ([`ae_history::hunk_places`]).
    written_at: (usize, usize),
}

/// Lines of `text` that were only added, and how far from there they may
/// have been, in characters.
struct Added {
    first: usize,
    count: usize,
    back: usize,
    forward: usize,
}

impl Added {
    /// How far, and whether back, is where most of the lines have a known
    /// author: here if nowhere is better, or else the nearest place.
    fn shift(&self, starts: &[usize], found: &[WroteAt]) -> isize {
        let lines = self.first..self.first + self.count;
        let known = |shift: isize| {
            let is_known = |line: &usize| {
                let (from, to) = shifted((starts[*line], starts[line + 1]), shift);
                found
                    .iter()
                    .any(|at| at.from < at.to && at.from < to && at.to > from)
            };
            lines.clone().filter(is_known).count()
        };
        let (from, to) = (starts[self.first], starts[self.first + self.count]);
        let here = known(0);
        if here == self.count {
            return 0;
        }
        // Where something written starts or ends.
        let places = found.iter().filter(|at| at.from < at.to).flat_map(|at| {
            [
                at.from as isize - from as isize,
                at.to as isize - to as isize,
            ]
        });
        places
            .filter(|shift| (-(self.back as isize)..=self.forward as isize).contains(shift))
            .map(|shift| (known(shift), shift))
            .filter(|(lines, _)| *lines > here)
            .min_by_key(|&(lines, shift)| (std::cmp::Reverse(lines), shift.abs(), shift))
            .map_or(0, |(_, shift)| shift)
    }
}

fn shifted((from, to): (usize, usize), by: isize) -> (usize, usize) {
    (from.saturating_add_signed(by), to.saturating_add_signed(by))
}

/// Marks each line of `text` that isn't as in `committed`, with who
/// changed it, by `entries`, the file's.
pub fn since_commit(marks: &mut Marks, committed: &str, text: &str, entries: &[&JournalEntry]) {
    let committed = with_the_line_ends_of(text, committed);
    if committed == text {
        return;
    }
    let starts = line_starts(text);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut changed: Vec<Changed> = Vec::new();
    let mut deleted = Vec::new();
    // Added lines equal to the ones around them: which of them are new,
    // only who wrote them tells.
    let mut sliding = Vec::new();
    let mut added = Vec::new();
    let hunks = ae_history::text_hunks_within(&committed, text, LONGEST);
    let places = ae_history::hunk_places(&committed, text, &hunks);
    for (hunk, place) in hunks.into_iter().zip(places) {
        let first = hunk.new_start_line - 1;
        let count = hunk.new_text.split_inclusive('\n').count();
        if count == 0 {
            deleted.push((first, place.reach()));
            continue;
        }
        if hunk.old_text.is_empty() {
            let up = (0..first)
                .rev()
                .zip((0..first + count).rev())
                .take_while(|&(before, last)| lines[before] == lines[last])
                .count();
            let down = (first + count..lines.len())
                .zip(first..)
                .take_while(|&(after, line)| lines[after] == lines[line])
                .count();
            if up + down > 0 {
                sliding.push((first - up, first, first + down, count, place));
            } else {
                added.push(Added {
                    first,
                    count,
                    back: place.back,
                    forward: place.forward,
                });
            }
            continue;
        }
        let new = new_parts(&hunk.old_text, &hunk.new_text, starts[first]);
        for line in first..first + count {
            let (start, end) = (starts[line], starts[line + 1]);
            let new = new
                .iter()
                .filter(|&&(from, to)| from < end && (to > start || from >= start))
                .map(|&(from, to)| (from.max(start), to.min(end)))
                .collect();
            changed.push(Changed {
                line,
                new,
                written_at: (start, end),
            });
        }
    }

    let mut wanted: Vec<(usize, usize)> = changed
        .iter()
        .flat_map(|changed| changed.new.iter().copied())
        .chain(deleted.iter().map(|&(_, reach)| reach))
        .collect();
    for &(first, _, last, count, place) in &sliding {
        let (from, to) = place.reach();
        wanted.push((starts[first].min(from), starts[last + count].max(to)));
    }
    for lines in &added {
        let (from, to) = (starts[lines.first], starts[lines.first + lines.count]);
        wanted.push((from - lines.back, to + lines.forward));
    }
    wanted.sort_unstable();
    let found = who_changed(entries, text, &wanted);

    for (first, usual, last, count, place) in sliding {
        let known = |start: usize| {
            (start..start + count)
                .filter(|&line| newest(&found, starts[line], starts[line + 1]).is_some())
                .count()
        };
        // The usual place unless another one is better known.
        let mut start = usual;
        for other in first..=last {
            if known(other) > known(start) {
                start = other;
            }
        }
        // The same places, counted from there.
        let (from, to) = place.reach();
        added.push(Added {
            first: start,
            count,
            back: starts[start].saturating_sub(from),
            forward: to.saturating_sub(starts[start + count]),
        });
    }
    for lines in added {
        let shift = lines.shift(&starts, &found);
        let lines = lines.first..lines.first + lines.count;
        changed.extend(lines.map(|line| {
            let written_at = shifted((starts[line], starts[line + 1]), shift);
            Changed {
                line,
                new: vec![written_at],
                written_at,
            }
        }));
    }

    for Changed {
        line,
        new,
        written_at,
    } in changed
    {
        let mut wrote: Vec<&WroteAt> = found
            .iter()
            .filter(|at| new.iter().any(|&range| touches(at, range)))
            .collect();
        // Which of two equal words is the new one is a guess: then
        // whoever last wrote in the line.
        if wrote.is_empty() {
            wrote.extend(newest(&found, written_at.0, written_at.1));
        }
        let by = wrote.iter().min_by_key(|at| {
            let entry = at.entry;
            (Who::of(&entry.author), std::cmp::Reverse(entry.ts_end))
        });
        let marks = marks.entry(line).or_default();
        let who = by.map_or(Who::External, |at| Who::of(&at.entry.author));
        marks.change = Some(Change::Changed(who));
        marks.wrote = by.map(|at| (at.entry.author.clone(), at.entry.ts_end));
    }
    for (line, (from, to)) in deleted {
        let is_there = |at: &WroteAt| at.from == at.to && (from..=to).contains(&at.from);
        let who = found
            .iter()
            .find(|at| is_there(at) && !at.entry.removed.is_empty())
            .map_or(Who::External, |at| Who::of(&at.entry.author));
        // Past the last line there is only the end of the text, which is
        // a line of its own after a line break.
        let last = lines.len() - usize::from(!text.is_empty() && !text.ends_with('\n'));
        let marks = marks.entry(line.min(last)).or_default();
        marks.change.get_or_insert(Change::DeletedBefore(who));
    }
}

/// Marks as to review the lines of a hunk of `count` lines from `first`
/// (from 0), by `authors`. One that only took lines out is at the line
/// after them.
pub fn to_review(
    marks: &mut Marks,
    first: usize,
    count: usize,
    last_line: usize,
    authors: &[Author],
) {
    for line in first..first + count.max(1) {
        let marks = marks.entry(line.min(last_line)).or_default();
        marks.mark(Marker::Review(Who::first_of(authors)));
    }
}

/// `text` with the line ends `like` has: a checkout may change them, and
/// no line is different for that.
fn with_the_line_ends_of(like: &str, text: &str) -> String {
    match (like.contains("\r\n"), text.contains("\r\n")) {
        (true, false) => text.replace('\n', "\r\n"),
        (false, true) => text.replace("\r\n", "\n"),
        _ => text.to_string(),
    }
}

fn touches(at: &WroteAt, (from, to): (usize, usize)) -> bool {
    if at.from == at.to || from == to {
        at.from <= to && from <= at.to && (at.from == at.to) == (from == to)
    } else {
        at.from < to && from < at.to
    }
}

/// The last to write in `from..to`, or to take something out of it:
/// `found` is from the newest.
fn newest<'a, 'b>(found: &'b [WroteAt<'a>], from: usize, to: usize) -> Option<&'b WroteAt<'a>> {
    found
        .iter()
        .find(|at| at.from < to && (at.to > from || at.from >= from))
}

/// What of `new` isn't in `old`, by words, counting characters from
/// `start`.
fn new_parts(old: &str, new: &str, start: usize) -> Vec<(usize, usize)> {
    let whole = vec![(start, start + new.chars().count())];
    if old.is_empty() || old.len() + new.len() > MAX_WORDS_LEN {
        return whole;
    }
    let diff = similar::TextDiff::configure()
        .timeout(LONGEST)
        .diff_words(old, new);
    let mut parts = Vec::new();
    let mut at = start;
    for change in diff.iter_all_changes() {
        let len = change.value().chars().count();
        match change.tag() {
            similar::ChangeTag::Equal => at += len,
            similar::ChangeTag::Delete => parts.push((at, at)),
            similar::ChangeTag::Insert => {
                parts.push((at, at + len));
                at += len;
            }
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent() -> Author {
        Author::Ai {
            agent: "claude-code".into(),
            session: "a1b2c3".into(),
        }
    }

    fn entry(ts: u64, author: Author, from: usize, removed: &str, inserted: &str) -> JournalEntry {
        JournalEntry {
            ts_start: ts,
            ts_end: ts,
            evidence: ae_history::Evidence::for_author(&author),
            author,
            command: "edit".into(),
            file: "f".into(),
            from,
            to: from + removed.chars().count(),
            removed: removed.into(),
            inserted: inserted.into(),
            group: None,
            tool_use: None,
        }
    }

    fn changes(committed: &str, text: &str, entries: &[JournalEntry]) -> Vec<(usize, Change)> {
        let mut marks = Marks::new();
        let entries: Vec<_> = entries.iter().collect();
        since_commit(&mut marks, committed, text, &entries);
        marks
            .into_iter()
            .map(|(line, marks)| (line, marks.change.unwrap()))
            .collect()
    }

    #[test]
    fn a_line_is_its_authors_and_an_equal_one_has_no_mark() {
        let text = "one\nTWO\nthree\nfour\n";
        let entries = [
            entry(1, Author::User, 4, "two", "TWO"),
            entry(2, agent(), 14, "", "four\n"),
        ];
        assert_eq!(
            changes("one\ntwo\nthree\n", text, &entries),
            [
                (1, Change::Changed(Who::You)),
                (3, Change::Changed(Who::Agent))
            ]
        );
        assert_eq!(changes(text, text, &entries), []);
    }

    #[test]
    fn a_change_nobody_recorded_is_external() {
        assert_eq!(
            changes("one\n", "ONE\n", &[]),
            [(0, Change::Changed(Who::External))]
        );
    }

    /// The agent's words are in the last commit: the change is yours.
    #[test]
    fn who_wrote_what_was_committed_doesnt_count() {
        let entries = [
            entry(1, agent(), 0, "", "the agent wrote this\n"),
            entry(2, Author::User, 4, "agent", "robot"),
        ];
        assert_eq!(
            changes("the agent wrote this\n", "the robot wrote this\n", &entries),
            [(0, Change::Changed(Who::You))]
        );
    }

    #[test]
    fn a_line_two_changed_is_whose_needs_the_review_most() {
        let entries = [
            entry(1, agent(), 0, "one", "ONE"),
            entry(2, Author::User, 4, "two", "TWO"),
        ];
        assert_eq!(
            changes("one two\n", "ONE TWO\n", &entries),
            [(0, Change::Changed(Who::Agent))]
        );
    }

    /// A line opened below another is a line break at that one's end.
    #[test]
    fn a_blank_line_is_whose_opened_it_wherever_the_diff_puts_it() {
        for (author, who) in [(Author::User, Who::You), (agent(), Who::Agent)] {
            let entries =
                |from, removed, inserted| [entry(1, author.clone(), from, removed, inserted)];
            let changed = Change::Changed(who);
            for (committed, text, at, line) in [
                ("a\nb\n", "a\n\nb\n", 1, 1),
                ("a\nb\n", "a\n\nb\n", 2, 1),
                ("a\n\nb\n", "a\n\n\nb\n", 1, 2),
            ] {
                let opened = entries(at, "", "\n");
                assert_eq!(
                    changes(committed, text, &opened),
                    [(line, changed)],
                    "{text:?} at {at}"
                );
            }
            let joined = entries(1, "\n", "");
            assert_eq!(
                changes("a\n\nb\n", "a\nb\n", &joined),
                [(1, Change::DeletedBefore(who))]
            );
        }
        // Nobody known did it, and what is beside it isn't an answer.
        let beside = [entry(1, agent(), 0, "x", "a")];
        assert_eq!(
            changes("x\nb\nc\n", "a\nb\n\nc\n", &beside),
            [
                (0, Change::Changed(Who::Agent)),
                (2, Change::Changed(Who::External))
            ]
        );
    }

    #[test]
    fn a_word_taken_out_changes_the_line() {
        let entries = [entry(1, agent(), 3, " two", "")];
        assert_eq!(
            changes("one two three\n", "one three\n", &entries),
            [(0, Change::Changed(Who::Agent))]
        );
    }

    #[test]
    fn a_deletion_is_on_the_line_after_it() {
        let committed = "one\ntwo\nthree\n";
        let gone = Change::DeletedBefore;
        let entries = [entry(1, agent(), 4, "two\n", "")];
        assert_eq!(
            changes(committed, "one\nthree\n", &entries),
            [(1, gone(Who::Agent))]
        );
        assert_eq!(
            changes(committed, "one\nthree\n", &[]),
            [(1, gone(Who::External))]
        );
        // The last lines: at the end of the text.
        let entries = [entry(1, Author::User, 8, "three\n", "")];
        assert_eq!(
            changes(committed, "one\ntwo\n", &entries),
            [(2, gone(Who::You))]
        );
        let entries = [entry(1, Author::User, 0, committed, "")];
        assert_eq!(changes(committed, "", &entries), [(0, gone(Who::You))]);
    }

    /// A comparison alone can't tell which of three "}" is the new one.
    #[test]
    fn of_equal_lines_the_new_one_is_the_one_somebody_wrote() {
        for at in 0..3 {
            let entries = [entry(1, Author::User, at * 2, "", "}\n")];
            assert_eq!(
                changes("}\n}\n", "}\n}\n}\n", &entries),
                [(at, Change::Changed(Who::You))]
            );
        }
    }

    #[test]
    fn other_line_ends_alone_change_nothing() {
        assert_eq!(changes("one\ntwo\n", "one\r\ntwo\r\n", &[]), []);
        assert_eq!(changes("one\r\ntwo\r\n", "one\ntwo\n", &[]), []);
    }

    #[test]
    fn a_mixed_hunk_is_whose_needs_the_review_most() {
        let extension = Author::Extension { name: "fmt".into() };
        let mixed = [Author::User, extension, agent()];
        assert_eq!(Who::first_of(&mixed), Who::Agent);
        assert_eq!(Who::first_of(&mixed[..2]), Who::External);
        assert_eq!(Who::first_of(&mixed[..1]), Who::You);
        assert_eq!(Who::first_of(&[]), Who::External);
        let mut order = [Who::You, Who::Other, Who::External, Who::Agent];
        order.sort();
        assert_eq!(order, [Who::Agent, Who::External, Who::Other, Who::You]);
    }

    #[test]
    fn a_hunk_to_review_marks_each_of_its_lines() {
        let mut marks = Marks::new();
        to_review(&mut marks, 1, 2, 9, &[agent()]);
        to_review(&mut marks, 2, 0, 9, &[Author::User]);
        to_review(&mut marks, 12, 0, 9, &[]);
        let marks: Vec<_> = marks.iter().map(|(n, m)| (*n, m.marker.unwrap())).collect();
        assert_eq!(
            marks,
            [
                (1, Marker::Review(Who::Agent)),
                (2, Marker::Review(Who::Agent)),
                (9, Marker::Review(Who::External)),
            ]
        );
    }

    #[test]
    fn without_colours_the_character_says_who() {
        let marks = |shapes: Shapes| {
            let all = [Who::You, Who::Agent, Who::External, Who::Other];
            let bars = all.map(|who| shapes.change(Change::Changed(who)));
            let review = shapes.marker(Marker::Review(Who::Agent));
            (bars.concat(), review)
        };
        let fossa = Theme::default();
        let console = include_str!("../../../contrib/themes/console.toml");
        let console = Theme::over_default(console).unwrap();
        assert_eq!(marks(Shapes::of(&fossa, false)), ("▌▌┆▌".into(), "●"));
        assert_eq!(marks(Shapes::of(&fossa, true)), ("|:./".into(), "*"));
        assert_eq!(marks(Shapes::of(&console, false)), ("|:./".into(), "*"));
    }

    #[test]
    fn a_terminal_without_colours_is_known_by_its_name() {
        for term in ["dumb", "vt100", "vt220", "xterm-m"] {
            assert!(is_colourless(term), "{term}");
        }
        for term in ["xterm-kitty", "linux", "screen-256color", "tmux"] {
            assert!(!is_colourless(term), "{term}");
        }
    }
}

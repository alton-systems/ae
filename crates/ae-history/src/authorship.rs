//! Who wrote each part of a file's text as it is now, for the margin
//! (docs/fossa.md, "The margin").
//!
//! The journal is walked backward from the text: each entry says what it
//! inserted and where, so it is taken only if that is really there. One
//! that isn't there is passed over: an edit of yours never saved is in the
//! journal and not in the file, and with changes of yours unsaved the
//! buffer never had what was read from the disk. After one of yours that
//! isn't there, the others of the same time may not be either, so each
//! needs enough text to be recognized by. What no entry answers for stays
//! unknown.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use crate::checkpoint::text_hunks_within;
use crate::disk_changes::JournalMark;
use crate::journal::{JournalEntry, journal_path, parse_lines};

/// What one entry left in the text: the characters `from..to`, or, when
/// the two are the same, the place it removed something from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WroteAt<'a> {
    pub from: usize,
    pub to: usize,
    pub entry: &'a JournalEntry,
}

/// A run of the text as it was at some moment.
struct Piece {
    chars: Vec<char>,
    /// Where it starts in the current text; `None` if it isn't there
    /// anymore.
    now: Option<usize>,
}

impl Piece {
    fn split_off(&mut self, at: usize) -> Piece {
        Piece {
            chars: self.chars.split_off(at),
            now: self.now.map(|now| now + at),
        }
    }
}

/// This many characters, spaces aside, aren't somewhere by chance.
const RECOGNIZABLE: usize = 3;

/// Which of `entries`, one file's in order, wrote what of `text`, the
/// newest first. `wanted` are the ranges asked about (one of no length is
/// a place): the walk stops once each is answered.
pub fn who_changed<'a>(
    entries: &[&'a JournalEntry],
    text: &str,
    wanted: &[(usize, usize)],
) -> Vec<WroteAt<'a>> {
    let mut pieces = vec![Piece {
        chars: text.chars().collect(),
        now: Some(0),
    }];
    let end = pieces[0].chars.len();
    let mut missing: Vec<(usize, usize)> = wanted.to_vec();
    let mut found = Vec::new();
    // One that isn't there was just passed over, and wasn't on disk.
    let mut in_doubt = false;
    for &entry in entries.iter().rev() {
        if missing.is_empty() {
            break;
        }
        let inserted: Vec<char> = entry.inserted.chars().collect();
        let there = cut_at(&mut pieces, entry.from)
            .is_some_and(|first| is_there(&pieces[first..], &inserted));
        let on_disk = entry.was_read_from_disk() || entry.changed_the_disk();
        if !there {
            in_doubt |= !on_disk;
            continue;
        }
        if in_doubt && !on_disk && entry.inserted.trim().chars().count() < RECOGNIZABLE {
            continue;
        }
        in_doubt = false;
        for step in steps(entry).into_iter().rev() {
            let first = cut_at(&mut pieces, step.from).expect("it is there");
            let last = cut_at(&mut pieces, step.from + step.inserted).expect("it is there");
            let left_nothing = step.removed.is_empty();
            let gone = Piece {
                chars: step.removed,
                now: None,
            };
            let took: Vec<Piece> = pieces.splice(first..last, [gone]).collect();
            let mut mark = |from: usize, to: usize| {
                found.push(WroteAt { from, to, entry });
                answer(&mut missing, from, to);
            };
            for piece in &took {
                if let Some(now) = piece.now {
                    mark(now, now + piece.chars.len());
                }
            }
            if !left_nothing {
                let place = pieces[first + 1..]
                    .iter()
                    .find_map(|piece| piece.now)
                    .unwrap_or(end);
                mark(place, place);
            }
        }
    }
    found
}

/// One place an entry changed.
pub(crate) struct Step {
    /// In the text the entry left.
    pub from: usize,
    pub removed: Vec<char>,
    /// How many characters it put there.
    pub inserted: usize,
}

/// The places `entry` changed. One that replaced several lines, as a
/// reload of the whole file does, may have left most of them as they
/// were: those keep who wrote them before.
pub(crate) fn steps(entry: &JournalEntry) -> Vec<Step> {
    const LONGEST: Duration = Duration::from_millis(20);
    let whole = |removed: &str, inserted: &str, from: usize| Step {
        from,
        removed: removed.chars().collect(),
        inserted: inserted.chars().count(),
    };
    if !entry.removed.contains('\n') || !entry.inserted.contains('\n') {
        return vec![whole(&entry.removed, &entry.inserted, entry.from)];
    }
    let mut lines = entry.inserted.split_inclusive('\n');
    let (mut line, mut at) = (1, entry.from);
    text_hunks_within(&entry.removed, &entry.inserted, LONGEST)
        .into_iter()
        .map(|hunk| {
            while line < hunk.new_start_line {
                at += lines.next().map_or(0, |text| text.chars().count());
                line += 1;
            }
            whole(&hunk.old_text, &hunk.new_text, at)
        })
        .collect()
}

/// Makes a piece start at character `at`, and says which. `None` past the
/// end of the text.
fn cut_at(pieces: &mut Vec<Piece>, at: usize) -> Option<usize> {
    let mut start = 0;
    for index in 0..pieces.len() {
        if start == at {
            return Some(index);
        }
        let len = pieces[index].chars.len();
        if at < start + len {
            let rest = pieces[index].split_off(at - start);
            pieces.insert(index + 1, rest);
            return Some(index + 1);
        }
        start += len;
    }
    (start == at).then_some(pieces.len())
}

fn is_there(pieces: &[Piece], text: &[char]) -> bool {
    let mut rest = text;
    for piece in pieces {
        if rest.is_empty() {
            break;
        }
        let len = piece.chars.len().min(rest.len());
        if piece.chars[..len] != rest[..len] {
            return false;
        }
        rest = &rest[len..];
    }
    rest.is_empty()
}

/// Takes `from..to` out of what is still asked about.
fn answer(missing: &mut Vec<(usize, usize)>, from: usize, to: usize) {
    let mut left = Vec::with_capacity(missing.len());
    for &(start, end) in missing.iter() {
        if start == end {
            if !(from..=to).contains(&start) {
                left.push((start, end));
            }
            continue;
        }
        if start < from.min(end) {
            left.push((start, from.min(end)));
        }
        if end > to.max(start) {
            left.push((to.max(start), end));
        }
    }
    *missing = left;
}

/// Reads the journal as it grows: each time, only what was added.
#[derive(Default)]
pub struct JournalReader {
    /// How far it read.
    mark: Option<JournalMark>,
    entries: Vec<JournalEntry>,
}

impl JournalReader {
    /// Reads what is new; whether anything is.
    pub fn read(&mut self, history_dir: &Path) -> io::Result<bool> {
        let now = JournalMark::now(history_dir);
        if now == self.mark {
            return Ok(false);
        }
        // Pruning puts another file there, shorter or not the same.
        let from = match (&self.mark, &now) {
            (Some(read), Some(now)) => read.length_if_grown(now),
            _ => None,
        };
        if from.is_none() {
            self.entries.clear();
            self.mark = None;
        }
        if now.is_none() {
            return Ok(true);
        }
        let from = from.unwrap_or(0);
        let mut file = File::open(journal_path(history_dir))?;
        file.seek(SeekFrom::Start(from))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        // A line still being written waits for the next time.
        let whole = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |n| n + 1);
        let added = String::from_utf8_lossy(&bytes[..whole]);
        self.entries
            .extend(parse_lines(&added)?.into_iter().map(|(_, entry)| entry));
        self.mark = now.map(|now| now.with_length(from + whole as u64));
        Ok(true)
    }

    /// Every entry read so far, in the order they were written.
    pub fn all(&self) -> impl Iterator<Item = &JournalEntry> {
        self.entries.iter()
    }

    /// `file`'s entries read so far, in the order they were written.
    pub fn of<'a>(&'a self, file: &'a str) -> impl Iterator<Item = &'a JournalEntry> {
        self.entries.iter().filter(move |entry| entry.file == file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::author::Author;
    use crate::evidence::Evidence;
    use crate::journal::Journal;

    fn ai() -> Author {
        Author::Ai {
            agent: "claude-code".into(),
            session: "a1b2".into(),
        }
    }

    fn entry(author: Author, from: usize, removed: &str, inserted: &str) -> JournalEntry {
        JournalEntry {
            ts_start: 1,
            ts_end: 1,
            evidence: Evidence::for_author(&author),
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

    fn who(entries: &[JournalEntry], text: &str) -> Vec<(usize, usize, Author)> {
        let all = [(0, text.chars().count())];
        let entries: Vec<_> = entries.iter().collect();
        let mut found: Vec<_> = who_changed(&entries, text, &all)
            .into_iter()
            .map(|at| (at.from, at.to, at.entry.author.clone()))
            .collect();
        found.sort_by_key(|at| (at.0, at.1));
        found
    }

    #[test]
    fn a_later_edit_splits_an_earlier_one() {
        let entries = [
            entry(ai(), 0, "", "abcdef"),
            entry(Author::User, 2, "cd", "XYZ"),
        ];
        assert_eq!(
            who(&entries, "abXYZefg"),
            [
                (0, 2, ai()),
                (2, 5, Author::User),
                (5, 5, Author::User),
                (5, 7, ai()),
            ]
        );
    }

    #[test]
    fn a_deletion_is_a_place() {
        let entries = [entry(ai(), 2, "gone\n", "")];
        assert_eq!(who(&entries, "a\nb\n"), [(2, 2, ai())]);
        // And at the end.
        let entries = [entry(ai(), 4, "gone\n", "")];
        assert_eq!(who(&entries, "a\nb\n"), [(4, 4, ai())]);
    }

    /// A reload journals the whole file.
    #[test]
    fn the_lines_a_reload_left_alone_keep_their_author() {
        let entries = [
            entry(Author::User, 0, "", "one\ntwo\nthree\n"),
            entry(
                Author::External,
                0,
                "one\ntwo\nthree\n",
                "one\nTWO\nthree\nfour\n",
            ),
        ];
        assert_eq!(
            who(&entries, "one\nTWO\nthree\nfour\n"),
            [
                (0, 4, Author::User),
                (4, 8, Author::External),
                (8, 8, Author::External),
                (8, 14, Author::User),
                (14, 19, Author::External),
            ]
        );
    }

    /// ae closed without saving: the journal has edits the file never got.
    #[test]
    fn an_edit_never_saved_doesnt_hide_who_wrote_the_rest() {
        let agent = Author::Ai {
            agent: "claude-code".into(),
            session: "s".into(),
        };
        let entries = [
            entry(agent.clone(), 4, "", "theirs\n"),
            entry(Author::User, 0, "one\n", ""),
            entry(Author::User, 0, "", "t"),
            entry(Author::User, 0, "", "never saved"),
        ];
        assert_eq!(who(&entries, "one\ntheirs\n"), [(4, 11, agent)]);
    }

    #[test]
    fn a_change_nobody_recorded_is_nobodys() {
        let entries = [
            entry(Author::User, 0, "", "old "),
            entry(Author::User, 4, "", "new"),
        ];
        assert_eq!(who(&entries, "old NEW"), [(0, 4, Author::User)]);
    }

    /// With your changes unsaved, an agent's edit is on the disk alone.
    #[test]
    fn an_agents_edit_the_buffer_never_had_is_passed_over() {
        let entries = [
            entry(Author::User, 0, "", "yours"),
            entry(ai(), 40, "", "the agent's"),
            entry(ai(), 0, "", "the agent's"),
        ];
        assert_eq!(who(&entries, "yours"), [(0, 5, Author::User)]);
    }

    #[test]
    fn the_walk_stops_when_everything_asked_is_answered() {
        let entries = [entry(Author::User, 0, "", "ab"), entry(ai(), 2, "", "cd")];
        let entries: Vec<_> = entries.iter().collect();
        let found = who_changed(&entries, "abcd", &[(2, 4)]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].entry.author, ai());
    }

    #[test]
    fn the_reader_reads_what_was_added_and_starts_again_after_pruning() {
        let dir = tempfile::tempdir().unwrap();
        let mut reader = JournalReader::default();
        let mut journal = Journal::open(dir.path()).unwrap();
        let mut write = |inserted: &str| {
            journal
                .record(100, ai(), "edit", "f", 0, 0, "", inserted)
                .unwrap();
            journal.flush(100).unwrap();
        };
        let texts = |reader: &JournalReader| {
            let of_file: Vec<String> = reader.of("f").map(|e| e.inserted.clone()).collect();
            of_file
        };
        write("one");
        assert!(reader.read(dir.path()).unwrap());
        assert!(!reader.read(dir.path()).unwrap());
        write("two");
        assert!(reader.read(dir.path()).unwrap());
        assert_eq!(texts(&reader), ["one", "two"]);

        let path = journal_path(dir.path());
        let content = std::fs::read_to_string(&path).unwrap();
        let last = content.lines().next_back().unwrap();
        let other = dir.path().join("other");
        std::fs::write(&other, format!("{last}\n")).unwrap();
        std::fs::rename(other, path).unwrap();
        assert!(reader.read(dir.path()).unwrap());
        assert_eq!(texts(&reader), ["two"]);
    }
}

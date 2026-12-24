//! Whose each part of a change on disk is, when more than one author
//! changed the file since ae last read it
//! (docs/decisions/0009-integracao-por-observacao.md, amendment
//! 2026-12-23, one undo step per author). The journal has the agents'
//! edits by then: walked back from what is on disk now, it gives the text
//! between one author's and the next's.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use crate::author::Author;
use crate::checkpoint::{hash_content, read_object};
use crate::journal::{JournalEntry, journal_path, parse_lines};
use crate::last_save::get_last_save;

/// How far the journal went at some moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournalMark {
    /// Pruning puts another file in the journal's place.
    file: u64,
    length: u64,
}

impl JournalMark {
    /// The journal's end now. `None` if there is no journal.
    pub fn now(history_dir: &Path) -> Option<Self> {
        let metadata = fs::metadata(journal_path(history_dir)).ok()?;
        Some(JournalMark {
            file: file_id(&metadata),
            length: metadata.len(),
        })
    }

    /// How far this one went, if `now` is the same journal and no shorter.
    pub(crate) fn length_if_grown(&self, now: &Self) -> Option<u64> {
        (self.file == now.file && self.length <= now.length).then_some(self.length)
    }

    pub(crate) fn with_length(self, length: u64) -> Self {
        JournalMark { length, ..self }
    }
}

#[cfg(unix)]
fn file_id(metadata: &fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::ino(metadata)
}

#[cfg(not(unix))]
fn file_id(_: &fs::Metadata) -> u64 {
    0
}

/// What one author did, and the text it left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskStep {
    pub author: Author,
    pub text: String,
}

/// A change on disk, by author.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskChange {
    /// In order, never two in a row by the same author. The last one
    /// leaves what is on disk now.
    pub steps: Vec<DiskStep>,
    /// The text the journal goes up to. What is on disk now, if somebody
    /// recorded all of it.
    pub journaled: String,
}

/// How `file` went from `old` to `new`. `since` is how far the journal
/// went when the file had `old`, if known.
///
/// `last_save` (unlike the journal, which pruning may have rotated away
/// by now — [`JournalMark::now`]) always says whose the content at its
/// hash is, so that author is credited for reaching it regardless of
/// whether the journal still has the entry to prove it. The walk back
/// through whatever entries remain only ever adds detail on top of
/// that floor: breaking "last_save's text" into finer steps when it
/// can, never taking the credit away when it can't. What the journal
/// doesn't tell beyond that is nobody's ae knows: a change after the
/// last recorded save, or one from before the first entry — those
/// gaps go to `Author::External`.
pub fn split_disk_change(
    history_dir: &Path,
    file: &str,
    since: Option<&JournalMark>,
    old: &str,
    new: &str,
) -> io::Result<DiskChange> {
    let whole = DiskChange {
        steps: vec![DiskStep {
            author: Author::External,
            text: new.to_string(),
        }],
        journaled: old.to_string(),
    };
    let Some(last) = get_last_save(history_dir, file)? else {
        return Ok(whole);
    };
    let mut steps = Vec::new();
    // `anchor` is `new` itself when nothing happened after the last
    // save, or `saved` (what the hash recorded) plus an unrecorded tail
    // step when something did. Either way, `last.author` is the floor
    // for reaching it — the walk below only ever adds detail on top,
    // breaking `anchor` into finer steps when the journal still can.
    let anchor = if last.hash == hash_content(new.as_bytes()) {
        new.to_string()
    } else {
        // Somebody wrote after the last save, and nobody recorded it.
        let saved = read_object(history_dir, &last.hash).ok();
        let Some(saved) = saved.and_then(|bytes| String::from_utf8(bytes).ok()) else {
            return Ok(whole);
        };
        steps.push(DiskStep {
            author: Author::External,
            text: new.to_string(),
        });
        saved
    };
    steps.push(DiskStep {
        author: last.author,
        text: anchor.clone(),
    });
    let mut text = anchor;
    let journaled = text.clone();

    let entries = entries_since(history_dir, since)?;
    let on_disk = entries
        .iter()
        .filter(|entry| entry.file == file && entry.changed_the_disk());
    let mut walked = false;
    let mut found = text == old;
    for entry in on_disk.rev() {
        if found {
            break;
        }
        let Some(before) = take_back(&text, entry) else {
            break;
        };
        steps.push(DiskStep {
            author: entry.author.clone(),
            text: std::mem::replace(&mut text, before),
        });
        walked = true;
        found = text == old;
    }
    // The walk didn't reach `old` — further back than the journal goes
    // (pruned away, or never recorded), or than `since` let it look.
    // What's left of `text` at that point is nobody ae knows; the floor
    // above, and anything the walk added past it, stay theirs. Only
    // worth a step of its own if the walk actually moved `text` away
    // from the floor — with nothing walked at all, it's still sitting
    // on `anchor`, and a bare "External also reached exactly that" atop
    // the floor would be a step with nothing in it.
    if !found && walked {
        steps.push(DiskStep {
            author: Author::External,
            text,
        });
    }

    steps.reverse();
    let mut merged: Vec<DiskStep> = Vec::new();
    for step in steps {
        match merged.last_mut() {
            Some(last) if last.author == step.author => last.text = step.text,
            _ => merged.push(step),
        }
    }
    Ok(DiskChange {
        steps: merged,
        journaled,
    })
}

/// The entries after `since` — all of them, if `since` is `None` or no
/// longer where it says (the journal was pruned or rotated since).
fn entries_since(history_dir: &Path, since: Option<&JournalMark>) -> io::Result<Vec<JournalEntry>> {
    let mut journal = match fs::File::open(journal_path(history_dir)) {
        Ok(journal) => journal,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let metadata = journal.metadata()?;
    let since =
        since.filter(|mark| mark.file == file_id(&metadata) && mark.length <= metadata.len());
    if let Some(mark) = since {
        journal.seek(SeekFrom::Start(mark.length))?;
    }
    let mut text = String::new();
    journal.read_to_string(&mut text)?;
    let entries = parse_lines(&text)?.into_iter().map(|(_, entry)| entry);
    Ok(entries.collect())
}

/// `text` as it was before `entry`. `None` if it isn't what the entry left.
fn take_back(text: &str, entry: &JournalEntry) -> Option<String> {
    let start = text
        .char_indices()
        .map(|(at, _)| at)
        .chain([text.len()])
        .nth(entry.from)?;
    let rest = text[start..].strip_prefix(entry.inserted.as_str())?;
    Some(format!("{}{}{rest}", &text[..start], entry.removed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Journal, record_last_save};

    fn agent(session: &str) -> Author {
        Author::Ai {
            agent: "claude-code".to_string(),
            session: session.to_string(),
        }
    }

    /// `author` left `after`, and the history knows.
    fn recorded(dir: &Path, author: Author, before: &str, after: &str) {
        let mut journal = Journal::open(dir).unwrap();
        let to = before.chars().count();
        journal
            .record(
                1,
                author.clone(),
                "hook-edit",
                "a.txt",
                0,
                to,
                before,
                after,
            )
            .unwrap();
        journal.flush(1).unwrap();
        record_last_save(dir, "a.txt", after.as_bytes(), author).unwrap();
    }

    fn split(dir: &Path, since: Option<JournalMark>, old: &str, new: &str) -> DiskChange {
        split_disk_change(dir, "a.txt", since.as_ref(), old, new).unwrap()
    }

    fn steps(change: &DiskChange) -> Vec<(Author, &str)> {
        change
            .steps
            .iter()
            .map(|step| (step.author.clone(), step.text.as_str()))
            .collect()
    }

    #[test]
    fn each_author_has_a_step_and_one_in_a_row_has_a_single_one() {
        let dir = tempfile::tempdir().unwrap();
        recorded(dir.path(), agent("one"), "", "é1");
        recorded(dir.path(), agent("one"), "é1", "é1 2");
        recorded(dir.path(), agent("two"), "é1 2", "é1 2 3");
        let change = split(dir.path(), None, "", "é1 2 3");
        assert_eq!(
            steps(&change),
            [(agent("one"), "é1 2"), (agent("two"), "é1 2 3")]
        );
        assert_eq!(change.journaled, "é1 2 3");
        // Only since the text ae had.
        let change = split(dir.path(), None, "é1", "é1 2 3");
        assert_eq!(steps(&change).len(), 2);
        let change = split(dir.path(), None, "é1 2", "é1 2 3");
        assert_eq!(steps(&change), [(agent("two"), "é1 2 3")]);
    }

    #[test]
    fn what_nobody_recorded_is_nobodys() {
        let dir = tempfile::tempdir().unwrap();
        let start = {
            Journal::open(dir.path()).unwrap();
            JournalMark::now(dir.path())
        };
        // Somebody wrote before the agent, and again after.
        recorded(dir.path(), agent("one"), "outside", "outside, agent");
        let change = split(dir.path(), start, "old", "outside, agent, outside");
        assert_eq!(
            steps(&change),
            [
                (Author::External, "outside"),
                (agent("one"), "outside, agent"),
                (Author::External, "outside, agent, outside"),
            ]
        );
        assert_eq!(change.journaled, "outside, agent", "the rest is to record");
    }

    /// The walk can't reach `old` — it predates every entry in the
    /// journal — but what it does find on the way stays theirs; only the
    /// gap it can't explain, between `old` and the earliest text proven,
    /// goes to `Author::External`. A short run of the same bug: #112's
    /// regression (one undo step for two authors) came from treating
    /// this exact case as "tells nothing", discarding a walked step
    /// along with the unprovable gap.
    #[test]
    fn an_entry_that_doesnt_reach_old_still_counts_for_what_it_proves() {
        let dir = tempfile::tempdir().unwrap();
        recorded(dir.path(), agent("one"), "older", "agent");
        let change = split(dir.path(), None, "old", "new");
        assert_eq!(
            steps(&change),
            [
                (Author::External, "older"),
                (agent("one"), "agent"),
                (Author::External, "new"),
            ]
        );
        assert_eq!(change.journaled, "agent");
    }

    /// `since` points past every entry for this file, and the walk
    /// finds nothing new: `last_save`'s author is still the floor, not
    /// "tells nothing" — the two already agree where `old` sits, so
    /// there's nothing left unexplained either.
    #[test]
    fn nothing_more_to_walk_still_has_the_last_save() {
        let dir = tempfile::tempdir().unwrap();
        recorded(dir.path(), agent("one"), "older", "agent");
        let change = split(dir.path(), JournalMark::now(dir.path()), "agent", "new");
        assert_eq!(
            steps(&change),
            [(agent("one"), "agent"), (Author::External, "new")]
        );
        assert_eq!(change.journaled, "agent");
    }

    /// The journal was pruned (rotated away, `JournalMark::now`'s own
    /// doc comment) between an edit and ae's next check — no entries
    /// left to walk, only `last_save`. Regression for seed 36
    /// (`journal-authors-known-36.txt`): a prune right after an edit
    /// used to turn its author into `Author::External`, because the
    /// walk finding nothing was treated as `last_save` knowing nothing
    /// either, instead of being its own, independent floor. `old` here
    /// is further back than even `last_save` can place — a buffer ae
    /// never read since before this edit — so there's no claim about
    /// that gap either way, just the two steps that are known for sure.
    #[test]
    fn a_pruned_journal_still_has_the_last_save_to_go_on() {
        let dir = tempfile::tempdir().unwrap();
        recorded(dir.path(), agent("one"), "", "agent one wrote <4>");
        fs::remove_file(journal_path(dir.path())).unwrap();
        let change = split(
            dir.path(),
            None,
            "foo bar\nlast line",
            "\nagent one wrote <4>",
        );
        assert_eq!(
            steps(&change),
            [
                (agent("one"), "agent one wrote <4>"),
                (Author::External, "\nagent one wrote <4>"),
            ]
        );
        assert_eq!(change.journaled, "agent one wrote <4>");
    }
}

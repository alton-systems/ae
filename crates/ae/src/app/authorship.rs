//! Keeps the margin's marks up to date (docs/fossa.md, "The margin"):
//! for each file on screen, from the journal, the last commit and the
//! review's checkpoint. Each source is read again only when it changed,
//! and the marks are worked out again only when a source or the text did.

use std::path::PathBuf;
use std::time::SystemTime;

use ae_history::JournalReader;

use super::*;
use crate::last_commit::{Committed, LastCommits};
use crate::margin::{self, Marks};
use crate::window::WindowId;

/// What every file's marks come from.
#[derive(Default)]
pub(super) struct Authorship {
    journal: JournalReader,
    /// Moves on when the journal does, on the disk or in memory.
    journal_version: u64,
    unwritten_count: usize,
    pub commits: LastCommits,
    review: ReviewBase,
    waiting: Waiting,
    /// The terminal shows no colours.
    pub no_colour: bool,
}

/// What `@ h` would review from.
#[derive(Default)]
struct ReviewBase {
    /// The checkpoints' and the review marks' files when they were read.
    stamp: Option<[Option<Stamp>; 2]>,
    /// Moves on when they do.
    version: u64,
    checkpoint: Option<CheckpointManifest>,
    marks: Vec<ae_history::ReviewMark>,
}

/// A buffer's marks.
#[derive(Default)]
pub(super) struct Margin {
    /// The buffer's path, and its key in the history.
    file: Option<(PathBuf, String)>,
    /// The revision of the text, and the versions of the journal, the
    /// review and the commit.
    made_from: Option<(u64, u64, u64, Option<u64>)>,
    marks: Marks,
    /// How many of its hunks wait for your review, and what that was
    /// counted from: as `made_from`, without the commit.
    to_review: Option<((u64, u64, u64), ToReview)>,
}

/// How many hunks wait for your review.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToReview {
    pub count: usize,
    /// Of their authors, the one that most needs it.
    pub who: Option<margin::Who>,
}

impl ToReview {
    fn of(hunks: &[ReviewHunk]) -> Self {
        ToReview {
            count: hunks.len(),
            who: hunks
                .iter()
                .map(|h| margin::Who::first_of(&h.authors))
                .min(),
        }
    }

    fn and(self, other: Self) -> Self {
        ToReview {
            count: self.count + other.count,
            who: self.who.into_iter().chain(other.who).min(),
        }
    }
}

/// What waits for review in the whole project: each file since the
/// review's checkpoint, open or not.
#[derive(Default)]
struct Waiting {
    total: ToReview,
    /// The files that aren't open, together.
    closed: ToReview,
    /// Each of those, and what it was counted from: the file on the disk,
    /// how many entries the journal has of it, and the review's version.
    files: HashMap<String, (FileSeen, ToReview)>,
    /// The files that are both open and part of the review.
    open: HashSet<String>,
    /// What says to look at every file again: the journal, the review,
    /// the periodic checks, a file the history follows from now on, and
    /// which files are open.
    looked: Option<Looked>,
    checks: u64,
    originals: Vec<ae_history::OriginalEntry>,
    originals_from: Option<(Option<Stamp>, u64)>,
}

/// When a file changed, and its size.
type Stamp = (SystemTime, u64);
type FileSeen = (Option<Stamp>, usize, u64);
type Looked = (u64, u64, u64, Option<Stamp>, Vec<String>);

fn stamp(path: impl AsRef<Path>) -> Option<Stamp> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

/// What a list says about a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AboutFile {
    /// Who changed it since the last commit, and of several, the one that
    /// most needs a review. Only of an open file.
    pub changed_by: Option<margin::Who>,
    pub to_review: ToReview,
}

/// What ae knows of each file the file selector may list.
pub struct ListedFiles {
    /// What a relative path starts from, as the history's keys have it.
    root: PathBuf,
    files: HashMap<String, AboutFile>,
}

impl ListedFiles {
    /// What is known of `path`, as the selector shows it.
    pub fn about(&self, path: &Path) -> AboutFile {
        let key = self.root.join(path).display().to_string();
        self.files.get(&key).copied().unwrap_or_default()
    }
}

/// Who changed the cursor's line, as the window says at its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineLabel {
    pub who: margin::Who,
    pub name: String,
    /// The session and how long ago, what is known of them.
    pub about: Vec<String>,
    pub to_review: bool,
}

/// Whether a hunk is one to review: not accepted, and not only yours.
/// What you undid and is back counts again.
fn awaits_review(hunk: &ReviewHunk) -> bool {
    hunk.decision != Some(ae_history::ReviewDecision::Accepted)
        && (hunk.authors.is_empty() || hunk.authors.iter().any(|author| *author != Author::User))
}

impl App {
    /// Lets the margin compare with the last commit, which runs `git`,
    /// and says whether the terminal has no colours.
    pub fn watch_commits(&mut self, no_colour: bool) {
        self.authorship.commits.turn_on();
        self.authorship.no_colour = no_colour;
    }

    /// Looks for a new last commit, and for changes on the disk to what
    /// waits for review.
    pub fn check_commits(&mut self) {
        self.authorship.commits.check();
        self.authorship.waiting.checks += 1;
    }

    /// The branch of the active window's file, when it isn't the default
    /// one. A window with no file shows the project's.
    pub fn branch(&self) -> Option<&str> {
        self.authorship.commits.branch()
    }

    fn follow_branch(&mut self) {
        let index = self.buffer_index_for(self.active_window);
        let has_file = self.buffers[index].document.path().is_some();
        let file = has_file.then(|| PathBuf::from(self.key_of(index)));
        let of_project = || Some(self.project_root()?.join("project"));
        if let Some(file) = file.or_else(of_project) {
            self.authorship.commits.follow_branch(&file);
        }
    }

    /// The hunks waiting for review in the whole project.
    pub fn to_review(&self) -> ToReview {
        self.authorship.waiting.total
    }

    /// Those of the file in a window.
    pub fn to_review_in(&self, window: WindowId) -> ToReview {
        let margin = &self.buffers[self.buffer_index_for(window)].margin;
        margin.to_review.map_or(ToReview::default(), |(_, is)| is)
    }

    /// What the margin and the review's count already know, by file.
    pub fn listed_files(&self) -> ListedFiles {
        let closed = &self.authorship.waiting.files;
        let mut files: HashMap<String, AboutFile> = closed
            .iter()
            .map(|(file, (_, to_review))| {
                let about = AboutFile {
                    changed_by: None,
                    to_review: *to_review,
                };
                (file.clone(), about)
            })
            .collect();
        for margin in self.buffers.iter().map(|buffer| &buffer.margin) {
            let Some((_, key)) = &margin.file else {
                continue;
            };
            let changes = margin.marks.values().filter_map(|marks| marks.change);
            let who = changes.map(|change| match change {
                margin::Change::Changed(who) | margin::Change::DeletedBefore(who) => who,
            });
            let about = AboutFile {
                changed_by: who.min(),
                to_review: margin
                    .to_review
                    .map_or_else(ToReview::default, |(_, is)| is),
            };
            files.insert(key.clone(), about);
        }
        let root = self.selector_root();
        ListedFiles {
            root: root.canonicalize().unwrap_or(root),
            files,
        }
    }

    /// What each open file has to review as drawn, and counted again with
    /// nothing remembered: name, one, the other.
    #[cfg(test)]
    pub(super) fn counts_again(&mut self) -> Vec<(String, ToReview, ToReview)> {
        let counts =
            |app: &App| -> Vec<_> { app.buffers.iter().map(|b| b.margin.to_review).collect() };
        let drawn = counts(self);
        let waiting = std::mem::take(&mut self.authorship.waiting);
        for buffer in &mut self.buffers {
            buffer.margin.to_review = None;
        }
        let history_dir = self.history_dir();
        // What was written since is no longer in memory.
        if let Some(history_dir) = &history_dir
            && self.authorship.journal.read(history_dir).unwrap_or(false)
        {
            self.authorship.journal_version += 1;
        }
        self.sync_to_review(history_dir.as_deref());
        let again = counts(self);
        self.authorship.waiting = waiting;
        let count = |one: &Option<((u64, u64, u64), ToReview)>| {
            one.map_or(ToReview::default(), |(_, count)| count)
        };
        let mut both = Vec::new();
        for ((buffer, drawn), again) in self.buffers.iter_mut().zip(&drawn).zip(&again) {
            buffer.margin.to_review = *drawn;
            let name = buffer
                .document
                .path()
                .map(|path| path.display().to_string());
            both.push((name.unwrap_or_default(), count(drawn), count(again)));
        }
        both
    }

    /// As if the last commit had `text` in `file`, or didn't have it.
    #[cfg(test)]
    pub(super) fn set_last_commit(&mut self, file: &Path, text: Option<&str>) {
        let key = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
        let committed = text.map_or(Committed::New, |text| Committed::Text(text.into()));
        self.authorship
            .commits
            .set(&key.display().to_string(), committed);
    }

    /// Whether a window's text isn't the last commit's, line ends aside;
    /// `None` with nothing to compare with.
    #[cfg(test)]
    pub(super) fn differs_from_last_commit(&self, window: WindowId) -> Option<bool> {
        let document = &self.buffers[self.buffer_index_for(window)].document;
        let had = match self.authorship.commits.known(&history_key(document))? {
            Committed::Nothing => return None,
            Committed::New => "",
            Committed::Text(had) => had,
        };
        let plain = |text: &str| text.replace("\r\n", "\n");
        Some(plain(&document.full_text()) != plain(had))
    }

    /// Whether `git` still has to say what a file had.
    pub fn is_waiting_for_git(&self) -> bool {
        self.authorship.commits.is_waiting()
    }

    /// Whether the window shows a file: only those have an author to
    /// mark. What ae writes itself, and a buffer with no name, have only
    /// line numbers.
    pub fn window_has_marks(&self, window: WindowId) -> bool {
        let buffer = &self.buffers[self.buffer_index_for(window)];
        buffer.document.path().is_some() && buffer.special.is_none()
    }

    pub fn marks_for_window(&self, window: WindowId) -> &Marks {
        &self.buffers[self.buffer_index_for(window)].margin.marks
    }

    /// The label of the active window's line `line` (docs/fossa.md, "The
    /// line's label"): only when it isn't as in the last commit, and the
    /// change isn't yours.
    pub fn line_label(&self, line: usize) -> Option<LineLabel> {
        if !self.window_has_marks(self.active_window) {
            return None;
        }
        let marks = self.marks_for_window(self.active_window).get(&line)?;
        let Some(margin::Change::Changed(who)) = marks.change else {
            return None;
        };
        if who == margin::Who::You {
            return None;
        }
        let mut about = Vec::new();
        let name = match &marks.wrote {
            Some((author, when)) => {
                if let Author::Ai { session, .. } = author
                    && !session.is_empty()
                {
                    let session = short_session(session);
                    about.push(tr!(self.catalog, "author-session", "session" => session));
                }
                about.push(ago(&self.catalog, *when, ae_history::now_unix()));
                short_author(&self.catalog, author)
            }
            None => tr!(self.catalog, "author-unknown"),
        };
        Some(LineLabel {
            who,
            name,
            about,
            to_review: marks.marker.is_some(),
        })
    }

    pub fn shows_no_colour(&self) -> bool {
        self.authorship.no_colour
    }

    pub fn margin_shapes(&self) -> margin::Shapes {
        margin::Shapes::of(&self.theme, self.authorship.no_colour)
    }

    /// Brings the marks of the files on screen up to date, and those of
    /// every open one while the file selector, which shows them, is open.
    pub fn sync_margins(&mut self) {
        self.authorship.commits.poll();
        let mut shown: Vec<usize> = if self.file_selector.is_some() {
            let is_file = |b: &Buffer| b.document.path().is_some() && b.special.is_none();
            let files = self.buffers.iter().enumerate();
            files
                .filter(|(_, buffer)| is_file(buffer))
                .map(|(index, _)| index)
                .collect()
        } else {
            self.arrangement
                .window_ids()
                .into_iter()
                .filter(|window| self.window_has_marks(*window))
                .map(|window| self.buffer_index_for(window))
                .collect()
        };
        shown.sort_unstable();
        shown.dedup();
        self.follow_branch();
        let history_dir = self.history_dir();
        if let Some(history_dir) = &history_dir {
            let unwritten = match self.history.lock() {
                Ok(journal) => journal.as_ref().map_or(0, |j| j.unwritten_count()),
                Err(_) => 0,
            };
            let is_new = self.authorship.journal.read(history_dir).unwrap_or(false);
            if is_new || unwritten != self.authorship.unwritten_count {
                self.authorship.journal_version += 1;
                self.authorship.unwritten_count = unwritten;
            }
            self.authorship.review.read(history_dir);
        }
        for buffer in shown {
            self.sync_margin(buffer, history_dir.as_deref());
        }
        self.sync_to_review(history_dir.as_deref());
    }

    /// The buffer's file as the history knows it. Only for one with a
    /// path.
    fn key_of(&mut self, index: usize) -> String {
        let buffer = &mut self.buffers[index];
        let path = buffer.document.path().expect("the buffer has a path");
        match &buffer.margin.file {
            Some((known, key)) if known == path => key.clone(),
            _ => {
                let key = history_key(&buffer.document);
                buffer.margin.file = Some((path.to_path_buf(), key.clone()));
                key
            }
        }
    }

    /// Counts what waits for review. A file is read again only when
    /// something about it changed: this runs before each drawing.
    fn sync_to_review(&mut self, history_dir: Option<&Path>) {
        let review = self.authorship.review.version;
        let journal = self.authorship.journal_version;
        let (Some(history_dir), Some(checkpoint)) =
            (history_dir, self.authorship.review.checkpoint.clone())
        else {
            self.authorship.waiting.total = ToReview::default();
            self.authorship.waiting.looked = None;
            for buffer in &mut self.buffers {
                buffer.margin.to_review = None;
            }
            return;
        };
        let mut open = Vec::new();
        for index in 0..self.buffers.len() {
            let buffer = &self.buffers[index];
            if buffer.document.path().is_some() && buffer.special.is_none() {
                open.push((index, self.key_of(index)));
            }
        }
        let names: Vec<String> = open.iter().map(|(_, file)| file.clone()).collect();
        let originals = stamp(ae_history::originals_dir(history_dir));
        let checks = self.authorship.waiting.checks;
        let look = Some((journal, review, checks, originals, names));
        if look != self.authorship.waiting.looked {
            self.authorship.waiting.looked = look;
            let open = open.iter().map(|(_, file)| file.as_str()).collect();
            self.look_at_closed_files(history_dir, &checkpoint, &open);
        }

        let mut total = self.authorship.waiting.closed;
        let mut counted = HashSet::new();
        for (index, file) in open {
            if !self.authorship.waiting.open.contains(&file) {
                self.buffers[index].margin.to_review = None;
                continue;
            }
            let from = (self.buffers[index].document.revision(), journal, review);
            let count = match self.buffers[index].margin.to_review {
                Some((known, count)) if known == from => count,
                _ => {
                    let text = self.buffers[index].document.full_text();
                    let originals = &self.authorship.waiting.originals;
                    let unwritten = self.unwritten(&file);
                    let written = self.authorship.journal.of(&file);
                    let entries: Vec<&JournalEntry> = written.chain(&unwritten).collect();
                    let hunks = self.hunks_to_review(
                        history_dir,
                        &checkpoint,
                        originals,
                        &file,
                        &text,
                        &entries,
                    );
                    ToReview::of(&hunks)
                }
            };
            self.buffers[index].margin.to_review = Some((from, count));
            // One file open twice, by two paths to it, counts once.
            if counted.insert(file) {
                total = total.and(count);
            }
        }
        self.authorship.waiting.total = total;
    }

    /// Counts again each file of the review that isn't open and changed.
    fn look_at_closed_files(
        &mut self,
        history_dir: &Path,
        checkpoint: &CheckpointManifest,
        open_now: &HashSet<&str>,
    ) {
        let review = self.authorship.review.version;
        let from = (
            stamp(ae_history::originals_dir(history_dir)),
            self.authorship.journal_version,
        );
        if self.authorship.waiting.originals_from != Some(from) {
            let originals = ae_history::list_tracked(history_dir).unwrap_or_default();
            self.authorship.waiting.originals = originals;
            self.authorship.waiting.originals_from = Some(from);
        }
        let mut entries: HashMap<&str, usize> = HashMap::new();
        for entry in self.authorship.journal.all() {
            *entries.entry(&entry.file).or_default() += 1;
        }
        let waiting = &self.authorship.waiting;
        let tracked: HashSet<&str> = checkpoint
            .files
            .iter()
            .map(|file| file.path.as_str())
            .chain(waiting.originals.iter().map(|file| file.path.as_str()))
            .filter(|file| {
                self.project_root()
                    .is_some_and(|root| ae_history::is_valid_project_key(root, file))
            })
            .collect();
        let mut open = HashSet::new();
        let mut files = HashMap::new();
        let mut closed = ToReview::default();
        for file in tracked {
            if open_now.contains(file) {
                open.insert(file.to_string());
                continue;
            }
            let from = (
                stamp(file),
                entries.get(file).copied().unwrap_or_default(),
                review,
            );
            let count = match waiting.files.get(file) {
                Some((known, count)) if *known == from => *count,
                _ => self.count_closed_file(history_dir, checkpoint, file),
            };
            closed = closed.and(count);
            files.insert(file.to_string(), (from, count));
        }
        let waiting = &mut self.authorship.waiting;
        waiting.open = open;
        waiting.files = files;
        waiting.closed = closed;
    }

    fn count_closed_file(
        &self,
        history_dir: &Path,
        checkpoint: &CheckpointManifest,
        file: &str,
    ) -> ToReview {
        let originals = &self.authorship.waiting.originals;
        let Some(now) = self.current_content_for(file) else {
            let before = text_before_review(history_dir, checkpoint, originals, file);
            if before.is_empty() {
                return ToReview::default();
            }
            let marks = &self.authorship.review.marks;
            let gone = removed_file_hunk(history_dir, checkpoint, file, before, marks);
            let waits = Some(gone).filter(awaits_review);
            return ToReview::of(waits.as_slice());
        };
        let text = String::from_utf8_lossy(&now);
        let entries: Vec<&JournalEntry> = self.authorship.journal.of(file).collect();
        let hunks = self.hunks_to_review(history_dir, checkpoint, originals, file, &text, &entries);
        ToReview::of(&hunks)
    }

    /// What the journal has of a file and isn't on the disk yet: after
    /// what `authorship.journal` has of it.
    fn unwritten(&self, file: &str) -> Vec<JournalEntry> {
        let unwritten = match self.history.lock() {
            Ok(journal) => journal.as_ref().map(|journal| journal.unwritten(file)),
            Err(_) => None,
        };
        unwritten.unwrap_or_default()
    }

    /// The hunks of a file of the review, which now has `text`, that wait
    /// for you.
    fn hunks_to_review(
        &self,
        history_dir: &Path,
        checkpoint: &CheckpointManifest,
        originals: &[ae_history::OriginalEntry],
        file: &str,
        text: &str,
        entries: &[&JournalEntry],
    ) -> Vec<ReviewHunk> {
        let before = text_before_review(history_dir, checkpoint, originals, file);
        if before == text {
            return Vec::new();
        }
        let marks = &self.authorship.review.marks;
        hunks_since(checkpoint, file, &before, text, entries, marks)
            .into_iter()
            .map(|(hunk, _)| hunk)
            .filter(awaits_review)
            .collect()
    }

    fn sync_margin(&mut self, index: usize, history_dir: Option<&Path>) {
        let file = self.key_of(index);
        let committed = self.authorship.commits.of(&file);
        let made_from = (
            self.buffers[index].document.revision(),
            self.authorship.journal_version,
            self.authorship.review.version,
            committed.as_ref().map(|(_, version)| *version),
        );
        if self.buffers[index].margin.made_from == Some(made_from) {
            return;
        }
        let text = self.buffers[index].document.full_text();
        let (marks, to_review) =
            self.marks_of(&file, &text, committed.map(|(is, _)| is), history_dir);
        let margin = &mut self.buffers[index].margin;
        margin.marks = marks;
        margin.made_from = Some(made_from);
        let (revision, journal, review, _) = made_from;
        margin.to_review = Some(((revision, journal, review), to_review));
    }

    fn marks_of(
        &self,
        file: &str,
        text: &str,
        committed: Option<Committed>,
        history_dir: Option<&Path>,
    ) -> (Marks, ToReview) {
        let unwritten = self.unwritten(file);
        let written = self.authorship.journal.of(file);
        let entries: Vec<&JournalEntry> = written.chain(&unwritten).collect();

        let mut marks = Marks::new();
        let mut to_review = ToReview::default();
        match committed {
            Some(Committed::Text(had)) => margin::since_commit(&mut marks, &had, text, &entries),
            Some(Committed::New) => margin::since_commit(&mut marks, "", text, &entries),
            Some(Committed::Nothing) | None => {}
        }
        let base = &self.authorship.review;
        if let (Some(history_dir), Some(checkpoint)) = (history_dir, &base.checkpoint) {
            let originals = ae_history::list_tracked(history_dir).unwrap_or_default();
            let tracked = checkpoint.files.iter().any(|known| known.path == file)
                || originals.iter().any(|known| known.path == file);
            let ours = self
                .project_root()
                .is_some_and(|root| ae_history::is_valid_project_key(root, file));
            if tracked && ours {
                let last_line = text.split('\n').count() - 1;
                let hunks =
                    self.hunks_to_review(history_dir, checkpoint, &originals, file, text, &entries);
                for hunk in &hunks {
                    let first = hunk.after_start_line - 1;
                    let count = hunk.after.split_inclusive('\n').count();
                    margin::to_review(&mut marks, first, count, last_line, &hunk.authors);
                }
                to_review = ToReview::of(&hunks);
            }
        }
        (marks, to_review)
    }
}

/// How long before `now` `when` was, in its biggest whole unit.
pub(super) fn ago(catalog: &ae_translations::Catalog, when: u64, now: u64) -> String {
    let minutes = now.saturating_sub(when) / 60;
    match minutes {
        0 => tr!(catalog, "ago-now"),
        1..60 => tr!(catalog, "ago-minutes", "count" => minutes),
        60..1440 => tr!(catalog, "ago-hours", "count" => minutes / 60),
        _ => tr!(catalog, "ago-days", "count" => minutes / 1440),
    }
}

impl ReviewBase {
    fn read(&mut self, history_dir: &Path) {
        let stamp = Some([
            stamp(ae_history::checkpoints_dir(history_dir)),
            stamp(ae_history::review_marks_path(history_dir)),
        ]);
        if stamp == self.stamp {
            return;
        }
        self.stamp = stamp;
        self.version += 1;
        let checkpoints = ae_history::list_checkpoints(history_dir).unwrap_or_default();
        let id = App::default_review_checkpoint(&checkpoints);
        self.checkpoint = checkpoints.into_iter().find(|c| Some(&c.id) == id.as_ref());
        self.marks = self
            .checkpoint
            .as_ref()
            .and_then(|c| ae_history::marks_for_checkpoint(history_dir, &c.id).ok())
            .unwrap_or_default();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, UNIX_EPOCH};

    use ae_history::clock::SetClock;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::style::{Color, Modifier};

    use super::*;

    const BEFORE: &str = "same\nmine\nx\ntheirs\ny\noutside\nz\ngone\nend\n";
    const AFTER: &str = "same\nMINE\nx\nTHEIRS\ny\nOUTSIDE\nz\nend\n";
    const NOW: u64 = 1_790_000_000;

    struct Desk {
        app: App,
        _clock: SetClock,
        folder: tempfile::TempDir,
        _state: tempfile::TempDir,
    }

    fn agent() -> Author {
        Author::Ai {
            agent: "claude-code".into(),
            session: "a1b2c3d4".into(),
        }
    }

    /// `f.txt` had [`BEFORE`] in the last commit and when the agent's
    /// session started. Since then you wrote MINE, the agent wrote THEIRS
    /// and took "gone" out, and nobody ae knows wrote OUTSIDE.
    fn desk() -> Desk {
        let clock = SetClock::at(UNIX_EPOCH + Duration::from_secs(NOW));
        let folder = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let path = folder.path().canonicalize().unwrap().join("f.txt");
        fs::write(&path, AFTER).unwrap();
        let project = ProjectId::discover(folder.path()).unwrap();
        let history_dir = project.ensure_history_dir(state.path()).unwrap();
        let key = path.display().to_string();
        let files = [(key.clone(), BEFORE.as_bytes().to_vec())];
        let start = NOW - 600;
        ae_history::create_checkpoint(&history_dir, "session", agent(), start, true, &files)
            .unwrap();
        let mut journal = String::new();
        for (author, from, removed, inserted) in [
            (agent(), 12, "theirs", "THEIRS"),
            (agent(), 31, "gone\n", ""),
            (Author::User, 5, "mine", "MINE"),
        ] {
            let entry = JournalEntry {
                ts_start: NOW - 240,
                ts_end: NOW - 240,
                evidence: ae_history::Evidence::for_author(&author),
                author,
                command: "edit".into(),
                file: key.clone(),
                from,
                to: from + removed.chars().count(),
                removed: removed.into(),
                inserted: inserted.into(),
                group: None,
                tool_use: None,
            };
            assert_eq!(BEFORE.find(removed), Some(from), "{removed}");
            journal.push_str(&serde_json::to_string(&entry).unwrap());
            journal.push('\n');
        }
        fs::write(ae_history::journal_path(&history_dir), journal).unwrap();

        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        app.attach_history(Arc::new(Mutex::new(Some(
            Journal::open(&history_dir).unwrap(),
        ))));
        app.attach_project(project, state.path().to_path_buf());
        app.set_last_commit(&path, Some(BEFORE));
        Desk {
            app,
            _clock: clock,
            folder,
            _state: state,
        }
    }

    impl Desk {
        fn draw(&mut self, width: u16) -> Buffer {
            let mut terminal = Terminal::new(TestBackend::new(width, 12)).unwrap();
            terminal
                .draw(|frame| crate::ui::draw(frame, &mut self.app))
                .unwrap();
            terminal.backend().buffer().clone()
        }

        /// The first `count` rows of the screen.
        fn rows(&mut self, width: u16, count: u16) -> Vec<String> {
            let buffer = self.draw(width);
            let row = |y| {
                let cells = (0..width).map(|x| buffer[(x, y)].symbol());
                cells.collect::<String>().trim_end().to_string()
            };
            (0..count).map(row).collect()
        }

        fn go_to_line(&mut self, line: usize) {
            let start = self.app.document().line_start_offset(line);
            let (document, cursor) = self.app.document_and_cursor_mut();
            document.set_cursor(cursor, start);
        }
    }

    #[test]
    fn the_margin_says_what_to_review_and_who_changed_each_line() {
        let mut desk = desk();
        assert_eq!(
            desk.rows(40, 8),
            [
                "  1   same",
                "  2 ▌ MINE",
                "  3   x",
                "● 4 ▌ THEIRS",
                "  5   y",
                "● 6 ┆ OUTSIDE",
                "  7   z",
                "● 8 ▔ end",
            ]
        );
        let buffer = desk.draw(40);
        let rgb = |(r, g, b)| Color::Rgb(r, g, b);
        use ae_config::fossa::{ACCENT, AGENT, DIM, FG, MUTED};
        for (x, y, colour) in [
            (4, 1, ACCENT),
            (0, 3, AGENT),
            (4, 3, AGENT),
            (0, 5, MUTED),
            (4, 5, DIM),
            (4, 7, AGENT),
            (2, 0, FG),
            (2, 1, DIM),
        ] {
            assert_eq!(buffer[(x, y)].fg, rgb(colour), "{x}, {y}");
        }
        assert!(buffer[(2, 0)].modifier.contains(Modifier::BOLD));
        // The cursor's line has a background, to the window's edge.
        assert_ne!(buffer[(39, 0)].bg, Color::Reset);
        assert_eq!(buffer[(39, 1)].bg, Color::Reset);
    }

    /// The files with no window or no buffer count too, and one the agent
    /// removed; a file's own count is only its own.
    #[test]
    fn what_waits_for_review_is_counted_in_the_whole_project() {
        let mut desk = desk();
        desk.draw(40);
        let three = ToReview {
            count: 3,
            who: Some(margin::Who::Agent),
        };
        assert_eq!(desk.app.to_review(), three);
        assert_eq!(desk.app.to_review_in(desk.app.active_window), three);
        // As many as the review opens on.
        assert_eq!(desk.app.pending_review_hunks().unwrap().1.len(), 3);

        // Closed, it still waits.
        desk.app.press_keys("/ ;");
        desk.app.run_command("close-buffer");
        desk.draw(80);
        assert!(desk.app.document().path().is_none());
        assert_eq!(desk.app.to_review(), three);
        assert_eq!(
            desk.app.to_review_in(desk.app.active_window),
            ToReview::default()
        );

        // And removed, as one hunk, once ae looks at the disk again.
        fs::remove_file(desk.folder.path().join("f.txt")).unwrap();
        desk.draw(80);
        assert_eq!(desk.app.to_review(), three);
        desk.app.check_commits();
        desk.draw(80);
        assert_eq!(desk.app.to_review().count, 1);
    }

    #[test]
    fn accepting_takes_a_hunk_out_of_the_count() {
        let mut desk = desk();
        desk.draw(40);
        // The first one is yours, and never counted.
        desk.app.press_keys("M-@ h RET");
        desk.draw(40);
        assert_eq!(desk.app.to_review().count, 3);
        desk.app.press_keys("h k RET");
        desk.draw(40);
        assert_eq!(desk.app.to_review().count, 2);
    }

    /// A blank line you open is a line break at the end of the line above,
    /// and a diff has it after that one: it was a hunk by nobody ae knew.
    #[test]
    fn a_blank_line_you_open_or_take_out_is_yours() {
        let folder = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let path = folder.path().canonicalize().unwrap().join("f.txt");
        let had = "one\ntwo\n\nthree\n";
        for (from, keys, text, line) in [
            (0, "- RET ESC", "one\n\ntwo\n\nthree\n", 1),
            (0, "- S-RET ESC", "\none\ntwo\n\nthree\n", 0),
            (2, "- RET ESC", "one\ntwo\n\n\nthree\n", 2),
            (2, "RET DEL ESC", "one\ntwo\nthree\n", 2),
        ] {
            fs::write(&path, had).unwrap();
            let project = ProjectId::discover(folder.path()).unwrap();
            let history_dir = project.ensure_history_dir(state.path()).unwrap();
            fs::remove_dir_all(&history_dir).unwrap();
            let history_dir = project.ensure_history_dir(state.path()).unwrap();
            ae_history::create_session_start(&history_dir, agent(), 1, &[]).unwrap();
            let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
            let journal = Journal::open(&history_dir).unwrap();
            app.attach_history(Arc::new(Mutex::new(Some(journal))));
            app.attach_project(project, state.path().to_path_buf());
            app.set_last_commit(&path, Some(had));
            let start = app.document().line_start_offset(from);
            let (document, cursor) = app.document_and_cursor_mut();
            document.set_cursor(cursor, start);
            app.press_keys(keys);
            assert_eq!(app.document().full_text(), text, "{keys}");
            app.sync_margins();

            let marks = app.marks_for_window(app.active_window);
            let changes: Vec<_> = marks.iter().map(|(line, is)| (*line, is.change)).collect();
            let who = match changes.as_slice() {
                [(at, Some(margin::Change::Changed(who) | margin::Change::DeletedBefore(who)))] => {
                    assert_eq!(*at, line, "{keys}");
                    *who
                }
                other => panic!("{keys}: {other:?}"),
            };
            assert_eq!(who, margin::Who::You, "{keys}");
            assert_eq!(app.to_review(), ToReview::default(), "{keys}");
            app.press_keys("M-@ h");
            let hunks = &app.review.as_ref().expect("the review is open").hunks;
            assert_eq!(hunks.len(), 1, "{keys}");
            assert_eq!(hunks[0].authors, [Author::User], "{keys}");
        }
    }

    #[test]
    fn without_colours_the_margin_still_says_who() {
        let mut desk = desk();
        desk.app.authorship.no_colour = true;
        assert_eq!(
            desk.rows(40, 8),
            [
                "  1   same",
                "  2 | MINE",
                "  3   x",
                "* 4 : THEIRS",
                "  5   y",
                "* 6 . OUTSIDE",
                "  7   z",
                "* 8 ▔ end",
            ]
        );
    }

    #[test]
    fn with_nothing_to_compare_with_there_is_only_what_to_review() {
        let mut desk = desk();
        desk.app.authorship.commits = LastCommits::default();
        assert_eq!(
            desk.rows(40, 4)[1..],
            ["  2   MINE", "  3   x", "● 4   THEIRS"]
        );
    }

    #[test]
    fn a_file_the_last_commit_doesnt_have_is_all_new() {
        let mut desk = desk();
        let path = desk.folder.path().join("f.txt");
        desk.app.set_last_commit(&path, None);
        let rows = desk.rows(20, 9);
        assert_eq!(rows[0], "  1 ┆ same");
        assert_eq!(rows[3], "● 4 ▌ THEIRS");
        assert_eq!(rows[8], "  9", "past the last line there is nothing");
    }

    #[test]
    fn the_margin_follows_what_you_type_and_a_new_commit() {
        let mut desk = desk();
        desk.rows(40, 1);
        desk.app.press_keys("M-SPC o n e");
        assert_eq!(desk.rows(40, 1), ["  1 ▌ onesame"]);
        let path = desk.folder.path().join("f.txt");
        let text = desk.app.document().full_text();
        desk.app.set_last_commit(&path, Some(&text));
        assert_eq!(desk.rows(40, 4)[0], "  1   onesame");
    }

    #[test]
    fn line_numbers_off_leaves_the_marks() {
        let mut desk = desk();
        desk.app.config.line_numbers = false;
        assert_eq!(desk.rows(40, 4)[2..], ["    x", "● ▌ THEIRS"]);
    }

    /// The label is at the end of the cursor's line only when somebody
    /// else changed it since the last commit.
    #[test]
    fn the_label_is_only_on_a_line_somebody_else_changed() {
        let mut desk = desk();
        for (line, label) in [
            (0, ""),
            (1, ""),
            (
                3,
                "◆ claude-code · session a1b2 · 4 min ago · ● not reviewed",
            ),
            (5, "unknown authorship · ● not reviewed"),
            // It is as it was: what is gone was before it.
            (7, ""),
        ] {
            desk.go_to_line(line);
            let rows = desk.rows(80, 8);
            for (n, row) in rows.iter().enumerate() {
                if n == line && !label.is_empty() {
                    assert!(row.ends_with(label), "{row}");
                    assert_eq!(row.contains('◆'), label.contains('◆'), "{row}");
                } else {
                    let has_label = row.contains('◆') || row.contains("authorship");
                    assert!(!has_label, "{line}: {row}");
                }
            }
        }
    }

    #[test]
    fn the_label_doesnt_say_not_reviewed_of_what_you_accepted() {
        let mut desk = desk();
        desk.app.press_keys("M-@ h");
        let count = desk.app.review.as_ref().unwrap().hunks.len();
        for _ in 0..count {
            desk.app.press_keys("RET");
            desk.app.press_keys("h k");
        }
        desk.app.press_keys("ESC");
        desk.go_to_line(3);
        let rows = desk.rows(80, 8);
        assert!(rows[3].starts_with("  4 ▌ THEIRS"), "{}", rows[3]);
        assert!(rows[3].ends_with("a1b2 · 4 min ago"), "{}", rows[3]);
    }

    #[test]
    fn the_label_hides_when_it_doesnt_fit_beside_the_text() {
        let mut desk = desk();
        desk.go_to_line(3);
        // The margin's 6, THEIRS and the cursor's 7, 2 between, the
        // label's 57.
        let least = 6 + 7 + 2 + 57;
        assert!(desk.rows(least, 4)[3].contains('◆'));
        assert_eq!(desk.rows(least - 1, 4)[3], "● 4 ▌ THEIRS");
    }

    /// In both themes, whatever is drawn on the cursor's line, wrapped or
    /// not: the number, the marks, the text and the label.
    #[test]
    fn all_of_the_cursors_line_is_readable_on_its_background() {
        use ae_config::{Theme, ThemeName, fossa};

        let mut desk = desk();
        desk.app.config.wrap = ae_config::AutoSwitch::On;
        for name in ThemeName::NAMES {
            let theme = Theme::built_in(ThemeName::from_name(name).unwrap());
            let label = theme.style("ui.label").fg.unwrap();
            desk.app.attach_theme(theme);
            let mut quiet = String::new();
            // At 9 columns the longer lines wrap.
            for (line, width) in (0..8).flat_map(|line| [(line, 80), (line, 9)]) {
                desk.go_to_line(line);
                let buffer = desk.draw(width);
                // The modeline is below, with a background of its own.
                for cell in &buffer.content()[..usize::from(width) * 9] {
                    let (Color::Rgb(r, g, b), Color::Rgb(br, bg, bb)) = (cell.fg, cell.bg) else {
                        continue;
                    };
                    let ratio = fossa::contrast((r, g, b), (br, bg, bb));
                    let symbol = cell.symbol();
                    assert!(ratio >= 4.5, "{name}, line {line}, {symbol:?}: {ratio:.2}");
                    if (r, g, b) == label {
                        quiet.push_str(symbol);
                    }
                }
            }
            for part in ["┆", "↪", "4 min ago"] {
                assert!(quiet.contains(part), "{name}, {part}: {quiet}");
            }
        }
    }

    #[test]
    fn an_inactive_window_has_no_label_and_no_cursor_line() {
        let mut desk = desk();
        desk.go_to_line(3);
        desk.app.press_keys("/ ;");
        let rows = desk.rows(200, 4);
        assert_eq!(rows[3].matches('◆').count(), 1, "{}", rows[3]);
        let buffer = desk.draw(200);
        assert_eq!(buffer[(60, 3)].bg, Color::Reset);
        assert_ne!(buffer[(140, 3)].bg, Color::Reset);
    }

    /// Edits by one author are a block, and a commit cuts it.
    #[test]
    fn the_blame_says_who_and_when_once_for_each_block() {
        let entry = |ts: u64, author: Author, command: &str| JournalEntry {
            ts_start: ts,
            ts_end: ts,
            evidence: ae_history::Evidence::for_author(&author),
            author,
            command: command.into(),
            file: "f".into(),
            from: 3,
            to: 5,
            removed: "ab".into(),
            inserted: String::new(),
            group: None,
            tool_use: None,
        };
        let entries = [
            entry(NOW - 9_000, agent(), "edit"),
            entry(NOW - 8_990, agent(), "write"),
            entry(NOW - 8_000, agent(), "edit"),
            entry(NOW - 7_990, Author::User, "insert"),
            entry(NOW - 7_980, Author::User, "delete"),
            entry(NOW - 7_970, Author::User, "insert"),
        ];
        let commits = [crate::last_commit::Commit {
            hash: "9f8e7d6".into(),
            time: NOW - 7_975,
            subject: "Say who".into(),
        }];
        let (catalog, _) = ae_translations::Catalog::load("en", None);
        let lines = blame_lines(&catalog, &entries, &commits);
        let text = |line: &OverlayLine| line.iter().map(|(t, _)| t.as_str()).collect::<String>();
        let starts: Vec<String> = lines
            .iter()
            .map(|line| {
                text(line)
                    .split_whitespace()
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        assert_eq!(
            starts,
            [
                "you 2026-09-21",
                "9f8e7d6 2026-09-21",
                "you 2026-09-21",
                "│ insert",
                "◆ claude-code",
                "◆ claude-code",
                "│ edit",
            ]
        );
        // Without an agent's ◆, the name is still in the names' column.
        assert!(text(&lines[0]).starts_with("  you "));
        assert_eq!(lines[3][0].1, Tone::You);
        assert_eq!(lines[6][0].1, Tone::Agent);
        assert_eq!(lines[1][0].1, Tone::Dim);
        assert_eq!(crate::list::ListRow::pieces(&lines[1]).tone, Tone::Dim);
        // The commands are in one column, under each other.
        let column = |n: usize| {
            let text = text(&lines[n]);
            let words = ["insert", "delete", "edit", "write"];
            let at = words.iter().find_map(|word| text.find(word)).unwrap();
            text[..at].chars().count()
        };
        assert_eq!((column(3), column(6)), (column(0), column(0)));
    }

    /// The file selector says of each file what ae already knows.
    #[test]
    fn the_file_selector_says_who_changed_a_file_and_what_there_is_to_review() {
        let mut desk = desk();
        let folder = desk.folder.path().canonicalize().unwrap();
        for file in ["src/deep/theirs.rs", "src/theirs.md", "plain.txt"] {
            let path = folder.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x\n").unwrap();
        }
        // Yours alone, open and not on screen when the list opens.
        let yours = folder.join("src/yours.rs");
        fs::write(&yours, "a\n").unwrap();
        desk.app.set_last_commit(&yours, Some("a\n"));
        desk.app.open_file(yours.to_str().unwrap());
        desk.app.press_keys("RET");
        desk.app.press_keys("b");
        desk.app.press_keys("M-SPC");
        desk.app.open_file(folder.join("f.txt").to_str().unwrap());
        // Closed, by the agent since the session began.
        let project = ProjectId::discover(&folder).unwrap();
        let history_dir = project.ensure_history_dir(desk._state.path()).unwrap();
        let closed = folder.join("src/deep/theirs.rs").display().to_string();
        ae_history::ensure_tracked(&history_dir, &closed, Some(b"")).unwrap();

        let ctrl_o = KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL);
        desk.app.handle_key(ctrl_o);
        while desk.app.file_selector_is_scanning() {
            desk.app.poll_file_selector();
            std::thread::sleep(Duration::from_millis(1));
        }
        insta::assert_snapshot!("file_selector", desk.rows(70, 12).join("\n"));

        let colour = |(r, g, b): ae_config::fossa::Rgb| Color::Rgb(r, g, b);
        let at = |screen: &Buffer, text: &str| {
            let rows =
                (0..12).map(|y| -> String { (0..70).map(|x| screen[(x, y)].symbol()).collect() });
            let mut found = rows.enumerate().filter_map(|(y, row)| {
                let at = row.find(text)?;
                Some((row[..at].chars().count() as u16, y as u16))
            });
            found
                .next()
                .unwrap_or_else(|| panic!("{text:?} not on screen"))
        };
        desk.app.press_keys("<down>");
        let screen = desk.draw(70);
        let (x, y) = at(&screen, "f.txt");
        assert_eq!(screen[(x - 2, y)].symbol(), "▌");
        assert_eq!(screen[(x - 2, y)].fg, colour(ae_config::fossa::AGENT));
        let (x, y) = at(&screen, "● ");
        assert_eq!(screen[(x, y)].fg, colour(ae_config::fossa::AGENT));

        // The letters that match are lit where they matched: the name, or
        // else the folder.
        let lit = |desk: &mut Desk, keys: &str, text: &str| {
            desk.app.press_keys(keys);
            let screen = desk.draw(70);
            let (x, y) = at(&screen, text);
            let bold = |n: &u16| screen[(x + n, y)].modifier.contains(Modifier::BOLD);
            (0..text.chars().count() as u16)
                .filter(bold)
                .collect::<Vec<_>>()
        };
        assert_eq!(lit(&mut desk, "t h e", "theirs.rs  src"), [0, 1, 2]);
        let keys = "DEL DEL DEL d e e p";
        assert_eq!(
            lit(&mut desk, keys, "theirs.rs  src/deep"),
            [15, 16, 17, 18]
        );
        insta::assert_snapshot!("file_selector_filtered", desk.rows(70, 12).join("\n"));
    }
}

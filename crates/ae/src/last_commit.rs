//! What each open file had in the last commit, for the margin
//! (docs/ponto.md, "The margin"), the commits of a file, for `@ -`, and
//! the branch, for the modeline.
//!
//! The branch is read from the repository's own files. The rest is read with `git` itself, on a thread: a big repository or a slow disk
//! never holds the editor. Only the repository on disk is read, never the
//! network, not even in a partial clone (`GIT_NO_LAZY_FETCH`), and
//! nothing the repository's configuration could run.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::SystemTime;

/// A file as the last commit has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Committed {
    /// There is nothing to compare with: no repository, no commit yet, or
    /// what is there isn't text.
    Nothing,
    /// The last commit doesn't have the file.
    New,
    Text(Arc<str>),
}

/// A commit that changed a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub hash: String,
    /// Seconds since the Unix epoch.
    pub time: u64,
    pub subject: String,
}

/// Bigger than this, a file isn't compared.
const MAX_SIZE: usize = 5 * 1024 * 1024;
/// The most commits `@ -` lists.
const MAX_COMMITS: &str = "--max-count=200";

#[derive(Default)]
struct Known {
    committed: Option<Committed>,
    /// The repository's last commit when `committed` was asked for.
    head: Head,
    /// Moves on when `committed` changes.
    version: u64,
}

#[derive(Default)]
pub struct LastCommits {
    /// Whether to run `git` at all. Off until `main` turns it on, so no
    /// test depends on the repository around it.
    on: bool,
    files: HashMap<String, Known>,
    asked: usize,
    /// The file on screen and the branch it is on, for the modeline.
    branch: Option<(PathBuf, Option<String>)>,
    answers: Option<(Sender<Answer>, Receiver<Answer>)>,
}

type Answer = (String, Committed);

impl LastCommits {
    pub fn turn_on(&mut self) {
        self.on = true;
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// `file` (its canonical path) in the last commit, and a number that
    /// changes with it. `None` until `git` answers.
    pub fn of(&mut self, file: &str) -> Option<(Committed, u64)> {
        if !self.files.contains_key(file) {
            if !self.on {
                return None;
            }
            self.files.insert(file.to_string(), Known::default());
            self.ask(file);
        }
        let known = &self.files[file];
        Some((known.committed.clone()?, known.version))
    }

    /// Asks again about each file whose repository has another last
    /// commit since. A few small reads for each file.
    pub fn check(&mut self) {
        let moved: Vec<String> = self
            .files
            .iter()
            .filter(|(file, known)| Head::of(Path::new(file)) != known.head)
            .map(|(file, _)| file.clone())
            .collect();
        if self.on {
            for file in moved {
                self.ask(&file);
            }
            if let Some((file, branch)) = &mut self.branch {
                *branch = branch_off_default(file);
            }
        }
    }

    /// [`branch_off_default`] of `file`, read again at each [`Self::check`].
    pub fn follow_branch(&mut self, file: &Path) {
        let known = self.branch.as_ref().is_some_and(|(of, _)| of == file);
        if self.on && !known {
            self.branch = Some((file.to_path_buf(), branch_off_default(file)));
        }
    }

    pub fn branch(&self) -> Option<&str> {
        self.branch.as_ref()?.1.as_deref()
    }

    /// Whether `git` still has to answer something.
    pub fn is_waiting(&self) -> bool {
        self.asked > 0
    }

    /// Takes in what `git` answered.
    pub fn poll(&mut self) {
        let Some((_, answers)) = &self.answers else {
            return;
        };
        for (file, committed) in answers.try_iter() {
            self.asked -= 1;
            keep(&mut self.files, file, committed);
        }
    }

    fn ask(&mut self, file: &str) {
        if let Some(known) = self.files.get_mut(file) {
            known.head = Head::of(Path::new(file));
        }
        let (sender, _) = self.answers.get_or_insert_with(channel);
        let (sender, file) = (sender.clone(), file.to_string());
        self.asked += 1;
        std::thread::spawn(move || {
            let committed = read(Path::new(&file));
            let _ = sender.send((file, committed));
        });
    }

    #[cfg(test)]
    pub fn known(&self, file: &str) -> Option<&Committed> {
        self.files.get(file)?.committed.as_ref()
    }

    #[cfg(test)]
    pub fn set(&mut self, file: &str, committed: Committed) {
        keep(&mut self.files, file.to_string(), committed);
    }
}

fn keep(files: &mut HashMap<String, Known>, file: String, committed: Committed) {
    let known = files.entry(file).or_default();
    if known.committed.as_ref() != Some(&committed) {
        known.committed = Some(committed);
        known.version += 1;
    }
}

/// What says that a repository's last commit is another one.
#[derive(Debug, Default, PartialEq, Eq)]
struct Head {
    /// `HEAD`: the branch, or a commit.
    head: Option<String>,
    /// The branch's own file.
    branch: Option<String>,
    /// Where the branches without a file of their own are.
    packed: [Option<SystemTime>; 2],
}

impl Head {
    fn of(file: &Path) -> Self {
        let Some(git) = repository(file).and_then(|root| git_dir(&root)) else {
            return Head::default();
        };
        let common = common_dir(&git);
        let head = fs::read_to_string(git.join("HEAD")).ok();
        let branch = head
            .as_deref()
            .and_then(|head| head.trim().strip_prefix("ref: "))
            .and_then(|name| fs::read_to_string(common.join(name)).ok());
        let changed = |name: &str| fs::metadata(common.join(name)).and_then(|m| m.modified());
        Head {
            head,
            branch,
            packed: [
                changed("packed-refs").ok(),
                changed("reftable/tables.list").ok(),
            ],
        }
    }
}

/// The nearest folder above `file` with a `.git`. `None` for what is
/// inside a `.git` itself, as a commit message being written.
fn repository(file: &Path) -> Option<PathBuf> {
    if file.components().any(|part| part.as_os_str() == ".git") {
        return None;
    }
    let mut folders = file.ancestors().skip(1);
    let root = folders.find(|folder| folder.join(".git").exists())?;
    Some(root.to_path_buf())
}

/// A repository's `.git`, which in a worktree is a file that says where.
fn git_dir(root: &Path) -> Option<PathBuf> {
    let git = root.join(".git");
    if git.is_dir() {
        return Some(git);
    }
    let says = fs::read_to_string(git).ok()?;
    Some(root.join(says.trim().strip_prefix("gitdir: ")?))
}

/// Where a repository's branches are: for a worktree, in the main one.
fn common_dir(git: &Path) -> PathBuf {
    fs::read_to_string(git.join("commondir"))
        .map(|common| git.join(common.trim()))
        .unwrap_or_else(|_| git.to_path_buf())
}

/// The branch the repository of `file` is on, only when it isn't the
/// default one: what `origin/HEAD` points to or, not knowing it, `main`
/// or `master`. The start of the commit's hash when it is on no branch;
/// `None` outside a repository.
pub fn branch_off_default(file: &Path) -> Option<String> {
    let git = git_dir(&repository(file)?)?;
    let head = fs::read_to_string(git.join("HEAD")).ok()?;
    let head = head.trim();
    let Some(branch) = head.strip_prefix("ref: ") else {
        let is_hash = head.len() >= 40 && head.bytes().all(|b| b.is_ascii_hexdigit());
        return is_hash.then(|| head[..7].to_string());
    };
    // Where the branches are in a table (`reftable`), HEAD says this and
    // the files don't tell.
    let branch = branch.strip_prefix("refs/heads/")?;
    if branch == ".invalid" {
        return None;
    }
    let origin = fs::read_to_string(common_dir(&git).join("refs/remotes/origin/HEAD")).ok();
    let default = origin
        .as_deref()
        .and_then(|says| says.trim().strip_prefix("ref: refs/remotes/origin/"));
    let is_default = match default {
        Some(default) => branch == default,
        None => matches!(branch, "main" | "master"),
    };
    (!is_default).then(|| branch.to_string())
}

/// Runs `git` in `root`, never looking above it; what it printed, if it
/// went well.
fn git(root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let mut command = Command::new("git");
    // ae may be the editor `git commit` opened, which says where its own
    // repository is.
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_NAMESPACE",
        "GIT_PREFIX",
    ] {
        command.env_remove(name);
    }
    if let Some(above) = root.parent() {
        command.env("GIT_CEILING_DIRECTORIES", above);
    }
    let output = command
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["--no-pager", "--literal-pathspecs", "-C"])
        .arg(root)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

fn read(file: &Path) -> Committed {
    let Some(root) = repository(file) else {
        return Committed::Nothing;
    };
    let Some(name) = file.strip_prefix(&root).ok().and_then(Path::to_str) else {
        return Committed::Nothing;
    };
    // "<mode> blob <id>\t<name>": nothing if the commit has no such file,
    // an error if there is no commit.
    let Some(listed) = git(&root, &["ls-tree", "-z", "HEAD", "--", name]) else {
        return Committed::Nothing;
    };
    if listed.is_empty() {
        return Committed::New;
    }
    let listed = String::from_utf8_lossy(&listed);
    let mut words = listed.split([' ', '\t']);
    let (Some("100644" | "100755"), Some("blob"), Some(id)) =
        (words.next(), words.next(), words.next())
    else {
        return Committed::Nothing;
    };
    git(&root, &["cat-file", "blob", id])
        .filter(|bytes| bytes.len() <= MAX_SIZE)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map_or(Committed::Nothing, |text| Committed::Text(text.into()))
}

/// The commits that changed `file`, the newest first.
pub fn commits_of(file: &Path) -> Vec<Commit> {
    let commits = || {
        let root = repository(file)?;
        let name = file.strip_prefix(&root).ok()?.to_str()?;
        let format = "--format=%h%x09%ct%x09%s";
        let log = [
            "log",
            "--no-show-signature",
            "--no-color",
            MAX_COMMITS,
            format,
            "--",
            name,
        ];
        let printed = git(&root, &log)?;
        let commit = |line: &str| {
            let mut parts = line.splitn(3, '\t');
            Some(Commit {
                hash: parts.next()?.to_string(),
                time: parts.next()?.parse().ok()?,
                subject: parts.next()?.to_string(),
            })
        };
        let printed = String::from_utf8_lossy(&printed);
        Some(printed.lines().filter_map(commit).collect())
    };
    commits().unwrap_or_default()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A repository with `files` committed.
    pub(crate) fn committed(files: &[(&str, &str)]) -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        run(folder.path(), &["init", "--quiet"]);
        for (name, text) in files {
            fs::write(folder.path().join(name), text).unwrap();
        }
        commit(folder.path(), "first");
        folder
    }

    pub(crate) fn commit(root: &Path, subject: &str) {
        run(root, &["add", "--all"]);
        run(root, &["commit", "--quiet", "--allow-empty", "-m", subject]);
    }

    fn run(root: &Path, args: &[&str]) {
        let status = Command::new("git")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-C"])
            .arg(root)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn path(folder: &tempfile::TempDir, name: &str) -> PathBuf {
        folder.path().canonicalize().unwrap().join(name)
    }

    #[test]
    fn the_branch_is_told_only_off_the_default_one() {
        let folder = committed(&[("a.txt", "a\n")]);
        let root = folder.path();
        let file = root.join("a.txt");
        let branch = || branch_off_default(&file);
        run(root, &["checkout", "--quiet", "-B", "main"]);
        assert_eq!(branch(), None);
        run(root, &["checkout", "--quiet", "-b", "fix/retry"]);
        assert_eq!(branch().as_deref(), Some("fix/retry"));
        // Where the branches are packed too.
        run(root, &["pack-refs", "--all"]);
        assert_eq!(branch().as_deref(), Some("fix/retry"));

        // What origin says wins over the names.
        let origin = ["symbolic-ref", "refs/remotes/origin/HEAD"];
        run(
            root,
            &[&origin[..], &["refs/remotes/origin/fix/retry"]].concat(),
        );
        assert_eq!(branch(), None);
        run(root, &["checkout", "--quiet", "main"]);
        assert_eq!(branch().as_deref(), Some("main"));

        run(root, &["checkout", "--quiet", "--detach"]);
        let hash = branch().unwrap();
        assert_eq!(commits_of(&file)[0].hash[..7], hash);

        let bare = tempfile::tempdir().unwrap();
        assert_eq!(branch_off_default(&bare.path().join("a.txt")), None);
    }

    #[test]
    fn a_worktree_has_its_own_branch_and_the_main_ones_default() {
        let folder = committed(&[("a.txt", "a\n")]);
        let root = folder.path().join("repo");
        fs::create_dir(&root).unwrap();
        let main = folder.path();
        run(main, &["checkout", "--quiet", "-B", "trunk"]);
        run(
            main,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/trunk",
            ],
        );
        let beside = root.join("beside");
        let path = beside.to_str().unwrap();
        run(main, &["worktree", "add", "--quiet", "-b", "side", path]);
        let file = beside.join("a.txt");
        assert_eq!(branch_off_default(&file).as_deref(), Some("side"));
        assert_eq!(branch_off_default(&main.join("a.txt")), None);
    }

    #[test]
    fn the_branch_is_followed_at_each_check() {
        let folder = committed(&[("a.txt", "a\n")]);
        let file = folder.path().join("a.txt");
        run(folder.path(), &["checkout", "--quiet", "-B", "one"]);
        let mut commits = LastCommits::default();
        commits.follow_branch(&file);
        assert_eq!(commits.branch(), None, "off until it is turned on");
        commits.turn_on();
        commits.follow_branch(&file);
        assert_eq!(commits.branch(), Some("one"));
        run(folder.path(), &["checkout", "--quiet", "-b", "two"]);
        commits.follow_branch(&file);
        assert_eq!(commits.branch(), Some("one"));
        commits.check();
        assert_eq!(commits.branch(), Some("two"));
    }

    #[test]
    fn a_file_is_what_the_last_commit_has_whatever_is_on_disk() {
        let folder = committed(&[("a file.txt", "one\n")]);
        let file = path(&folder, "a file.txt");
        fs::write(&file, "two\n").unwrap();
        assert_eq!(read(&file), Committed::Text("one\n".into()));
        assert_eq!(read(&path(&folder, "new.txt")), Committed::New);
        assert_eq!(read(&path(&folder, ".git/HEAD")), Committed::Nothing);
    }

    #[test]
    fn with_no_commit_or_no_repository_there_is_nothing() {
        let folder = tempfile::tempdir().unwrap();
        // One that isn't a repository hides whatever is above it.
        fs::create_dir(folder.path().join(".git")).unwrap();
        fs::write(folder.path().join("a.txt"), "one\n").unwrap();
        let file = path(&folder, "a.txt");
        assert_eq!(read(&file), Committed::Nothing);
        run(folder.path(), &["init", "--quiet"]);
        assert_eq!(read(&file), Committed::Nothing);
        assert_eq!(commits_of(&file), []);
    }

    #[test]
    fn a_new_commit_is_noticed() {
        let folder = committed(&[("a.txt", "one\n")]);
        let file = path(&folder, "a.txt").display().to_string();
        let mut commits = LastCommits::default();
        assert_eq!(commits.of(&file), None, "off, git never runs");
        commits.turn_on();
        let answer = |commits: &mut LastCommits| {
            while commits.is_waiting() || commits.of(&file).is_none() {
                commits.poll();
                std::thread::yield_now();
            }
            commits.of(&file).unwrap()
        };
        assert_eq!(answer(&mut commits), (Committed::Text("one\n".into()), 1));
        commits.check();
        assert!(!commits.is_waiting(), "nothing changed");
        fs::write(folder.path().join("a.txt"), "two\n").unwrap();
        commit(folder.path(), "second");
        commits.check();
        assert_eq!(answer(&mut commits), (Committed::Text("two\n".into()), 2));

        let subjects: Vec<_> = commits_of(Path::new(&path(&folder, "a.txt")))
            .into_iter()
            .map(|commit| commit.subject)
            .collect();
        assert_eq!(subjects, ["second", "first"]);
    }
}

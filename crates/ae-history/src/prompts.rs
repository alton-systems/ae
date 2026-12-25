//! What you asked of an agent, turn by turn: `ae hook` appends one line
//! of JSON per prompt to `prompts.jsonl`, and a journal entry's
//! [`ToolUse`] says which turn it was made in
//! (docs/decisions/0009-integracao-por-observacao.md, amendment of
//! 2026-12-25).
//!
//! **A prompt never leaves this machine.** Nothing that writes for
//! someone else, a git note or any export, may read this file.

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::author::Author;
use crate::journal::JournalEntry;

/// The call of an agent's tool that made an edit, as its hooks name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolUse {
    pub id: String,
    /// The [`Prompt::turn`] it was in. `None` if the agent doesn't tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
}

/// One prompt an agent's session got.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prompt {
    pub ts: u64,
    pub agent: String,
    pub session: String,
    /// The agent's own id of the turn. One you send while the agent works
    /// joins the turn it is in, so a turn may have several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    /// What you wrote. `None` with `record_prompts` off, and in a turn
    /// the agent started by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The agent started the turn: something it left running ended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_itself: bool,
    /// The agent's own record of the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
}

pub fn prompts_path(history_dir: &Path) -> PathBuf {
    history_dir.join("prompts.jsonl")
}

/// Appends `prompt`. Only you can read the file: what is pasted in a
/// prompt may be a secret.
pub fn append_prompt(history_dir: &Path, prompt: &Prompt) -> io::Result<()> {
    let _lock = crate::lock::HistoryLock::acquire(history_dir)?;
    let mut line = serde_json::to_string(prompt)?;
    line.push('\n');
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(prompts_path(history_dir))?
        .write_all(line.as_bytes())
}

/// Every prompt still kept, oldest first. A line that doesn't read, one
/// half written or of a newer ae, is left out.
pub fn read_prompts(history_dir: &Path) -> io::Result<Vec<Prompt>> {
    match fs::read_to_string(prompts_path(history_dir)) {
        Ok(text) => Ok(parse(&text).filter_map(|(_, prompt)| prompt).collect()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(err) => Err(err),
    }
}

fn parse(text: &str) -> impl Iterator<Item = (&str, Option<Prompt>)> {
    let lines = text.split_inclusive('\n');
    lines.map(|line| (line, serde_json::from_str(line).ok()))
}

/// Which of `prompts`, in order, `entry` answers: those its turn had by
/// then, or, in a turn the agent started by itself, those of the last one
/// you started before it in that session. Empty if that isn't known.
pub fn requests_behind<'a>(prompts: &'a [Prompt], entry: &JournalEntry) -> Vec<&'a Prompt> {
    let Author::Ai { agent, session } = &entry.author else {
        return Vec::new();
    };
    let Some(turn) = entry.tool_use.as_ref().and_then(|tool| tool.turn.as_ref()) else {
        return Vec::new();
    };
    let of_session: Vec<&Prompt> = prompts
        .iter()
        .filter(|prompt| (&prompt.agent, &prompt.session) == (agent, session))
        .filter(|prompt| prompt.ts <= entry.ts_end)
        .collect();
    let in_turn = |turn: &Option<String>| -> Vec<&Prompt> {
        let yours = of_session.iter().filter(|prompt| !prompt.by_itself);
        yours
            .filter(|prompt| prompt.turn == *turn)
            .copied()
            .collect()
    };
    let turn = Some(turn.clone());
    let Some(start) = of_session.iter().position(|prompt| prompt.turn == turn) else {
        return Vec::new();
    };
    let mut own = in_turn(&turn);
    if of_session[start].by_itself {
        // One of yours that joined it in the second of the edit came
        // after: until then the edit answered the one before.
        own.retain(|prompt| prompt.ts < entry.ts_end);
    }
    if !own.is_empty() {
        return own;
    }
    let before = of_session[..start].iter().rfind(|p| !p.by_itself);
    before.map_or_else(Vec::new, |prompt| in_turn(&prompt.turn))
}

/// Drops the prompts from before `cutoff`, except the ones an entry of
/// the journal still answers.
pub(crate) fn prune_prompts(
    history_dir: &Path,
    journal: &[JournalEntry],
    cutoff: u64,
) -> io::Result<u64> {
    crate::atomic::rewrite_log(history_dir, &prompts_path(history_dir), |text| {
        let prompts: Vec<Prompt> = parse(text).filter_map(|(_, prompt)| prompt).collect();
        let key = |prompt: &Prompt| (prompt.session.clone(), prompt.turn.clone());
        let mut needed = HashSet::new();
        for entry in journal {
            for prompt in requests_behind(&prompts, entry) {
                needed.insert(key(prompt));
            }
            // A turn of the agent's own is what leads to yours.
            if let (Author::Ai { session, .. }, Some(tool)) = (&entry.author, &entry.tool_use) {
                needed.insert((session.clone(), tool.turn.clone()));
            }
        }
        let is_kept = |prompt: &Prompt| prompt.ts >= cutoff || needed.contains(&key(prompt));
        Ok(parse(text)
            .filter(|(_, prompt)| prompt.as_ref().is_none_or(is_kept))
            .map(|(line, _)| line)
            .collect())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evidence::Evidence;

    fn prompt(ts: u64, session: &str, turn: &str, text: &str) -> Prompt {
        Prompt {
            ts,
            agent: "claude-code".into(),
            session: session.into(),
            turn: Some(turn.into()),
            by_itself: text.is_empty(),
            text: (!text.is_empty()).then(|| text.into()),
            transcript: Some("/t.jsonl".into()),
        }
    }

    fn edit(ts: u64, session: &str, turn: Option<&str>) -> JournalEntry {
        let author = Author::Ai {
            agent: "claude-code".into(),
            session: session.into(),
        };
        JournalEntry {
            ts_start: ts,
            ts_end: ts,
            evidence: Evidence::for_author(&author),
            author,
            command: crate::HOOK_EDIT.into(),
            file: "f".into(),
            from: 0,
            to: 0,
            removed: String::new(),
            inserted: "x".into(),
            group: None,
            tool_use: Some(ToolUse {
                id: "toolu".into(),
                turn: turn.map(str::to_string),
            }),
        }
    }

    fn texts(prompts: &[Prompt], entry: &JournalEntry) -> Vec<String> {
        let requests = requests_behind(prompts, entry).into_iter();
        requests.filter_map(|p| p.text.clone()).collect()
    }

    #[test]
    fn an_edit_answers_what_its_turn_had_been_asked_by_then() {
        let prompts = [
            prompt(10, "a", "1", "do this"),
            prompt(11, "b", "1", "another session"),
            prompt(20, "a", "1", "and that"),
            prompt(30, "a", "2", "later"),
        ];
        assert_eq!(texts(&prompts, &edit(15, "a", Some("1"))), ["do this"]);
        assert_eq!(
            texts(&prompts, &edit(25, "a", Some("1"))),
            ["do this", "and that"]
        );
        assert_eq!(texts(&prompts, &edit(30, "a", Some("2"))), ["later"]);
        let nothing: [&str; 0] = [];
        assert_eq!(texts(&prompts, &edit(40, "a", Some("3"))), nothing);
        assert_eq!(texts(&prompts, &edit(40, "a", None)), nothing);
    }

    /// Something it left running ended, and it went on by itself.
    #[test]
    fn a_turn_the_agent_started_answers_your_last_request() {
        let prompts = [
            prompt(10, "a", "1", "run the tests and fix them"),
            prompt(12, "b", "9", "another session"),
            prompt(20, "a", "2", ""),
            prompt(30, "a", "3", ""),
            prompt(40, "a", "4", "later"),
        ];
        let asked = ["run the tests and fix them"];
        assert_eq!(texts(&prompts, &edit(25, "a", Some("2"))), asked);
        assert_eq!(texts(&prompts, &edit(35, "a", Some("3"))), asked);
        assert!(requests_behind(&prompts[2..], &edit(35, "a", Some("3"))).is_empty());
    }

    /// The times are whole seconds.
    #[test]
    fn a_prompt_in_the_second_of_an_edit_doesnt_take_it_from_the_one_before() {
        let prompts = [
            prompt(10, "a", "1", "first"),
            prompt(20, "a", "2", ""),
            prompt(20, "a", "2", "joins the agent's turn"),
        ];
        assert_eq!(texts(&prompts, &edit(20, "a", Some("2"))), ["first"]);
        assert_eq!(
            texts(&prompts, &edit(21, "a", Some("2"))),
            ["joins the agent's turn"]
        );
    }

    #[test]
    fn pruning_keeps_what_the_journal_still_answers() {
        let dir = tempfile::tempdir().unwrap();
        for prompt in [
            prompt(10, "a", "1", "no edit left"),
            prompt(11, "a", "2", "asked"),
            prompt(12, "a", "3", ""),
            prompt(13, "b", "2", "another session"),
            prompt(100, "a", "4", "new"),
        ] {
            append_prompt(dir.path(), &prompt).unwrap();
        }
        let entries = [edit(20, "a", Some("3"))];
        assert!(prune_prompts(dir.path(), &entries, 100).unwrap() > 0);
        let kept = read_prompts(dir.path()).unwrap();
        let turns: Vec<_> = kept.iter().map(|p| p.turn.as_deref().unwrap()).collect();
        assert_eq!(turns, ["2", "3", "4"]);
        assert_eq!(texts(&kept, &entries[0]), ["asked"]);
        assert_eq!(prune_prompts(dir.path(), &entries, 100).unwrap(), 0);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let metadata = fs::metadata(prompts_path(dir.path())).unwrap();
            assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
        }
    }
}

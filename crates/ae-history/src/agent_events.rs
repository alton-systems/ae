//! What an agent's sessions did, as its hooks tell: a session started, a
//! turn ended, it waits for you
//! (docs/decisions/0009-integracao-por-observacao.md, amendment of
//! 2026-12-23). `ae hook` appends one line of JSON per event to
//! `agent_events.jsonl`, and ae reads it to notify.
//!
//! An event is who, when and what kind, never what was said: no message,
//! no error details, no text of the agent's, not even a file's name. What
//! you asked is in a file of its own (`crate::prompts`).

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// How long an event is of use, in seconds: a day.
pub const KEPT_FOR: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentEventKind {
    SessionStart,
    SessionEnd,
    PreToolUse,
    /// A tool of any kind ran.
    PostToolUse,
    /// A tool ran and failed.
    PostToolUseFailure,
    /// The session got a prompt: a turn began, or goes on with it.
    UserPromptSubmit,
    /// The turn ended.
    Stop,
    /// The turn ended on an API error.
    StopFailure,
    /// The turn was stopped, by whoever [`AgentEvent::by`] says.
    Interrupt,
    /// It asks to run [`AgentEvent::tool`]. Only for the `Notification`
    /// after it to say which: nothing else follows from it.
    PermissionRequest,
    /// It waits for an answer.
    Notification,
}

impl AgentEventKind {
    /// Whether the turn's edits end here. After a failure they don't:
    /// the next turn goes on with the same work.
    pub fn closes_the_turn(self) -> bool {
        matches!(self, AgentEventKind::Stop | AgentEventKind::Interrupt)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentEvent {
    pub ts: u64,
    pub agent: String,
    pub session: String,
    pub event: AgentEventKind,
    /// The kind of error of a `StopFailure`: `rate_limit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Who made an `Interrupt`: `user`, `session` or `system`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// What a `Notification` waits for: `permission_prompt`. `None` in
    /// what an older ae wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits_for: Option<String>,
    /// The tool a permission is asked for: `Bash`. `None` when the hook
    /// doesn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
}

impl AgentEvent {
    pub fn is_of(&self, other: &AgentEvent) -> bool {
        (&self.agent, &self.session) == (&other.agent, &other.session)
    }
}

pub fn agent_events_path(history_dir: &Path) -> PathBuf {
    history_dir.join("agent_events.jsonl")
}

pub fn append_agent_event(history_dir: &Path, event: &AgentEvent) -> io::Result<()> {
    let _lock = crate::lock::HistoryLock::acquire(history_dir)?;
    let mut line = serde_json::to_string(event)?;
    line.push('\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(agent_events_path(history_dir))?
        .write_all(line.as_bytes())
}

/// Every event still kept, oldest first. A line that doesn't read, one
/// half written or of a newer ae, is left out.
pub fn read_agent_events(history_dir: &Path) -> io::Result<Vec<AgentEvent>> {
    let text = match fs::read_to_string(agent_events_path(history_dir)) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    Ok(text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect())
}

/// Drops what is older than [`KEPT_FOR`].
pub fn drop_old_agent_events(history_dir: &Path, now: u64) -> io::Result<()> {
    let _lock = crate::lock::HistoryLock::acquire(history_dir)?;
    let events = read_agent_events(history_dir)?;
    let is_kept = |event: &&AgentEvent| now.saturating_sub(event.ts) <= KEPT_FOR;
    if events.iter().all(|event| is_kept(&event)) {
        return Ok(());
    }
    let mut text = String::new();
    for event in events.iter().filter(is_kept) {
        text.push_str(&serde_json::to_string(event)?);
        text.push('\n');
    }
    crate::atomic::write_atomic(&agent_events_path(history_dir), text.as_bytes())
}

/// Which of `now` came after `before`, an earlier reading of the same
/// file: its old events may have been dropped since. The index of the
/// first new one.
pub fn first_new_agent_event(before: &[AgentEvent], now: &[AgentEvent]) -> usize {
    (0..=before.len())
        .find(|dropped| now.starts_with(&before[*dropped..]))
        .map_or(0, |dropped| before.len() - dropped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(ts: u64, session: &str, event: AgentEventKind) -> AgentEvent {
        AgentEvent {
            ts,
            agent: "claude-code".to_string(),
            session: session.to_string(),
            event,
            error: None,
            by: None,
            waits_for: None,
            tool: None,
        }
    }

    #[test]
    fn events_come_back_in_order_and_a_broken_line_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_agent_events(dir.path()).unwrap(), []);
        let failed = AgentEvent {
            error: Some("rate_limit".to_string()),
            ..event(2, "a", AgentEventKind::StopFailure)
        };
        let events = [event(1, "a", AgentEventKind::PostToolUse), failed];
        for event in &events {
            append_agent_event(dir.path(), event).unwrap();
        }
        let path = agent_events_path(dir.path());
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.ends_with(
            "{\"ts\":2,\"agent\":\"claude-code\",\"session\":\"a\",\
             \"event\":\"stop-failure\",\"error\":\"rate_limit\"}\n"
        ));
        fs::write(&path, text + "{\"ts\":3,\"agent\":\"cl").unwrap();
        assert_eq!(read_agent_events(dir.path()).unwrap(), events);
    }

    #[test]
    fn events_older_than_a_day_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let events = [10, 20, 30].map(|ts| event(ts, "a", AgentEventKind::Stop));
        for event in &events {
            append_agent_event(dir.path(), event).unwrap();
        }
        drop_old_agent_events(dir.path(), KEPT_FOR + 20).unwrap();
        assert_eq!(read_agent_events(dir.path()).unwrap(), events[1..]);
        assert_eq!(first_new_agent_event(&events, &events[1..]), 2);
    }

    #[test]
    fn what_is_new_is_found_even_after_dropping() {
        let all: Vec<_> = (1..=6)
            .map(|ts| event(ts, "a", AgentEventKind::Stop))
            .collect();
        assert_eq!(first_new_agent_event(&all[..3], &all), 3);
        assert_eq!(first_new_agent_event(&all[..3], &all[1..]), 2);
        assert_eq!(first_new_agent_event(&all[..3], &all[3..]), 0);
        assert_eq!(first_new_agent_event(&[], &all), 0);
        assert_eq!(first_new_agent_event(&all, &all), 6);
        assert_eq!(first_new_agent_event(&all, &[]), 0, "history deleted");
    }
}

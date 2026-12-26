//! An agent finished, stopped, or waits for you: what its hooks tell
//! (`ae_history::AgentEvent`) becomes notifications
//! (docs/decisions/0026-placement-notifications-scratchpad.md §3, "The AI
//! finished, stopped, or waits for you").

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use ae_history::{AgentEvent, AgentEventKind, Author, LastPrune};
use ae_translations::tr;

use super::{App, notify};
use crate::history_cli::pruned_text;
use crate::notices::Notice;

/// Without the `Stop` hook, a session that edited and then didn't for
/// this long has finished.
const FINISHED_AFTER: Duration = Duration::from_secs(30);

/// With the hook, a session with no event for this long, in seconds, may
/// have died: it isn't said to be at work any more.
const GONE_AFTER: u64 = 10 * 60;

/// How many of the files it edited the desktop names.
const FILES_NAMED: usize = 3;

/// What an agent does, as far as its hooks tell (docs/observacao.md,
/// "What the modeline knows of an agent"). In the order they need you:
/// of an agent's several sessions, the last one here is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AgentState {
    /// A session is open, and nothing else is known.
    Idle,
    /// It got a prompt or used a tool, and its turn isn't over.
    Working,
    /// Its last turn ended on an error.
    Stopped,
    /// It waits for your answer, in its own terminal.
    Asks,
}

/// A session, from its events.
struct Session {
    agent: String,
    session: String,
    state: AgentState,
    /// Its last event.
    ts: u64,
    ended: bool,
}

/// The sessions `events` tell of, in the order they appeared.
fn sessions(events: &[AgentEvent]) -> Vec<Session> {
    let mut sessions: Vec<Session> = Vec::new();
    for event in events {
        if event.event == AgentEventKind::PermissionRequest {
            continue;
        }
        if event.event == AgentEventKind::SessionStart {
            sessions.retain(|known| !(known.ended && known.agent == event.agent));
        }
        let known = sessions
            .iter()
            .position(|known| (&known.agent, &known.session) == (&event.agent, &event.session));
        let index = known.unwrap_or_else(|| {
            sessions.push(Session {
                agent: event.agent.clone(),
                session: event.session.clone(),
                state: AgentState::Idle,
                ts: event.ts,
                ended: false,
            });
            sessions.len() - 1
        });
        let session = &mut sessions[index];
        session.ts = event.ts;
        session.ended = event.event == AgentEventKind::SessionEnd;
        session.state = match event.event {
            AgentEventKind::UserPromptSubmit
            | AgentEventKind::PreToolUse
            | AgentEventKind::PostToolUse
            | AgentEventKind::PostToolUseFailure => AgentState::Working,
            AgentEventKind::StopFailure => AgentState::Stopped,
            AgentEventKind::Notification => match event.waits_for.as_deref() {
                Some(crate::hook::FINISHED_AND_IDLE) | None => session.state.once_over(),
                Some(_) => AgentState::Asks,
            },
            AgentEventKind::SessionEnd => session.state.once_over(),
            AgentEventKind::SessionStart
            | AgentEventKind::Stop
            | AgentEventKind::Interrupt
            | AgentEventKind::PermissionRequest => AgentState::Idle,
        };
    }
    sessions.retain(|known| !known.ended || known.state == AgentState::Stopped);
    sessions
}

/// The tool that the permission `events[index]` waits for is about: the
/// one of the `PermissionRequest` before it. `None` if several are open
/// and they aren't all for the same tool, as nothing says which one the
/// agent shows.
fn tool_asked_for(events: &[AgentEvent], index: usize) -> Option<String> {
    let asks = &events[index];
    if asks.tool.is_some() || asks.waits_for.as_deref() != Some(crate::hook::PERMISSION) {
        return asks.tool.clone();
    }
    let mut tool: Option<&str> = None;
    for event in events[..index].iter().rev().filter(|e| e.is_of(asks)) {
        match event.event {
            AgentEventKind::PermissionRequest => {
                let named = event.tool.as_deref()?;
                if tool.is_some_and(|tool| tool != named) {
                    return None;
                }
                tool = Some(named);
            }
            AgentEventKind::PreToolUse => {}
            // One that ran beside the one asked for.
            AgentEventKind::PostToolUse | AgentEventKind::PostToolUseFailure if tool.is_none() => {}
            _ => break,
        }
    }
    tool.map(str::to_string)
}

impl AgentState {
    /// When nothing goes on any more: an error is still to be seen.
    fn once_over(self) -> Self {
        match self {
            AgentState::Stopped => AgentState::Stopped,
            _ => AgentState::Idle,
        }
    }
}

/// What ae has read of the agents' events.
pub(super) struct Agents {
    /// The whole file, at the last reading.
    seen: Vec<AgentEvent>,
    /// What `seen` says of each session.
    sessions: Vec<Session>,
    /// Whether the `Stop` hook was there at that reading.
    stop_tells: bool,
    stat: Option<(SystemTime, u64)>,
    /// The last tool each session still in a turn used, and when ae saw
    /// it.
    active: HashMap<String, (Instant, AgentEvent)>,
    /// Up to when a session's edits were told without a `Stop`.
    told_until: HashMap<String, u64>,
    /// The last pruning of the history, which a session start does.
    pruned: Option<LastPrune>,
    /// The events of the hooks installed for a project.
    pub(super) installed: fn(&Path) -> Vec<&'static str>,
}

impl Default for Agents {
    fn default() -> Self {
        Agents {
            seen: Vec::new(),
            sessions: Vec::new(),
            stop_tells: true,
            stat: None,
            active: HashMap::new(),
            told_until: HashMap::new(),
            pruned: None,
            installed: crate::hooks_install::installed_events,
        }
    }
}

/// The notification about a session: its newest replaces the one before.
fn about(event: &AgentEvent) -> String {
    format!("agent {} {}", event.agent, event.session)
}

fn stat_of(history_dir: &Path) -> Option<(SystemTime, u64)> {
    let metadata = std::fs::metadata(ae_history::agent_events_path(history_dir)).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

impl App {
    /// What the agents did before ae opened is not news.
    pub(super) fn start_watching_agents(&mut self) {
        if let Some(history_dir) = self.history_dir() {
            self.agents.stat = stat_of(&history_dir);
            self.agents.seen = ae_history::read_agent_events(&history_dir).unwrap_or_default();
            self.agents.pruned = ae_history::last_prune(&history_dir);
            self.follow_sessions();
        }
    }

    fn follow_sessions(&mut self) {
        self.agents.sessions = sessions(&self.agents.seen);
        self.agents.stop_tells = self.agents.sessions.is_empty() || self.stop_hook_is_installed();
    }

    #[cfg(test)]
    pub(super) fn forget_agent_states(&mut self) {
        for session in &mut self.agents.sessions {
            session.state = AgentState::Idle;
        }
    }

    /// The events ae has read.
    #[cfg(test)]
    pub(super) fn agent_events(&self) -> &[AgentEvent] {
        &self.agents.seen
    }

    fn stop_hook_is_installed(&self) -> bool {
        self.project_root()
            .is_some_and(|root| (self.agents.installed)(root).contains(&"Stop"))
    }

    /// Every agent whose hooks told something here, in order.
    pub(super) fn agents_seen(&self) -> impl Iterator<Item = &str> {
        self.agents.seen.iter().map(|event| event.agent.as_str())
    }

    /// Each agent with a session open here, by name, and what it does.
    pub fn agents_now(&self) -> Vec<(&str, AgentState)> {
        let now = ae_history::now_unix();
        let working_for = match self.agents.stop_tells {
            true => GONE_AFTER,
            false => FINISHED_AFTER.as_secs(),
        };
        let mut agents: BTreeMap<&str, AgentState> = BTreeMap::new();
        for session in &self.agents.sessions {
            let quiet = now.saturating_sub(session.ts);
            if quiet > ae_history::KEPT_FOR {
                continue;
            }
            let state = match session.state {
                AgentState::Working if quiet >= working_for => AgentState::Idle,
                state => state,
            };
            let shown = agents.entry(&session.agent).or_insert(state);
            *shown = state.max(*shown);
        }
        agents.into_iter().collect()
    }

    /// Tells what the agents' hooks wrote since the last time. Called by
    /// the periodic checks, after those that follow the agent's edits.
    pub fn check_agents(&mut self, now: Instant) {
        let Some(history_dir) = self.history_dir() else {
            return;
        };
        let stat = stat_of(&history_dir);
        if stat != self.agents.stat {
            self.agents.stat = stat;
            if let Ok(events) = ae_history::read_agent_events(&history_dir) {
                let first = ae_history::first_new_agent_event(&self.agents.seen, &events);
                self.agents.seen = events;
                for index in first..self.agents.seen.len() {
                    self.agent_did(&history_dir, index, now);
                }
                self.follow_sessions();
            }
        }
        self.tell_agents_gone_quiet(&history_dir, now);
        self.note_pruning(&history_dir);
    }

    /// The history was pruned: only a line in `* >`, nothing to see to.
    fn note_pruning(&mut self, history_dir: &Path) {
        let last = ae_history::last_prune(history_dir);
        if last == self.agents.pruned {
            return;
        }
        let report = last.as_ref().and_then(|last| last.report.as_ref());
        let text = report.and_then(|report| pruned_text(&self.catalog, report));
        if let Some(text) = text {
            self.notices
                .note(notify::HISTORY, text, notify::time_of_day());
        }
        self.agents.pruned = last;
    }

    fn agent_did(&mut self, history_dir: &Path, index: usize, now: Instant) {
        let event = self.agents.seen[index].clone();
        if event.event == AgentEventKind::PermissionRequest {
            return;
        }
        let about = about(&event);
        // It goes on, so it isn't stopped or waiting any more.
        self.notices.withdraw_alarm(&about);
        match event.event {
            AgentEventKind::PostToolUse | AgentEventKind::PostToolUseFailure => {
                self.agents.active.insert(about, (now, event));
                return;
            }
            AgentEventKind::SessionStart
            | AgentEventKind::UserPromptSubmit
            | AgentEventKind::PreToolUse
            | AgentEventKind::PermissionRequest => return,
            AgentEventKind::Notification => {
                let tool = tool_asked_for(&self.agents.seen, index);
                let text = match (event.waits_for.as_deref(), &tool) {
                    (Some(crate::hook::PERMISSION), Some(tool)) => {
                        tr!(self.catalog, "agent-asks-to-run", "tool" => tool.as_str())
                    }
                    (Some(crate::hook::PERMISSION), None) => tr!(self.catalog, "agent-asks"),
                    _ => tr!(self.catalog, "agent-waiting"),
                };
                let notice = Notice {
                    strong: tool,
                    detail: Some(tr!(self.catalog, "agent-answer-there")),
                    waits_since: Some(event.ts),
                    ..Notice::alarm(event.agent, text)
                };
                self.notify(notice.by_ai().about(about));
                return;
            }
            AgentEventKind::SessionEnd
            | AgentEventKind::Stop
            | AgentEventKind::StopFailure
            | AgentEventKind::Interrupt => {}
        }

        // The turn is over: what the agent did is told as a whole.
        self.agents.active.remove(&about);
        self.notices.withdraw(notify::REVIEW);
        match event.event {
            AgentEventKind::Stop => {
                let before = &self.agents.seen[..index];
                let since = before
                    .iter()
                    .rfind(|e| e.is_of(&event) && e.event.closes_the_turn())
                    .map_or(0, |e| e.ts);
                self.notify_edits(history_dir, &event, since, true);
            }
            AgentEventKind::StopFailure => {
                let error = self.agent_error(event.error.as_deref().unwrap_or("unknown"));
                let text = tr!(
                    self.catalog,
                    "agent-stopped-on-error",
                    "error" => error
                );
                self.notify(Notice::error(event.agent, text).by_ai().about(about));
            }
            AgentEventKind::Interrupt => {
                let who = match event.by.as_deref() {
                    // You are there: you did it.
                    None | Some("user") => return,
                    Some("session") => tr!(self.catalog, "agent-stopped-by-session"),
                    Some("system") => tr!(self.catalog, "agent-stopped-by-hook"),
                    Some(other) => other.to_string(),
                };
                let text = tr!(
                    self.catalog,
                    "agent-stopped-by",
                    "who" => who
                );
                self.notify(Notice::info(event.agent, text).by_ai().about(about));
            }
            _ => {}
        }
    }

    /// An error's kind in words; one ae doesn't know, as it came.
    fn agent_error(&self, kind: &str) -> String {
        let key = format!("agent-error-{}", kind.replace('_', "-"));
        let text = self.catalog.get(&key);
        if text == key { kind.to_string() } else { text }
    }

    /// "finished · ● 6 hunks": those still to review, as `@ h` shows, in
    /// the files `event`'s session edited after `since`, up to `event`.
    /// With none to review, how many files. Nothing if it edited none.
    /// Only the hook says that it `finished`.
    fn notify_edits(&mut self, history_dir: &Path, event: &AgentEvent, since: u64, finished: bool) {
        let about = about(event);
        let told = self.agents.told_until.get(&about).copied();
        // A turn from before the oldest event kept has no start.
        let since = since
            .max(told.unwrap_or(0))
            .max(event.ts.saturating_sub(ae_history::KEPT_FOR));
        let author = Author::Ai {
            agent: event.agent.clone(),
            session: event.session.clone(),
        };
        let journal = ae_history::read_entries(&ae_history::journal_path(history_dir));
        let files: BTreeSet<String> = journal
            .unwrap_or_default()
            .into_iter()
            .filter(|edit| edit.author == author)
            .filter(|edit| edit.ts_end > since && edit.ts_start <= event.ts)
            .map(|edit| edit.file)
            .collect();
        if files.is_empty() {
            return;
        }
        let hunks = self.pending_review_hunks().map_or(0, |(_, hunks)| {
            hunks
                .iter()
                .filter(|hunk| files.contains(&hunk.file))
                .count()
        });
        let mut start = String::new();
        if finished {
            start = tr!(self.catalog, "agent-finished") + " · ";
        }
        let (text, on_desktop) = if hunks > 0 {
            let count = tr!(self.catalog, "agent-hunks", "count" => hunks);
            let to_review = tr!(self.catalog, "agent-hunks-to-review", "count" => hunks);
            (format!("● {count}"), to_review)
        } else {
            let count = tr!(self.catalog, "agent-files-changed", "count" => files.len());
            (count.clone(), count)
        };
        let place = self.where_edited(&files);
        let mut notice = Notice {
            on_desktop: Some(format!("{start}{on_desktop}\n{place}")),
            ..Notice::info(event.agent.clone(), start + text.as_str())
        };
        if hunks > 0 {
            notice = notice.action("review-open");
        }
        self.notify(notice.by_ai().about(about));
    }

    /// "nas · registry.rs, context.rs": the project and the first files'
    /// names.
    fn where_edited(&self, files: &BTreeSet<String>) -> String {
        let name = |path: &Path| {
            let name = path.file_name().unwrap_or(path.as_os_str());
            name.to_string_lossy().into_owned()
        };
        let mut names: Vec<String> = files
            .iter()
            .take(FILES_NAMED)
            .map(|file| name(Path::new(file)))
            .collect();
        if files.len() > FILES_NAMED {
            names.push("…".to_string());
        }
        let project = self.project_root().map(name);
        let parts = project.into_iter().chain([names.join(", ")]);
        parts.collect::<Vec<_>>().join(" · ")
    }

    /// Without the `Stop` hook nobody says when a turn ends: a while
    /// with no tool used does.
    fn tell_agents_gone_quiet(&mut self, history_dir: &Path, now: Instant) {
        let quiet: Vec<String> = self
            .agents
            .active
            .iter()
            .filter(|(_, (since, _))| now.saturating_duration_since(*since) >= FINISHED_AFTER)
            .map(|(about, _)| about.clone())
            .collect();
        if quiet.is_empty() {
            return;
        }
        let stop_tells = self.stop_hook_is_installed();
        for about in quiet {
            let Some((_, last)) = self.agents.active.remove(&about) else {
                continue;
            };
            if stop_tells {
                continue;
            }
            self.notices.withdraw(notify::REVIEW);
            let closed = self.agents.seen.iter().rfind(|event| {
                event.is_of(&last) && event.event.closes_the_turn() && event.ts <= last.ts
            });
            let since = closed.map_or(0, |event| event.ts);
            self.notify_edits(history_dir, &last, since, false);
            self.agents.told_until.insert(about, last.ts);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notices::Kind;
    use ae_history::clock;
    use ae_history::{Evidence, Journal, ProjectId};
    use ae_keys::Layout;
    use ae_text::Document;
    use std::path::PathBuf;
    use tempfile::TempDir;

    /// ae open on a project where an agent works.
    struct Desk {
        app: App,
        now: Instant,
        project: TempDir,
        state: TempDir,
    }

    impl Desk {
        fn new() -> Self {
            let project = tempfile::tempdir().unwrap();
            let state = tempfile::tempdir().unwrap();
            let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
            app.agents.installed = |_| vec!["PostToolUse", "Stop"];
            let id = ProjectId::discover(project.path()).unwrap();
            app.attach_project(id, state.path().to_path_buf());
            Desk {
                app,
                now: clock::now(),
                project,
                state,
            }
        }

        fn history(&self) -> PathBuf {
            self.app.history_dir().unwrap()
        }

        /// What Claude Code runs, with more fields than ae keeps.
        fn hook(&self, event: &str, session: &str, more: serde_json::Value) {
            let mut payload = serde_json::json!({
                "session_id": session,
                "cwd": self.project.path(),
                "message": "SECRET message",
                "error_details": "SECRET details",
                "last_assistant_message": "SECRET text",
            });
            let fields = more.as_object().unwrap().clone();
            payload.as_object_mut().unwrap().extend(fields);
            crate::hook::dispatch(event, &payload.to_string(), self.state.path()).unwrap();
        }

        fn plain_hook(&self, event: &str, session: &str) {
            self.hook(event, session, serde_json::json!({}));
        }

        fn edits(&self, session: &str, name: &str, text: &str) {
            let path = self.project.path().canonicalize().unwrap().join(name);
            let tool = serde_json::json!({
                "tool_name": "Write",
                "tool_use_id": format!("{session}-{name}-{}", text.len()),
                "tool_input": { "file_path": path },
            });
            self.hook("pre-tool-use", session, tool.clone());
            std::fs::write(&path, text).unwrap();
            self.hook("post-tool-use", session, tool);
        }

        /// An event at a given second, as if the hook had run then.
        fn event_at(&self, ts: u64, session: &str, event: AgentEventKind) {
            let event = AgentEvent {
                ts,
                agent: "claude-code".to_string(),
                session: session.to_string(),
                event,
                error: None,
                by: None,
                waits_for: None,
                tool: None,
            };
            ae_history::append_agent_event(&self.history(), &event).unwrap();
        }

        fn edit_at(&self, ts: u64, session: &str, file: &str) {
            let mut journal = Journal::open(&self.history()).unwrap();
            let author = Author::Ai {
                agent: "claude-code".to_string(),
                session: session.to_string(),
            };
            assert_eq!(Evidence::for_author(&author), Evidence::Confirmed);
            journal
                .record(ts, author, "hook-edit", file, 0, 0, "", "x")
                .unwrap();
            journal.flush(ts).unwrap();
            self.event_at(ts, session, AgentEventKind::PostToolUse);
        }

        fn check(&mut self) {
            self.app.check_agents(self.now);
        }

        fn shown(&mut self) -> Vec<(Kind, String)> {
            self.check();
            let (shown, _) = self.app.notices.on_screen(9, clock::now());
            let notices = shown.iter().map(|shown| &shown.message.notice);
            notices
                .map(|n| {
                    assert_eq!(n.source, "claude-code");
                    let key = n.action.map(|c| self.app.command_key_label(c));
                    let key = key.map(|key| format!(" · {key}")).unwrap_or_default();
                    (n.kind, format!("{}{key}", n.text))
                })
                .collect()
        }
    }

    /// The states that `events` leave `claude-code` in, at `now`.
    fn state_after(now: u64, events: &[(u64, &str, AgentEventKind, &str)]) -> Option<AgentState> {
        let desk = Desk::new();
        let _clock = clock::SetClock::at(std::time::UNIX_EPOCH + Duration::from_secs(now));
        for (ts, session, event, waits_for) in events {
            let event = AgentEvent {
                ts: *ts,
                agent: "claude-code".to_string(),
                session: session.to_string(),
                event: *event,
                error: None,
                by: None,
                waits_for: (!waits_for.is_empty()).then(|| waits_for.to_string()),
                tool: None,
            };
            ae_history::append_agent_event(&desk.history(), &event).unwrap();
        }
        let mut app = desk.app;
        app.start_watching_agents();
        let agents = app.agents_now();
        assert!(agents.len() <= 1, "one name for all its sessions");
        agents.first().map(|(_, state)| *state)
    }

    #[test]
    fn a_state_is_only_what_the_hooks_tell() {
        use AgentEventKind::*;
        use AgentState::*;
        let start = (1000, "a", SessionStart, "");
        let edit = (1001, "a", PostToolUse, "");
        let failed = (1002, "a", StopFailure, "");
        for (events, state) in [
            (vec![], None),
            (vec![start], Some(Idle)),
            (vec![start, (1001, "a", PreToolUse, "")], Some(Working)),
            (
                vec![start, (1001, "a", UserPromptSubmit, "")],
                Some(Working),
            ),
            (
                vec![
                    start,
                    (1001, "a", UserPromptSubmit, ""),
                    (1002, "a", Stop, ""),
                ],
                Some(Idle),
            ),
            // You allowed a command, and it ended or failed.
            (
                vec![
                    start,
                    (1001, "a", Notification, "permission_prompt"),
                    (1002, "a", PostToolUseFailure, ""),
                ],
                Some(Working),
            ),
            (vec![start, edit], Some(Working)),
            (vec![start, edit, (1002, "a", Stop, "")], Some(Idle)),
            (vec![start, edit, (1002, "a", Interrupt, "")], Some(Idle)),
            (vec![start, edit, (1002, "a", SessionEnd, "")], None),
            (
                vec![start, edit, (1002, "a", Notification, "permission_prompt")],
                Some(Asks),
            ),
            (
                vec![start, edit, (1002, "a", Notification, "idle_prompt")],
                Some(Idle),
            ),
            // Written before ae kept which: it could be either.
            (vec![start, edit, (1002, "a", Notification, "")], Some(Idle)),
            (vec![start, edit, failed], Some(Stopped)),
            (
                vec![start, failed, (1003, "a", Notification, "idle_prompt")],
                Some(Stopped),
            ),
            (
                vec![start, failed, (1003, "a", SessionEnd, "")],
                Some(Stopped),
            ),
            (
                vec![
                    start,
                    failed,
                    (1003, "a", SessionEnd, ""),
                    (1004, "b", SessionStart, ""),
                ],
                Some(Idle),
            ),
            (
                vec![start, failed, (1003, "a", PreToolUse, "")],
                Some(Working),
            ),
            // Of two sessions, the one that needs you more.
            (
                vec![start, edit, (1002, "b", Notification, "permission_prompt")],
                Some(Asks),
            ),
        ] {
            assert_eq!(state_after(1010, &events), state, "{events:?}");
        }
    }

    #[test]
    fn a_session_that_died_isnt_at_work_for_ever() {
        let events = [(1000, "a", AgentEventKind::PostToolUse, "")];
        assert_eq!(state_after(1599, &events), Some(AgentState::Working));
        assert_eq!(state_after(1600, &events), Some(AgentState::Idle));
        let day = ae_history::KEPT_FOR;
        assert_eq!(state_after(1000 + day, &events), Some(AgentState::Idle));
        assert_eq!(state_after(1001 + day, &events), None);
    }

    #[test]
    fn the_hook_keeps_which_notification_it_was() {
        let mut desk = Desk::new();
        for (kind, state) in [
            ("permission_prompt", AgentState::Asks),
            ("idle_prompt", AgentState::Idle),
        ] {
            let payload = serde_json::json!({ "notification_type": kind });
            desk.hook("notification", "s", payload);
            desk.check();
            assert_eq!(desk.app.agents_now(), [("claude-code", state)]);
        }
        let events = ae_history::read_agent_events(&desk.history()).unwrap();
        assert_eq!(events[0].waits_for.as_deref(), Some("permission_prompt"));
    }

    #[test]
    fn a_permission_says_for_which_tool_if_the_hook_does() {
        let mut desk = Desk::new();
        let of_tool = |kind: &str, tool: &str| {
            serde_json::json!({
                "notification_type": kind,
                "tool_name": tool,
                "tool_input": { "command": "SECRET" },
            })
        };
        let mcp = "mcp__some_very_long_server_name__and_its_own_long_tool_name";
        for (kind, tool, text) in [
            (
                "permission_prompt",
                "Bash",
                "asks for permission to run Bash",
            ),
            (
                "permission_prompt",
                mcp,
                &format!("asks for permission to run {mcp}"),
            ),
            ("permission_prompt", "SECRET words", "asks for permission"),
            ("idle_prompt", "Bash", "is waiting for you"),
        ] {
            desk.hook("notification", "s", of_tool(kind, tool));
            assert_eq!(desk.shown(), [alarm(text)]);
            let notice = &desk.app.message_history().last().unwrap().notice;
            let detail = Some("answer in its own terminal");
            assert_eq!(notice.detail.as_deref(), detail);
            assert!(notice.waits_since.is_some());
        }
        let kept = std::fs::read_to_string(ae_history::agent_events_path(&desk.history())).unwrap();
        assert!(!kept.contains("SECRET"), "{kept}");
    }

    /// As Claude Code does it: the request has the tool's name, and the
    /// notification that comes later doesn't.
    #[test]
    fn a_permission_is_for_the_tool_of_the_request_before_it() {
        let ran = ("post-tool-use", "Read");
        let ask = |tool| ("permission-request", tool);
        for (before, tool) in [
            (vec![], None),
            (vec![ask("Bash")], Some("Bash")),
            // Answered before a notification came.
            (vec![ask("Bash"), ran, ask("WebFetch")], Some("WebFetch")),
            (vec![ask("Bash"), ran], Some("Bash")),
            (vec![ask("Bash"), ask("Bash")], Some("Bash")),
            // Several at once: no event says which one it shows.
            (vec![ask("Bash"), ask("WebFetch")], None),
            (vec![ask("SECRET words")], None),
            // Of a turn before.
            (vec![ask("Bash"), ("stop", "")], None),
            (vec![ask("Bash"), ("user-prompt-submit", "")], None),
        ] {
            let mut desk = Desk::new();
            for (event, tool) in &before {
                let payload = serde_json::json!({
                    "tool_name": tool,
                    "tool_use_id": "t",
                    "prompt": "go",
                    "tool_input": { "command": "SECRET" },
                });
                desk.hook(event, "s", payload);
            }
            desk.hook(
                "permission-request",
                "other",
                serde_json::json!({ "tool_name": "Edit" }),
            );
            let asks = serde_json::json!({ "notification_type": "permission_prompt" });
            desk.hook("notification", "s", asks);
            let text = match tool {
                Some(tool) => format!("asks for permission to run {tool}"),
                None => "asks for permission".to_string(),
            };
            assert!(desk.shown().contains(&alarm(&text)), "{before:?}");
            let notice = &desk.app.message_history().last().unwrap().notice;
            assert_eq!(notice.strong.as_deref(), tool, "{before:?}");
            let events = ae_history::agent_events_path(&desk.history());
            let kept = std::fs::read_to_string(events).unwrap();
            assert!(!kept.contains("SECRET"), "{kept}");
        }
    }

    /// It only names the tool: the state and the alarms are as without it.
    #[test]
    fn a_permission_request_alone_changes_nothing() {
        let mut desk = Desk::new();
        let bash = serde_json::json!({ "tool_name": "Bash" });
        desk.hook("permission-request", "s", bash.clone());
        assert_eq!(desk.shown(), []);
        assert_eq!(desk.app.agents_now(), []);

        desk.hook(
            "user-prompt-submit",
            "s",
            serde_json::json!({ "prompt": "go" }),
        );
        desk.hook("permission-request", "s", bash.clone());
        assert_eq!(desk.shown(), []);
        let working = [("claude-code", AgentState::Working)];
        assert_eq!(desk.app.agents_now(), working);

        let asks = serde_json::json!({ "notification_type": "permission_prompt" });
        desk.hook("notification", "s", asks);
        desk.hook("permission-request", "s", bash);
        assert_eq!(desk.shown(), [alarm("asks for permission to run Bash")]);
        assert_eq!(desk.app.agents_now(), [("claude-code", AgentState::Asks)]);
    }

    #[test]
    fn the_desktop_says_where_the_agent_worked() {
        let mut desk = Desk::new();
        desk.app.notices.set_focused(false, desk.now);
        for file in ["/p/a.rs", "/p/b.rs", "/p/c.rs", "/p/d.rs"] {
            desk.edit_at(10, "s", file);
        }
        desk.event_at(11, "s", AgentEventKind::Stop);
        desk.check();
        let project = desk.app.project_root().unwrap().file_name().unwrap();
        let project = project.to_str().unwrap();
        let text = format!("finished · 4 files changed\n{project} · a.rs, b.rs, c.rs, …");
        let told = desk.app.notices.take_desktop();
        let [crate::desktop::Desktop::Show { title, body, .. }] = told.as_slice() else {
            panic!("one: {told:?}");
        };
        assert_eq!((title.as_str(), body), ("◆ claude-code", &text));
    }

    fn info(text: &str) -> (Kind, String) {
        (Kind::Info, text.to_string())
    }

    fn alarm(text: &str) -> (Kind, String) {
        (Kind::Alarm, text.to_string())
    }

    #[test]
    fn a_turn_that_edited_is_told_when_it_ends_and_one_that_didnt_isnt() {
        let mut desk = Desk::new();
        for name in ["a.txt", "b.txt"] {
            std::fs::write(desk.project.path().join(name), "one\n").unwrap();
        }
        desk.plain_hook("session-start", "s");
        desk.plain_hook("stop", "s");
        assert_eq!(desk.shown(), [], "only talk");

        desk.edits("s", "a.txt", "ONE\n");
        desk.edits("s", "b.txt", "one\ntwo\n");
        assert_eq!(desk.shown(), [], "not over yet");
        // The Stop before was in this same second.
        ae_history::drop_old_agent_events(&desk.history(), u64::MAX).unwrap();
        desk.plain_hook("stop", "s");
        assert_eq!(desk.shown(), [info("finished · ● 2 hunks · @ h")]);
    }

    #[test]
    fn a_pruning_is_one_line_already_read_and_no_notification() {
        let mut desk = Desk::new();
        for ts in 0..23 {
            let you = Author::User;
            ae_history::create_checkpoint(&desk.history(), "cp", you, ts, true, &[]).unwrap();
        }
        ae_history::prune(&desk.history()).unwrap();
        assert_eq!(desk.shown(), [], "nothing on the screen");
        desk.check();

        let [line] = desk.app.message_history() else {
            panic!("one line: {:?}", desk.app.message_history());
        };
        assert!(line.read);
        assert_eq!(
            (line.notice.source.as_str(), line.notice.kind),
            ("history", Kind::Info)
        );
        let text = &line.notice.text;
        assert!(text.starts_with("history pruned: "), "{text}");
        assert!(text.ends_with(" freed, 3 old checkpoints gone"), "{text}");
    }

    #[test]
    fn a_pruning_from_before_ae_opened_isnt_told() {
        let mut desk = Desk::new();
        for ts in 0..23 {
            let you = Author::User;
            ae_history::create_checkpoint(&desk.history(), "cp", you, ts, true, &[]).unwrap();
        }
        ae_history::prune(&desk.history()).unwrap();
        desk.app.start_watching_agents();
        desk.check();
        assert_eq!(desk.app.message_history(), []);
    }

    #[test]
    fn what_happened_before_ae_opened_is_not_news() {
        let mut desk = Desk::new();
        desk.plain_hook("notification", "s");
        desk.event_at(1, "s", AgentEventKind::Notification);
        desk.app.start_watching_agents();
        assert_eq!(desk.shown(), []);
        desk.event_at(2, "s", AgentEventKind::Notification);
        assert_eq!(desk.shown().len(), 1);
    }

    #[test]
    fn an_error_is_an_alarm_until_the_same_session_goes_on() {
        let mut desk = Desk::new();
        let error = |kind: &str| serde_json::json!({ "error": kind });
        desk.hook("stop-failure", "one", error("rate_limit"));
        desk.hook("stop-failure", "two", error("solar_flare"));
        let one = alarm("stopped: rate limit");
        let two = alarm("stopped: solar_flare");
        assert_eq!(desk.shown(), [two.clone(), one]);
        let bash = serde_json::json!({ "tool_name": "Bash", "tool_use_id": "t" });
        desk.hook("pre-tool-use", "one", bash);
        assert_eq!(desk.shown(), [two]);
        desk.plain_hook("session-end", "two");
        assert_eq!(desk.shown(), []);
    }

    #[test]
    fn waiting_is_an_alarm_only_for_the_types_that_wait() {
        let mut desk = Desk::new();
        let of_type = |kind: &str| serde_json::json!({ "notification_type": kind });
        for kind in ["auth_success", "agent_completed"] {
            desk.hook("notification", "s", of_type(kind));
        }
        desk.plain_hook("notification", "s");
        assert_eq!(desk.shown(), []);
        for kind in crate::hook::WAITING {
            desk.hook("notification", "s", of_type(kind));
            let text = match kind {
                "permission_prompt" => "asks for permission",
                _ => "is waiting for you",
            };
            assert_eq!(desk.shown(), [alarm(text)]);
            desk.edits("s", "a.txt", kind);
            assert_eq!(desk.shown(), [], "{kind}: answered");
        }
    }

    /// What a permission is asked for is often no edit.
    #[test]
    fn a_command_you_allowed_answers_the_alarm_too() {
        let mut desk = Desk::new();
        let asks = serde_json::json!({ "notification_type": "permission_prompt" });
        for event in ["post-tool-use", "post-tool-use-failure"] {
            desk.hook("notification", "s", asks.clone());
            assert_eq!(desk.shown(), [alarm("asks for permission")]);
            assert_eq!(desk.app.agents_now(), [("claude-code", AgentState::Asks)]);
            let bash = serde_json::json!({
                "tool_name": "Bash",
                "tool_use_id": "t",
                "tool_input": { "command": "SECRET" },
            });
            desk.hook(event, "s", bash);
            assert_eq!(desk.shown(), [], "{event}");
            assert_eq!(
                desk.app.agents_now(),
                [("claude-code", AgentState::Working)]
            );
        }
        assert!(!ae_history::journal_path(&desk.history()).exists());
    }

    #[test]
    fn an_interrupted_turn_is_silent_and_its_edits_arent_the_next_ones() {
        let mut desk = Desk::new();
        desk.edit_at(10, "s", "/a");
        desk.edit_at(11, "s", "/b");
        desk.event_at(12, "s", AgentEventKind::Interrupt);
        assert_eq!(desk.shown(), []);
        desk.edit_at(20, "s", "/c");
        desk.edit_at(20, "other session", "/d");
        desk.event_at(21, "s", AgentEventKind::Stop);
        assert_eq!(desk.shown(), [info("finished · 1 file changed")]);
    }

    #[test]
    fn a_turn_someone_else_stopped_says_who() {
        let mut desk = Desk::new();
        for (source, who) in [
            ("session", "another session"),
            ("system", "a hook"),
            ("gremlin", "gremlin"),
        ] {
            let by = serde_json::json!({ "source": source, "reason": "stop" });
            desk.hook("interrupt", "s", by);
            let text = format!("was stopped by {who}");
            assert_eq!(desk.shown(), [info(&text)]);
        }
        desk.app.dismiss_notifications();
        desk.hook("interrupt", "s", serde_json::json!({ "source": "user" }));
        desk.plain_hook("interrupt", "s");
        assert_eq!(desk.shown(), [], "you, or nobody said");
    }

    #[test]
    fn after_an_error_the_next_turn_counts_both() {
        let mut desk = Desk::new();
        desk.edit_at(10, "s", "/a");
        desk.event_at(12, "s", AgentEventKind::StopFailure);
        desk.edit_at(20, "s", "/b");
        desk.edit_at(21, "s", "/b");
        desk.event_at(22, "s", AgentEventKind::Stop);
        assert_eq!(desk.shown(), [info("finished · 2 files changed")]);
    }

    #[test]
    fn without_the_stop_hook_thirty_quiet_seconds_end_the_turn() {
        let mut desk = Desk::new();
        desk.app.agents.installed = |_| vec!["SessionStart", "PreToolUse", "PostToolUse"];
        desk.edit_at(10, "s", "/a");
        desk.check();
        desk.now += Duration::from_secs(29);
        desk.edit_at(39, "s", "/b");
        desk.check();
        desk.now += Duration::from_secs(29);
        assert_eq!(desk.shown(), [], "it went on at 29");
        desk.now += Duration::from_secs(1);
        assert_eq!(desk.shown(), [info("2 files changed")]);
        desk.edit_at(90, "s", "/c");
        desk.check();
        desk.now += Duration::from_secs(30);
        assert_eq!(desk.shown(), [info("1 file changed")], "since then");

        let mut with_stop = Desk::new();
        with_stop.edit_at(10, "s", "/a");
        with_stop.check();
        with_stop.now += Duration::from_secs(600);
        assert_eq!(with_stop.shown(), [], "a long command; Stop will tell");
    }

    #[test]
    fn the_end_of_the_turn_takes_the_reviews_update_with_it() {
        let mut desk = Desk::new();
        desk.app.notify_review_update(1);
        desk.edit_at(10, "s", "/a");
        desk.event_at(11, "s", AgentEventKind::Stop);
        assert_eq!(desk.shown(), [info("finished · 1 file changed")]);
    }

    #[test]
    fn nothing_that_was_said_is_ever_in_the_events() {
        let desk = Desk::new();
        for event in ["session-start", "stop", "interrupt", "session-end"] {
            desk.plain_hook(event, "s");
        }
        let prompt = serde_json::json!({ "prompt": "SECRET" });
        desk.hook("user-prompt-submit", "s", prompt);
        desk.edits("s", "SECRET.txt", "SECRET");
        let waiting = serde_json::json!({ "notification_type": "idle_prompt" });
        desk.hook("notification", "s", waiting);
        let sentence = "SECRET: a sentence in the kind's place";
        desk.hook(
            "stop-failure",
            "s",
            serde_json::json!({ "error": sentence }),
        );
        desk.hook("interrupt", "s", serde_json::json!({ "source": sentence }));
        let kept = std::fs::read_to_string(ae_history::agent_events_path(&desk.history())).unwrap();
        assert_eq!(kept.lines().count(), 10);
        assert!(!kept.contains("SECRET"), "{kept}");
    }

    #[test]
    fn every_known_error_has_words_in_both_languages() {
        let known = [
            "rate_limit",
            "authentication_failed",
            "oauth_org_not_allowed",
            "account_on_hold",
            "billing_error",
            "invalid_request",
            "model_not_found",
            "server_error",
            "max_output_tokens",
            "cloud_credential_error",
            "unknown",
        ];
        for language in ["en", "pt-BR"] {
            let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
            app.attach_catalog(ae_translations::Catalog::load(language, None).0);
            for kind in known {
                assert_ne!(app.agent_error(kind), kind, "{language}");
            }
        }
    }
}

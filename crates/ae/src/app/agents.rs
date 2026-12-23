//! An agent finished, stopped, or waits for you: what its hooks tell
//! (`ae_history::AgentEvent`) becomes notifications
//! (docs/decisions/0026-placement-notifications-scratchpad.md §3, "The AI
//! finished, stopped, or waits for you").

use std::collections::{BTreeSet, HashMap};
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

/// What ae has read of the agents' events.
pub(super) struct Agents {
    /// The whole file, at the last reading.
    seen: Vec<AgentEvent>,
    stat: Option<(SystemTime, u64)>,
    /// The last edit of each session still in a turn, and when ae saw
    /// it.
    editing: HashMap<String, (Instant, AgentEvent)>,
    /// Up to when a session's edits were told without a `Stop`.
    told_until: HashMap<String, u64>,
    /// The last pruning of the history, which a session start does.
    pruned: Option<LastPrune>,
    /// The events of the hooks installed for a project.
    installed: fn(&Path) -> Vec<&'static str>,
}

impl Default for Agents {
    fn default() -> Self {
        Agents {
            seen: Vec::new(),
            stat: None,
            editing: HashMap::new(),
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
        }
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
            self.notices.note(notify::HISTORY, text, notify::clock());
        }
        self.agents.pruned = last;
    }

    fn agent_did(&mut self, history_dir: &Path, index: usize, now: Instant) {
        let event = self.agents.seen[index].clone();
        let about = about(&event);
        // It goes on, so it isn't stopped or waiting any more.
        self.notices.withdraw_alarm(&about);
        match event.event {
            AgentEventKind::PostToolUse => {
                self.agents.editing.insert(about, (now, event));
                return;
            }
            AgentEventKind::SessionStart | AgentEventKind::PreToolUse => return,
            AgentEventKind::Notification => {
                let text = tr!(self.catalog, "agent-waiting", "agent" => event.agent.as_str());
                self.notify(Notice::alarm(event.agent, text).by_ai().about(about));
                return;
            }
            AgentEventKind::SessionEnd
            | AgentEventKind::Stop
            | AgentEventKind::StopFailure
            | AgentEventKind::Interrupt => {}
        }

        // The turn is over: what the agent did is told as a whole.
        self.agents.editing.remove(&about);
        self.notices.withdraw(notify::REVIEW);
        match event.event {
            AgentEventKind::Stop => {
                let before = &self.agents.seen[..index];
                let since = before
                    .iter()
                    .rfind(|e| e.is_of(&event) && e.event.closes_the_turn())
                    .map_or(0, |e| e.ts);
                self.notify_edits(history_dir, &event, since);
            }
            AgentEventKind::StopFailure => {
                let error = self.agent_error(event.error.as_deref().unwrap_or("unknown"));
                let text = tr!(
                    self.catalog,
                    "agent-stopped-on-error",
                    "agent" => event.agent.as_str(),
                    "error" => error
                );
                self.notify(Notice::alarm(event.agent, text).by_ai().about(about));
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
                    "agent" => event.agent.as_str(),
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

    /// "4 files changed, 6 hunks": the files `event`'s session edited
    /// after `since`, up to `event`, and the hunks in them still to
    /// review, as `@ h` shows. Nothing if it edited none.
    fn notify_edits(&mut self, history_dir: &Path, event: &AgentEvent, since: u64) {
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
        let mut text = tr!(self.catalog, "agent-files-changed", "count" => files.len());
        if hunks > 0 {
            let hunks = tr!(self.catalog, "agent-hunks", "count" => hunks);
            text = format!("{text}, {hunks}");
        }
        let mut notice = Notice::info(event.agent.clone(), text).by_ai().about(about);
        if hunks > 0 {
            notice = notice.action("review-open");
        }
        self.notify(notice);
    }

    /// Without the `Stop` hook nobody says when a turn ends: a while
    /// with no new edit does.
    fn tell_agents_gone_quiet(&mut self, history_dir: &Path, now: Instant) {
        let quiet: Vec<String> = self
            .agents
            .editing
            .iter()
            .filter(|(_, (since, _))| now.saturating_duration_since(*since) >= FINISHED_AFTER)
            .map(|(about, _)| about.clone())
            .collect();
        if quiet.is_empty() {
            return;
        }
        let stop_tells = self
            .project_root()
            .is_some_and(|root| (self.agents.installed)(root).contains(&"Stop"));
        for about in quiet {
            let Some((_, last_edit)) = self.agents.editing.remove(&about) else {
                continue;
            };
            if stop_tells {
                continue;
            }
            self.notices.withdraw(notify::REVIEW);
            let closed = self.agents.seen.iter().rfind(|event| {
                event.is_of(&last_edit) && event.event.closes_the_turn() && event.ts <= last_edit.ts
            });
            let since = closed.map_or(0, |event| event.ts);
            self.notify_edits(history_dir, &last_edit, since);
            self.agents.told_until.insert(about, last_edit.ts);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notices::Kind;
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
                now: Instant::now(),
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
            let (shown, _) = self.app.notices.on_screen(9, Instant::now());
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
        assert_eq!(desk.shown(), [info("2 files changed, 2 hunks · @ h")]);
    }

    #[test]
    fn a_pruning_is_one_line_already_read_and_no_notification() {
        let mut desk = Desk::new();
        for ts in 0..23 {
            let you = Author::User;
            ae_history::create_checkpoint(&desk.history(), "cp", you, ts, true, &[]).unwrap();
        }
        let payload = serde_json::json!({ "session_id": "s", "cwd": desk.project.path() });
        let prune = || crate::hook::prune_project(&payload.to_string(), desk.state.path());
        assert!(prune().unwrap().is_some());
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
        let one = alarm("claude-code stopped: rate limit");
        let two = alarm("claude-code stopped: solar_flare");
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
            assert_eq!(desk.shown(), [alarm("claude-code is waiting for you")]);
            desk.edits("s", "a.txt", kind);
            assert_eq!(desk.shown(), [], "{kind}: answered");
        }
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
        assert_eq!(desk.shown(), [info("1 file changed")]);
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
            let text = format!("claude-code was stopped by {who}");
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
        assert_eq!(desk.shown(), [info("2 files changed")]);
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
        assert_eq!(desk.shown(), [info("1 file changed")]);
    }

    #[test]
    fn nothing_that_was_said_is_ever_kept() {
        let desk = Desk::new();
        for event in ["session-start", "stop", "interrupt", "session-end"] {
            desk.plain_hook(event, "s");
        }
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
        assert_eq!(kept.lines().count(), 9);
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

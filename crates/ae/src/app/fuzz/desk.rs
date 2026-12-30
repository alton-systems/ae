//! ae open on a project in a folder of its own, with no terminal: what
//! `main::run` does with an event, done here with an [`Action`] and a
//! clock that only the actions move.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use ae_history::ProjectId;
use ae_history::clock::{self, SetClock};
use ae_keys::Layout;
use ae_text::Document;
use ratatui::Terminal;
use ratatui::backend::{Backend as _, TestBackend};
use ratatui::crossterm::event::{KeyCode, KeyEvent};

use super::action::{Action, AgentStep, Page, Start};
use super::generate::{FILES, IN_NO_FOLDER};
use super::invariants::{self, Broken, HistoryWatch, Typing, Writers};
use super::{Told, Way, real_now};
use crate::agent_terminal::tests::Fake;
use crate::app::{App, HOOK_WAIT, PromptKind, SystemAction, is_yes, synthesize_key_event};
use crate::list::Opened;
use crate::notices::Notice;
use crate::pace::Checks;

/// When every run starts, in seconds since the Unix epoch, and how far
/// into that second.
const START: Duration = Duration::from_millis(1_790_000_000_250);

/// How long each part of a run took, for the report.
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct Times {
    pub act: Duration,
    pub draw: Duration,
    pub check: Duration,
}

/// An edit whose hook after hasn't run.
struct Begun {
    session: String,
    /// The hook's own name for it.
    id: String,
    file: String,
    text: String,
    written: Instant,
}

/// What a session was asked.
#[derive(Default)]
struct Turn {
    /// Its turn's id, while there is one and after.
    id: Option<String>,
    open: bool,
}

pub struct Desk {
    pub app: App,
    root: PathBuf,
    start: Start,
    clock: SetClock,
    checks: Checks,
    terminal: Terminal<TestBackend>,
    way: Way,
    /// The list that was open before the last step.
    pub(super) list_before: Option<Opened>,
    /// What stands for tmux, Kitty and i3.
    pub(super) programs: Arc<Fake>,
    /// The sessions `@ a` could go to before the last step.
    pub(super) may_go_to: Vec<String>,
    /// The folder that isn't there was, before the last step, or that step
    /// says yes to creating it.
    pub(super) folder_allowed: bool,
    begun: Vec<Begun>,
    turns: HashMap<String, Turn>,
    /// How many prompts there were, for a text of its own each.
    prompts: u32,
    /// How many edits the agents' hooks heard of, for a name of its own
    /// each.
    edits: u32,
    /// How many files the outside wrote, for a time of its own each.
    writes: u32,
    pub(super) writers: Writers,
    pub(super) history: HistoryWatch,
    pub times: Times,
}

impl Desk {
    /// Everything of the run is under `root`, which is emptied first.
    pub fn new(root: &Path, start: &Start, way: Way) -> Self {
        for part in ["project", "state", "config"] {
            empty(&root.join(part));
        }
        let project = root.join("project");
        // So that the project is this folder, whatever is above it.
        fs::create_dir(project.join(".git")).unwrap();
        fs::create_dir(project.join("sub")).unwrap();
        fs::write(root.join("config/config.toml"), &start.config).unwrap();
        let clock = SetClock::at(UNIX_EPOCH + START);
        for (file, text) in [
            (FILES[0], "foo bar\nline two\n\nfoo 漢字 foo\n\tlast line"),
            (
                FILES[1],
                "# Title\n\n- a long item in a list, long enough to be broken in two or three lines by the edge of the window\n",
            ),
            (FILES[2], "fn main() {\n    let foo = \"bar\";\r\n}\n"),
        ] {
            fs::write(project.join(file), text).unwrap();
        }

        // One session's terminal is found, and the other's isn't.
        let programs = Arc::new(Fake::where_work(&["kitty"]));
        let mut desk = Desk {
            app: open(root, start, way, &programs),
            programs,
            may_go_to: Vec::new(),
            folder_allowed: false,
            root: root.to_path_buf(),
            start: start.clone(),
            clock,
            checks: Checks::every(crate::EXTERNAL_CHANGE_CHECK_INTERVAL, clock::now()),
            terminal: Terminal::new(TestBackend::new(start.width, start.height)).unwrap(),
            way,
            list_before: None,
            begun: Vec::new(),
            turns: HashMap::new(),
            prompts: 0,
            edits: 0,
            writes: 0,
            writers: Writers::default(),
            history: HistoryWatch::default(),
            times: Times::default(),
        };
        desk.draw();
        desk
    }

    pub fn project(&self) -> PathBuf {
        self.root.join("project")
    }

    /// The folder of [`IN_NO_FOLDER`].
    pub(super) fn no_folder(&self) -> PathBuf {
        let file = self.project().join(IN_NO_FOLDER);
        file.parent().unwrap().to_path_buf()
    }

    /// `action` answers yes to creating a folder.
    fn says_yes(&self, action: &Action) -> bool {
        let prompt = self.app.prompt.as_ref();
        matches!(action, Action::Key(name) if event(name).code == KeyCode::Enter)
            && prompt.is_some_and(|prompt| {
                prompt.kind == PromptKind::CreateFolder && is_yes(&prompt.input)
            })
    }

    fn state(&self) -> PathBuf {
        self.root.join("state")
    }

    pub fn history_dir(&self) -> PathBuf {
        self.app.history_dir().expect("a project")
    }

    /// A list, or anything else that takes every key, is over the
    /// windows.
    pub fn list_open(&self) -> bool {
        let app = &self.app;
        app.overlay.is_some()
            || app.palette.is_some()
            || app.file_selector.is_some()
            || app.pick_list.is_some()
            || app.checkpoint_picker.is_some()
            || app.config_picker.is_some()
    }

    /// A line of text takes the keys.
    pub fn line_open(&self) -> bool {
        let app = &self.app;
        app.command_line.is_some()
            || app.prompt.is_some()
            || app.replace_prompt.is_some()
            || app.is_typing_a_number()
    }

    /// One turn of the event loop, then every invariant, in the first pass.
    pub fn step(&mut self, action: &Action) -> Result<(), Broken> {
        let started = real_now();
        self.mute();
        self.list_before = self.app.list_room.opened();
        self.may_go_to = invariants::who_waits(&self.app);
        self.folder_allowed = self.no_folder().exists() || self.says_yes(action);
        let acted = self.act(action);
        self.stay_inside();
        self.give_up_on_hooks();
        self.go_on();
        self.times.act += real_now() - started;
        acted?;
        self.draw();
        if self.way != Way::First {
            return Ok(());
        }
        let started = real_now();
        let checked = invariants::check(self);
        self.times.check += real_now() - started;
        checked
    }

    /// The end of the run: what was still in memory is written.
    pub fn finish(&mut self) -> Result<(), Broken> {
        self.app.flush_history();
        // What is counted from the history is counted at each drawing.
        self.draw();
        match self.way {
            Way::First => invariants::check(self),
            _ => Ok(()),
        }
    }

    /// The edits ae may journal as nobody's before their hook comes: it
    /// waited long enough, or you saved over them.
    fn give_up_on_hooks(&mut self) {
        for edit in &self.begun {
            let on_disk = fs::read_to_string(self.project().join(&edit.file));
            if clock::now() - edit.written >= HOOK_WAIT || on_disk.ok() != Some(edit.text.clone()) {
                self.writers.may_be(&edit.text, None);
            }
        }
    }

    /// `text` is about to be left in `file`: an edit there whose hook is
    /// still to come takes it for its own.
    fn write_over_begun(&mut self, file: &str, text: &str) {
        for edit in self.begun.iter().filter(|edit| edit.file == file) {
            self.writers.may_be(text, Some(&edit.session));
            self.writers.may_be(&edit.text, None);
        }
    }

    fn mute(&mut self) {
        if self.way == Way::Muted {
            self.app.notices.forget_live();
        }
        // The one answer about the notifications themselves: on a small
        // screen its row changes what there is room for.
        // So is where `@ a` went: to the newest one on the screen.
        let about_them = ["notice-none", "agent-none-waits", "agent-terminal-unknown"];
        let said = self.app.status_message();
        if about_them
            .iter()
            .any(|key| said == Some(self.app.catalog.get(key).as_str()))
        {
            self.app.status_message = None;
        }
    }

    fn act(&mut self, action: &Action) -> Result<(), Broken> {
        match action {
            Action::Key(name) => {
                let key = event(name);
                let typing = Typing::of(&self.app, key);
                self.app.handle_key(key);
                if let Some(typing) = typing {
                    typing.check(&self.app)?;
                }
            }
            Action::Paste(text) => self.app.handle_paste(text.clone()),
            Action::Resize(width, height) => {
                self.terminal.backend_mut().resize(*width, *height);
            }
            Action::Focus(true) => self.app.handle_focus_gained(),
            Action::Focus(false) => self.app.handle_focus_lost(),
            Action::Wait(millis) => self.wait(Duration::from_millis(*millis)),
            Action::NextSecond => {
                let into = clock::system_now().duration_since(UNIX_EPOCH).unwrap();
                let into = Duration::from_nanos(u64::from(into.subsec_nanos()));
                self.wait(Duration::from_secs(1) - into);
            }
            Action::Agent { session, does } => self.agent(session, does),
            Action::Disk { file, text } => {
                self.writers
                    .wrote(&self.project().join(file), text.as_deref(), None);
                self.write_over_begun(file, text.as_deref().unwrap_or_default());
                match text {
                    Some(text) => self.write(file, text.as_bytes()),
                    None => {
                        let _ = fs::remove_file(self.project().join(file));
                    }
                }
            }
            Action::Config { project, text } => {
                let path = match project {
                    true => ae_config::project_config_path(&self.project()),
                    false => self.root.join("config/config.toml"),
                };
                match text {
                    Some(text) => {
                        fs::create_dir_all(path.parent().unwrap()).unwrap();
                        self.write_at(&path, text.as_bytes());
                    }
                    None => {
                        let _ = fs::remove_file(path);
                    }
                }
            }
            Action::DiskBinary(file) => self.write(file, b"\xff\xfe\x00 not text"),
            Action::Commit => {
                for file in FILES {
                    let path = self.project().join(file);
                    let text = fs::read_to_string(&path).ok();
                    self.app.set_last_commit(&path, text.as_deref());
                }
            }
            Action::Notify { .. } if self.way == Way::Muted => {}
            Action::Notify {
                alarm,
                error,
                ai,
                text,
                action,
            } => {
                let mut notice = Notice::info("fuzz", text.clone());
                if *alarm {
                    notice = Notice::alarm("fuzz", text.clone());
                    notice.error = *error;
                }
                notice.ai = *ai;
                match action.as_deref() {
                    Some("review-open") => notice = notice.action("review-open"),
                    Some(_) => notice = notice.action("reload-buffer"),
                    None => {}
                }
                self.app.notify(notice);
            }
            Action::OpenAndClose(page) => return self.open_and_close(*page),
        }
        Ok(())
    }

    /// A path typed by chance must not reach the files of whoever runs
    /// this: one that leaves the run's folder is never opened or saved.
    fn stay_inside(&mut self) {
        let leaves = |typed: &str| {
            let path = Path::new(typed.trim());
            typed.contains("..") || (path.is_absolute() && !path.starts_with(&self.root))
        };
        if self.app.prompt.as_ref().is_some_and(|p| leaves(&p.input)) {
            self.app.prompt = None;
        }
        if self
            .app
            .file_selector
            .as_ref()
            .is_some_and(|l| leaves(&l.query))
        {
            self.app.file_selector = None;
        }
    }

    fn wait(&mut self, time: Duration) {
        self.clock.advance(time);
        self.app.poll_replace_preview();
    }

    /// What the loop does after every event.
    fn go_on(&mut self) {
        // The scan runs on a thread, so its results come when they come:
        // all of them are waited for, or no run would be the same twice.
        while self.app.file_selector_is_scanning() {
            self.app.poll_file_selector();
            std::thread::yield_now();
        }
        while self.app.is_going_to_agent() {
            self.app.poll_going_to_agent();
            std::thread::yield_now();
        }
        self.mute();
        if self.checks.due(clock::now()) {
            crate::periodic_checks(&mut self.app, clock::now());
        }
        self.app.notices.take_desktop();
        self.app.pending_clipboard_write = None;
        if self.app.pending_paste {
            self.app.apply_pending_paste();
        }
        if self.app.should_quit {
            // Opened again, on the same project and history.
            self.app = open(&self.root, &self.start, self.way, &self.programs);
        }
        self.history.keep_the_time(&self.history_dir());
    }

    pub(super) fn draw(&mut self) {
        let started = real_now();
        self.mute();
        self.terminal
            .draw(|frame| crate::ui::draw(frame, &mut self.app))
            .unwrap();
        self.times.draw += real_now() - started;
    }

    /// All that is seen of the screen: its text, its colours and where the
    /// cursor is.
    pub(super) fn screen(&mut self) -> Told {
        let backend = self.terminal.backend_mut();
        let cursor = backend.get_cursor_position().unwrap();
        let cells = &backend.buffer().content;
        // Only where they change.
        let mut colours = String::new();
        let mut last = None;
        for (at, cell) in cells.iter().enumerate() {
            let looks = (cell.fg, cell.bg, cell.modifier);
            if last != Some(looks) {
                write!(colours, "{at}: {looks:?} ").unwrap();
                last = Some(looks);
            }
        }
        vec![
            ("the screen", self.rows().join("\n")),
            ("the colours", colours),
            ("the cursor", format!("{cursor:?}")),
        ]
    }

    /// The screen, as it was last drawn.
    pub(super) fn rows(&self) -> Vec<String> {
        let buffer = self.terminal.backend().buffer();
        let width = usize::from(buffer.area.width).max(1);
        let rows = buffer.content.chunks(width);
        rows.map(|row| row.iter().map(|cell| cell.symbol()).collect())
            .collect()
    }

    /// Writes from outside ae. Each has its own time, or two in a row
    /// could look like one to ae only when the disk is quick.
    fn write(&mut self, file: &str, text: &[u8]) {
        self.write_at(&self.project().join(file), text);
    }

    fn write_at(&mut self, path: &Path, text: &[u8]) {
        fs::write(path, text).unwrap();
        self.writes += 1;
        let time = clock::system_now() + Duration::from_nanos(u64::from(self.writes));
        File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.set_modified(time))
            .unwrap();
    }

    fn agent(&mut self, session: &str, does: &AgentStep) {
        let nothing = serde_json::json!({});
        let ends = matches!(
            does,
            AgentStep::Stop
                | AgentStep::StopFailure
                | AgentStep::Interrupt(_)
                | AgentStep::SessionStart
                | AgentStep::SessionEnd
        );
        if ends && let Some(turn) = self.turns.get_mut(session) {
            turn.open = false;
        }
        match does {
            AgentStep::SessionStart => {
                self.hook("session-start", session, nothing);
                // What `hook::run` does next, not in another process.
                let history_dir = self.history_dir();
                if ae_history::claim_daily_prune(&history_dir, ae_history::now_unix()).unwrap() {
                    ae_history::prune(&history_dir).unwrap();
                }
            }
            AgentStep::Prompt => self.prompt(session, false),
            AgentStep::PromptByItself => self.prompt(session, true),
            AgentStep::Tool { failed } => {
                let event = match failed {
                    true => "post-tool-use-failure",
                    false => "post-tool-use",
                };
                let id = self.edit_id();
                let bash = serde_json::json!({ "tool_name": "Bash", "tool_use_id": id });
                self.hook(event, session, bash);
            }
            AgentStep::Edit { file, text } => {
                self.begin_edit(session, file, text);
                if let Some(edit) = self.begun.pop() {
                    self.end_edit(edit);
                }
            }
            AgentStep::BeginEdit { file, text } => {
                self.begin_edit(session, file, text);
            }
            AgentStep::RefusedEdit(file) => {
                let id = self.edit_id();
                self.tool_hook("pre-tool-use", session, &id, file);
            }
            AgentStep::EndEdit => {
                if !self.begun.is_empty() {
                    let edit = self.begun.remove(0);
                    self.end_edit(edit);
                }
            }
            AgentStep::Stop => self.hook("stop", session, nothing),
            AgentStep::StopFailure => {
                let error = serde_json::json!({ "error": "rate_limit" });
                self.hook("stop-failure", session, error);
            }
            AgentStep::Notification => {
                let waits = serde_json::json!({ "notification_type": "permission_prompt" });
                self.hook("notification", session, waits);
            }
            AgentStep::PermissionRequest(tool) => {
                let asks = serde_json::json!({ "tool_name": tool });
                self.hook("permission-request", session, asks);
            }
            AgentStep::AsksToRun(tool) => {
                let waits = serde_json::json!({
                    "notification_type": "permission_prompt",
                    "tool_name": tool,
                });
                self.hook("notification", session, waits);
            }
            AgentStep::Idle => {
                let waits = serde_json::json!({ "notification_type": "idle_prompt" });
                self.hook("notification", session, waits);
            }
            AgentStep::Interrupt(by) => {
                self.hook("interrupt", session, serde_json::json!({ "source": by }));
            }
            AgentStep::SessionEnd => self.hook("session-end", session, nothing),
        }
    }

    /// As Claude Code does: a prompt during a turn has that turn's id, and
    /// one of its own starts another.
    fn prompt(&mut self, session: &str, by_itself: bool) {
        self.prompts += 1;
        let number = self.prompts;
        let turn = self.turns.entry(session.to_string()).or_default();
        if !turn.open || by_itself {
            turn.id = Some(format!("turn {number}"));
            turn.open = true;
        }
        let text = match by_itself {
            true => "<task-notification> done".to_string(),
            false => invariants::a_request(session, number),
        };
        let prompt = serde_json::json!({ "prompt": text });
        self.hook("user-prompt-submit", session, prompt);
    }

    /// How many edits have a record from before them.
    fn pending(&self) -> usize {
        ae_history::count_pending(&self.history_dir()).unwrap()
    }

    fn edit_id(&mut self) -> String {
        self.edits += 1;
        format!("edit {}", self.edits)
    }

    fn begin_edit(&mut self, session: &str, file: &str, text: &str) {
        let id = self.edit_id();
        let pending = self.pending();
        self.tool_hook("pre-tool-use", session, &id, file);
        let recorded = self.pending() > pending;
        let path = self.project().join(file);
        self.writers.wrote(&path, Some(text), Some(session));
        // The file wasn't text: with no record from before the edit nothing
        // proves whose it is (ADR 0009 §5), and ae waits for no hook.
        if !recorded {
            self.writers.may_be(text, None);
        }
        self.write_over_begun(file, text);
        self.write(file, text.as_bytes());
        self.begun.push(Begun {
            session: session.to_string(),
            id,
            file: file.to_string(),
            text: text.to_string(),
            written: clock::now(),
        });
    }

    fn end_edit(&mut self, edit: Begun) {
        let Begun {
            session, id, file, ..
        } = edit;
        let before = self.pending();
        self.tool_hook("post-tool-use", &session, &id, &file);
        // Without the record from before the edit nothing proves whose it
        // is (ADR 0009 §5): the history was deleted meanwhile, or a day
        // went by.
        if self.pending() == before {
            self.writers.anyone_wrote(&self.project().join(&file));
        }
    }

    fn tool_hook(&self, event: &str, session: &str, id: &str, file: &str) {
        let tool = serde_json::json!({
            "tool_name": "Write",
            "tool_use_id": id,
            "tool_input": { "file_path": self.project().join(file) },
        });
        self.hook(event, session, tool);
    }

    fn hook(&self, event: &str, session: &str, more: serde_json::Value) {
        let turn = self.turns.get(session).and_then(|turn| turn.id.clone());
        let mut payload = serde_json::json!({
            "session_id": session,
            "cwd": self.project(),
            "prompt_id": turn,
        });
        let more = more.as_object().unwrap().clone();
        payload.as_object_mut().unwrap().extend(more);
        // A failure is only logged, as `hook::run` does; what it leaves
        // behind is what the invariants look at.
        let payload = payload.to_string();
        let terminal = Some(invariants::terminal_of(session));
        let _ = crate::hook::dispatch_with(event, &payload, &self.state(), None, terminal);
    }

    fn open_and_close(&mut self, page: Page) -> Result<(), Broken> {
        // Nobody could ask for a page from there.
        if self.list_open() || self.line_open() {
            return Ok(());
        }
        // What changed on disk is read before, not halfway.
        self.app.check_external_changes();
        let before = invariants::Layout::of(&self.app);
        self.app.dispatch_system_action(match page {
            Page::Help => SystemAction::Help,
            Page::Sponsor => SystemAction::Sponsor,
            Page::Messages => SystemAction::ListMessages,
            Page::Scratch => SystemAction::Scratch,
            Page::Review => SystemAction::ReviewOpen,
            Page::Config => SystemAction::Config,
        });
        self.draw();
        let Some(mut opened) = before.opened_by_a_rule(&self.app) else {
            return Ok(());
        };
        // It opens a second window, which closes with the first, if a
        // rule made that one.
        if matches!(page, Page::Config) {
            opened = self.app.active_window;
            // Nor with the file there from another time: it closes too.
            let had_file = self.app.config_file_window().is_some_and(|w| before.had(w));
            if !self.app.shows_config(opened) || !before.placed_since(&self.app, opened) || had_file
            {
                return Ok(());
            }
        }
        self.app.close_window_by_id(opened);
        self.draw();
        before.is_back(&self.app)
    }
}

/// Opens ae as `main` does.
fn open(root: &Path, start: &Start, way: Way, programs: &Arc<Fake>) -> App {
    let project = root.join("project");
    let config_dir = root.join("config");
    let key_system = crate::load_key_system();
    let loaded = ae_config::load(
        Some(&config_dir),
        Some(&project),
        key_system.keymap_source(),
    );
    // The run may have left an error in it.
    let (config, theme) = loaded
        .map(|loaded| (loaded.config, loaded.theme))
        .unwrap_or_default();
    let document = if start.file {
        Document::open(project.join(FILES[0])).unwrap_or_else(|_| Document::empty())
    } else {
        Document::empty()
    };
    let layout = if start.abnt {
        Layout::QwertyAbnt
    } else {
        Layout::Qwerty
    };
    let id = ProjectId::discover(&project).unwrap();
    let state = root.join("state");
    let journal = crate::open_project_journal(&id, &state);
    let start_screen = crate::wants_start_screen(start.file, &config);

    let mut app = App::new(document, layout, key_system);
    app.reversed = way == Way::Reversed;
    app.agents.installed = if start.stop_hook {
        |_| vec!["PostToolUse", "Stop"]
    } else {
        |_| vec!["PostToolUse"]
    };
    app.agents.programs = programs.clone();
    // A line's second is real time, and not the run's clock.
    app.ashilla.without_clock = true;
    app.attach_history(Arc::new(Mutex::new(journal)));
    app.attach_config(config, Some(config_dir), Some(project));
    app.attach_theme(theme);
    app.attach_project(id, state);
    if start_screen {
        app.start_on_intro();
    }
    app.start_with_scratch();
    app
}

/// `name` as the terminal sends it.
fn event(name: &str) -> KeyEvent {
    let (name, ctrl) = match name.strip_prefix("C-") {
        Some(rest) if !rest.is_empty() => (rest, true),
        _ => (name, false),
    };
    let key = name.parse().unwrap_or_else(|_| panic!("not a key: {name}"));
    synthesize_key_event(key, ctrl)
}

/// Makes `dir` an empty folder.
fn empty(dir: &Path) {
    if dir.exists() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                fs::remove_dir_all(path).unwrap();
            } else {
                fs::remove_file(path).unwrap();
            }
        }
    }
    fs::create_dir_all(dir).unwrap();
}

//! What is always true, whatever was done. Each has a name, which a
//! failure is known by.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use ae_config::{Theme, ThemeName};
use ae_history::{AgentEvent, AgentEventKind, AgentTerminal, Author, JournalEntry, Prompt, clock};
use ae_keys::ModalState;
use ae_text::Cursors;
use ae_translations::tr;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};

use super::desk::Desk;
use super::generate::SESSIONS;
use crate::app::{
    AgentState, App, BufferUid, DiffSign, HOOK_WAIT, MESSAGES, PromptKind, ReviewCursor, Said,
};
use crate::command_line::{CommandLine, CommandLineMode};
use crate::hook::AGENT;
use crate::replace::ReplaceField;
use crate::window::{Arrangement, FloatKind, Placement, WindowId, WindowTree};

pub const NO_PANIC: &str = "no-panic";
pub const NO_HANG: &str = "no-hang";
pub const CURSOR_INSIDE_TEXT: &str = "cursor-inside-text";
pub const WINDOW_TREE_VALID: &str = "window-tree-valid";
pub const ACTIVE_WINDOW_SHOWN: &str = "active-window-shown";
pub const FLOATING_INSIDE_SCREEN: &str = "floating-inside-screen";
pub const CLOSING_RESTORES_LAYOUT: &str = "closing-restores-layout";
pub const NOTIFICATIONS_CHANGE_NOTHING: &str = "notifications-change-nothing";
pub const JOURNAL_AUTHORS_KNOWN: &str = "journal-authors-known";
pub const HOOK_WAIT_ENDS: &str = "hook-wait-ends";
pub const MARGIN_MATCHES_TEXT: &str = "margin-matches-text";
pub const TYPED_AS_SENT: &str = "typed-as-sent";
pub const REVIEW_SELECTION_SHOWN: &str = "review-selection-shown";
pub const MODELINE_FITS: &str = "modeline-fits";
pub const SPINNER_STANDS_STILL: &str = "spinner-stands-still";
pub const MESSAGE_KIND_TRUE: &str = "message-kind-true";
pub const COUNT_IS_FRESH: &str = "count-is-fresh";
pub const AGENT_STATE_TRUE: &str = "agent-state-true";
pub const WAITING_NOTICE_TRUE: &str = "waiting-notice-true";
pub const GOES_TO_WHO_WAITS: &str = "goes-to-who-waits";
pub const REQUESTS_KEPT: &str = "requests-kept";
pub const LIST_KEEPS_ITS_BOX: &str = "list-keeps-its-box";
pub const CONFIG_SCREEN_TRUE: &str = "config-screen-true";
pub const HISTORY_READABLE: &str = "history-readable";
pub const THEME_IS_CHOSEN: &str = "theme-is-chosen";
pub const NOTICE_SAID_ONCE: &str = "notice-said-once";
pub const FOLDER_ONLY_IF_ASKED: &str = "folder-only-if-asked";
/// Not about ae: without it the others can't be trusted or shrunk.
pub const SAME_RUN_TWICE: &str = "same-run-twice";

/// An invariant that didn't hold, and how.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Broken {
    pub invariant: String,
    pub how: String,
}

pub fn broken(invariant: &str, how: impl Into<String>) -> Broken {
    Broken {
        invariant: invariant.to_string(),
        how: how.into(),
    }
}

macro_rules! ensure {
    ($invariant:expr, $holds:expr, $($how:tt)+) => {
        if !$holds {
            return Err(broken($invariant, format!($($how)+)));
        }
    };
}

/// Every invariant that can be told from ae as it is now.
pub fn check(desk: &mut Desk) -> Result<(), Broken> {
    window_tree_valid(&desk.app)?;
    active_window_shown(&desk.app)?;
    cursors_inside_text(&desk.app)?;
    floating_inside_screen(&desk.app)?;
    hook_wait_ends(&desk.app)?;
    margin_matches_text(&desk.app)?;
    review_selection_shown(&desk.app)?;
    modeline_fits(&desk.app)?;
    spinner_stands_still(&desk.app)?;
    agent_state_true(&desk.app)?;
    waiting_notice_true(&desk.app)?;
    goes_to_who_waits(desk)?;
    message_kind_true(&desk.app)?;
    notice_said_once(desk)?;
    count_is_fresh(&mut desk.app)?;
    config_screen_true(&desk.app)?;
    list_keeps_its_box(desk)?;
    folder_only_if_asked(desk)?;
    theme_is_chosen(&desk.app)?;
    let history_dir = desk.history_dir();
    desk.history.check(&history_dir, &desk.writers)
}

/// A folder for your file is there only after you said yes.
fn folder_only_if_asked(desk: &Desk) -> Result<(), Broken> {
    let folder = desk.no_folder();
    ensure!(
        FOLDER_ONLY_IF_ASKED,
        desk.folder_allowed || !folder.exists(),
        "{} was created with no yes",
        folder.display()
    );
    let prompt = desk.app.prompt.as_ref();
    let asks = prompt.is_some_and(|prompt| prompt.kind == PromptKind::CreateFolder);
    ensure!(
        FOLDER_ONLY_IF_ASKED,
        asks == desk.app.folder_asked().is_some(),
        "the question is there: {asks}, and its folder: {:?}",
        desk.app.folder_asked()
    );
    Ok(())
}

/// Typing in a list and moving in it change what is in its box, and never
/// the box.
fn list_keeps_its_box(desk: &mut Desk) -> Result<(), Broken> {
    let boxes = desk
        .list_before
        .take()
        .zip(desk.app.list_room.opened())
        .and_then(|(before, now)| before.same_list(&now));
    ensure!(
        LIST_KEEPS_ITS_BOX,
        boxes.is_none_or(|(before, after)| before == after),
        "it was at {:?} before the last step, and is at {:?}",
        boxes.unwrap_or_default().0,
        boxes.unwrap_or_default().1
    );
    Ok(())
}

fn cursors_inside_text(app: &App) -> Result<(), Broken> {
    let inside = |cursors: &Cursors, buffer: usize, what: &str| {
        let buffer = &app.buffers[buffer];
        let len = buffer.document.len_chars();
        for range in cursors.ranges() {
            let last = range.position.max(range.selection_anchor.unwrap_or(0));
            ensure!(
                CURSOR_INSIDE_TEXT,
                last <= len,
                "{what} {last} in {:?}, of {len} characters",
                app.display_name(buffer)
            );
        }
        Ok(())
    };
    for id in every_window(app) {
        let window = app.windows.get(id).expect("checked with the tree");
        inside(&window.cursors, window.buffer, "a cursor at")?;
        if let Some(placed) = &window.placed
            && let Placement::Reused(had, view) = &placed.how
            && let Some(buffer) = app.buffer_index_by_uid(*had)
        {
            inside(&view.cursors, buffer, "a cursor to give back at")?;
        }
    }
    Ok(())
}

/// The windows on screen, and the scratchpad's hidden ones.
fn every_window(app: &App) -> Vec<WindowId> {
    let mut ids = app.arrangement.window_ids();
    ids.extend(app.arrangement.hidden_ids());
    ids
}

fn window_tree_valid(app: &App) -> Result<(), Broken> {
    let ids = every_window(app);
    let distinct: HashSet<_> = ids.iter().collect();
    ensure!(
        WINDOW_TREE_VALID,
        distinct.len() == ids.len(),
        "a window in two places: {ids:?}"
    );
    for id in &ids {
        let Some(window) = app.windows.get(*id) else {
            return Err(broken(
                WINDOW_TREE_VALID,
                format!("{id:?} is placed and doesn't exist"),
            ));
        };
        ensure!(
            WINDOW_TREE_VALID,
            window.buffer < app.buffers.len(),
            "{id:?} shows buffer {} of {}",
            window.buffer,
            app.buffers.len()
        );
    }
    ensure!(
        WINDOW_TREE_VALID,
        app.windows.len() == ids.len(),
        "{} windows, {} of them in a place",
        app.windows.len(),
        ids.len()
    );
    ratios_leave_room(&app.arrangement.tree)?;
    let shown = FloatKind::Scratchpad { shown: true };
    let floating = &app.arrangement.floating;
    let shown = floating.iter().filter(|f| f.kind == shown).count();
    ensure!(
        WINDOW_TREE_VALID,
        shown <= 1,
        "{shown} of the scratchpad's windows on screen"
    );
    let mut held = HashSet::new();
    for window in floating.iter().filter(|f| f.in_scratchpad()) {
        let buffer = app.buffer_index_for(window.window);
        ensure!(
            WINDOW_TREE_VALID,
            held.insert(buffer),
            "{:?} is in the scratchpad twice",
            app.display_name(&app.buffers[buffer])
        );
    }
    if let Some(review) = &app.review {
        let window = app.windows.get(review.window_id);
        ensure!(
            WINDOW_TREE_VALID,
            window.is_some_and(|window| window.buffer == review.buffer_index),
            "the review's window doesn't show it"
        );
    }
    Ok(())
}

fn ratios_leave_room(tree: &WindowTree) -> Result<(), Broken> {
    let WindowTree::Split {
        ratio,
        first,
        second,
        ..
    } = tree
    else {
        return Ok(());
    };
    ensure!(
        WINDOW_TREE_VALID,
        (0.05..=0.95).contains(ratio),
        "a split at {ratio}"
    );
    ratios_leave_room(first)?;
    ratios_leave_room(second)
}

fn active_window_shown(app: &App) -> Result<(), Broken> {
    let active = app.active_window;
    ensure!(
        ACTIVE_WINDOW_SHOWN,
        app.arrangement.window_ids().contains(&active),
        "{active:?} is active and not on screen"
    );
    ensure!(
        ACTIVE_WINDOW_SHOWN,
        app.zoomed.is_none_or(|zoomed| zoomed == active),
        "{active:?} is active behind {:?}, which is zoomed",
        app.zoomed
    );
    Ok(())
}

fn floating_inside_screen(app: &App) -> Result<(), Broken> {
    let area = app.last_window_area;
    for (id, rect) in app.arrangement.floating_rects(area, app.small_screen) {
        ensure!(
            FLOATING_INSIDE_SCREEN,
            rect.intersection(area) == rect && rect.is_empty() == area.is_empty(),
            "{id:?} is at {rect}, the windows at {area}"
        );
    }
    Ok(())
}

/// ae asks again at every check of the disk, and one may be just gone.
fn hook_wait_ends(app: &App) -> Result<(), Broken> {
    let longest = HOOK_WAIT + crate::EXTERNAL_CHANGE_CHECK_INTERVAL;
    for buffer in &app.buffers {
        let waited = buffer
            .hook_wait
            .as_ref()
            .map(|wait| clock::now() - wait.since);
        ensure!(
            HOOK_WAIT_ENDS,
            waited.is_none_or(|waited| waited <= longest),
            "{:?} waited {waited:?} for an agent's hook",
            app.display_name(buffer)
        );
    }
    Ok(())
}

/// Every mark is on a line there is, and there is a change exactly when
/// the text isn't the last commit's.
fn margin_matches_text(app: &App) -> Result<(), Broken> {
    for window in app.arrangement.window_ids() {
        if !app.window_has_marks(window) {
            continue;
        }
        let buffer = &app.buffers[app.buffer_index_for(window)];
        let name = app.display_name(buffer);
        let lines = buffer.document.len_lines();
        let marks = app.marks_for_window(window);
        if let Some((line, _)) = marks.last_key_value() {
            ensure!(
                MARGIN_MATCHES_TEXT,
                *line < lines,
                "a mark on line {line} of {name:?}, which has {lines}"
            );
        }
        let Some(differs) = app.differs_from_last_commit(window) else {
            continue;
        };
        let marked = marks.values().any(|marks| marks.change.is_some());
        ensure!(
            MARGIN_MATCHES_TEXT,
            marked == differs,
            "{name:?} differs from the last commit: {differs}, and the margin says {marked}"
        );
    }
    Ok(())
}

/// With hunks to decide on, one is selected, in the list and beside it:
/// what the review's keys act on is what it shows.
fn review_selection_shown(app: &App) -> Result<(), Broken> {
    let (Some(review), Some(screen)) = (&app.review, app.review_screen()) else {
        return Ok(());
    };
    let selected = screen.rows.iter().filter(|row| row.selected).count();
    ensure!(
        REVIEW_SELECTION_SHOWN,
        (selected > 0) == !review.hunks.is_empty() && screen.rows.len() >= review.hunks.len(),
        "{selected} of {} rows selected, with {} hunks",
        screen.rows.len(),
        review.hunks.len()
    );
    let shown = match (screen.cursor, &screen.hunk) {
        (None, None) => review.hunks.is_empty(),
        (Some(ReviewCursor::Row(row)), Some(_)) => {
            screen.rows.get(row).is_some_and(|row| row.selected)
        }
        (Some(ReviewCursor::Line(line, _)), Some(hunk)) => hunk
            .lines
            .get(line)
            .is_some_and(|line| line.sign != DiffSign::Same),
        _ => false,
    };
    ensure!(
        REVIEW_SELECTION_SHOWN,
        shown,
        "the cursor is at {:?}, which isn't the selected hunk's",
        screen.cursor
    );
    Ok(())
}

/// Nothing of a window's line is past its width, at any width; and what
/// always stays is there.
fn modeline_fits(app: &App) -> Result<(), Broken> {
    for window in app.arrangement.window_ids() {
        for width in [0, 1, 2, 5, 9, 14, 24, 32, 100] {
            let wrong = crate::modeline::wrong_at(app, window, width);
            ensure!(
                MODELINE_FITS,
                wrong.is_none(),
                "{}",
                wrong.unwrap_or_default()
            );
        }
    }
    Ok(())
}

/// The run has no `theme.toml`, so what is drawn is the theme that the
/// option `theme` names, whole.
fn theme_is_chosen(app: &App) -> Result<(), Broken> {
    static THEMES: LazyLock<[(ThemeName, Theme); 2]> = LazyLock::new(|| {
        [ThemeName::Fossa, ThemeName::FossaMatrix].map(|name| (name, Theme::built_in(name)))
    });
    let named = THEMES.iter().find(|(name, _)| *name == app.config.theme);
    ensure!(
        THEME_IS_CHOSEN,
        named.is_some_and(|(_, theme)| *theme == app.theme),
        "the theme in use isn't {:?}",
        app.config.theme
    );
    Ok(())
}

/// It moves only with the terminal's focus and `spinner` on, and ae wakes
/// for its next frame only while an agent works.
fn spinner_stands_still(app: &App) -> Result<(), Broken> {
    let may = app.config.spinner && app.notices.is_focused();
    ensure!(
        SPINNER_STANDS_STILL,
        app.spinner.moves == may,
        "it moves: {}, and may: {may}",
        app.spinner.moves
    );
    let agents = app.agents_now();
    let works = agents
        .iter()
        .any(|(_, state)| *state == AgentState::Working);
    let next = app.next_spinner_frame(clock::now());
    ensure!(
        SPINNER_STANDS_STILL,
        next.is_some() == (may && works),
        "the next frame is in {next:?}, with {agents:?}"
    );
    ensure!(
        SPINNER_STANDS_STILL,
        next.is_none_or(|next| !next.is_zero() && next.as_millis() <= 120),
        "the next frame is in {next:?}"
    );
    Ok(())
}

/// An agent asks only while a session's last word is that it waits for
/// you, and works from the prompt on.
fn agent_state_true(app: &App) -> Result<(), Broken> {
    let mut last: HashMap<(&str, &str), &AgentEvent> = HashMap::new();
    for event in app.agent_events() {
        // It only names the tool.
        if event.event != AgentEventKind::PermissionRequest {
            last.insert((&event.agent, &event.session), event);
        }
    }
    // A session that said nothing for a day isn't shown.
    let now = ae_history::now_unix();
    last.retain(|_, event| now.saturating_sub(event.ts) <= ae_history::KEPT_FOR);
    for (name, state) in app.agents_now() {
        let of_agent = || last.values().filter(|event| event.agent == name);
        let waits = |event: &&AgentEvent| {
            event.event == AgentEventKind::Notification
                && event.waits_for.as_deref() != Some(crate::hook::FINISHED_AND_IDLE)
        };
        ensure!(
            AGENT_STATE_TRUE,
            (state == AgentState::Asks) == of_agent().any(waits),
            "{name} is {state:?}, after {:?}",
            of_agent().collect::<Vec<_>>()
        );
        let asked = of_agent().any(|event| {
            event.event == AgentEventKind::UserPromptSubmit && now.saturating_sub(event.ts) < 30
        });
        ensure!(
            AGENT_STATE_TRUE,
            !asked || state >= AgentState::Working,
            "{name} is {state:?}, and was just asked something"
        );
    }
    Ok(())
}

/// A notification that an agent waits is there only while that is the
/// last its session said, and counts from then. A tool it names is the
/// last one the session asked for.
fn waiting_notice_true(app: &App) -> Result<(), Broken> {
    for notice in app.notices.live() {
        let Some(since) = notice.waits_since else {
            continue;
        };
        let of_session = |event: &&AgentEvent| {
            let session = format!("agent {} {}", event.agent, event.session);
            notice.key == Some(session)
        };
        let events: Vec<_> = app.agent_events().iter().filter(of_session).collect();
        let last = events
            .iter()
            .rposition(|event| event.event != AgentEventKind::PermissionRequest);
        // What a session said over a day ago isn't kept.
        let Some(at) = last else { continue };
        let last = events[at];
        ensure!(
            WAITING_NOTICE_TRUE,
            last.event == AgentEventKind::Notification && last.ts == since,
            "{:?} since {since}, and the last was {last:?}",
            notice.text
        );
        let asked_for = events[..=at].iter().rfind(|event| event.tool.is_some());
        ensure!(
            WAITING_NOTICE_TRUE,
            asked_for.is_none() || notice.strong.is_none() || {
                notice.strong == asked_for.and_then(|event| event.tool.clone())
            },
            "{:?} names {:?}, and the last asked for was {asked_for:?}",
            notice.text,
            notice.strong
        );
    }
    Ok(())
}

/// The echo line says nothing that a notification on the screen does.
fn notice_said_once(desk: &Desk) -> Result<(), Broken> {
    let app = &desk.app;
    let catalog = app.catalog();
    let key = app.command_key_label("review-open");
    let review = format!("{key} {}", catalog.get("echo-review"));
    let goes = app.command_key_label("go-to-agent");
    let waits = [AGENT, "fuzz"].map(|agent| {
        let waits = tr!(catalog, "echo-agent-waits", "agent" => agent);
        (agent, waits)
    });
    let twice = said_twice(&desk.rows(), &waits, &goes, (&key, &review));
    ensure!(
        NOTICE_SAID_ONCE,
        twice.is_none(),
        "{:?} is in a notification and in the echo line",
        twice.unwrap_or_default()
    );
    Ok(())
}

/// What the last of `rows` says that a box above it does too, read as it
/// was drawn: of each agent that it `waits`, in a box of its own with the
/// key that `goes` there; and the `review`'s key, in the corner of one.
pub fn said_twice(
    rows: &[String],
    waits: &[(&str, String)],
    goes: &str,
    review: (&str, &str),
) -> Option<String> {
    let (line, above) = rows.split_last()?;
    let line = line.trim();
    // The words in it get fewer beside the time; its title is whole.
    let box_with = |title: &str, key: &str| {
        let corner = format!("─ {key} ─┐");
        above
            .iter()
            .any(|row| row.contains(title) && row.ends_with(&corner))
    };
    for (agent, says) in waits {
        if line.starts_with(says.as_str()) && box_with(&format!("┌─ ◆ {agent} ─"), goes) {
            return Some(says.clone());
        }
    }
    let (key, says) = review;
    (line == says && box_with("", key)).then(|| says.to_string())
}

/// Each session is in a terminal of its own.
pub fn terminal_of(session: &str) -> AgentTerminal {
    let number = SESSIONS.iter().position(|known| *known == session);
    let number = 101 + number.unwrap_or(SESSIONS.len()) as u64;
    AgentTerminal {
        kitty_listen_on: (number == 101).then(|| "unix:/fuzz".to_string()),
        kitty_window_id: Some(number),
        window_id: Some(number),
        ..AgentTerminal::default()
    }
}

/// The sessions `@ a` may go to: those whose last word is that they wait
/// for you, or any with a row in `*messages*` while you are in it.
pub fn who_waits(app: &App) -> Vec<String> {
    let active = &app.buffers[app.active_buffer_index()];
    if active.special.as_deref() == Some(MESSAGES) {
        return SESSIONS.map(str::to_string).to_vec();
    }
    let mut last: BTreeMap<&str, AgentEventKind> = BTreeMap::new();
    for event in app.agent_events() {
        if event.event != AgentEventKind::PermissionRequest {
            last.insert(&event.session, event.event);
        }
    }
    last.retain(|_, event| *event == AgentEventKind::Notification);
    last.into_keys().map(str::to_string).collect()
}

/// Every program ae ran got the terminal of a session that waited for you,
/// and ae is on its way nowhere.
fn goes_to_who_waits(desk: &Desk) -> Result<(), Broken> {
    ensure!(
        GOES_TO_WHO_WAITS,
        !desk.app.is_going_to_agent(),
        "it is still on its way"
    );
    for ran in desk.programs.ran() {
        let is_of = |session: &&str| {
            let id = terminal_of(session).window_id.unwrap_or_default();
            ran.contains(&id.to_string())
        };
        let session = SESSIONS.iter().copied().find(is_of);
        ensure!(
            GOES_TO_WHO_WAITS,
            session.is_some_and(|session| desk.may_go_to.iter().any(|may| may == session)),
            "{ran:?} ran, and who waited was {:?}",
            desk.may_go_to
        );
    }
    Ok(())
}

/// Only what was done offers to be undone, and a message fits in its
/// line at any width.
fn message_kind_true(app: &App) -> Result<(), Broken> {
    let Some(message) = app.said() else {
        return Ok(());
    };
    ensure!(
        MESSAGE_KIND_TRUE,
        !message.can_undo || message.kind == Said::Done,
        "{message:?} can be undone"
    );
    for width in [4, 20, 80] {
        let line = crate::echo::message_line(app, message, width);
        ensure!(
            MESSAGE_KIND_TRUE,
            line.width() <= width,
            "{message:?} takes {} columns of {width}",
            line.width()
        );
    }
    Ok(())
}

/// What ae remembers of each open file's hunks to review is what counting
/// them again gives.
fn count_is_fresh(app: &mut App) -> Result<(), Broken> {
    for (file, drawn, again) in app.counts_again() {
        ensure!(
            COUNT_IS_FRESH,
            drawn == again,
            "{file:?} says {drawn:?}, and has {again:?}"
        );
    }
    Ok(())
}

/// `*config*` says what is in use, which is what the files say, and what
/// is being chosen there can be.
fn config_screen_true(app: &App) -> Result<(), Broken> {
    let wrong = app.config_screen_wrong();
    ensure!(
        CONFIG_SCREEN_TRUE,
        wrong.is_none(),
        "{}",
        wrong.unwrap_or_default()
    );
    Ok(())
}

/// Where a character about to be typed goes, if it is text there.
pub struct Typing {
    typed: char,
    into: Goes,
}

enum Goes {
    /// Insert: the buffer, and how long its text is.
    Text(BufferUid, usize),
    Line(String),
}

impl Typing {
    pub fn of(app: &App, key: KeyEvent) -> Option<Self> {
        let KeyCode::Char(typed) = key.code else {
            return None;
        };
        if key.modifiers != KeyModifiers::NONE
            || app.overlay.is_some()
            || app.config_picker.is_some()
        {
            return None;
        }
        let into = if let Some(line) = line_typed(app) {
            Goes::Line(line)
        } else if app.modal.state() == ModalState::Insert
            && app.modal.pending_hint(&app.catalog).is_none()
        {
            let buffer = &app.buffers[app.buffer_index_for(app.active_window)];
            Goes::Text(buffer.uid, buffer.document.len_chars())
        } else {
            return None;
        };
        Some(Typing { typed, into })
    }

    /// If the text grew, it was by the character typed, whatever the
    /// keyboard's layout.
    pub fn check(&self, app: &App) -> Result<(), Broken> {
        let typed = self.typed;
        match &self.into {
            Goes::Text(uid, len) => {
                let window = app.windows.get(app.active_window).unwrap();
                let buffer = &app.buffers[window.buffer];
                if buffer.uid != *uid || buffer.document.len_chars() <= *len {
                    return Ok(());
                }
                let at = window.cursors.primary().position;
                let got = buffer.document.text_in(at.saturating_sub(1), at);
                ensure!(
                    TYPED_AS_SENT,
                    got == typed.to_string(),
                    "{typed:?} typed {got:?} in the text"
                );
            }
            Goes::Line(before) => {
                let Some(after) = line_typed(app) else {
                    return Ok(());
                };
                ensure!(
                    TYPED_AS_SENT,
                    after.len() <= before.len() || after == format!("{before}{typed}"),
                    "{typed:?} made {after:?} of {before:?}"
                );
            }
        }
        Ok(())
    }
}

/// What is typed in the line of text that takes the keys, in the order
/// `App::handle_key` gives them.
fn line_typed(app: &App) -> Option<String> {
    if app.is_typing_a_number() {
        return app.number_typed();
    }
    if let Some(picker) = &app.checkpoint_picker {
        return Some(picker.query.clone());
    }
    if let Some(palette) = &app.palette {
        let arguments = palette.arguments().map(|args| args.arg_input());
        return Some(arguments.unwrap_or(&palette.query).to_string());
    }
    if let Some(line) = &app.command_line {
        return Some(command_line_typed(line).to_string());
    }
    if let Some(prompt) = &app.replace_prompt {
        let field = match prompt.field {
            ReplaceField::Search => &prompt.search,
            ReplaceField::Replacement => &prompt.replacement,
        };
        return (!app.replace_stepping()).then(|| field.clone());
    }
    let selector = app.file_selector.as_ref().map(|list| &list.query);
    let list = || app.pick_list.as_ref().map(|list| &list.query);
    let prompt = || app.prompt.as_ref().map(|prompt| &prompt.input);
    selector.or_else(list).or_else(prompt).cloned()
}

fn command_line_typed(line: &CommandLine) -> &str {
    match line.mode() {
        CommandLineMode::Name { typed, .. } => typed,
        CommandLineMode::Arguments(args) => args.arg_input(),
        CommandLineMode::Ashilla(text)
        | CommandLineMode::Shell(text)
        | CommandLineMode::Ai(text) => text,
    }
}

/// Where everything is, to compare after a page opened and closed.
#[derive(Debug, PartialEq)]
pub struct Layout {
    /// The splits, the side columns, and what floats: without the
    /// scratchpad's order, which a page that opens there changes for
    /// good.
    arrangement: Arrangement,
    floating: BTreeSet<WindowId>,
    active: WindowId,
    /// What each window shows, and its cursors.
    windows: BTreeMap<WindowId, (BufferUid, Cursors)>,
    placed: BTreeSet<WindowId>,
    in_scratchpad: Option<WindowId>,
    review: bool,
}

impl Layout {
    pub fn of(app: &App) -> Self {
        let ids = every_window(app);
        let window = |id: &WindowId| app.windows.get(*id).unwrap();
        let mut arrangement = app.arrangement.clone();
        arrangement.floating.clear();
        Layout {
            arrangement,
            floating: app.arrangement.floating.iter().map(|f| f.window).collect(),
            active: app.active_window,
            windows: ids
                .iter()
                .map(|id| {
                    let window = window(id);
                    let buffer = &app.buffers[window.buffer];
                    let mut cursors = window.cursors.clone();
                    if app.shows_config(*id) {
                        // Its rows are written again for each width, and
                        // the cursor stays on the option: its line, not
                        // where that starts nor the column.
                        let at = buffer.document.cursor_position(&cursors.primary());
                        let mut row = ae_text::Cursor::at_start();
                        row.position = at.line;
                        cursors.set_single(row);
                    }
                    (*id, (buffer.uid, cursors))
                })
                .collect(),
            placed: ids
                .iter()
                .copied()
                .filter(|id| window(id).placed.is_some())
                .collect(),
            in_scratchpad: app.shown_in_scratchpad(),
            review: app.review.is_some(),
        }
    }

    /// The window a rule made or borrowed since. Not one it had already:
    /// closing that goes back to before this layout. Nor anything while a
    /// review is open, which the page may have ended.
    pub fn opened_by_a_rule(&self, app: &App) -> Option<WindowId> {
        if self.review {
            return None;
        }
        every_window(app)
            .into_iter()
            .filter(|id| !self.placed.contains(id))
            .find(|id| app.windows.get(*id).unwrap().placed.is_some())
    }

    /// Whether a rule made or borrowed this window since.
    pub fn placed_since(&self, app: &App, window: WindowId) -> bool {
        let placed = app.windows.get(window).unwrap().placed.is_some();
        placed && !self.placed.contains(&window)
    }

    pub fn had(&self, window: WindowId) -> bool {
        self.windows.contains_key(&window)
    }

    pub fn is_back(&self, app: &App) -> Result<(), Broken> {
        let now = Layout::of(app);
        let same = |what: &str, same: bool, before: String, after: String| {
            ensure!(
                CLOSING_RESTORES_LAYOUT,
                same,
                "{what} was {before} and is {after}"
            );
            Ok(())
        };
        let tiled = |layout: &Layout| format!("{:?}", layout.arrangement);
        same(
            "the layout",
            self.arrangement == now.arrangement,
            tiled(self),
            tiled(&now),
        )?;
        let floating = |layout: &Layout| format!("{:?}", layout.floating);
        same(
            "what floats",
            self.floating == now.floating,
            floating(self),
            floating(&now),
        )?;
        let in_scratchpad = |layout: &Layout| format!("{:?}", layout.in_scratchpad);
        same(
            "the scratchpad's window on screen",
            self.in_scratchpad == now.in_scratchpad,
            in_scratchpad(self),
            in_scratchpad(&now),
        )?;
        let active = |layout: &Layout| format!("{:?}", layout.active);
        same(
            "the active window",
            self.active == now.active,
            active(self),
            active(&now),
        )?;
        let windows = |layout: &Layout| format!("{:?}", layout.windows);
        same(
            "a window",
            self.windows == now.windows,
            windows(self),
            windows(&now),
        )
    }
}

/// Whether `*messages*`, which lists the notifications, is there.
pub fn lists_notifications(desk: &Desk) -> bool {
    let mut buffers = desk.app.buffers.iter();
    buffers.any(|b| b.special.as_deref() == Some(MESSAGES))
}

/// Everything a key can change, by name, to compare two passes of a run.
pub fn what_keys_did(desk: &Desk) -> Vec<(&'static str, String)> {
    let app = &desk.app;
    let texts: Vec<_> = app
        .buffers
        .iter()
        .map(|b| {
            (
                app.display_name(b),
                b.document.full_text(),
                b.document.is_modified(),
            )
        })
        .collect();
    let windows: Vec<_> = every_window(app)
        .into_iter()
        .map(|id| {
            let window = app.windows.get(id).unwrap();
            (
                id,
                window.buffer,
                &window.cursors,
                window.scroll,
                window.scroll_left,
            )
        })
        .map(|window| format!("{window:?}"))
        .collect();
    let list = (
        app.overlay
            .as_ref()
            .map(|overlay| (&overlay.title, overlay.scroll)),
        app.palette
            .as_ref()
            .map(|palette| (&palette.query, palette.selected)),
        app.file_selector
            .as_ref()
            .map(|list| (&list.query, list.selected)),
        app.pick_list
            .as_ref()
            .map(|list| (list.kind, &list.query, list.selected)),
        app.checkpoint_picker
            .as_ref()
            .map(|list| (&list.query, list.selected)),
        app.config_picker
            .as_ref()
            .map(|list| (list.option, list.selected, &list.marked)),
    );
    let line = (
        app.command_line
            .as_ref()
            .map(|line| format!("{:?}", line.mode())),
        app.prompt
            .as_ref()
            .map(|prompt| (prompt.kind, &prompt.input)),
        app.replace_prompt
            .as_ref()
            .map(|prompt| (&prompt.search, &prompt.replacement)),
    );
    let says = app.said();
    let says = says.map(|said| (said.kind, said.can_undo, &said.text));
    vec![
        ("the texts", format!("{texts:?}")),
        ("the windows", format!("{windows:?}")),
        (
            "the layout",
            format!("{:?} {:?}", app.arrangement, app.zoomed),
        ),
        ("the active window", format!("{:?}", app.active_window)),
        (
            "the mode",
            format!("{:?} {:?}", app.modal.state(), app.modal.pending_sequence()),
        ),
        ("the list", format!("{list:?}")),
        ("the line", format!("{line:?}")),
        ("the clipboard", app.clipboard.clone()),
        ("the message", format!("{says:?}")),
    ]
}

/// Who put each line in the project's files from outside ae: every
/// session, or `None` for nobody ae knows. Those lines are all different.
#[derive(Debug, Default)]
pub struct Writers {
    of: HashMap<String, HashSet<Option<String>>>,
}

impl Writers {
    /// `who` is about to leave `text` in the file at `path`.
    pub fn wrote(&mut self, path: &Path, text: Option<&str>, who: Option<&str>) {
        let before = fs::read_to_string(path).unwrap_or_default();
        let before: HashSet<_> = before.lines().collect();
        for line in text.unwrap_or_default().lines() {
            if line.contains(" wrote <") && !before.contains(line) {
                let writers = self.of.entry(line.to_string()).or_default();
                writers.insert(who.map(str::to_string));
            }
        }
    }

    /// Nothing tells any more who wrote what is in the file at `path`.
    pub fn anyone_wrote(&mut self, path: &Path) {
        self.may_be(&fs::read_to_string(path).unwrap_or_default(), None);
    }

    /// ae may also take the lines of `text` for `who`'s.
    pub fn may_be(&mut self, text: &str, who: Option<&str>) {
        for line in text.lines() {
            if let Some(writers) = self.of.get_mut(line) {
                writers.insert(who.map(str::to_string));
            }
        }
    }

    fn check(&self, entry: &JournalEntry) -> Result<(), Broken> {
        let who = match &entry.author {
            Author::User => return Ok(()),
            Author::Ai { agent, session } => {
                ensure!(
                    JOURNAL_AUTHORS_KNOWN,
                    agent == "claude-code" && SESSIONS.contains(&session.as_str()),
                    "an edit by {agent}, session {session:?}"
                );
                Some(session.clone())
            }
            Author::External => None,
            Author::Extension { name } => {
                ensure!(
                    JOURNAL_AUTHORS_KNOWN,
                    !name.is_empty(),
                    "an edit by an extension with no name"
                );
                return Ok(());
            }
        };
        let removed: HashSet<_> = entry.removed.lines().collect();
        for line in entry
            .inserted
            .lines()
            .filter(|line| !removed.contains(line))
        {
            if let Some(writers) = self.of.get(line) {
                ensure!(
                    JOURNAL_AUTHORS_KNOWN,
                    writers.contains(&who),
                    "{line:?} is in the journal as an edit by {who:?} ({})",
                    entry.command
                );
            }
        }
        Ok(())
    }
}

/// What you ask a session, the `number`th time you ask one.
pub fn a_request(session: &str, number: impl std::fmt::Display) -> String {
    format!("asked of {session}: {number}")
}

/// The history's files, read again only when they change.
#[derive(Debug, Default)]
pub struct HistoryWatch {
    seen: HashMap<PathBuf, (SystemTime, u64)>,
    /// The journal as last read.
    journal: String,
    prompts: Vec<Prompt>,
    /// The files that have the clock's own time already.
    timed: HashSet<PathBuf>,
}

impl HistoryWatch {
    /// Gives the new files whose age the history looks at the time of the
    /// run's clock: the disk gave them the real one.
    pub fn keep_the_time(&mut self, history_dir: &Path) {
        for dir in ["objects", "hook_pending"] {
            let dir = history_dir.join(dir);
            // Asked before the files are read: a later one shows again.
            if !self.changed(&dir) {
                continue;
            }
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if !self.timed.contains(&path)
                    && let Ok(file) = fs::File::options().write(true).open(&path)
                {
                    let _ = file.set_modified(clock::system_now());
                    self.timed.insert(path);
                }
            }
        }
    }

    fn changed(&mut self, path: &Path) -> bool {
        let Ok(metadata) = fs::metadata(path) else {
            return self.seen.remove(path).is_some();
        };
        let now = (metadata.modified().unwrap(), metadata.len());
        self.seen.insert(path.to_path_buf(), now) != Some(now)
    }

    fn check(&mut self, history_dir: &Path, writers: &Writers) -> Result<(), Broken> {
        // Both are asked.
        let prompts = self.changed(&ae_history::prompts_path(history_dir));
        if self.check_journal(history_dir, writers)? || prompts {
            self.check_prompts(history_dir)?;
        }
        let lines =
            |path: &Path| -> usize { fs::read_to_string(path).unwrap_or_default().lines().count() };
        let events = ae_history::agent_events_path(history_dir);
        if self.changed(&events) {
            read_whole(
                "the agents' events",
                ae_history::read_agent_events(history_dir),
                lines(&events),
            )?;
        }
        let marks = ae_history::review_marks_path(history_dir);
        if self.changed(&marks) {
            read_whole(
                "the review's marks",
                ae_history::read_marks(history_dir),
                lines(&marks),
            )?;
        }
        let reviews = ae_history::reviews_log_path(history_dir);
        if self.changed(&reviews) {
            read_whole(
                "the reviews",
                ae_history::read_log_entries(history_dir),
                lines(&reviews),
            )?;
        }
        let dirs = [
            "checkpoints",
            "originals",
            "last_saves",
            "hook_pending",
            "objects",
        ];
        // All of them: each has to be asked.
        let changed = dirs.map(|dir| self.changed(&history_dir.join(dir)));
        if changed.contains(&true) {
            check_records(history_dir)?;
        }
        let prune = history_dir.join("last_prune.json");
        ensure!(
            HISTORY_READABLE,
            !self.changed(&prune)
                || !prune.exists()
                || ae_history::last_prune(history_dir).is_some(),
            "the last pruning's record doesn't read"
        );
        Ok(())
    }

    /// Every prompt reads. An edit's request is one its own session got,
    /// and what an edit could say before a pruning it still can.
    fn check_prompts(&mut self, history_dir: &Path) -> Result<(), Broken> {
        let path = ae_history::prompts_path(history_dir);
        let lines = fs::read_to_string(path).unwrap_or_default().lines().count();
        let prompts = ae_history::read_prompts(history_dir);
        read_whole("the prompts", prompts, lines)?;
        let now = ae_history::read_prompts(history_dir).unwrap();
        // The history was deleted: nothing is left to compare with.
        let before = match now.is_empty() {
            true => Vec::new(),
            false => std::mem::take(&mut self.prompts),
        };
        for line in self.journal.lines() {
            let entry: JournalEntry = serde_json::from_str(line).expect("read just before");
            let Author::Ai { session, .. } = &entry.author else {
                continue;
            };
            ensure!(
                REQUESTS_KEPT,
                entry.command != ae_history::HOOK_EDIT || entry.tool_use.is_some(),
                "an agent's edit doesn't say which call made it: {line}"
            );
            let requests = ae_history::requests_behind(&now, &entry);
            for request in &requests {
                let text = request.text.as_deref().unwrap_or_default();
                ensure!(
                    REQUESTS_KEPT,
                    text.starts_with(&a_request(session, "")),
                    "an edit by {session:?} answers {text:?}"
                );
            }
            let could = ae_history::requests_behind(&before, &entry);
            ensure!(
                REQUESTS_KEPT,
                could.iter().all(|request| requests.contains(request)),
                "an edit answered {could:?}, and now {requests:?}"
            );
        }
        self.prompts = now;
        Ok(())
    }

    /// Whether it changed.
    fn check_journal(&mut self, history_dir: &Path, writers: &Writers) -> Result<bool, Broken> {
        let path = ae_history::journal_path(history_dir);
        if !self.changed(&path) {
            return Ok(false);
        }
        let text = fs::read_to_string(&path)
            .map_err(|err| broken(HISTORY_READABLE, format!("the journal: {err}")))?;
        ensure!(
            HISTORY_READABLE,
            text.is_empty() || text.ends_with('\n'),
            "the journal ends in half a line"
        );
        // Pruning writes it again without some of what was read already.
        let new = text.strip_prefix(self.journal.as_str());
        for line in new.unwrap_or(&text).lines() {
            let entry: JournalEntry = serde_json::from_str(line)
                .map_err(|err| broken(HISTORY_READABLE, format!("{err} in the journal: {line}")))?;
            if new.is_some() {
                writers.check(&entry)?;
            }
        }
        self.journal = text;
        Ok(true)
    }
}

/// Every line of a file whose reader leaves out the ones it can't read.
fn read_whole<T>(what: &str, read: std::io::Result<Vec<T>>, lines: usize) -> Result<(), Broken> {
    let read = read.map_err(|err| broken(HISTORY_READABLE, format!("{what}: {err}")))?;
    ensure!(
        HISTORY_READABLE,
        read.len() == lines,
        "{what}: {} of {lines} lines read",
        read.len()
    );
    Ok(())
}

/// Every record reads, and every text one points to is there.
fn check_records(history_dir: &Path) -> Result<(), Broken> {
    let unread =
        |what: &str, err: std::io::Error| broken(HISTORY_READABLE, format!("{what}: {err}"));
    let mut texts = Vec::new();
    for checkpoint in
        ae_history::list_checkpoints(history_dir).map_err(|err| unread("the checkpoints", err))?
    {
        let what = format!("checkpoint {:?}", checkpoint.name);
        texts.extend(
            checkpoint
                .files
                .into_iter()
                .filter_map(|f| Some((what.clone(), f.content_hash?))),
        );
    }
    let originals =
        ae_history::list_tracked(history_dir).map_err(|err| unread("the originals", err))?;
    texts.extend(
        originals
            .into_iter()
            .filter_map(|o| Some((format!("the original of {}", o.path), o.content_hash?))),
    );
    ae_history::list_last_saves(history_dir).map_err(|err| unread("the last saves", err))?;
    for (what, hash) in texts {
        let object = history_dir.join("objects").join(&hash);
        ensure!(
            HISTORY_READABLE,
            object.exists(),
            "{what} has no text: {hash}"
        );
    }
    Ok(())
}

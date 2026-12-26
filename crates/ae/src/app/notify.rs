//! What deserves a notification, and the commands about them
//! (docs/decisions/0026-placement-notifications-scratchpad.md §3). The
//! rule: the answer to a key goes to the echo area; what happened on
//! its own is a notification.

use std::time::{Duration, Instant};

use ae_history::clock;
use ae_text::Document;
use ae_translations::tr;
use unicode_width::UnicodeWidthStr;

use super::authorship::ago;
use super::{App, PaintedPiece, Said, history_key};
use crate::notices::{Message, Notice};

/// Sources, as shown.
pub(crate) const DISK: &str = "disk";
pub(crate) const CONFIG: &str = "config";
pub(crate) const INIT: &str = "init.ashl";
pub(super) const HISTORY: &str = "history";
pub(super) const REVIEW: &str = "review";

/// The command a notification that an agent waits has.
pub(super) const GO_TO_AGENT: &str = "go-to-agent";

/// The shortest wait for a border to drain: with a second or two to
/// leave, a column goes faster than anyone sees.
const SHORTEST_DRAIN: Duration = Duration::from_millis(50);

/// The time of day a message carries.
pub(super) fn time_of_day() -> String {
    if cfg!(test) {
        return "14:31".to_string(); // the snapshots show it
    }
    ae_history::format_clock(ae_history::now_unix())
}

/// The notification about `document`'s file changing on the disk.
pub(super) fn about_disk(document: &Document) -> String {
    format!("disk {}", history_key(document))
}

impl App {
    pub(crate) fn notify(&mut self, notice: Notice) {
        self.notices.notify(notice, time_of_day(), clock::now());
    }

    /// What a notification with no key has in its corner: for how long an
    /// agent waits, from a minute on, or an alarm's time.
    pub(crate) fn notice_fact(&self, message: &Message) -> Option<String> {
        if let Some(since) = message.notice.waits_since {
            let now = ae_history::now_unix();
            let waits = now.saturating_sub(since);
            return (waits >= 60).then(|| ago(&self.catalog, since, now));
        }
        let has_a_time = message.notice.has_a_time();
        has_a_time.then(|| message.clock.clone())
    }

    /// The options about notifications changed.
    pub(super) fn configure_notices(&mut self) {
        let time = Duration::from_secs(self.config.notification_seconds);
        self.notices
            .configure(time, self.config.notification_allow.clone());
    }

    /// The open review changed by itself, by `delta` hunks. While the
    /// notification is there, they add up in it.
    pub(super) fn notify_review_update(&mut self, delta: i64) {
        if !self.notices.is_live(REVIEW) {
            self.review_update = 0;
        }
        self.review_update += delta;
        if self.review_update == 0 {
            self.notices.withdraw(REVIEW);
            return;
        }
        let sign = if self.review_update > 0 { "+" } else { "-" };
        let text = tr!(
            self.catalog,
            "review-live-update",
            "sign" => sign,
            "count" => self.review_update.unsigned_abs()
        );
        self.notify(Notice::info(REVIEW, text).about(REVIEW));
    }

    /// `! >`.
    pub(super) fn dismiss_notifications(&mut self) {
        if !self.notices.dismiss() {
            self.say(Said::Note, tr!(self.catalog, "notice-none"));
        }
    }

    /// `>dnd`: on until it runs again. With a time (`30m`), on for that
    /// long, whether it was on or not.
    pub(super) fn do_not_disturb(&mut self, time: &str) {
        let now = clock::now();
        let time = time.trim();
        if time.is_empty() && self.notices.is_quiet() {
            self.notices.end_quiet(now);
            self.say(Said::Done, tr!(self.catalog, "notice-quiet-off"));
            return;
        }
        let key = self.command_key_label("list-messages");
        let message = match ae_commands::parse_duration(time) {
            Some(length) => {
                // An end too far for the clock is no end.
                self.notices.start_quiet(now.checked_add(length), now);
                tr!(self.catalog, "notice-quiet-for", "time" => time, "key" => key)
            }
            None => {
                self.notices.start_quiet(None, now);
                tr!(self.catalog, "notice-quiet-on", "key" => key)
            }
        };
        self.say(Said::Done, message);
    }

    /// The modeline's word while do not disturb is on, with how many
    /// alarms it holds.
    pub(crate) fn quiet_label(&self) -> Option<String> {
        if !self.notices.is_quiet() {
            return None;
        }
        Some(match self.notices.held() {
            0 => "dnd".to_string(),
            held => format!("dnd {held}"),
        })
    }

    /// What `*messages*` shows, and for each of its rows the agent's
    /// session to go to, if it is about one that waits.
    ///
    /// `*messages*`: every message, newest first, one under another in
    /// columns: its time, what it is, its source and what it says. A
    /// message of several lines goes on under its own text.
    pub(super) fn messages_text(&self) -> (String, Vec<PaintedPiece>, Vec<Option<String>>) {
        let messages = self.message_history().iter().rev();
        let widths = messages.clone().map(|m| m.notice.source.width());
        let source_width = widths.max().unwrap_or(0);

        let mut text = String::new();
        let mut painted = Vec::new();
        let mut rows = Vec::new();
        let mut at = 0;
        for message in messages {
            let notice = &message.notice;
            let goes_to = notice.key.clone();
            let goes_to = goes_to.filter(|_| notice.action == Some(GO_TO_AGENT));
            let lines = notice.text.trim_end().split('\n').count();
            rows.extend(std::iter::repeat_n(goes_to, lines));
            let mut write = |piece: &str, scope: Option<&'static str>, bold: bool| {
                let from = at;
                at += piece.chars().count();
                text.push_str(piece);
                if let Some(scope) = scope {
                    let piece = PaintedPiece {
                        from,
                        to: at,
                        scope,
                        bold,
                    };
                    painted.push(piece);
                }
            };
            write(&message.clock, Some("ui.margin"), false);
            write("  ", None, false);
            // The same mark as on the screen, in the same colour.
            let scope = notice.mark().map(|mark| match mark {
                "✗" => "ui.notice.error",
                "◆" => "ui.notice.ai",
                _ => "ui.notice.alarm",
            });
            let mark = notice.mark().unwrap_or(" ");
            write(mark, scope, false);
            write(" ", None, false);
            // Read, all of it is quiet; what is new stands out.
            let muted = message.read.then_some("ui.label");
            let source = muted.or(scope).unwrap_or("text");
            write(&notice.source, Some(source), !message.read);
            let pad = source_width - notice.source.width() + 2;
            write(&" ".repeat(pad), None, false);
            let start = message.clock.width() + 2 + 2 + source_width + 2;
            let below = format!("\n{}", " ".repeat(start));
            let said = notice.text.trim_end().replace('\n', &below);
            // What is to review, in its author's colour.
            for (n, piece) in said.split('●').enumerate() {
                if n > 0 {
                    write("●", scope.filter(|_| notice.ai).or(muted), false);
                }
                write(piece, muted, false);
            }
            if let Some(command) = notice.action {
                write(" · ", Some(muted.unwrap_or("ui.margin")), false);
                let key = self.command_key_label(command);
                write(&key, Some(muted.unwrap_or("ui.list.key")), false);
            }
            write("\n", None, false);
        }
        (text, painted, rows)
    }

    /// How long until a notification needs the screen drawn again.
    /// `None` when none does.
    pub fn next_notice_change(&self, now: Instant) -> Option<Duration> {
        self.notices
            .next_change(self.notice_columns, now)
            .map(|wait| wait.max(SHORTEST_DRAIN))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notices::Kind;
    use ae_keys::Layout;
    use ae_text::Document;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn app() -> App {
        App::with_layout(Document::empty(), Layout::Qwerty)
    }

    fn press(app: &mut App, keys: &str) {
        for key in keys.chars() {
            let code = match key {
                '\n' => KeyCode::Enter,
                key => KeyCode::Char(key),
            };
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        }
    }

    fn text(app: &App) -> String {
        app.document().text_in(0, app.document().len_chars())
    }

    fn tell(app: &mut App, notice: Notice, clock: &str) {
        app.notices.notify(notice, clock.to_string(), clock::now());
    }

    fn agent() -> Notice {
        let text = "finished · ● 6 hunks";
        let notice = Notice::info("claude-code", text).by_ai();
        notice.action("review-open").about("claude-code s1")
    }

    #[test]
    fn messages_are_in_columns_with_their_time_first() {
        let mut app = app();
        tell(&mut app, Notice::alarm("biji", "Call the dentist"), "14:30");
        app.notices.echo("Saved.".into(), "14:31".into());
        tell(&mut app, agent(), "14:32");
        press(&mut app, "*>");
        assert_eq!(
            text(&app),
            "\
14:32  ◆ claude-code  finished · ● 6 hunks · @ h
14:31    ae           Saved.
14:30  ▲ biji         Call the dentist
"
        );
        assert_eq!(app.notices.on_screen(9, clock::now()).0.len(), 0);

        tell(&mut app, Notice::info("disk", "a\nb\n"), "14:33");
        press(&mut app, "*>");
        let again = text(&app);
        assert!(
            again.starts_with(
                "14:33    disk         a\n                      b\n14:32  ◆ claude-code"
            ),
            "{again}"
        );
    }

    /// What is new has its source in bold, in its colour, and its text
    /// plain; what was read is muted, but for the mark.
    #[test]
    fn messages_say_whose_they_are_and_which_are_new() {
        use ae_config::fossa;
        use ratatui::style::{Color, Modifier};

        let mut app = app();
        app.notices.echo("Saved.".into(), "14:29".into());
        tell(&mut app, Notice::alarm("biji", "Call the dentist"), "14:30");
        tell(&mut app, Notice::error("config", "It is wrong"), "14:31");
        tell(&mut app, agent(), "14:32");
        let asks = Notice::alarm("claude-code", "waits for you").by_ai();
        tell(&mut app, asks, "14:33");
        tell(&mut app, Notice::info("disk", "notes.md changed"), "14:34");
        let draw = |app: &mut App, width| {
            let backend = ratatui::backend::TestBackend::new(width, 24);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal.draw(|frame| crate::ui::draw(frame, app)).unwrap();
            let screen = terminal.backend().buffer().clone();
            let row = |y| -> String { (0..width).map(|x| screen[(x, y)].symbol()).collect() };
            ((0..24).map(row).collect::<Vec<_>>(), screen)
        };
        // Each row's mark, source and text: their colours and weights.
        let looks = |app: &mut App, text: &str| {
            let (rows, screen) = draw(app, 70);
            let y = rows.iter().position(|row| row.contains(text)).unwrap();
            let at = rows[y].find(text).unwrap();
            let at = rows[y][..at].chars().count() as u16;
            [9, 11, at].map(|x| {
                let cell = &screen[(x, y as u16)];
                (cell.fg, cell.modifier.contains(Modifier::BOLD))
            })
        };
        let rgb = |(r, g, b): fossa::Rgb| Color::Rgb(r, g, b);
        let (fg, muted) = (rgb(fossa::FG), rgb(fossa::MUTED));
        let marks = [
            ("Call the", Some(rgb(fossa::ATTENTION))),
            ("It is", Some(rgb(fossa::ERROR))),
            ("finished", Some(rgb(fossa::AGENT))),
            ("waits for", Some(rgb(fossa::AGENT))),
            ("notes.md", None),
        ];
        press(&mut app, "*>");
        for (text, mark) in marks {
            let [shown, source, said] = looks(&mut app, text);
            assert_eq!(mark.unwrap_or(shown.0), shown.0, "{text}");
            assert_eq!(source, (mark.unwrap_or(fg), true), "{text}");
            assert_eq!(said, (fg, false), "{text}");
        }
        assert_eq!(looks(&mut app, "Saved")[1..], [(muted, false); 2]);
        let (rows, screen) = draw(&mut app, 70);
        let time = rows.iter().position(|row| row.contains("14:30  ")).unwrap();
        assert_eq!(screen[(2, time as u16)].fg, rgb(fossa::DIM));
        insta::assert_snapshot!("messages_70", rows.join("\n"));
        insta::assert_snapshot!("messages_30", draw(&mut app, 30).0.join("\n"));

        press(&mut app, "*>");
        for (text, mark) in marks {
            let [shown, source, said] = looks(&mut app, text);
            assert_eq!(mark.unwrap_or(shown.0), shown.0, "{text}");
            assert_eq!([source, said], [(muted, false); 2], "{text}");
        }
        // On the cursor's line that wouldn't be readable enough.
        press(&mut app, "l");
        let (shown, moved) = draw(&mut app, 70);
        let tint = fossa::blend(fossa::LINE, fossa::BG, fossa::CURSOR_LINE_TINT);
        let here = (0..24u16).find(|y| moved[(2, *y)].bg == rgb(tint));
        let here = here.expect("the cursor's line is on screen");
        assert!(shown[usize::from(here)].contains("14:3"), "{shown:?}");
        assert_eq!(moved[(2, here)].fg, muted);
    }

    #[test]
    fn dismissing_reads_them_by_key_or_by_name() {
        for keys in ["!>", ">dismiss-notifications\n"] {
            let mut app = app();
            tell(&mut app, agent(), "14:32");
            tell(&mut app, Notice::alarm("biji", "x"), "14:32");
            press(&mut app, keys);
            assert!(app.message_history().iter().all(|m| m.read), "{keys}");
            assert_eq!(app.status_message(), None, "{keys}");
            press(&mut app, keys);
            assert_eq!(app.status_message(), Some("No notifications to dismiss."));
        }
    }

    #[test]
    fn running_the_action_sees_it_whatever_ran_it() {
        // A key, the command line, the palette ("* Space").
        for keys in ["@h", ">review-open\n", "* review-open\n"] {
            let mut app = app();
            tell(&mut app, agent(), "14:32");
            press(&mut app, keys);
            assert!(app.message_history()[0].read, "{keys}");
        }
    }

    #[test]
    fn dnd_with_or_without_a_time_by_either_name() {
        let quiet = |app: &App, after: u64| {
            let later = clock::now() + Duration::from_secs(after);
            app.notices.is_quiet_at(later)
        };
        let mut toggled = app();
        press(&mut toggled, ">dnd\n");
        assert!(toggled.command_line.is_none(), "runs at once");
        assert!(quiet(&toggled, 1_000_000), "until it runs again");
        press(&mut toggled, ">do-not-disturb\n");
        assert!(!toggled.notices.is_quiet());

        for typed in [">dnd 30m\n", ">do-not-disturb 30m\n"] {
            let mut timed = app();
            press(&mut timed, typed);
            assert!(quiet(&timed, 1_790) && !quiet(&timed, 1_800), "{typed}");
            press(&mut timed, ">dnd 1h\n");
            assert!(quiet(&timed, 3_590), "a new end, not off");
        }

        let mut wrong = app();
        press(&mut wrong, ">dnd soon\n");
        assert!(wrong.command_line.is_some(), "still there to fix");
        assert!(!wrong.notices.is_quiet());
    }

    #[test]
    fn your_aliases_keep_the_built_in_one() {
        let mut app = app();
        let keymap = "[aliases]\nw = \"save\"\n";
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("keymap.toml"), keymap).unwrap();
        let system = zigen::KEYMAP;
        let loaded = ae_config::load(Some(dir.path()), None, Some(system)).unwrap();
        app.modal.set_keymap(loaded.keymap.unwrap());
        assert_eq!(app.modal.resolve_command_alias("w"), "save");
        assert_eq!(app.modal.resolve_command_alias("dnd"), "do-not-disturb");
    }

    #[test]
    fn the_allow_list_and_the_time_come_from_the_options() {
        let mut app = app();
        let config = ae_config::Config {
            notification_seconds: 60,
            notification_allow: vec!["biji".to_string()],
            ..Default::default()
        };
        app.attach_config(config, None, None);
        press(&mut app, ">dnd\n");
        tell(&mut app, Notice::info("biji", "x"), "14:32");
        tell(&mut app, Notice::info("disk", "y"), "14:32");
        let later = clock::now() + Duration::from_secs(50);
        assert_eq!(app.notices.on_screen(9, later).0.len(), 1);
    }

    /// A file open in ae, and the way to change it from outside.
    fn app_on_file(dir: &std::path::Path) -> (App, impl Fn(&str)) {
        let path = dir.join("notes.txt");
        std::fs::write(&path, "original").unwrap();
        let document = Document::open(path.to_str().unwrap()).unwrap();
        let app = App::with_layout(document, Layout::Qwerty);
        let outside = move |text: &str| std::fs::write(&path, text).unwrap();
        (app, outside)
    }

    fn ctrl(app: &mut App, key: char) {
        app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::CONTROL));
    }

    fn on_screen(app: &App) -> Vec<(Kind, String)> {
        let (shown, _) = app.notices.on_screen(9, clock::now());
        let notices = shown.iter().map(|shown| &shown.message.notice);
        notices
            .map(|n| (n.kind, format!("{}: {}", n.source, n.text)))
            .collect()
    }

    #[test]
    fn a_file_changed_outside_with_unsaved_edits_is_an_alarm_until_resolved() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, outside) = app_on_file(dir.path());
        press(&mut app, "\nmine ");
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::ALT));
        outside("theirs");
        app.check_external_changes();
        assert_eq!(app.status_message(), None);
        let alarm = on_screen(&app);
        assert_eq!(alarm.len(), 1);
        assert_eq!(alarm[0].0, Kind::Alarm);
        assert!(alarm[0].1.contains("notes.txt changed on disk, and you"));

        ctrl(&mut app, 'r');
        assert!(app.status_message().unwrap().contains("ctrl+r again"));
        assert_eq!(on_screen(&app), alarm, "it only asked");
        ctrl(&mut app, 'r');
        assert_eq!(text(&app), "theirs");
        assert!(on_screen(&app).is_empty());
    }

    #[test]
    fn saving_over_a_change_outside_asks_in_the_echo_area_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, outside) = app_on_file(dir.path());
        press(&mut app, "\nmine ");
        outside("theirs");
        ctrl(&mut app, 's');
        assert!(app.status_message().unwrap().contains("ctrl+s again"));
        assert!(on_screen(&app).is_empty());
        ctrl(&mut app, 's');
        assert_eq!(app.status_message(), Some("Saved."));

        // Told before the save, the alarm is over once it is done.
        press(&mut app, "more ");
        outside("theirs again");
        app.check_external_changes();
        assert_eq!(on_screen(&app).len(), 1);
        ctrl(&mut app, 's');
        assert_eq!(on_screen(&app).len(), 1, "it only asked");
        ctrl(&mut app, 's');
        assert!(on_screen(&app).is_empty());
    }

    #[test]
    fn answers_that_never_reached_the_messages_do() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _) = app_on_file(dir.path());
        app.attach_project(
            ae_history::ProjectId::discover(dir.path()).unwrap(),
            dir.path().join("state"),
        );
        press(&mut app, "@=");
        press(&mut app, "@zno\n");
        let said: Vec<&str> = app
            .message_history()
            .iter()
            .map(|message| message.notice.text.as_str())
            .collect();
        assert_eq!(said.len(), 2, "{said:?}");
        assert_eq!(app.status_message(), Some(said[1]));
    }
}

//! What deserves a notification, and the commands about them
//! (docs/decisions/0026-placement-notifications-scratchpad.md §3). The
//! rule: the answer to a key goes to the echo area; what happened on
//! its own is a notification.

use std::time::{Duration, Instant};

use ae_translations::tr;
use unicode_width::UnicodeWidthStr;

use super::App;
use crate::notices::{Kind, Notice};

/// The shortest wait for a border to drain: with a second or two to
/// leave, a column goes faster than anyone sees.
const SHORTEST_DRAIN: Duration = Duration::from_millis(50);

/// The time of day a message carries.
pub(super) fn clock() -> String {
    if cfg!(test) {
        return "14:31".to_string(); // the snapshots show it
    }
    ae_history::format_clock(ae_history::now_unix())
}

impl App {
    // Nothing notifies yet: the next commits do.
    #[allow(dead_code)]
    pub(crate) fn notify(&mut self, notice: Notice) {
        self.notices.notify(notice, clock(), Instant::now());
    }

    /// The options about notifications changed.
    pub(super) fn configure_notices(&mut self) {
        let time = Duration::from_secs(self.config.notification_seconds);
        self.notices.configure(time, Vec::new());
    }

    /// `! >`.
    pub(super) fn dismiss_notifications(&mut self) {
        if !self.notices.dismiss() {
            self.set_status_message(tr!(self.catalog, "notice-none"));
        }
    }

    /// `*messages*`: every message, newest first, one under another in
    /// columns. A message of several lines goes on under its own text.
    pub(super) fn messages_text(&self) -> String {
        let kind = |kind| match kind {
            Kind::Echo => tr!(self.catalog, "notice-kind-echo"),
            Kind::Info => tr!(self.catalog, "notice-kind-info"),
            Kind::Alarm => tr!(self.catalog, "notice-kind-alarm"),
        };
        let messages: Vec<_> = self
            .message_history()
            .iter()
            .rev()
            .map(|message| (message, kind(message.notice.kind)))
            .collect();
        let sources = messages.iter().map(|(m, _)| m.notice.source.width());
        let source_width = sources.max().unwrap_or(0);
        let kinds = messages.iter().map(|(_, kind)| kind.width());
        let kind_width = kinds.max().unwrap_or(0);
        let pad = |text: &str, width: usize| {
            let missing = width.saturating_sub(text.width());
            format!("{text}{}", " ".repeat(missing))
        };

        let mut text = String::new();
        for (message, kind) in messages {
            let mark = if message.read { " " } else { "•" };
            let start = format!(
                "{mark} {}  {}  {}  ",
                message.clock,
                pad(&message.notice.source, source_width),
                pad(&kind, kind_width),
            );
            let below = format!("\n{}", " ".repeat(start.width()));
            text.push_str(&start);
            text.push_str(&message.notice.text.trim_end().replace('\n', &below));
            if let Some(command) = message.notice.action {
                text.push_str(&format!(" · {}", self.command_key_label(command)));
            }
            text.push('\n');
        }
        text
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
        app.notices
            .notify(notice, clock.to_string(), Instant::now());
    }

    fn agent() -> Notice {
        let text = "4 files changed, 6 hunks";
        let notice = Notice::info("claude-code", text).by_ai();
        notice.action("review-open").about("claude-code s1")
    }

    #[test]
    fn messages_are_in_columns_with_a_dot_on_what_was_unread() {
        let mut app = app();
        tell(&mut app, Notice::alarm("biji", "Call the dentist"), "14:30");
        app.notices.echo("Saved.".into(), "14:31".into());
        tell(&mut app, agent(), "14:32");
        press(&mut app, "*>");
        assert_eq!(
            text(&app),
            "\
• 14:32  claude-code  info   4 files changed, 6 hunks · @ h
  14:31  ae           echo   Saved.
• 14:30  biji         alarm  Call the dentist
"
        );
        assert_eq!(app.notices.on_screen(9, Instant::now()).0.len(), 0);

        tell(&mut app, Notice::info("disk", "a\nb\n"), "14:33");
        press(&mut app, "*>");
        let again = text(&app);
        assert!(
            again.starts_with(
                "• 14:33  disk         info   a\n                             b\n  14:32"
            ),
            "{again}"
        );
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
}

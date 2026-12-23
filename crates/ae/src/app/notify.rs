//! What deserves a notification, and the commands about them
//! (docs/decisions/0026-placement-notifications-scratchpad.md §3). The
//! rule: the answer to a key goes to the echo area; what happened on
//! its own is a notification.

use std::time::{Duration, Instant};

use super::App;
use crate::notices::Notice;

/// The shortest wait for a border to drain: with a second or two to
/// leave, a column goes faster than anyone sees.
const SHORTEST_DRAIN: Duration = Duration::from_millis(50);

/// The time of day a message carries.
pub(super) fn clock() -> String {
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

    /// How long until a notification needs the screen drawn again.
    /// `None` when none does.
    pub fn next_notice_change(&self, now: Instant) -> Option<Duration> {
        self.notices
            .next_change(self.notice_columns, now)
            .map(|wait| wait.max(SHORTEST_DRAIN))
    }
}

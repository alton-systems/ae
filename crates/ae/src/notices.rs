//! What ae says on its own (docs/decisions/
//! 0026-placement-notifications-scratchpad.md §3): the record of every
//! message, and which notifications are on the screen.
//!
//! Nothing here reads a clock or draws: "now" is always a parameter, so
//! the tests don't sleep. `crate::notice_view` draws, `App` decides what
//! is worth a notification (`app/notify.rs`).

use std::time::{Duration, Instant};

use crate::desktop::Desktop;

/// How many messages the record keeps; past it the oldest goes.
const RECORD_LIMIT: usize = 1000;

/// The source of what the echo area said.
const ECHO_SOURCE: &str = "ae";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The echo area's answer to what you did. Always read.
    Echo,
    /// Leaves by itself.
    Info,
    /// Stays until seen.
    Alarm,
}

/// Something to notify.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub source: String,
    pub kind: Kind,
    /// The source is an AI agent: drawn in the agent's colour.
    pub ai: bool,
    /// Something went wrong, or was refused: an alarm in the error's
    /// colour.
    pub error: bool,
    pub text: String,
    /// The word of `text` in bold: the tool an agent asks for.
    pub strong: Option<String>,
    /// A quiet line under the text: where to answer.
    pub detail: Option<String>,
    /// The same in fewer words, for where `detail` leaves no room for the
    /// time beside it.
    pub short_detail: Option<String>,
    /// What the desktop says in place of `text`, where nothing around it
    /// tells which project it is.
    pub on_desktop: Option<String>,
    /// An agent waits for you since then, in Unix seconds.
    pub waits_since: Option<u64>,
    /// The command to act on it. Shown by its key; running it, in
    /// whatever way, sees the notification.
    pub action: Option<&'static str>,
    /// What it is about. A newer one about the same thing takes its
    /// place, and [`Notices::withdraw`] finds it by this.
    pub key: Option<String>,
}

impl Notice {
    pub fn info(source: impl Into<String>, text: impl Into<String>) -> Self {
        Notice {
            source: source.into(),
            kind: Kind::Info,
            ai: false,
            error: false,
            text: text.into(),
            strong: None,
            detail: None,
            short_detail: None,
            on_desktop: None,
            waits_since: None,
            action: None,
            key: None,
        }
    }

    pub fn alarm(source: impl Into<String>, text: impl Into<String>) -> Self {
        Notice {
            kind: Kind::Alarm,
            ..Notice::info(source, text)
        }
    }

    /// An alarm because something went wrong.
    pub fn error(source: impl Into<String>, text: impl Into<String>) -> Self {
        Notice {
            error: true,
            ..Notice::alarm(source, text)
        }
    }

    pub fn by_ai(self) -> Self {
        Notice { ai: true, ..self }
    }

    pub fn action(self, command: &'static str) -> Self {
        Notice {
            action: Some(command),
            ..self
        }
    }

    pub fn about(self, key: impl Into<String>) -> Self {
        Notice {
            key: Some(key.into()),
            ..self
        }
    }

    /// The shape that says what it is (docs/fossa.md, "The
    /// notifications"); its colour says whose. Background work has none.
    pub fn mark(&self) -> Option<&'static str> {
        match (self.kind, self.ai) {
            _ if self.error => Some("✗"),
            (_, true) => Some("◆"),
            (Kind::Alarm, false) => Some("▲"),
            (_, false) => None,
        }
    }

    /// Whether its time of day says something: an alarm's does, and what
    /// just happened is always "now".
    pub fn has_a_time(&self) -> bool {
        self.kind == Kind::Alarm && !self.ai && !self.error
    }
}

/// One entry of the record (`* >`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    id: u64,
    /// The time of day, as shown: `14:32`.
    pub clock: String,
    pub notice: Notice,
    pub read: bool,
}

/// A notification not seen yet: on the screen, or an alarm that do not
/// disturb holds.
#[derive(Debug)]
struct Live {
    id: u64,
    /// `None` for an alarm, which has no time to run out.
    countdown: Option<Countdown>,
}

#[derive(Debug)]
struct Countdown {
    whole: Duration,
    /// What was left at `since`, or is left while it doesn't run.
    left: Duration,
    /// `None` while the terminal is out of focus.
    since: Option<Instant>,
}

impl Countdown {
    fn left(&self, now: Instant) -> Duration {
        let run = self
            .since
            .map_or(Duration::ZERO, |since| now.saturating_duration_since(since));
        self.left.saturating_sub(run)
    }
}

/// Do not disturb is on, until `until` or until turned off.
#[derive(Debug, Clone, Copy)]
struct Quiet {
    until: Option<Instant>,
}

/// A notification to draw.
#[derive(Debug, Clone, Copy)]
pub struct Shown<'a> {
    pub message: &'a Message,
    /// How much of an info's time is left, 0.0 to 1.0. An alarm's is
    /// always 1.0.
    pub left: f32,
}

#[derive(Debug)]
pub struct Notices {
    /// Oldest first.
    record: Vec<Message>,
    /// In the order they came: the last is on top.
    live: Vec<Live>,
    quiet: Option<Quiet>,
    /// Whether the terminal has the focus. Until it says otherwise, it
    /// does.
    focused: bool,
    /// What the desktop is still to be told.
    pending_desktop: Vec<Desktop>,
    /// The notifications it was told to show, by id.
    on_desktop: Vec<u64>,
    next_id: u64,
    /// `notification_seconds`.
    info_time: Duration,
    /// `notification_allow`.
    allow: Vec<String>,
}

impl Default for Notices {
    fn default() -> Self {
        Notices {
            record: Vec::new(),
            live: Vec::new(),
            quiet: None,
            focused: true,
            pending_desktop: Vec::new(),
            on_desktop: Vec::new(),
            next_id: 1,
            info_time: Duration::from_secs(5),
            allow: Vec::new(),
        }
    }
}

impl Notices {
    pub fn configure(&mut self, info_time: Duration, allow: Vec<String>) {
        self.info_time = info_time;
        self.allow = allow;
    }

    /// Every message, oldest first.
    pub fn record(&self) -> &[Message] {
        &self.record
    }

    /// The echo area said `text`.
    pub fn echo(&mut self, text: String, clock: String) {
        self.push(
            Notice {
                kind: Kind::Echo,
                ..Notice::info(ECHO_SOURCE, text)
            },
            clock,
            true,
        );
    }

    /// Something done on its own that nobody needs to be told: a line in
    /// the record, already read.
    pub fn note(&mut self, source: &str, text: String, clock: String) {
        self.push(Notice::info(source, text), clock, true);
    }

    fn push(&mut self, notice: Notice, clock: String, read: bool) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.record.push(Message {
            id,
            clock,
            notice,
            read,
        });
        if self.record.len() > RECORD_LIMIT {
            // One still to be seen stays, however old.
            let live = &self.live;
            let oldest = self
                .record
                .iter()
                .position(|m| live.iter().all(|l| l.id != m.id));
            if let Some(oldest) = oldest {
                self.record.remove(oldest);
            }
        }
        id
    }

    /// Tells `notice`: on the screen, unless do not disturb keeps it for
    /// the record. One about the same thing that is still there is
    /// updated in place, and its time starts over.
    pub fn notify(&mut self, notice: Notice, clock: String, now: Instant) {
        self.tick(now);
        let shows = self.gets_through(&notice.source);
        let kind = notice.kind;
        let place = notice.key.as_ref().and_then(|key| {
            self.live.iter().position(|live| {
                self.message(live.id)
                    .is_some_and(|m| m.notice.key.as_ref() == Some(key))
            })
        });
        let id = match place.map(|place| self.live[place].id) {
            Some(id) => {
                self.update(id, notice, clock);
                id
            }
            None => self.push(notice, clock, false),
        };
        // An info that do not disturb holds back is only in the record.
        let live = (shows || kind == Kind::Alarm).then(|| Live {
            id,
            countdown: (kind != Kind::Alarm).then(|| Countdown {
                whole: self.info_time,
                left: self.info_time,
                since: self.focused.then_some(now),
            }),
        });
        match (place, live) {
            (Some(place), Some(live)) => self.live[place] = live,
            (Some(place), None) => {
                self.live.remove(place);
            }
            (None, Some(live)) => self.live.push(live),
            (None, None) => {}
        }
        if shows {
            self.tell_desktop(id);
        }
    }

    /// The notification `id` goes to the desktop too, if ae is out of
    /// focus.
    fn tell_desktop(&mut self, id: u64) {
        if self.focused {
            return;
        }
        let Some(message) = self.message(id) else {
            return;
        };
        let notice = &message.notice;
        // The mark first: a desktop's rules tell them apart by it
        // (contrib/themes/fossa/dunstrc).
        let title = match notice.mark() {
            Some(mark) => format!("{mark} {}", notice.source),
            None => notice.source.clone(),
        };
        let text = notice.on_desktop.as_ref().unwrap_or(&notice.text);
        let clock = notice.has_a_time().then_some(&message.clock);
        let lines = [Some(text), notice.detail.as_ref(), clock];
        let lines: Vec<&str> = lines.into_iter().flatten().map(String::as_str).collect();
        let is_alarm = notice.kind == Kind::Alarm;
        let show = Desktop::Show {
            id,
            title,
            body: lines.join("\n"),
            alarm: is_alarm,
            leaves_after: (!is_alarm).then_some(self.info_time),
        };
        self.pending_desktop.push(show);
        if !self.on_desktop.contains(&id) {
            self.on_desktop.push(id);
        }
    }

    /// What to tell the desktop since the last time.
    pub fn take_desktop(&mut self) -> Vec<Desktop> {
        std::mem::take(&mut self.pending_desktop)
    }

    /// The message `id` now says `notice`, and is the newest.
    fn update(&mut self, id: u64, notice: Notice, clock: String) {
        if let Some(index) = self.record.iter().position(|m| m.id == id) {
            let mut message = self.record.remove(index);
            message.notice = notice;
            message.clock = clock;
            self.record.push(message);
        }
    }

    fn message(&self, id: u64) -> Option<&Message> {
        self.record.iter().rev().find(|m| m.id == id)
    }

    fn gets_through(&self, source: &str) -> bool {
        self.quiet.is_none() || self.allow.iter().any(|allowed| allowed == source)
    }

    /// Whether the live notification `id` is on the screen, not held.
    fn is_showing(&self, id: u64) -> bool {
        self.message(id)
            .is_some_and(|m| self.gets_through(&m.notice.source))
    }

    /// Lets time pass: infos whose time ran out leave, still unread, and
    /// do not disturb ends when it should.
    pub fn tick(&mut self, now: Instant) {
        self.live.retain(|live| {
            live.countdown
                .as_ref()
                .is_none_or(|countdown| !countdown.left(now).is_zero())
        });
        if let Some(Quiet { until: Some(until) }) = self.quiet
            && now >= until
        {
            self.stop_holding();
        }
    }

    /// Do not disturb is over: the alarms it held show.
    fn stop_holding(&mut self) {
        let held: Vec<u64> = self
            .live
            .iter()
            .map(|live| live.id)
            .filter(|id| !self.is_showing(*id))
            .collect();
        self.quiet = None;
        for id in held {
            self.tell_desktop(id);
        }
    }

    /// The terminal got or lost the focus. An info's time runs only with
    /// it, so it is still there when you come back.
    pub fn is_focused(&self) -> bool {
        self.focused
    }

    pub fn set_focused(&mut self, focused: bool, now: Instant) {
        self.tick(now);
        if self.focused == focused {
            return;
        }
        self.focused = focused;
        for countdown in self.live.iter_mut().filter_map(|l| l.countdown.as_mut()) {
            countdown.left = countdown.left(now);
            countdown.since = focused.then_some(now);
        }
    }

    /// At most `most` notifications to draw, newest first, and how many
    /// more there are. When not all fit, alarms go before infos.
    pub fn on_screen(&self, most: usize, now: Instant) -> (Vec<Shown<'_>>, usize) {
        let mut showing: Vec<(usize, Shown)> = self
            .live
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, live)| self.is_showing(live.id))
            .filter_map(|(place, live)| {
                let left = live.countdown.as_ref().map_or(1.0, |countdown| {
                    countdown.left(now).as_secs_f32() / countdown.whole.as_secs_f32()
                });
                let message = self.message(live.id)?;
                Some((place, Shown { message, left }))
            })
            .filter(|(_, shown)| shown.left > 0.0)
            .collect();
        let more = showing.len().saturating_sub(most);
        showing.sort_by_key(|(_, shown)| shown.message.notice.kind != Kind::Alarm);
        showing.truncate(most);
        showing.sort_by_key(|(place, _)| std::cmp::Reverse(*place));
        (showing.into_iter().map(|(_, shown)| shown).collect(), more)
    }

    /// How long until something here changes by itself: a border of
    /// `columns` columns drains by one, an info leaves, do not disturb
    /// ends. `None` when nothing will.
    pub fn next_change(&self, columns: u16, now: Instant) -> Option<Duration> {
        let drains = self
            .live
            .iter()
            .filter(|live| self.is_showing(live.id))
            .filter_map(|live| live.countdown.as_ref())
            .filter(|countdown| countdown.since.is_some())
            .map(|countdown| {
                let left = countdown.left(now);
                let column = countdown.whole / u32::from(columns.max(1));
                // The columns still full once this one is gone.
                let full = (left.as_nanos().saturating_sub(1)) / column.as_nanos().max(1);
                left.saturating_sub(column * full as u32)
            });
        let quiet = self
            .quiet
            .and_then(|quiet| quiet.until)
            .map(|until| until.saturating_duration_since(now));
        drains.chain(quiet).min()
    }

    /// `command` ran: a notification whose action it is was seen. With
    /// `about`, only the one about that.
    pub fn command_ran(&mut self, command: &str, about: Option<&str>) {
        self.see(|message| {
            message.notice.action == Some(command)
                && (about.is_none() || message.notice.key.as_deref() == about)
        });
    }

    /// `* >` was opened: everything in it was seen.
    pub fn see_all(&mut self) {
        self.see(|_| true);
    }

    /// Puts away what is on the screen, "+N more" included. `false` when
    /// there was nothing: what do not disturb holds isn't.
    pub fn dismiss(&mut self) -> bool {
        let showing: Vec<u64> = self
            .live
            .iter()
            .map(|live| live.id)
            .filter(|id| self.is_showing(*id))
            .collect();
        self.see(|message| showing.contains(&message.id));
        !showing.is_empty()
    }

    /// What `key` was about is over: it leaves the screen, as read.
    pub fn withdraw(&mut self, key: &str) {
        self.see(|message| message.notice.key.as_deref() == Some(key));
    }

    /// The same, leaving an info to its time.
    pub fn withdraw_alarm(&mut self, key: &str) {
        self.see(|message| {
            message.notice.kind == Kind::Alarm && message.notice.key.as_deref() == Some(key)
        });
    }

    /// No notification is there any more, as if none had been told.
    #[cfg(test)]
    pub fn forget_live(&mut self) {
        self.live.clear();
    }

    /// What isn't seen yet, on the screen or held.
    #[cfg(test)]
    pub fn live(&self) -> impl Iterator<Item = &Notice> {
        let messages = self.live.iter().filter_map(|live| self.message(live.id));
        messages.map(|message| &message.notice)
    }

    /// Whether the notification about `key` is on the screen or held.
    pub fn is_live(&self, key: &str) -> bool {
        self.live
            .iter()
            .filter_map(|live| self.message(live.id))
            .any(|message| message.notice.key.as_deref() == Some(key))
    }

    fn see(&mut self, which: impl Fn(&Message) -> bool) {
        for message in self.record.iter_mut().filter(|m| !m.read) {
            if which(message) {
                message.read = true;
                let id = message.id;
                self.live.retain(|live| live.id != id);
                if self.on_desktop.contains(&id) {
                    self.on_desktop.retain(|shown| *shown != id);
                    self.pending_desktop.push(Desktop::Close { id });
                }
            }
        }
    }

    /// Turns do not disturb on, until `until` or until turned off. What
    /// is on the screen goes too: alarms are held, infos stay unread in
    /// the record.
    pub fn start_quiet(&mut self, until: Option<Instant>, now: Instant) {
        self.tick(now);
        self.quiet = Some(Quiet { until });
        let held_back: Vec<u64> = self
            .live
            .iter()
            .filter(|live| live.countdown.is_some() && !self.is_showing(live.id))
            .map(|live| live.id)
            .collect();
        self.live.retain(|live| !held_back.contains(&live.id));
    }

    /// Turns it off: the alarms it held show.
    pub fn end_quiet(&mut self, now: Instant) {
        self.tick(now);
        self.stop_holding();
    }

    pub fn is_quiet(&self) -> bool {
        self.quiet.is_some()
    }

    #[cfg(test)]
    pub fn is_quiet_at(&self, now: Instant) -> bool {
        self.quiet
            .is_some_and(|quiet| quiet.until.is_none_or(|until| now < until))
    }

    /// How many alarms do not disturb holds.
    pub fn held(&self) -> usize {
        self.live
            .iter()
            .filter(|live| !self.is_showing(live.id))
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ae_history::clock;

    /// A model and a clock that only moves when told.
    struct Desk {
        notices: Notices,
        now: Instant,
    }

    impl Desk {
        fn new() -> Self {
            Desk {
                notices: Notices::default(),
                now: clock::now(),
            }
        }

        fn notify(&mut self, notice: Notice) {
            let clock = "14:32".to_string();
            self.notices.notify(notice, clock, self.now);
        }

        fn info(&mut self, text: &str) {
            self.notify(Notice::info("disk", text));
        }

        fn alarm(&mut self, text: &str) {
            self.notify(Notice::alarm("biji", text));
        }

        fn wait(&mut self, millis: u64) {
            self.now += Duration::from_millis(millis);
            self.notices.tick(self.now);
        }

        fn shown_of(&self, most: usize) -> (Vec<String>, usize) {
            let (shown, more) = self.notices.on_screen(most, self.now);
            let texts = shown.iter().map(|s| s.message.notice.text.clone());
            (texts.collect(), more)
        }

        fn shown(&self) -> Vec<String> {
            self.shown_of(100).0
        }

        fn unread(&self) -> Vec<String> {
            let unread = self.notices.record().iter().filter(|m| !m.read);
            unread.map(|m| m.notice.text.clone()).collect()
        }
    }

    #[test]
    fn an_info_leaves_on_its_time_unread_and_an_alarm_stays() {
        let mut desk = Desk::new();
        desk.info("a");
        desk.alarm("b");
        desk.wait(4_999);
        assert_eq!(desk.shown(), ["b", "a"]);
        desk.wait(1);
        assert_eq!(desk.shown(), ["b"]);
        desk.wait(1_000_000);
        assert_eq!(desk.shown(), ["b"]);
        assert_eq!(desk.unread(), ["a", "b"]);
    }

    #[test]
    fn the_newest_is_on_top_and_alarms_take_the_places_first() {
        let mut desk = Desk::new();
        desk.alarm("alarm");
        for text in ["one", "two", "three"] {
            desk.info(text);
        }
        assert_eq!(desk.shown(), ["three", "two", "one", "alarm"]);
        let (shown, more) = desk.shown_of(3);
        assert_eq!(
            (shown.as_slice(), more),
            (&["three", "two", "alarm"].map(String::from)[..], 1)
        );
        assert_eq!(desk.shown_of(1), (vec!["alarm".to_string()], 3));
    }

    #[test]
    fn one_about_the_same_thing_takes_its_place_and_its_time_starts_over() {
        let mut desk = Desk::new();
        desk.notify(Notice::info("disk", "old").about("a.rs"));
        desk.info("other");
        desk.wait(4_000);
        desk.notify(Notice::info("disk", "new").about("a.rs"));
        assert_eq!(desk.shown(), ["other", "new"], "where the old one was");
        desk.wait(4_000);
        assert_eq!(desk.shown(), ["new"]);
        assert_eq!(desk.notices.record().len(), 2);

        desk.wait(1_000);
        desk.notify(Notice::info("disk", "later").about("a.rs"));
        assert_eq!(desk.notices.record().len(), 3, "that one had left");
    }

    #[test]
    fn an_info_can_become_an_alarm_in_place() {
        let mut desk = Desk::new();
        desk.notify(Notice::info("disk", "reloaded").about("a.rs"));
        desk.notify(Notice::alarm("disk", "changed").about("a.rs"));
        desk.wait(60_000);
        assert_eq!(desk.shown(), ["changed"]);
    }

    #[test]
    fn each_way_of_being_seen_takes_it_off_the_screen_as_read() {
        let review = || Notice::alarm("claude-code", "x").action("review-open");
        type See = fn(&mut Notices);
        let ways: [See; 3] = [
            |notices| notices.command_ran("review-open", None),
            |notices| notices.see_all(),
            |notices| assert!(notices.dismiss()),
        ];
        for way in ways {
            let mut desk = Desk::new();
            desk.notify(review());
            desk.notices.command_ran("reload-buffer", None);
            assert_eq!(desk.shown(), ["x"], "another command");
            way(&mut desk.notices);
            assert!(desk.shown().is_empty() && desk.unread().is_empty());
        }
    }

    #[test]
    fn a_command_about_one_thing_sees_only_its_notification() {
        let mut desk = Desk::new();
        for file in ["a", "b"] {
            desk.notify(
                Notice::alarm("disk", file)
                    .action("reload-buffer")
                    .about(file),
            );
        }
        desk.notices.command_ran("reload-buffer", Some("a"));
        assert_eq!(desk.shown(), ["b"]);
    }

    #[test]
    fn a_withdrawn_alarm_is_read_and_the_others_stay() {
        let mut desk = Desk::new();
        desk.notify(Notice::alarm("claude-code", "waiting").about("session 1"));
        desk.notify(Notice::alarm("claude-code", "stopped").about("session 2"));
        assert!(desk.notices.is_live("session 1"));
        desk.notices.withdraw("session 1");
        assert!(!desk.notices.is_live("session 1"));
        assert_eq!(desk.shown(), ["stopped"]);
        assert_eq!(desk.unread(), ["stopped"]);
    }

    #[test]
    fn an_infos_time_stops_while_the_terminal_is_out_of_focus() {
        let mut desk = Desk::new();
        desk.info("before");
        desk.wait(3_000);
        desk.notices.set_focused(false, desk.now);
        desk.info("while away");
        desk.wait(3_600_000);
        assert_eq!(desk.shown(), ["while away", "before"]);
        assert_eq!(desk.notices.next_change(30, desk.now), None);
        desk.notices.set_focused(true, desk.now);
        desk.wait(2_000);
        assert_eq!(desk.shown(), ["while away"]);
        desk.wait(3_000);
        assert!(desk.shown().is_empty());
    }

    #[test]
    fn do_not_disturb_keeps_everything_for_the_record_and_holds_alarms() {
        let mut desk = Desk::new();
        desk.info("already there");
        desk.alarm("already there too");
        desk.notices.start_quiet(None, desk.now);
        assert!(desk.shown().is_empty());
        desk.info("info");
        desk.alarm("alarm");
        assert!(desk.shown().is_empty());
        assert_eq!(desk.notices.held(), 2);
        assert!(!desk.notices.dismiss(), "nothing on the screen to put away");
        assert_eq!(desk.unread().len(), 4);

        desk.notices.end_quiet(desk.now);
        assert_eq!(desk.shown(), ["alarm", "already there too"], "no infos");
        assert_eq!(desk.notices.held(), 0);
    }

    #[test]
    fn do_not_disturb_ends_on_its_time_and_a_new_one_moves_the_end() {
        let mut desk = Desk::new();
        let minute = Duration::from_secs(60);
        desk.notices.start_quiet(Some(desk.now + minute), desk.now);
        desk.alarm("alarm");
        desk.wait(30_000);
        assert_eq!(desk.notices.next_change(1, desk.now), Some(minute / 2));
        desk.notices.start_quiet(Some(desk.now + minute), desk.now);
        desk.wait(59_999);
        assert!(desk.notices.is_quiet() && desk.shown().is_empty());
        desk.wait(1);
        assert!(!desk.notices.is_quiet());
        assert_eq!(desk.shown(), ["alarm"]);
    }

    #[test]
    fn a_held_alarm_can_be_seen_or_withdrawn_too() {
        let mut desk = Desk::new();
        desk.notices.start_quiet(None, desk.now);
        desk.notify(Notice::alarm("claude-code", "waiting").about("s"));
        desk.alarm("call");
        desk.notices.withdraw("s");
        assert_eq!(desk.notices.held(), 1);
        desk.notices.see_all();
        assert_eq!(desk.notices.held(), 0);
    }

    #[test]
    fn an_allowed_source_gets_through_do_not_disturb() {
        let mut desk = Desk::new();
        let time = Duration::from_secs(2);
        desk.notices.configure(time, vec!["biji".to_string()]);
        desk.alarm("on the screen");
        desk.notices.start_quiet(None, desk.now);
        desk.alarm("call");
        desk.info("no");
        assert_eq!(desk.shown(), ["call", "on the screen"]);
        assert_eq!(desk.notices.held(), 0);
    }

    #[test]
    fn a_border_drains_one_column_at_a_time() {
        let mut desk = Desk::new();
        assert_eq!(desk.notices.next_change(50, desk.now), None);
        desk.alarm("b");
        assert_eq!(desk.notices.next_change(50, desk.now), None);
        desk.info("a");
        let column = Duration::from_millis(100);
        for _ in 0..50 {
            assert_eq!(desk.notices.next_change(50, desk.now), Some(column));
            desk.wait(100);
        }
        assert_eq!(desk.notices.next_change(50, desk.now), None);
        desk.info("c");
        desk.wait(30);
        assert_eq!(
            desk.notices.next_change(50, desk.now),
            Some(Duration::from_millis(70))
        );
    }

    #[test]
    fn the_record_drops_the_oldest_but_never_one_still_to_be_seen() {
        let mut desk = Desk::new();
        desk.alarm("alarm");
        for n in 0..RECORD_LIMIT + 5 {
            desk.notices.echo(n.to_string(), "14:32".to_string());
        }
        assert_eq!(desk.notices.record().len(), RECORD_LIMIT);
        assert_eq!(desk.shown(), ["alarm"]);
        assert!(desk.unread() == ["alarm"], "an echo is always read");
    }

    /// What the desktop was told, in short.
    fn desktop(desk: &mut Desk) -> Vec<String> {
        let told = desk.notices.take_desktop().into_iter();
        told.map(|change| match change {
            Desktop::Show { id, body, .. } => format!("{id} {}", body.replace('\n', " / ")),
            Desktop::Close { id } => format!("{id} closes"),
        })
        .collect()
    }

    #[test]
    fn the_desktop_hears_only_while_out_of_focus() {
        let mut desk = Desk::new();
        desk.info("in focus until told otherwise");
        assert_eq!(desktop(&mut desk), [""; 0]);
        desk.notices.set_focused(false, desk.now);
        desk.alarm("two");
        desk.notify(Notice::info("disk", "three").about("x"));
        desk.notify(Notice::info("disk", "three again").about("x"));
        assert_eq!(
            desktop(&mut desk),
            ["2 two / 14:32", "3 three", "3 three again"]
        );
        desk.notices.set_focused(true, desk.now);
        desk.info("four");
        assert_eq!(desktop(&mut desk), [""; 0]);
        desk.notices.dismiss();
        assert_eq!(desktop(&mut desk), ["2 closes", "3 closes"]);
        desk.notices.see_all();
        assert_eq!(desktop(&mut desk), [""; 0]);
    }

    #[test]
    fn what_ends_while_out_of_focus_leaves_the_desktop() {
        let mut desk = Desk::new();
        desk.notices.set_focused(false, desk.now);
        desk.notify(Notice::alarm("claude-code", "waiting").by_ai().about("s"));
        desk.notices.withdraw("s");
        assert_eq!(desktop(&mut desk), ["1 waiting", "1 closes"]);
    }

    #[test]
    fn do_not_disturb_keeps_the_desktop_quiet_too() {
        let mut desk = Desk::new();
        desk.notices
            .configure(Duration::from_secs(5), vec!["biji".to_string()]);
        desk.notices.set_focused(false, desk.now);
        let until = desk.now + Duration::from_secs(60);
        desk.notices.start_quiet(Some(until), desk.now);
        desk.info("one");
        desk.notify(Notice::alarm("disk", "two"));
        desk.alarm("three, allowed");
        assert_eq!(desktop(&mut desk), ["3 three, allowed / 14:32"]);
        desk.wait(60_000);
        assert_eq!(desktop(&mut desk), ["2 two / 14:32"], "the alarm it held");
    }

    #[test]
    fn the_desktop_has_the_mark_what_it_needs_and_how_long() {
        let mut desk = Desk::new();
        let time = Duration::from_secs(8);
        desk.notices.configure(time, Vec::new());
        desk.notices.set_focused(false, desk.now);
        let told = |notice: Notice, desk: &mut Desk| {
            desk.notify(notice);
            let Some(Desktop::Show {
                title,
                body,
                alarm,
                leaves_after,
                ..
            }) = desk.notices.take_desktop().pop()
            else {
                panic!("it shows");
            };
            (title, body, alarm, leaves_after)
        };
        let of = |title: &str, body: &str, stays: bool| {
            let leaves_after = (!stays).then_some(time);
            (title.to_string(), body.to_string(), stays, leaves_after)
        };
        let finished = Notice {
            on_desktop: Some("4 hunks to review\nnas · a.rs".to_string()),
            ..Notice::info("claude-code", "● 4 hunks").by_ai()
        };
        let asks = Notice {
            detail: Some("answer in its terminal".to_string()),
            ..Notice::alarm("claude-code", "asks").by_ai()
        };
        for (notice, expected) in [
            (
                finished,
                of("◆ claude-code", "4 hunks to review\nnas · a.rs", false),
            ),
            (
                asks,
                of("◆ claude-code", "asks\nanswer in its terminal", true),
            ),
            (
                Notice::error("claude-code", "stopped").by_ai(),
                of("✗ claude-code", "stopped", true),
            ),
            (
                Notice::alarm("biji", "call"),
                of("▲ biji", "call\n14:32", true),
            ),
            (
                Notice::info("disk", "changed"),
                of("disk", "changed", false),
            ),
        ] {
            assert_eq!(told(notice, &mut desk), expected);
        }
    }
}

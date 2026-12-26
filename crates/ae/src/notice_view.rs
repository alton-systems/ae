//! Draws the notifications (docs/decisions/
//! 0026-placement-notifications-scratchpad.md §3): the stack in the
//! top-right corner, over everything, in the same box and colours as the
//! lists. They take no focus and no keys.

use std::time::Instant;

use ae_config::Theme;
use ae_translations::tr;
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Clear;
use unicode_width::UnicodeWidthStr;

use crate::app::App;
use crate::list::{self, Palette, clip, put, wrap};
use crate::notices::{Kind, Message, Notice, Shown};
use crate::ui::ui_scope_style;

/// A notification's width: this share of the screen, in percent,
/// between the two.
const SHARE: u32 = 45;
const MIN_WIDTH: u16 = 30;
const MAX_WIDTH: u16 = 48;
/// The most notifications on the screen.
const MOST: usize = 3;
const MAX_TEXT_LINES: usize = 2;
/// The least between the quiet line and the time at its end.
const BEFORE_FACT: usize = 2;
/// Between a notification's text and its action's key, on one line.
const BEFORE_KEY: &str = " · ";

fn width_on(area: Rect) -> u16 {
    ((area.width as u32 * SHARE / 100) as u16)
        .clamp(MIN_WIDTH, MAX_WIDTH)
        .min(area.width)
}

/// What a notification says, ready to draw.
struct Card {
    lines: Vec<String>,
    /// Under the text, quiet.
    detail: Option<String>,
    /// At the end of that line, when the corner has the key: for how long
    /// an agent waits.
    fact: Option<String>,
    corner: Option<Corner>,
}

/// What the top border has at its right end.
enum Corner {
    /// The action's.
    Key(String),
    /// How long an agent waits, or an alarm's time.
    Fact(String),
}

impl Card {
    fn new(app: &App, message: &Message, width: usize) -> Self {
        let notice = &message.notice;
        let mut lines = wrap(&one_line(&notice.text), width);
        if lines.len() > MAX_TEXT_LINES {
            lines.truncate(MAX_TEXT_LINES);
            if let Some(line) = lines.last_mut() {
                line.push('…');
                *line = clip(line, width);
            }
        }
        let mut fact = app.notice_fact(message);
        let corner = match notice.action {
            Some(command) => Some(Corner::Key(app.command_key_label(command))),
            None => fact.take().map(Corner::Fact),
        };
        // Beside the time, in fewer words or not at all, but never cut.
        let room = match &fact {
            Some(fact) => width.saturating_sub(fact.width() + BEFORE_FACT),
            None => width,
        };
        let detail = notice.detail.as_ref().map(|detail| {
            let short = notice.short_detail.as_ref().unwrap_or(detail);
            match [detail, short].into_iter().find(|d| d.width() <= room) {
                Some(fits) => fits.clone(),
                None if fact.is_some() => String::new(),
                None => clip(detail, width),
            }
        });
        Card {
            lines,
            fact: fact.filter(|_| detail.is_some()),
            detail,
            corner,
        }
    }

    fn height(&self) -> u16 {
        (self.lines.len() + usize::from(self.detail.is_some())) as u16 + 2
    }
}

/// An error may come in several lines.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The notifications that `area` has room for, how many more there are,
/// and the rows it all takes.
struct Stack<'a> {
    shown: Vec<Shown<'a>>,
    cards: Vec<Card>,
    more: usize,
    height: u16,
}

impl<'a> Stack<'a> {
    fn new(app: &'a App, area: Rect, now: Instant) -> Option<Self> {
        // One row less than half: the two places never overlap, nor does
        // the lower one cover the status line.
        let room = area.height.saturating_sub(1) / 2;
        let text_width = usize::from(width_on(area)).saturating_sub(4);
        let fits = (0..=MOST).rev().find_map(|most| {
            let (shown, more) = app.notices.on_screen(most, now);
            let cards: Vec<Card> = shown
                .iter()
                .map(|shown| Card::new(app, shown.message, text_width))
                .collect();
            let height = cards.iter().map(Card::height).sum::<u16>() + u16::from(more > 0);
            (height <= room).then_some(Stack {
                shown,
                cards,
                more,
                height,
            })
        });
        fits.filter(|stack| stack.height > 0)
    }
}

/// The notifications that [`draw`] puts in boxes over `area`, on a
/// terminal of `screen`: not those held, nor the ones that "+2 more" is
/// for.
pub(crate) fn in_boxes(app: &App, screen: Rect, area: Rect, now: Instant) -> Vec<&Notice> {
    if list::is_small(screen) {
        return Vec::new();
    }
    let shown = Stack::new(app, area, now).map(|stack| stack.shown);
    let shown = shown.into_iter().flatten();
    shown.map(|shown| &shown.message.notice).collect()
}

/// The notifications' stack over `area`, the windows' part of the
/// screen, out of the way of the terminal's `cursor`.
pub(crate) fn draw(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    cursor: Option<Position>,
    now: Instant,
) {
    let small = list::is_small(frame.area());
    let width = width_on(area);
    app.notice_columns = if small { 1 } else { width.saturating_sub(2) };
    if small {
        return;
    }
    let Some(Stack {
        shown,
        cards,
        more,
        height,
    }) = Stack::new(app, area, now)
    else {
        app.notices_low = false;
        return;
    };
    let top = Rect {
        x: area.right() - width,
        y: area.y,
        width,
        height,
    };
    let bottom = Rect {
        y: area.bottom() - 1 - height,
        ..top
    };
    let low = match cursor {
        Some(cursor) if top.contains(cursor) => true,
        Some(cursor) => app.notices_low && cursor.y < top.bottom() + 2 && !bottom.contains(cursor),
        None => app.notices_low,
    };
    let stack = if low { bottom } else { top };

    let colours = Palette::new(app.theme());
    let mut y = stack.y;
    for (shown, card) in shown.iter().zip(&cards) {
        let outer = Rect {
            y,
            height: card.height(),
            ..stack
        };
        frame.render_widget(Clear, outer);
        draw_card(
            frame.buffer_mut(),
            outer,
            shown,
            card,
            app.theme(),
            &colours,
        );
        y += outer.height;
    }
    if more > 0 {
        let key = app.command_key_label("list-messages");
        let text = tr!(app.catalog(), "notice-more", "count" => more, "key" => key.as_str());
        let text = format!(" {}", clip(&text, usize::from(width) - 1));
        let row = Rect {
            x: stack.right() - text.width() as u16,
            y,
            width: text.width() as u16,
            height: 1,
        };
        frame.render_widget(Clear, row);
        // Not in a box, so on the terminal's own background.
        let bare = |style: Style| Style { bg: None, ..style };
        let buffer = frame.buffer_mut();
        put(buffer, row.x, y, &text, row.width, bare(colours.dim));
        if text.ends_with(&key) {
            let at = row.right() - key.width() as u16;
            put(buffer, at, y, &key, row.width, bare(colours.key));
        }
    }
    app.notices_low = low;
}

fn draw_card(
    buffer: &mut Buffer,
    outer: Rect,
    shown: &Shown,
    card: &Card,
    theme: &Theme,
    colours: &Palette,
) {
    let notice = &shown.message.notice;
    let tone = tone(notice, theme, colours);
    // Background work is nobody's: its lines are the panels' own.
    let border = match notice.mark() {
        Some(_) => tone,
        None => colours.border,
    };
    buffer.set_style(outer, colours.base);
    list::draw_square_border(buffer, outer, border);

    // `┌─ ◆ claude-code ───── @ h ─┐`
    let mut right = outer.right() - 2;
    if let Some(corner) = &card.corner {
        let (text, style) = match corner {
            Corner::Key(key) => (key, colours.accent.add_modifier(Modifier::BOLD)),
            Corner::Fact(fact) => (fact, colours.dim),
        };
        let text = format!(" {} ", clip(text, usize::from(outer.width) / 2));
        let width = text.width() as u16;
        right -= width;
        put(buffer, right, outer.y, &text, width, style);
    }
    let left = outer.x + 2;
    // A line at least between the two.
    let room = usize::from(right - left).saturating_sub(3);
    let title = match notice.mark() {
        Some(mark) => format!("{mark} {}", notice.source),
        None => notice.source.clone(),
    };
    let title = format!(" {} ", clip(&title, room));
    let bold = tone.add_modifier(Modifier::BOLD);
    put(buffer, left, outer.y, &title, title.width() as u16, bold);

    let (x, width) = (outer.x + 2, outer.width - 4);
    let mut y = outer.y + 1;
    for line in &card.lines {
        put(buffer, x, y, line, width, colours.base);
        if notice.ai {
            // What is to review, in its author's colour.
            for x in x..x + width {
                if buffer[(x, y)].symbol() == "●" {
                    buffer[(x, y)].set_style(tone);
                }
            }
        }
        if let Some(strong) = &notice.strong
            && let Some(at) = line.rfind(strong.as_str())
        {
            let at = x + line[..at].width() as u16;
            let bold = colours.base.add_modifier(Modifier::BOLD);
            put(buffer, at, y, strong, x + width - at, bold);
        }
        y += 1;
    }
    if let Some(detail) = &card.detail {
        put(buffer, x, y, detail, width, colours.dim);
    }
    if let Some(fact) = &card.fact {
        let columns = (fact.width() as u16).min(width);
        put(buffer, x + width - columns, y, fact, columns, colours.dim);
    }

    if notice.kind != Kind::Alarm {
        // The same two characters with no colour: the shape is enough.
        let columns = outer.width - 2;
        let full = (f32::from(columns) * shown.left).ceil() as u16;
        for n in 0..columns {
            let (symbol, style) = match n < full {
                true => ("━", border),
                false => ("─", colours.border),
            };
            buffer[(outer.x + 1 + n, outer.bottom() - 1)]
                .set_symbol(symbol)
                .set_style(style);
        }
    }
}

/// The colour says whose it is (docs/fossa.md): the alarm's own is for
/// what needs you and isn't the AI.
fn tone(notice: &Notice, theme: &Theme, colours: &Palette) -> Style {
    let scope = match (notice.kind, notice.ai) {
        _ if notice.error => "ui.notice.error",
        (_, true) => "ui.notice.ai",
        (Kind::Alarm, false) => "ui.notice.alarm",
        (_, false) => "ui.notice",
    };
    colours.base.patch(ui_scope_style(theme, scope))
}

/// The echo area's line on a terminal too small for boxes: one
/// notification, an alarm before an info.
pub(crate) fn line(app: &App, width: usize, now: Instant) -> Option<Line<'static>> {
    let (shown, _) = app.notices.on_screen(1, now);
    let notice = &shown.first()?.message.notice;
    let colours = Palette::new(app.theme());
    let tone = tone(notice, app.theme(), &colours);
    let key = notice.action.map(|command| app.command_key_label(command));
    let source = format!("{}: ", notice.source);
    let mut room = width.saturating_sub(source.width());
    if let Some(key) = &key {
        room = room.saturating_sub(BEFORE_KEY.width() + key.width());
    }
    let mut spans = vec![Span::styled(source, tone)];
    for (n, piece) in clip(&one_line(&notice.text), room).split('●').enumerate() {
        if n > 0 {
            let style = if notice.ai { tone } else { colours.base };
            spans.push(Span::styled("●", style));
        }
        spans.push(Span::styled(piece.to_string(), colours.base));
    }
    if let Some(key) = key {
        spans.push(Span::styled(BEFORE_KEY, colours.dim));
        spans.push(Span::styled(key, colours.key));
    }
    Some(Line::from(spans))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Said;
    use ae_history::clock;
    use std::time::Duration;

    use ae_keys::Layout;
    use ae_text::Document;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// ae with a page of text and the start's cursor, and "now".
    struct Screen {
        app: App,
        now: Instant,
    }

    impl Screen {
        fn new() -> Self {
            let mut document = Document::empty();
            let mut cursor = ae_text::Cursor::at_start();
            for n in 1..=40 {
                let line = format!("line {n:02} {}\n", "of the text ".repeat(7));
                for ch in line.chars() {
                    document.insert_char(&mut cursor, ch);
                }
            }
            Screen {
                app: App::with_layout(document, Layout::Qwerty),
                now: clock::now(),
            }
        }

        fn notify(&mut self, notice: Notice, clock: &str) {
            self.app.notices.notify(notice, clock.to_string(), self.now);
        }

        fn agent(&mut self) {
            let text = "finished · ● 6 hunks";
            let notice = Notice::info("claude-code", text).by_ai();
            self.notify(notice.action("review-open"), "14:32");
        }

        fn alarm(&mut self) {
            self.notify(Notice::alarm("biji", "Call the dentist"), "14:30");
        }

        /// The first mark's colour.
        fn mark_colour(&mut self) -> Option<ratatui::style::Color> {
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            let (app, now) = (&mut self.app, self.now);
            terminal
                .draw(|frame| crate::ui::draw_at(frame, app, now))
                .unwrap();
            let cells = &terminal.backend().buffer().content;
            let mark = cells.iter().find(|cell| "▲◆✗".contains(cell.symbol()));
            mark.map(|cell| cell.fg)
        }

        fn draw(&mut self, width: u16, height: u16) -> String {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let (app, now) = (&mut self.app, self.now);
            terminal
                .draw(|frame| crate::ui::draw_at(frame, app, now))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let row = |y| -> String { (0..width).map(|x| buffer[(x, y)].symbol()).collect() };
            (0..height)
                .map(|y| row(y).trim_end().to_string() + "\n")
                .collect()
        }

        fn press(&mut self, keys: &str) {
            for key in keys.chars() {
                let key = KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE);
                self.app.handle_key(key);
            }
        }
    }

    #[test]
    fn each_kind_in_the_corner() {
        let mut screen = Screen::new();
        screen.press("kkkkkkkkkkkkkk");
        screen.alarm();
        screen.notify(Notice::info("disk", "app.rs was reloaded"), "14:31");
        screen.agent();
        screen.now += Duration::from_secs(2);
        insta::assert_snapshot!(screen.draw(80, 24));
    }

    #[test]
    fn a_notifications_colour_says_whose_it_is_and_what_went_wrong() {
        let cases = [
            (Notice::info("a", "x").by_ai(), "ui.notice.ai"),
            (Notice::alarm("a", "x"), "ui.notice.alarm"),
            (Notice::alarm("a", "x").by_ai(), "ui.notice.ai"),
            (Notice::error("a", "x"), "ui.notice.error"),
            (Notice::error("a", "x").by_ai(), "ui.notice.error"),
        ];
        for (notice, scope) in cases {
            let mut screen = Screen::new();
            screen.notify(notice, "14:32");
            let expected = ui_scope_style(screen.app.theme(), scope).fg;
            assert_eq!(screen.mark_colour(), expected, "{scope}");
        }
    }

    fn asks(tool: Option<&str>) -> Notice {
        let text = match tool {
            Some(tool) => format!("asks for permission to run {tool}"),
            None => "asks for permission".to_string(),
        };
        Notice {
            strong: tool.map(str::to_string),
            detail: Some("answer in its own terminal".to_string()),
            short_detail: Some("in its terminal".to_string()),
            waits_since: Some(ae_history::now_unix()),
            ..Notice::alarm("claude-code", text)
                .by_ai()
                .action("go-to-agent")
        }
    }

    #[test]
    fn an_agent_that_asks_says_for_how_long_after_a_minute() {
        let time = clock::SetClock::at(std::time::UNIX_EPOCH + Duration::from_secs(1_790_000_000));
        let mut screen = Screen::new();
        screen.press("kkkkkkkkkkkkkk");
        screen.notify(asks(Some("Bash")), "14:32");
        let top = |screen: &mut Screen| screen.draw(80, 24).lines().next().unwrap().to_string();
        time.advance(Duration::from_secs(59));
        let second = |screen: &mut Screen, width| {
            let screen = screen.draw(width, 24);
            let line = screen.lines().nth(2).unwrap().to_string();
            let line = line.trim_end_matches([' ', '│']).to_string();
            line[line.rfind('│').unwrap() + '│'.len_utf8()..]
                .trim()
                .to_string()
        };
        assert!(top(&mut screen).ends_with("claude-code ──────────── @ a ─┐"));
        assert_eq!(second(&mut screen, 80), "answer in its own terminal");
        time.advance(Duration::from_secs(61));
        assert!(top(&mut screen).ends_with("─ @ a ─┐"));
        // Whole, in fewer words, or only the time.
        let whole = "answer in its own terminal         2 min ago";
        assert_eq!(second(&mut screen, 110), whole);
        assert_eq!(second(&mut screen, 80), "in its terminal        2 min ago");
        time.advance(Duration::from_secs(12 * 60 * 60));
        for width in 60..110 {
            let drawn = screen.draw(width, 24);
            let line = drawn.lines().find(|line| line.contains(" ago"));
            let line = line.unwrap_or_else(|| panic!("{width}: no time in\n{drawn}"));
            assert!(line.trim_end().ends_with(" ago │"), "{width}: {line}");
            assert!(!line.contains('…'), "{width}: {line}");
        }
        time.advance(Duration::from_secs(1));
        screen.notify(asks(None), "14:34");
        screen.notify(
            Notice::error("claude-code", "stopped: rate limit").by_ai(),
            "14:35",
        );
        insta::assert_snapshot!(screen.draw(80, 24));
    }

    /// Whose it is, on every line around the box; what passed of its time,
    /// and all of what is nobody's, in the panels' own.
    #[test]
    fn the_lines_have_the_sources_colour_and_the_key_the_accent() {
        use ae_config::fossa;
        use ratatui::style::Color;

        let mut screen = Screen::new();
        screen.press("kkkkkkkkkkkkkk");
        screen.notify(Notice::info("disk", "app.rs was reloaded"), "14:31");
        screen.agent();
        screen.now += Duration::from_secs(2);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let (app, now) = (&mut screen.app, screen.now);
        terminal
            .draw(|frame| crate::ui::draw_at(frame, app, now))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rgb = |(r, g, b): fossa::Rgb| Color::Rgb(r, g, b);
        let x = 80 - width_on(Rect::new(0, 0, 80, 23));
        let look = |x: u16, y: u16| (buffer[(x, y)].symbol(), buffer[(x, y)].fg);
        let (agent, line) = (rgb(fossa::AGENT), rgb(fossa::LINE));
        assert_eq!(look(x, 0), ("┌", agent));
        assert_eq!(look(79, 1), ("│", agent));
        assert_eq!(look(x + 1, 2), ("━", agent));
        assert_eq!(look(78, 2), ("─", line));
        let find = |y, what| (x..80).find(|x| buffer[(*x, y)].symbol() == what);
        assert_eq!(look(find(1, "●").unwrap(), 1).1, agent);
        assert_eq!(look(find(0, "@").unwrap(), 0).1, rgb(fossa::ACCENT));
        for at in [(x, 3), (79, 4), (x + 1, 5), (78, 5)] {
            assert_eq!(look(at.0, at.1).1, line, "{at:?}");
        }
        assert_eq!(look(x + 3, 3), ("d", rgb(fossa::MUTED)));
    }

    #[test]
    fn past_three_the_rest_is_one_line_and_alarms_stay() {
        let mut screen = Screen::new();
        screen.press("kkkkkkkkkkkkkk");
        screen.alarm();
        for n in 1..=4 {
            screen.notify(
                Notice::info("disk", format!("{n}.rs was reloaded")),
                "14:31",
            );
        }
        insta::assert_snapshot!(screen.draw(80, 24));
    }

    #[test]
    fn a_long_text_takes_two_lines_and_leaves_the_key_alone() {
        let mut screen = Screen::new();
        screen.press("kkkkkkkkkkkkkk");
        let long = "crates/ae/src/app.rs changed on disk, and it has edits \
                    of yours that were never saved to it";
        screen.notify(Notice::alarm("disk", long).action("reload-buffer"), "14:31");
        let two = "nine words that fill the whole first line up";
        screen.notify(Notice::info("disk", two).action("reload-buffer"), "14:32");
        insta::assert_snapshot!(screen.draw(80, 24));
    }

    #[test]
    fn the_stack_leaves_the_cursors_way_and_comes_back() {
        let mut screen = Screen::new();
        let at_top = |screen: &mut Screen| {
            let drawn = screen.draw(80, 24);
            drawn.lines().next().unwrap().ends_with('┐')
        };
        // The cursor at the end of the first line: under it.
        screen.press(";;;;;;;;;;");
        for _ in 0..70 {
            screen.press(";");
        }
        screen.agent();
        assert!(!at_top(&mut screen));
        insta::assert_snapshot!(screen.draw(80, 24));
        // The stack is 3 rows: 3 and 4 aren't clear of it by two.
        screen.press("kkkk");
        assert!(!at_top(&mut screen), "not two rows clear yet");
        screen.press("k");
        assert!(at_top(&mut screen));
        screen.press("l");
        assert!(at_top(&mut screen), "under it, not near it, moves it");
    }

    #[test]
    fn over_a_list_nothing_is_dimmed_and_the_list_stays() {
        let mut screen = Screen::new();
        screen.agent();
        screen.press("* ");
        insta::assert_snapshot!(screen.draw(100, 24));
    }

    #[test]
    fn over_a_floating_window() {
        let mut screen = Screen::new();
        screen.app.run_command("scratch");
        for _ in 0..6 {
            screen.app.press_keys("M-+"); // under the corner
        }
        screen.agent();
        insta::assert_snapshot!(screen.draw(100, 24));
    }

    #[test]
    fn a_small_terminal_has_a_line_when_the_echo_area_is_free() {
        let mut screen = Screen::new();
        screen.agent();
        let last = |screen: &mut Screen| -> String {
            let drawn = screen.draw(50, 10);
            assert!(!drawn.contains('┌'));
            drawn.lines().last().unwrap().to_string()
        };
        let agent = " claude-code: finished · ● 6 hunks · @ h";
        assert_eq!(last(&mut screen), agent);
        screen.app.say(Said::Done, "Saved.");
        assert_eq!(last(&mut screen), " ✓ Saved.");
        screen.press("k");
        assert_eq!(last(&mut screen), agent, "back after the answer");
        screen.alarm();
        assert_eq!(last(&mut screen), " biji: Call the dentist");
        screen.now += Duration::from_secs(60);
        assert_eq!(last(&mut screen), " biji: Call the dentist");
        screen.app.notices.see_all();
        assert_eq!(last(&mut screen), "");
    }

    #[test]
    fn do_not_disturb_shows_only_in_the_status_line() {
        let mut screen = Screen::new();
        screen.alarm();
        screen.agent();
        screen.app.notices.start_quiet(None, screen.now);
        screen.alarm();
        insta::assert_snapshot!(screen.draw(60, 15));
        screen.app.notices.end_quiet(screen.now);
        let after = screen.draw(60, 15);
        assert_eq!(after.matches("Call the dentist").count(), 2, "{after}");
        assert!(!after.contains("claude-code"), "infos aren't replayed");
    }

    #[test]
    fn at_any_size_it_draws_and_stays_in_its_half() {
        let mut screen = Screen::new();
        screen.alarm();
        screen.agent();
        for n in 0..3 {
            let text = "a long text ".repeat(20);
            screen.notify(Notice::alarm("s".repeat(n * 40), text), "14:32");
        }
        for (width, height) in [(60, 15), (60, 16), (200, 60), (61, 17), (10, 3), (1, 1)] {
            for notices_low in [false, true] {
                screen.app.notices_low = notices_low;
                let drawn = screen.draw(width, height);
                let boxed = drawn.lines().filter(|l| l.contains(['┐', '│', '┘']));
                assert!(boxed.count() <= height as usize / 2);
            }
        }
    }

    #[test]
    fn a_notification_changes_no_key() {
        let run = |with: bool| {
            let mut screen = Screen::new();
            if with {
                screen.agent();
                screen.alarm();
            }
            for keys in ["kk;;", "d-", "* ", "s;;y", "u"] {
                screen.press(keys);
                screen.draw(80, 24);
                let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
                screen.app.handle_key(esc);
            }
            let cursor = screen.app.cursor().position;
            let document = screen.app.document();
            (document.text_in(0, document.len_chars()), cursor)
        };
        assert_eq!(run(true), run(false));
    }
}

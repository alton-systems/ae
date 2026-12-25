//! The scratchpad: windows outside the layout, over it, shown and hidden
//! with one key (docs/decisions/
//! 0026-placement-notifications-scratchpad.md §4). Each buffer there has
//! a window of its own, which waits hidden with its cursors and scroll.

use ae_config::BufferKind;
use ae_translations::tr;

use super::{App, BufferUid, INTRO, Said};
use crate::window::{Covered, FloatKind, Floating, Window, WindowId};

const HIDDEN: FloatKind = FloatKind::Scratchpad { shown: false };
const SHOWN: FloatKind = FloatKind::Scratchpad { shown: true };

impl App {
    /// `scratchpad-show` (`# s`): shows the scratchpad's next buffer,
    /// goes to the one on screen, or, from it, hides it.
    pub(super) fn show_or_hide_scratchpad(&mut self) {
        match self.shown_in_scratchpad() {
            Some(window) if window == self.active_window => self.hide_in_scratchpad(window),
            Some(window) => self.set_active_window(window),
            None => match self.arrangement.next_in_scratchpad() {
                Some(window) => self.show_in_scratchpad(window),
                None => self.say_scratchpad_is_empty(),
            },
        }
    }

    /// `scratchpad-send` (`# S`): the active window's buffer goes to the
    /// scratchpad, hidden and the next to show, seen as it is here. The
    /// window stays, with the buffer it had before; a floating one goes
    /// there itself.
    pub(super) fn send_to_scratchpad(&mut self) {
        let window = self.active_window;
        if self.is_review_buffer_for_window(window) {
            self.say(Said::Error, tr!(self.catalog, "scratchpad-review-refused"));
            return;
        }
        let index = self.active_buffer_index();
        let name = self.buffer_display_name_for_window(window);
        // One window there for each buffer.
        if let Some(held) = self.in_scratchpad(index).filter(|held| *held != window) {
            self.arrangement.remove(held);
            self.windows.remove(held);
        }
        if self.arrangement.floating(window).is_some() {
            let back = self.focus_after(window);
            self.arrangement.send_to_scratchpad(window);
            self.focus_back(back);
        } else {
            let mut sent = Window::new(index);
            if let Some(here) = self.windows.get(window) {
                sent.set_view(here.view());
            }
            let sent = self.windows.insert(sent);
            self.arrangement.floating.push(Floating {
                window: sent,
                width: self.config.scratchpad_width,
                height: self.config.scratchpad_height,
                origin: window,
                kind: HIDDEN,
                over: None,
            });
            self.arrangement.send_to_scratchpad(sent);
            self.show_what_it_had(window, self.buffers[index].uid);
        }
        let show = self.command_key_label("scratchpad-show");
        self.say(
            Said::Done,
            tr!(
                self.catalog,
                "scratchpad-sent",
                "name" => name,
                "show" => show
            ),
        );
    }

    /// `scratchpad-return` (`# ! S`): the scratchpad's buffer, the one on
    /// screen or else the next, goes to the window you came from, seen as
    /// it is there, and leaves the scratchpad.
    pub(super) fn return_from_scratchpad(&mut self) {
        let next = self.arrangement.next_in_scratchpad();
        let Some(held) = self.shown_in_scratchpad().or(next) else {
            self.say_scratchpad_is_empty();
            return;
        };
        let Some(view) = self.windows.get(held).map(Window::view) else {
            return;
        };
        let index = self.buffer_index_for(held);
        let back = if held == self.active_window {
            self.focus_after(held)
        } else {
            Some(self.active_window)
        };
        self.arrangement.remove(held);
        self.windows.remove(held);
        self.focus_back(back);
        self.switch_active_window_to(index);
        // Switching reads the file again if it changed on disk.
        let view = view.inside(&self.buffers[self.active_buffer_index()].document);
        if let Some(window) = self.windows.get_mut(self.active_window) {
            window.set_view(view);
        }
    }

    /// The scratchpad's window for the buffer at `index`, hidden or not.
    pub(super) fn in_scratchpad(&self, index: usize) -> Option<WindowId> {
        self.arrangement
            .floating
            .iter()
            .filter(|floating| floating.in_scratchpad())
            .map(|floating| floating.window)
            .find(|window| self.buffer_index_for(*window) == index)
    }

    /// Whether `window` is one of the scratchpad's, on a buffer of its
    /// own: not one a rule opened there, which gives back the buffer that
    /// is.
    pub(super) fn is_scratchpads_own(&self, window: WindowId) -> bool {
        let there = self.arrangement.floating(window);
        there.is_some_and(Floating::in_scratchpad) && !self.gives_a_buffer_back(window)
    }

    /// The scratchpad's window on screen: at most one.
    pub(super) fn shown_in_scratchpad(&self) -> Option<WindowId> {
        self.arrangement
            .floating
            .iter()
            .find(|floating| floating.kind == SHOWN)
            .map(|floating| floating.window)
    }

    /// Shows `window`, one of the scratchpad's, in place of the one on
    /// screen, and goes to it.
    pub(super) fn show_in_scratchpad(&mut self, window: WindowId) {
        let mut from = self.active_window;
        if let Some(shown) = self.shown_in_scratchpad().filter(|shown| *shown != window) {
            if shown == from {
                from = self.focus_after(shown).unwrap_or(from);
            }
            self.arrangement.hide(shown);
        }
        if let Some(floating) = self.arrangement.floating_mut(window) {
            floating.kind = SHOWN;
            floating.over = None;
        }
        self.arrangement.came_from(window, from);
        self.set_active_window(window);
    }

    /// [`Self::show_in_scratchpad`] for a page a command opened: closing
    /// it shows again the window it took the place of.
    pub(super) fn open_in_scratchpad(&mut self, window: WindowId) {
        let shown = self.shown_in_scratchpad().filter(|shown| *shown != window);
        let over = shown.map(|shown| Covered {
            window: shown,
            had_focus: shown == self.active_window,
        });
        self.show_in_scratchpad(window);
        if let Some(floating) = self.arrangement.floating_mut(window) {
            floating.over = over;
        }
    }

    /// The scratchpad's window that closing `window` shows again. Asked
    /// before it closes.
    pub(super) fn covered_by(&self, window: WindowId) -> Option<Covered> {
        let page = self.arrangement.floating(window)?;
        page.over.filter(|_| page.is_shown())
    }

    /// The page over `covered` closed: shows that window again, if it is
    /// still there. Where the page's focus goes: to it if it had the focus
    /// then, else `back`.
    pub(super) fn uncover_or(
        &mut self,
        covered: Option<Covered>,
        back: Option<WindowId>,
    ) -> Option<WindowId> {
        let Some(covered) = covered else {
            return back;
        };
        let Some(floating) = self.arrangement.floating_mut(covered.window) else {
            return back;
        };
        floating.kind = SHOWN;
        if covered.had_focus {
            Some(covered.window)
        } else {
            back
        }
    }

    /// Hides `window`, which has the focus: it goes to the end of the
    /// line, and you to where you came from.
    fn hide_in_scratchpad(&mut self, window: WindowId) {
        let back = self.focus_after(window);
        self.arrangement.hide(window);
        self.focus_back(back);
    }

    /// `window` goes on without the buffer `sent`: with what a rule took
    /// from it, or the buffer it showed before, or the one used last,
    /// none of them in the scratchpad; with none, as when the last buffer
    /// closes.
    fn show_what_it_had(&mut self, window: WindowId, sent: BufferUid) {
        if self.give_buffer_back(window) {
            return;
        }
        let may_show = |index: &usize| {
            let buffer = &self.buffers[*index];
            buffer.uid != sent
                && buffer.kind != Some(BufferKind::Review)
                && self.in_scratchpad(*index).is_none()
        };
        let before = self
            .windows
            .get(window)
            .and_then(|window| window.previous_buffer)
            .and_then(|uid| self.buffer_index_by_uid(uid))
            .filter(may_show);
        let last_used = || {
            (0..self.buffers.len())
                .filter(may_show)
                .max_by_key(|index| self.buffers[*index].last_used)
        };
        match before.or_else(last_used) {
            Some(index) => self.switch_active_window_to(index),
            None if self.config.start_screen
                && self.active_buffer_special() != Some(INTRO)
                && self.intro_index().is_none() =>
            {
                let intro = self.intro_index_or_create();
                self.switch_active_window_to(intro);
            }
            None => self.start_new_text(),
        }
    }

    fn say_scratchpad_is_empty(&mut self) {
        let send = self.command_key_label("scratchpad-send");
        self.say(
            Said::Note,
            tr!(self.catalog, "scratchpad-empty", "send" => send),
        );
    }
}

#[cfg(test)]
mod tests {
    use ae_keys::Layout;
    use ae_text::Document;
    use ratatui::layout::Rect;

    use super::*;

    const SCREEN: Rect = Rect::new(0, 0, 100, 30);

    fn document(text: &str) -> Document {
        let mut document = Document::empty();
        document.replace_all(&mut ae_text::Cursor::at_start(), text);
        document
    }

    /// ae on a 100x30 screen, on a buffer of 60 lines, "line 1" and so
    /// on, with the buffers `*one*`, `*two*`... of `others` open too.
    fn app(others: &[&str]) -> App {
        let text: String = (1..=60).map(|n| format!("line {n}\n")).collect();
        let mut app = App::with_layout(document(&text), Layout::Qwerty);
        app.set_last_window_area(SCREEN);
        for name in others {
            app.special_buffer(name, &text);
        }
        app
    }

    /// `name` in the active window, chosen, then sent.
    fn send(app: &mut App, name: &str) {
        choose(app, name);
        app.press_keys("# S");
    }

    fn choose(app: &mut App, name: &str) {
        let index = app
            .buffers
            .iter()
            .position(|b| app.display_name(b) == name)
            .expect("an open buffer");
        app.switch_active_window_to(index);
    }

    /// `>name` and `Enter`, typed.
    fn command(app: &mut App, name: &str) {
        app.press_keys(">");
        let name: Vec<String> = name.chars().map(String::from).collect();
        app.press_keys(&name.join(" "));
        app.press_keys("RET");
    }

    fn active(app: &App) -> String {
        app.buffer_display_name_for_window(app.active_window)
    }

    /// What each window on screen shows, as they are numbered.
    fn on_screen(app: &App) -> Vec<String> {
        let order = app.window_label_order();
        order
            .iter()
            .map(|(id, _)| app.buffer_display_name_for_window(*id))
            .collect()
    }

    fn says(app: &App, key: &str) -> bool {
        app.status_message() == Some(app.catalog.get(key).as_str())
    }

    #[test]
    fn one_key_shows_the_scratchpad_goes_to_it_and_hides_it() {
        let mut app = app(&["one"]);
        let text = app.active_window;
        send(&mut app, "*one*");
        assert_eq!(on_screen(&app), ["[no name]"], "hidden, and yours is back");
        assert_eq!(app.active_window, text);
        assert_eq!(
            app.status_message(),
            Some("*one* is in the scratchpad: # s shows it.")
        );

        app.press_keys("# s");
        assert_eq!(on_screen(&app), ["[no name]", "*one*"]);
        assert_eq!(active(&app), "*one*");

        // The focus leaves it, and it stays.
        app.press_keys("# 1");
        assert_eq!(app.active_window, text);
        assert_eq!(on_screen(&app), ["[no name]", "*one*"]);
        app.press_keys("# s");
        assert_eq!(active(&app), "*one*");
        app.press_keys("# s");
        assert_eq!(app.active_window, text);
        assert_eq!(on_screen(&app), ["[no name]"]);
    }

    #[test]
    fn it_works_from_insert_and_from_the_command_line() {
        let mut app = app(&["one"]);
        choose(&mut app, "*one*");
        command(&mut app, "scratchpad-send");
        assert_eq!(on_screen(&app), ["[no name]"]);
        app.press_keys("RET M-# s");
        assert_eq!(active(&app), "*one*");
        app.press_keys("M-SPC");
        command(&mut app, "scratchpad-return");
        assert_eq!(on_screen(&app), ["*one*"]);
    }

    #[test]
    fn with_several_buffers_each_press_shows_the_next_one() {
        let mut app = app(&["one", "two", "three"]);
        for name in ["*one*", "*two*", "*three*"] {
            send(&mut app, name);
        }
        let mut shown = Vec::new();
        for _ in 0..4 {
            app.press_keys("# s");
            shown.push(active(&app));
            assert_eq!(on_screen(&app).len(), 2, "one at a time");
            app.press_keys("# s");
        }
        // The last one sent is the first to show, as the message said.
        assert_eq!(shown, ["*three*", "*two*", "*one*", "*three*"]);
    }

    #[test]
    fn an_empty_scratchpad_says_how_to_fill_it() {
        let mut app = app(&[]);
        for keys in ["# s", "# ! S"] {
            app.press_keys(keys);
            assert_eq!(
                app.status_message(),
                Some("The scratchpad is empty: # S sends this window's buffer there."),
                "{keys}"
            );
        }
        assert_eq!(on_screen(&app), ["[no name]"]);
    }

    #[test]
    fn cursors_and_scroll_survive_hiding_and_follow_an_edit_made_meanwhile() {
        let mut app = app(&[]);
        app.press_keys("/ ;");
        let (left, right) = (app.arrangement.window_ids()[0], app.active_window);
        let (document, cursor) = app.document_and_cursor_mut();
        document.goto_line(cursor, 40);
        app.press_keys("| k"); // two cursors
        app.ensure_cursor_visible_for_window(right, 60, 10);
        let before = app.windows.get(right).map(Window::view).unwrap();
        assert!(before.cursors.is_multi());

        app.press_keys("# S # s");
        let floating = app.active_window;
        assert_eq!(app.windows.get(floating).unwrap().view(), before);
        app.press_keys("# s");

        app.set_active_window(left);
        app.press_keys("K"); // whatever moves there changes nothing here
        app.press_keys("L RET a b c M-SPC");
        app.press_keys("# s");
        assert_eq!(app.active_window, floating);
        let after = app.windows.get(floating).unwrap().view();
        assert_eq!(after.scroll, before.scroll);
        let positions = |view: &crate::window::View| -> Vec<usize> {
            view.cursors.ranges().iter().map(|r| r.position).collect()
        };
        let moved: Vec<_> = positions(&before).iter().map(|at| at + 3).collect();
        assert_eq!(positions(&after), moved);
    }

    #[test]
    fn sending_shows_what_the_window_had() {
        // What a rule took from it, as it was.
        let mut app = app(&["one"]);
        let (document, cursor) = app.document_and_cursor_mut();
        document.goto_line(cursor, 40);
        let before = app.cursor().position;
        app.run_command("help");
        app.press_keys("# S");
        assert_eq!(
            (active(&app).as_str(), app.cursor().position),
            ("[no name]", before)
        );

        // Never a buffer already in the scratchpad.
        send(&mut app, "*one*");
        assert_eq!(on_screen(&app), ["[no name]"]);

        // Nothing left to show: as when the last buffer closes.
        app.press_keys("# S");
        assert_eq!(on_screen(&app), ["*intro*"]);
        app.press_keys("# S");
        assert_eq!(on_screen(&app), ["[no name]"], "a new one");
        assert_eq!(app.document().len_chars(), 0);
        assert_eq!(app.arrangement.floating.len(), 4);
    }

    #[test]
    fn a_buffer_sent_again_has_one_window_there_as_last_seen() {
        let mut app = app(&["one"]);
        send(&mut app, "*one*");
        choose(&mut app, "*one*");
        app.press_keys("k k # S");
        assert_eq!(app.arrangement.floating.len(), 1);
        assert_eq!(app.windows.len(), 2);
        app.press_keys("# s");
        assert_eq!(app.document().cursor_position(app.cursor()).line, 2);
        // From the scratchpad it is only put away.
        app.press_keys("# S");
        assert_eq!(on_screen(&app), ["[no name]"]);
        assert_eq!(app.arrangement.floating.len(), 1);
    }

    #[test]
    fn bringing_it_back_puts_the_buffer_in_the_window_you_came_from() {
        for shown in [true, false] {
            let mut app = app(&["one"]);
            app.press_keys("/ ;");
            let right = app.active_window;
            choose(&mut app, "*one*");
            app.press_keys("k k k # S");
            if shown {
                app.press_keys("# s");
            }
            app.press_keys("# ! S");
            assert_eq!(app.active_window, right);
            assert_eq!(on_screen(&app), ["[no name]", "*one*"], "{shown}");
            assert_eq!(app.document().cursor_position(app.cursor()).line, 3);
            assert!(app.arrangement.floating.is_empty());
            assert_eq!(app.windows.len(), 2);
        }
        // With the focus in another window, that is where you are.
        let mut app = app(&["one"]);
        send(&mut app, "*one*");
        app.press_keys("/ ; # s # 1 # ! S");
        assert_eq!(on_screen(&app), ["*one*", "[no name]"]);
    }

    #[test]
    fn hiding_goes_back_even_when_that_window_is_gone() {
        let mut app = app(&["one"]);
        send(&mut app, "*one*");
        app.press_keys("/ ;");
        let left = app.arrangement.window_ids()[0];
        app.press_keys("# s # q 2 # s");
        assert_eq!(app.active_window, left);
        assert_eq!(on_screen(&app), ["[no name]"]);
    }

    #[test]
    fn a_direction_always_leaves_a_floating_window_and_never_enters_one() {
        for (split, directions) in [
            // One window: back to it, whatever the direction.
            ("", [0, 0, 0, 0]),
            // Side by side, coming from the right one.
            ("/ ;", [0, 1, 1, 1]),
            // An L, 0 | (1 / 2), coming from the last.
            ("/ ; / k", [0, 1, 2, 1]),
        ] {
            for (key, expected) in ["M-j", "M-;", "M-k", "M-l"].iter().zip(directions) {
                let mut app = app(&["one"]);
                send(&mut app, "*one*");
                app.press_keys(split);
                let tiled = app.arrangement.window_ids();
                app.press_keys("# s");
                let floating = app.active_window;
                app.press_keys(key);
                assert_eq!(app.active_window, tiled[expected], "{split:?} {key}");
                assert!(app.arrangement.window_ids().contains(&floating));
                for key in ["M-j", "M-;", "M-k", "M-l"] {
                    app.press_keys(key);
                    assert_ne!(app.active_window, floating, "{split:?} {key}");
                }
            }
        }
    }

    #[test]
    fn closing_that_way_uses_the_same_measure() {
        let mut app = app(&["one"]);
        send(&mut app, "*one*");
        app.press_keys("/ ;");
        let tiled = app.arrangement.window_ids();
        app.press_keys("# s");
        let floating = app.active_window;
        app.press_keys("# q k");
        assert!(says(&app, "window-close-no-window"));
        app.press_keys("# q ;");
        assert_eq!(app.arrangement.window_ids(), [tiled[0], floating]);
        assert_eq!(app.active_window, floating);
        for key in ["# q j", "# q 1"] {
            app.press_keys(key);
            assert_eq!(app.arrangement.window_ids().len(), 2, "{key}");
        }
    }

    #[test]
    fn floating_windows_are_numbered_after_the_others() {
        let mut app = app(&["one"]);
        send(&mut app, "*one*");
        app.press_keys("/ ; # s");
        assert_eq!(on_screen(&app), ["[no name]", "[no name]", "*one*"]);
        let floating = app.active_window;
        app.press_keys("# 1");
        app.press_keys("# 3");
        assert_eq!(app.active_window, floating);
        app.press_keys("# 1 # q 3");
        assert_eq!(on_screen(&app).len(), 2);
        assert!(app.arrangement.floating.is_empty(), "closed, not hidden");
    }

    #[test]
    fn what_needs_the_layout_is_refused_from_a_floating_window() {
        let mut app = app(&["one"]);
        send(&mut app, "*one*");
        app.press_keys("/ ; # s");
        let before = app.arrangement.clone();
        for keys in ["/ j", "/ ;", "/ k", "/ l", "# /", "# q !"] {
            app.press_keys(keys);
            assert!(says(&app, "window-floating-not-a-split"), "{keys}");
            assert_eq!(app.arrangement, before, "{keys}");
        }
        // It equalizes the splits, as always, and zooms, as any window.
        app.arrangement.tree.resize(before.window_ids()[0], true);
        app.press_keys("# =");
        assert_eq!(app.arrangement, before);
        app.press_keys("# RET");
        assert_eq!(app.zoomed, Some(app.active_window));
        app.press_keys("# s");
        assert_eq!(app.zoomed, None);
    }

    #[test]
    fn keeping_one_window_hides_the_scratchpad_without_emptying_it() {
        let mut app = app(&["one"]);
        send(&mut app, "*one*");
        app.press_keys("/ ; # s # 1 # q !");
        assert_eq!(on_screen(&app), ["[no name]"]);
        assert_eq!(app.windows.len(), 2);
        app.press_keys("# s");
        assert_eq!(active(&app), "*one*");
    }

    #[test]
    fn closing_the_window_takes_the_buffer_out_and_leaves_it_open() {
        let mut app = app(&["one"]);
        let text = app.active_window;
        send(&mut app, "*one*");
        app.press_keys("# s # q q");
        assert_eq!(app.active_window, text);
        assert!(app.arrangement.floating.is_empty());
        assert!(app.buffers.iter().any(|b| app.display_name(b) == "*one*"));
        app.press_keys("# s");
        assert_eq!(on_screen(&app), ["[no name]"]);
    }

    #[test]
    fn closing_the_buffer_closes_its_window_there() {
        // From its window.
        let mut app = app(&["one"]);
        let text = app.active_window;
        send(&mut app, "*one*");
        app.press_keys("# s");
        app.run_command("close-buffer");
        assert_eq!(on_screen(&app), ["[no name]"]);
        assert_eq!((app.active_window, app.windows.len()), (text, 1));

        // Hidden, from the list; the other one there stays.
        let mut app = self::app(&["one", "two"]);
        send(&mut app, "*two*");
        send(&mut app, "*one*");
        app.press_keys("* b o n e <delete> ESC");
        assert_eq!(app.windows.len(), 2);
        app.press_keys("# s");
        assert_eq!(active(&app), "*two*");
    }

    #[test]
    fn closing_what_a_rule_opened_in_it_gives_the_buffer_back() {
        for close in ["close-window", "close-buffer"] {
            let mut app = app(&["one"]);
            send(&mut app, "*one*");
            app.press_keys("# s");
            app.run_command("help"); // here
            assert_eq!(on_screen(&app), ["[no name]", "*help*"]);
            app.run_command(close);
            assert_eq!(on_screen(&app), ["[no name]", "*one*"], "{close}");
        }
    }

    #[test]
    fn the_last_window_of_the_layout_stays_whatever_floats_over_it() {
        let mut app = app(&["one"]);
        send(&mut app, "*one*");
        app.press_keys("# s # q 1");
        assert!(says(&app, "window-close-last-split"));
        app.press_keys("# 1 # q q");
        assert!(says(&app, "window-close-last-split"));
        assert_eq!(on_screen(&app), ["[no name]", "*one*"]);
    }

    #[test]
    fn a_list_acts_on_the_floating_window_you_are_in() {
        let mut app = app(&["one", "two"]);
        send(&mut app, "*one*");
        app.press_keys("# s * b t w o RET");
        assert_eq!(on_screen(&app), ["[no name]", "*two*"]);
        app.press_keys("# s # s");
        assert_eq!(active(&app), "*two*", "what the scratchpad holds now");
    }

    /// The keys' column and the name of each row of the open list.
    fn listed(app: &App) -> Vec<(String, String)> {
        let list = app.pick_list.as_ref().expect("an open list");
        (0..list.len())
            .filter_map(|n| list.item(n))
            .map(|item| (item.key.clone().unwrap_or_default(), item.name.clone()))
            .collect()
    }

    #[test]
    fn the_lists_say_what_is_in_the_scratchpad() {
        let mut app = app(&["one", "two"]);
        send(&mut app, "*one*");
        send(&mut app, "*two*");
        let row = |key: &str, name: &str| (key.to_string(), name.to_string());
        app.press_keys("* b");
        let buffers = listed(&app);
        assert!(buffers.contains(&row("# s", "*one*")), "{buffers:?}");
        assert!(buffers.contains(&row("", "[no name]")), "{buffers:?}");
        app.press_keys("ESC * #");
        let all = [
            row("1", "[no name]"),
            row("# s", "*two*"),
            row("# s", "*one*"),
        ];
        assert_eq!(listed(&app), all);

        // Enter shows that one, not the next in the line.
        app.press_keys("o n e RET");
        assert_eq!(on_screen(&app), ["[no name]", "*one*"]);
        app.press_keys("* b");
        assert!(listed(&app).contains(&row("# 2", "*one*")));

        // From one to the other, hiding still goes back to your window.
        app.press_keys("ESC * # t w o RET");
        assert_eq!(on_screen(&app), ["[no name]", "*two*"]);
        app.press_keys("# s");
        assert_eq!(active(&app), "[no name]");
    }

    /// Gives `app` these `[[window_rule]]`s: a buffer and what its rule
    /// says.
    fn with_rules(app: &mut App, rules: &[(&str, &str)]) {
        let source: String = rules
            .iter()
            .map(|(buffer, rest)| format!("[[window_rule]]\nbuffer = \"{buffer}\"\n{rest}\n"))
            .collect();
        let parsed = ae_config::parse_window_rules("config.toml".as_ref(), &source);
        app.config.window_rules = parsed.expect("valid window rules").rules;
    }

    fn size(app: &App) -> (u8, u8) {
        let floating = app.arrangement.floating(app.active_window);
        floating.map(|f| (f.width, f.height)).expect("it floats")
    }

    #[test]
    fn a_rule_opens_a_buffer_over_the_layout_until_it_closes() {
        let mut app = app(&[]);
        with_rules(&mut app, &[("*help*", "open = \"float\"\nwidth = 70")]);
        app.press_keys("/ ;");
        let (before, you) = (app.arrangement.clone(), app.active_window);
        app.run_command("help");
        assert_eq!(on_screen(&app), ["[no name]", "[no name]", "*help*"]);
        assert_eq!(app.arrangement.tree, before.tree);
        assert_eq!(size(&app), (70, 60), "the options' height");

        // Already on screen: focused, not opened again.
        app.press_keys("# 1");
        app.run_command("help");
        assert_eq!(on_screen(&app).len(), 3);
        assert_eq!(active(&app), "*help*");
        // It isn't the scratchpad's.
        app.press_keys("# 2 # s");
        assert_eq!(app.active_window, you);

        app.press_keys("# 3 # q q");
        assert_eq!(app.arrangement, before);
        assert_eq!(app.active_window, you);
        app.run_command("help");
        app.press_keys("# 1 # q !");
        assert_eq!(on_screen(&app), ["[no name]"]);
        assert_eq!(app.windows.len(), 1);
    }

    #[test]
    fn growing_and_shrinking_change_the_box_and_not_the_splits() {
        let mut app = app(&["one"]);
        send(&mut app, "*one*");
        app.press_keys("/ ; # s");
        let tree = app.arrangement.tree.clone();
        app.press_keys("# + +");
        assert_eq!(size(&app), (70, 70));
        app.press_keys("M--");
        assert_eq!(size(&app), (65, 65));
        // It has that size the next time it shows.
        app.press_keys("# s # s");
        assert_eq!(size(&app), (65, 65));
        for (key, limit) in [("M-+", (100, 100)), ("M--", (20, 20))] {
            for _ in 0..20 {
                app.press_keys(key);
            }
            assert_eq!(size(&app), limit);
        }
        // One border alone is a split's.
        app.run_command("resize-grow-width");
        assert!(says(&app, "window-floating-not-a-split"));
        assert_eq!(app.arrangement.tree, tree);
    }

    #[test]
    fn a_floating_window_sent_to_the_scratchpad_goes_there_itself() {
        let mut app = app(&[]);
        with_rules(&mut app, &[("*help*", "open = \"float\"\nwidth = 70")]);
        app.run_command("help");
        let window = app.active_window;
        app.press_keys("k k # S");
        assert_eq!(on_screen(&app), ["[no name]"]);
        app.press_keys("# s");
        assert_eq!(app.active_window, window);
        assert_eq!(size(&app), (70, 60));
    }

    #[test]
    fn a_rule_sends_a_buffer_to_the_scratchpad_and_shows_it() {
        let mut app = app(&["one"]);
        with_rules(
            &mut app,
            &[
                ("*help*", "open = \"scratchpad\"\nheight = 80"),
                ("*sponsor*", "open = \"scratchpad\""),
            ],
        );
        let text = app.active_window;
        app.run_command("help");
        assert_eq!(on_screen(&app), ["[no name]", "*help*"]);
        assert_eq!(size(&app), (60, 80));
        // The next one takes its place on screen, and hiding still goes
        // back to your window.
        app.run_command("sponsor");
        assert_eq!(on_screen(&app), ["[no name]", "*sponsor*"]);
        app.press_keys("# s");
        assert_eq!(app.active_window, text);
        app.press_keys("# s");
        assert_eq!(active(&app), "*help*");
        app.press_keys("# s");

        // Asked for by name, it shows there, not the next in the line.
        app.run_command("help");
        assert_eq!(on_screen(&app), ["[no name]", "*help*"]);
        assert_eq!(app.arrangement.floating.len(), 2);
    }

    #[test]
    fn a_buffer_the_scratchpad_holds_opens_there_whatever_its_rule() {
        let mut app = app(&[]);
        with_rules(&mut app, &[("*help*", "open = \"below\"")]);
        app.run_command("help");
        app.press_keys("# S");
        app.run_command("help");
        let window = app.active_window;
        assert!(app.arrangement.floating(window).is_some());
        assert_eq!(active(&app), "*help*");
    }

    #[test]
    fn scratch_opens_in_the_scratchpad_but_not_at_startup() {
        for at_start in [true, false] {
            let mut app = app(&[]);
            app.config.scratch_at_start = at_start;
            app.start_with_scratch();
            assert_eq!(on_screen(&app), ["[no name]"]);
            assert!(app.arrangement.floating.is_empty());
            let listed = app
                .buffers
                .iter()
                .any(|b| app.display_name(b) == "*scratch*");
            assert_eq!(listed, at_start);

            app.run_command("scratch");
            assert_eq!(on_screen(&app), ["[no name]", "*scratch*"]);
            assert_eq!(size(&app), (60, 60));
            // On the line after the comment, ready to type.
            assert_eq!(app.document().cursor_position(app.cursor()).line, 1);
            app.press_keys("RET ( + SPC 1 SPC 2 ) M-SPC , ,");
            assert_eq!(app.status_message(), Some("3"));
            app.press_keys("# s");
            assert_eq!(on_screen(&app), ["[no name]"]);
            app.run_command("scratch");
            assert!(app.document().full_text().ends_with("(+ 1 2)"));
        }

        // Chosen from the list, it opens where you are: no rule runs.
        let mut app = app(&[]);
        app.start_with_scratch();
        choose(&mut app, "*scratch*");
        assert_eq!(on_screen(&app), ["*scratch*"]);
        app.run_command("scratch");
        assert_eq!(on_screen(&app), ["*scratch*"], "already on screen");
    }

    #[test]
    fn a_split_from_a_floating_window_divides_the_one_you_came_from() {
        let mut app = app(&[]);
        with_rules(
            &mut app,
            &[
                ("*help*", "open = \"float\""),
                ("*sponsor*", "open = \"below\""),
            ],
        );
        app.press_keys("/ ;");
        let right = app.active_window;
        app.run_command("help");
        let floating = app.active_window;
        app.run_command("sponsor");
        let below = app.active_window;
        assert_eq!(app.arrangement.tree.sibling(right), Some(below));
        app.press_keys("# q q");
        assert_eq!(app.active_window, floating, "back where you came from");
    }

    #[test]
    fn closing_the_buffer_of_a_rules_float_gives_the_window_another() {
        let mut app = app(&[]);
        with_rules(&mut app, &[("*help*", "open = \"float\"")]);
        app.run_command("help");
        app.run_command("close-buffer");
        assert_eq!(on_screen(&app), ["[no name]", "[no name]"]);
    }

    /// Every way back to a place kept in a buffer, after its file got
    /// empty on disk, seen by ae before or only on the way.
    #[test]
    fn a_kept_place_is_inside_a_text_that_got_shorter() {
        let ways = [
            ("# S", "# ! S"),
            ("# S", "# s"),
            ("* >", "M-b"),
            ("> s p o n s o r RET", "# q q"),
            ("> s p o n s o r RET", "> c l o s e - b u f f e r RET"),
            ("SPC f z", "ESC"),
            ("> s e a r c h SPC z", "ESC"),
            ("SPC r z", "ESC"),
            ("| f z", "ESC"),
        ];
        for name in ["a.rs", "a.txt"] {
            for (away, back) in ways {
                for noticed in [false, true] {
                    let case = format!("{name}, {away}, {back}, noticed: {noticed}");
                    let dir = tempfile::tempdir().unwrap();
                    let path = dir.path().join(name);
                    let text: String = (1..=60).map(|n| format!("line {n}\n")).collect();
                    std::fs::write(&path, text).unwrap();
                    let document = Document::open(&path).unwrap();
                    let mut app = App::with_layout(document, Layout::Qwerty);
                    let backend = ratatui::backend::TestBackend::new(100, 30);
                    let mut terminal = ratatui::Terminal::new(backend).unwrap();
                    let mut draw = |app: &mut App| {
                        terminal.draw(|frame| crate::ui::draw(frame, app)).unwrap();
                    };
                    draw(&mut app);
                    app.press_keys("K");
                    draw(&mut app);
                    app.press_keys(away);
                    draw(&mut app);
                    std::fs::write(&path, "").unwrap();
                    if noticed {
                        app.check_external_changes();
                    }
                    app.press_keys(back);
                    let window = app.windows.get(app.active_window).unwrap();
                    let document = &app.buffers[window.buffer].document;
                    let view = window.view();
                    assert_eq!(
                        view.cursors,
                        view.clone().inside(document).cursors,
                        "{case}"
                    );
                    draw(&mut app);
                    app.check_external_changes();
                    draw(&mut app);
                }
            }
        }
    }

    /// ae with `*one*` on screen in the scratchpad, and `*help*` opened
    /// there by a rule, over it, from `*one*` or from the splits.
    fn a_page_over(from_the_splits: bool) -> (App, WindowId, WindowId) {
        let mut app = app(&["one"]);
        with_rules(&mut app, &[("*help*", "open = \"scratchpad\"")]);
        let text = app.active_window;
        send(&mut app, "*one*");
        app.press_keys("# s");
        app.press_keys("j j");
        let one = app.active_window;
        if from_the_splits {
            app.press_keys("# 1");
        }
        command(&mut app, "help");
        assert_eq!(on_screen(&app), ["[no name]", "*help*"]);
        (app, text, one)
    }

    #[test]
    fn closing_a_page_shows_again_what_it_took_the_place_of() {
        for from_the_splits in [false, true] {
            for close in ["# q q", ">close-buffer"] {
                let (mut app, text, one) = a_page_over(from_the_splits);
                match close.strip_prefix('>') {
                    Some(name) => command(&mut app, name),
                    None => app.press_keys(close),
                }
                let case = format!("{close}, from the splits: {from_the_splits}");
                assert_eq!(on_screen(&app), ["[no name]", "*one*"], "{case}");
                let back = if from_the_splits { text } else { one };
                assert_eq!(app.active_window, back, "{case}");
            }
        }
    }

    #[test]
    fn a_page_you_hid_or_changed_brings_nothing_back() {
        // Hidden and shown again, it is only the next in the line.
        let (mut app, ..) = a_page_over(false);
        app.press_keys("# s");
        assert_eq!(on_screen(&app), ["[no name]"]);
        app.press_keys("# s");
        app.press_keys("# s");
        app.press_keys("# s");
        assert_eq!(active(&app), "*help*");
        app.press_keys("# q q");
        assert_eq!(on_screen(&app), ["[no name]"]);

        // With a buffer you chose, the window is yours.
        let (mut app, ..) = a_page_over(false);
        app.special_buffer("two", "two");
        choose(&mut app, "*two*");
        app.press_keys("# q q");
        assert_eq!(on_screen(&app), ["[no name]"]);
    }
}

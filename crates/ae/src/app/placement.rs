//! Where a buffer that a command opens goes
//! (docs/decisions/0026-placement-notifications-scratchpad.md §2).
//! Every such buffer goes through [`App::open_buffer`]; a buffer you
//! choose (`* b`, `Alt+b`, `Ctrl+o`) never does.

use ae_config::{BufferKind, Edge, RulePlace, SplitSide, WindowRule};

use super::{App, BufferUid};
use crate::window::{Axis, Placed, Placement, SideWindow, Window, WindowId};

/// What [`App::open_buffer`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Opened {
    /// The window that shows the buffer.
    pub window: WindowId,
    /// Where you were: closing the buffer goes back there.
    pub origin: WindowId,
}

/// The least a split may leave either window: with less, the buffer
/// opens in the active window instead.
const MIN_SPLIT_COLUMNS: u16 = 20;
const MIN_SPLIT_ROWS: u16 = 5;

impl App {
    /// Shows the buffer `uid`, which a command opened. A window that
    /// already shows it comes first; otherwise the first rule that
    /// matches says where it goes, and with none, the active window.
    /// `None` if there is no such buffer.
    pub(super) fn open_buffer(&mut self, uid: BufferUid) -> Option<Opened> {
        let index = self.buffer_index_by_uid(uid)?;
        let origin = self.active_window;
        let rule = self.window_rule_for(index);
        let (place, mut focus) = match rule {
            Some(rule) => (rule.place, rule.focus),
            None => (RulePlace::Here, true),
        };
        let window = match self.window_showing(index) {
            Some(window) => {
                if focus {
                    self.come_from_here(window);
                }
                window
            }
            None => {
                let placed = match place {
                    RulePlace::Here => None,
                    RulePlace::Split { side, size, share } => {
                        match self.shared_window(share.as_deref()) {
                            Some(window) => Some(self.reuse_window(window, uid)),
                            None => self.open_in_split(index, side, size, share),
                        }
                    }
                    RulePlace::Side { edge, columns } => self.open_in_side(index, edge, columns),
                };
                placed.unwrap_or_else(|| {
                    focus = true;
                    self.open_here(uid)
                })
            }
        };
        if window != self.active_window {
            if focus {
                self.set_active_window(window);
            } else {
                // Or a zoomed window would hide it.
                self.zoomed = None;
            }
        }
        Some(Opened { window, origin })
    }

    /// The rule for the buffer at `index`: the first that matches, yours
    /// before the built-in ones.
    fn window_rule_for(&self, index: usize) -> Option<WindowRule> {
        let buffer = &self.buffers[index];
        let name = self.display_name(buffer);
        let kind = buffer.kind.unwrap_or(BufferKind::Package);
        self.config
            .window_rules
            .iter()
            .chain(ae_config::builtin_window_rules())
            .find(|rule| rule.matches(&name, kind))
            .cloned()
    }

    /// The window that shows the buffer at `index`: the active one if it
    /// does, else the first in the layout.
    fn window_showing(&self, index: usize) -> Option<WindowId> {
        std::iter::once(self.active_window)
            .chain(self.arrangement.window_ids())
            .find(|id| self.buffer_index_for(*id) == index)
    }

    /// The window the rules named `share` use, if it is open.
    fn shared_window(&self, share: Option<&str>) -> Option<WindowId> {
        let share = share?;
        self.arrangement.window_ids().into_iter().find(|id| {
            self.windows
                .get(*id)
                .and_then(|window| window.placed.as_ref())
                .is_some_and(|placed| placed.share.as_deref() == Some(share))
        })
    }

    /// The active window shows the buffer, and remembers the one it
    /// had. A window a rule was already using goes on remembering what
    /// it was before the first one.
    fn open_here(&mut self, uid: BufferUid) -> WindowId {
        let window = self.active_window;
        let before = self.windows.get(window).and_then(|w| w.placed.clone());
        let had = self.buffers[self.active_buffer_index()].uid;
        if let Some(index) = self.buffer_index_by_uid(uid) {
            self.switch_active_window_to(index);
        }
        if had != uid
            && let Some(shown) = self.windows.get_mut(window)
        {
            shown.placed = before.or(Some(Placed {
                share: None,
                origin: window,
                how: Placement::Reused(had),
            }));
        }
        window
    }

    /// A window a rule already uses, showing another buffer. If it was
    /// the review's, the review ends, as when anything else takes its
    /// window.
    fn reuse_window(&mut self, window: WindowId, uid: BufferUid) -> WindowId {
        if self
            .review
            .as_ref()
            .is_some_and(|session| session.window_id == window)
        {
            self.end_review_session();
        }
        if let Some(index) = self.buffer_index_by_uid(uid) {
            self.set_window_buffer(window, index);
        }
        self.come_from_here(window);
        window
    }

    /// Closing `window`, which a rule placed, will go back to where you
    /// are now.
    fn come_from_here(&mut self, window: WindowId) {
        let here = self.active_window;
        if window != here
            && let Some(placed) = self
                .windows
                .get_mut(window)
                .and_then(|window| window.placed.as_mut())
        {
            placed.origin = here;
        }
    }

    /// The column on `edge` shows the buffer: the one there, or a new
    /// one. A split on that side instead, if you chose what the column
    /// shows, or if a new one would leave the splits too narrow.
    fn open_in_side(&mut self, index: usize, edge: Edge, columns: u16) -> Option<WindowId> {
        let area = self.last_window_area;
        // Before the first frame no size is known, and it fits.
        let fits = area.is_empty() || self.arrangement.side_fits(area, edge, columns);
        match self.arrangement.side_mut(edge) {
            Some(side) => {
                let window = side.window;
                let placed = |window: &Window| window.placed.is_some();
                if self.windows.get(window).is_some_and(placed) {
                    if fits {
                        side.columns = columns;
                    }
                    return Some(self.reuse_window(window, self.buffers[index].uid));
                }
            }
            slot if fits => {
                let mut window = Window::new(index);
                window.placed = Some(Placed {
                    share: None,
                    origin: self.active_window,
                    how: Placement::Created,
                });
                let window = self.windows.insert(window);
                *slot = Some(SideWindow { window, columns });
                return Some(window);
            }
            None => {}
        }
        let side = match edge {
            Edge::Left => SplitSide::Left,
            Edge::Right => SplitSide::Right,
        };
        self.open_in_split(index, side, 50, None)
    }

    /// The window a rule's split divides: the active one or, from a side
    /// column, the last of the splits you were in.
    fn window_to_split(&self) -> WindowId {
        [self.active_window, self.last_tree_window]
            .into_iter()
            .find(|window| self.arrangement.in_tree(*window))
            .unwrap_or_else(|| self.arrangement.first_in_tree())
    }

    /// Splits the active window for the buffer. `None`, and nothing
    /// done, if that would leave either half too small.
    fn open_in_split(
        &mut self,
        index: usize,
        side: SplitSide,
        size: u8,
        share: Option<String>,
    ) -> Option<WindowId> {
        let pivot = self.window_to_split();
        let (axis, first) = split_of(side);
        let part = f32::from(size) / 100.0;
        if !self.split_fits(pivot, axis, first, part) {
            return None;
        }
        let mut window = Window::new(index);
        window.placed = Some(Placed {
            share,
            origin: self.active_window,
            how: Placement::Created,
        });
        Some(self.split_from(pivot, axis, window, first, part))
    }

    /// Whether splitting `pivot` leaves both halves a usable size.
    /// Before the first frame no size is known, and it does.
    fn split_fits(&self, pivot: WindowId, axis: Axis, first: bool, part: f32) -> bool {
        let area = self.last_window_area;
        if area.is_empty() {
            return true;
        }
        // The same tree the split would make, measured.
        let new = WindowId(u64::MAX);
        let mut arrangement = self.arrangement.clone();
        arrangement.tree.split(pivot, axis, new, first, part);
        arrangement
            .tiled_rects(area)
            .into_iter()
            .filter(|(id, _)| *id == pivot || *id == new)
            .all(|(_, rect)| rect.width >= MIN_SPLIT_COLUMNS && rect.height >= MIN_SPLIT_ROWS)
    }
}

/// The axis of a split towards `side`, and whether the new window comes
/// first in it.
fn split_of(side: SplitSide) -> (Axis, bool) {
    match side {
        SplitSide::Right => (Axis::Horizontal, false),
        SplitSide::Left => (Axis::Horizontal, true),
        SplitSide::Below => (Axis::Vertical, false),
        SplitSide::Above => (Axis::Vertical, true),
    }
}

#[cfg(test)]
mod tests {
    use ae_keys::Layout;
    use ae_text::Document;
    use ratatui::layout::Rect;

    use super::*;
    use crate::app::AnswerPart;
    use crate::window::{Arrangement, WindowTree};

    const SCREEN: Rect = Rect::new(0, 0, 100, 30);

    /// ae on a file-like buffer with some text, on a 100x30 screen.
    fn app() -> App {
        let mut document = Document::empty();
        let text: String = (1..=60).map(|n| format!("line {n}\n")).collect();
        document.replace_all(&mut ae_text::Cursor::at_start(), &text);
        let mut app = App::with_layout(document, Layout::Qwerty);
        app.set_last_window_area(SCREEN);
        app
    }

    /// Gives `app` these `[[window_rule]]`s, as `config.toml` would.
    fn with_rules(app: &mut App, source: &str) {
        let parsed = ae_config::parse_window_rules("config.toml".as_ref(), source)
            .expect("valid window rules");
        app.config.window_rules = parsed.rules;
    }

    fn shown(app: &App, window: WindowId) -> String {
        app.buffer_display_name_for_window(window)
    }

    /// Every window's buffer, in the layout's order.
    fn all_shown(app: &App) -> Vec<String> {
        let ids = app.arrangement.window_ids();
        ids.into_iter().map(|id| shown(app, id)).collect()
    }

    fn share_of_first(arrangement: &Arrangement) -> f32 {
        match &arrangement.tree {
            WindowTree::Split { ratio, .. } => *ratio,
            WindowTree::Leaf(_) => panic!("expected a split"),
        }
    }

    #[test]
    fn a_rule_of_yours_says_where_a_buffer_opens() {
        for (open, order, axis, share) in [
            ("right", ["[no name]", "*help*"], Axis::Horizontal, 0.7),
            ("left", ["*help*", "[no name]"], Axis::Horizontal, 0.3),
            ("below", ["[no name]", "*help*"], Axis::Vertical, 0.7),
            ("above", ["*help*", "[no name]"], Axis::Vertical, 0.3),
        ] {
            let mut app = app();
            with_rules(
                &mut app,
                &format!("[[window_rule]]\nbuffer = \"*help*\"\nopen = \"{open}\"\nsize = 30\n"),
            );
            app.run_command("help");
            assert_eq!(all_shown(&app), order, "{open}");
            assert_eq!(shown(&app, app.active_window), "*help*");
            assert!((share_of_first(&app.arrangement) - share).abs() < 0.001);
            let WindowTree::Split { axis: split, .. } = &app.arrangement.tree else {
                panic!("expected a split");
            };
            assert_eq!(*split, axis);
        }
    }

    #[test]
    fn your_first_rule_that_matches_wins_and_then_the_built_in_ones() {
        let mut app = app();
        with_rules(
            &mut app,
            r#"
[[window_rule]]
buffer = "*help*"
open = "below"

[[window_rule]]
kind = "page"
open = "here"

[[window_rule]]
kind = "scratch"
open = "right"
"#,
        );
        app.run_command("sponsor");
        assert_eq!(app.windows.len(), 1, "kind = \"page\"");
        app.run_command("help");
        assert_eq!(app.windows.len(), 2, "the exception, written first");
        app.run_command("scratch");
        assert_eq!(app.windows.len(), 3, "before the built-in rule");

        app.config.window_rules.clear();
        app.press_keys("# q q");
        app.run_command("scratch");
        assert_eq!(app.windows.len(), 2, "the built-in rule: here");
    }

    #[test]
    fn a_buffer_on_screen_is_focused_not_opened_again() {
        let mut app = app();
        let text = app.active_window;
        with_rules(
            &mut app,
            "[[window_rule]]\nbuffer = \"*help*\"\nopen = \"right\"\n",
        );
        app.run_command("help");
        let help = app.active_window;
        app.set_active_window(text);

        app.run_command("help");
        assert_eq!(app.windows.len(), 2);
        assert_eq!(app.active_window, help);

        with_rules(
            &mut app,
            "[[window_rule]]\nbuffer = \"*help*\"\nopen = \"right\"\nfocus = false\n",
        );
        app.set_active_window(text);
        app.press_keys("# RET"); // zoom
        app.run_command("help");
        assert_eq!(app.windows.len(), 2);
        assert_eq!(app.active_window, text, "its rule says not to go there");
        assert_eq!(app.zoomed, None, "and it is on screen");
    }

    #[test]
    fn a_split_without_room_opens_here_instead() {
        for (open, width, height, splits) in [
            // One column goes to the separator.
            ("right", 41, 30, true),
            ("right", 40, 30, false),
            ("below", 100, 10, true),
            ("below", 100, 9, false),
            ("below", 19, 30, false),
            ("right", 100, 4, false),
        ] {
            let mut app = app();
            app.set_last_window_area(Rect::new(0, 0, width, height));
            // Even with `focus = false`: here is where you are.
            with_rules(
                &mut app,
                &format!(
                    "[[window_rule]]\nbuffer = \"*help*\"\nopen = \"{open}\"\nfocus = false\n"
                ),
            );
            app.run_command("help");
            let expected = if splits { 2 } else { 1 };
            assert_eq!(app.windows.len(), expected, "{open} {width}x{height}");
            let here = shown(&app, app.active_window) == "*help*";
            assert_eq!(here, !splits, "{open} {width}x{height}");
        }
    }

    /// Shows a value of `>(` too long for the echo area.
    fn evaluate_something_long(app: &mut App) {
        let outcome = app.evaluate_ashilla("(vector->list (make-vector 60 12))");
        app.show_ashilla_outcome(outcome);
    }

    #[test]
    fn messages_values_and_answers_share_one_window_at_the_bottom() {
        let mut app = app();
        let text = app.active_window;
        app.set_status_message("something happened");

        app.press_keys("* >");
        let bottom = app.active_window;
        assert_ne!(bottom, text, "you asked for the messages: you go there");
        assert_eq!(all_shown(&app), ["[no name]", "*messages*"]);
        assert!((share_of_first(&app.arrangement) - 0.7).abs() < 0.001);

        app.set_active_window(text);
        evaluate_something_long(&mut app);
        assert_eq!(all_shown(&app), ["[no name]", "*ashilla*"]);
        assert_eq!(app.active_window, text, "you go on where you were");

        app.show_answer(vec![
            AnswerPart {
                keys: "x".to_string(),
                text: "word ".repeat(15),
            };
            4
        ]);
        assert_eq!(all_shown(&app), ["[no name]", "*answer*"]);
        assert_eq!(app.active_window, text);
        assert!(app.answer().is_none(), "not in the echo area too");

        assert_eq!(app.arrangement.window_ids(), [text, bottom]);
        app.press_keys("M-k");
        assert_eq!(app.active_window, bottom);
        app.press_keys("M-l # q k");
        assert_eq!(app.arrangement.window_ids(), [text]);
    }

    #[test]
    fn a_new_value_shows_from_its_first_line() {
        let mut app = app();
        app.open_special_buffer("ashilla", &"old\n".repeat(50));
        app.set_active_window(app.arrangement.window_ids()[1]);
        let (document, cursor) = app.document_and_cursor_mut();
        document.set_cursor(cursor, 100);
        app.open_special_buffer("ashilla", &"new\n".repeat(50));
        assert_eq!(app.cursor().position, 0);
    }

    #[test]
    fn a_buffer_you_chose_in_the_bottom_window_is_never_replaced() {
        let mut app = app();
        let text = app.active_window;
        app.set_status_message("something happened");
        app.press_keys("* >");
        let yours = app.active_window;
        app.press_keys("* b RET");
        assert_eq!(all_shown(&app), ["[no name]", "[no name]"]);

        app.set_active_window(text);
        evaluate_something_long(&mut app);
        assert_eq!(shown(&app, yours), "[no name]");
        assert_eq!(all_shown(&app), ["[no name]", "*ashilla*", "[no name]"]);
    }

    #[test]
    fn only_an_answer_over_three_lines_leaves_the_echo_area() {
        for (width, in_echo_area) in [(70, true), (34, true), (20, false)] {
            let mut app = app();
            app.set_last_window_area(Rect::new(0, 0, width, 30));
            app.press_keys("? d w ;");
            assert_eq!(app.answer().is_some(), in_echo_area, "{width}");
            let windows = if in_echo_area { 1 } else { 2 };
            assert_eq!(app.windows.len(), windows, "{width}");
        }
        // In its buffer, one part to a line, wrapped to the window.
        let mut app = app();
        app.set_last_window_area(Rect::new(0, 0, 20, 30));
        app.press_keys("? d w ;");
        app.press_keys("M-k");
        assert_eq!(
            app.document().full_text(),
            "d w ; delete to\nthe next word\nd delete (verb)\nw word (unit)\n; right\n"
        );
    }

    const SIDES: &str = r#"
[[window_rule]]
buffer = "*help*"
open = "side"
edge = "right"
columns = 30

[[window_rule]]
buffer = "*sponsor*"
open = "side"
edge = "right"
columns = 35

[[window_rule]]
buffer = "*intro*"
open = "side"
edge = "left"
columns = 25
"#;

    #[test]
    fn a_side_column_opens_on_its_edge_and_the_next_one_there_takes_its_place() {
        let mut app = app();
        app.set_last_window_area(Rect::new(0, 0, 120, 30));
        with_rules(&mut app, SIDES);
        app.press_keys("/ ;"); // two splits
        let tree = app.arrangement.tree.clone();

        app.run_command("help");
        let column = app.active_window;
        assert_eq!(app.arrangement.right.map(|s| s.columns), Some(30));
        app.run_command("sponsor");
        assert_eq!(app.active_window, column);
        assert_eq!(shown(&app, column), "*sponsor*");
        assert_eq!(app.arrangement.right.map(|s| s.columns), Some(35));
        app.run_command("intro");
        assert_eq!(app.arrangement.window_ids().len(), 4, "one per edge");
        assert_eq!(app.arrangement.tree, tree, "it splits no window");
    }

    #[test]
    fn a_side_column_without_room_is_a_split_on_that_side() {
        for (width, column) in [(71, true), (70, false)] {
            let mut app = app();
            app.set_last_window_area(Rect::new(0, 0, width, 30));
            with_rules(&mut app, SIDES);
            app.run_command("help");
            assert_eq!(app.arrangement.right.is_some(), column, "{width}");
            assert_eq!(all_shown(&app), ["[no name]", "*help*"], "{width}");
        }
        // And with no room for that either, the active window.
        let mut app = app();
        app.set_last_window_area(Rect::new(0, 0, 40, 30));
        with_rules(&mut app, SIDES);
        app.run_command("help");
        assert_eq!(all_shown(&app), ["*help*"]);
    }

    #[test]
    fn a_side_column_you_put_a_buffer_in_is_left_alone() {
        let mut app = app();
        app.set_last_window_area(Rect::new(0, 0, 120, 30));
        with_rules(&mut app, SIDES);
        app.run_command("help");
        app.press_keys("* b RET");
        app.run_command("sponsor");
        assert_eq!(
            all_shown(&app),
            ["[no name]", "*sponsor*", "[no name]"],
            "a split on that side instead"
        );
    }

    #[test]
    fn from_a_side_column_a_rule_splits_the_window_you_came_from() {
        let mut app = app();
        app.set_last_window_area(Rect::new(0, 0, 120, 40));
        with_rules(&mut app, SIDES);
        app.press_keys("/ ;");
        let right = app.active_window;
        app.run_command("help");
        app.set_status_message("something happened");
        app.press_keys("* >");
        assert_eq!(
            app.arrangement.tree.sibling(right),
            Some(app.active_window),
            "under the split you were in, not the column or the other split"
        );
    }

    #[test]
    fn what_only_makes_sense_in_the_splits_is_refused_in_a_side_column() {
        let mut app = app();
        app.set_last_window_area(Rect::new(0, 0, 120, 30));
        with_rules(&mut app, SIDES);
        app.run_command("help");
        let before = app.arrangement.clone();
        for keys in ["/ ;", "/ k", "# /", "# +", "# -", "# q !"] {
            app.press_keys(keys);
            assert_eq!(app.arrangement, before, "{keys}");
            assert_eq!(app.windows.len(), 2, "{keys}");
            let said = app.catalog.get("window-not-a-split");
            assert_eq!(app.status_message(), Some(said.as_str()), "{keys}");
        }
        // The last of the splits stays; the column closes from there.
        app.press_keys("M-j # q q");
        assert_eq!(app.arrangement, before);
        app.press_keys("# q ;");
        assert_eq!(all_shown(&app), ["[no name]"]);
        app.run_command("help");
        app.press_keys("M-j # q !");
        assert_eq!(all_shown(&app), ["[no name]"]);
        assert_eq!(app.windows.len(), 1);
    }

    #[test]
    fn choosing_a_buffer_never_runs_a_rule() {
        let mut app = app();
        app.run_command("help");
        app.run_command("sponsor");
        with_rules(
            &mut app,
            "[[window_rule]]\nkind = \"page\"\nopen = \"below\"\n",
        );
        app.press_keys("* b RET");
        assert_eq!(shown(&app, app.active_window), "*help*");
        app.press_keys("M-b");
        assert_eq!(shown(&app, app.active_window), "*sponsor*");
        assert_eq!(app.windows.len(), 1);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "a\n").unwrap();
        app.open_file(path.to_str().unwrap());
        assert_eq!(app.windows.len(), 1);
    }
}

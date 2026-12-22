//! Where a buffer that a command opens goes
//! (docs/decisions/0026-placement-notifications-scratchpad.md §2).
//! Every such buffer goes through [`App::open_buffer`]; a buffer you
//! choose (`* b`, `Alt+b`, `Ctrl+o`) never does.

use ae_config::{BufferKind, Edge, RulePlace, SplitSide, WindowRule};

use super::{App, BufferUid};
use crate::window::{Axis, Placed, Placement, Window, WindowId};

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
            Some(window) => window,
            None => {
                let placed = match place {
                    RulePlace::Here => None,
                    RulePlace::Split { side, size, share } => {
                        match self.shared_window(share.as_deref()) {
                            Some(window) => Some(self.reuse_window(window, uid)),
                            None => self.open_in_split(index, side, size, share),
                        }
                    }
                    // Side columns come with the `Arrangement`'s sides.
                    RulePlace::Side { edge, .. } => {
                        let side = match edge {
                            Edge::Left => SplitSide::Left,
                            Edge::Right => SplitSide::Right,
                        };
                        self.open_in_split(index, side, 50, None)
                    }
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

    /// A window a rule already uses, showing another buffer.
    fn reuse_window(&mut self, window: WindowId, uid: BufferUid) -> WindowId {
        if let Some(index) = self.buffer_index_by_uid(uid) {
            self.set_window_buffer(window, index);
        }
        window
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
        let pivot = self.active_window;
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

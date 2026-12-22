//! Where a buffer that a command opens goes
//! (docs/decisions/0026-placement-notifications-scratchpad.md §2).
//! Every such buffer goes through [`App::open_buffer`]; a buffer you
//! choose (`* b`, `Alt+b`, `Ctrl+o`) never does.

use ae_config::{BufferKind, RulePlace, SplitSide, WindowRule};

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

impl App {
    /// Shows the buffer `uid`, which a command opened, where the first
    /// rule that matches it says; with no rule, in the active window.
    /// `None` if there is no such buffer.
    pub(super) fn open_buffer(&mut self, uid: BufferUid) -> Option<Opened> {
        let index = self.buffer_index_by_uid(uid)?;
        let origin = self.active_window;
        let rule = self.window_rule_for(index);
        let (place, focus) = match rule {
            Some(rule) => (rule.place, rule.focus),
            None => (RulePlace::Here, true),
        };
        let window = match place {
            RulePlace::Here => self.open_here(uid),
            RulePlace::Split { side, size, share } => match self.shared_window(share.as_deref()) {
                Some(window) => self.reuse_window(window, uid),
                None => self.open_in_split(index, side, size, share),
            },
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

    fn window_rule_for(&self, index: usize) -> Option<WindowRule> {
        let buffer = &self.buffers[index];
        let name = self.display_name(buffer);
        let kind = buffer.kind.unwrap_or(BufferKind::Package);
        ae_config::builtin_window_rules()
            .into_iter()
            .find(|rule| rule.matches(&name, kind))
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

    /// Splits the active window for the buffer.
    fn open_in_split(
        &mut self,
        index: usize,
        side: SplitSide,
        size: u8,
        share: Option<String>,
    ) -> WindowId {
        let (axis, first) = split_of(side);
        let mut window = Window::new(index);
        window.placed = Some(Placed {
            share,
            origin: self.active_window,
            how: Placement::Created,
        });
        self.split_from(self.active_window, axis, window, first, percent(size))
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

fn percent(size: u8) -> f32 {
    f32::from(size) / 100.0
}

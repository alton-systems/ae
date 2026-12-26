//! Windows (splits): docs/decisions/0015-windows.md.
//!
//! A `Window` is a view over a `Buffer` with its own cursor and
//! scroll — the same buffer can be shown in more than one `Window` at
//! once, each with an independent cursor/selection/scroll (Emacs/
//! Helix-style). `WindowTree` is the on-screen arrangement: a binary
//! tree of splits, always dividing exactly one existing window into
//! two (never an n-ary layout with a weight list) — the same thing
//! Emacs/Vim/Helix do.

use std::collections::BTreeMap;

use ae_config::Edge;
use ae_text::Cursors;
use ratatui::layout::{Constraint, Layout, Rect};

/// Identifies an open buffer in `App::buffers` — a plain index today.
/// Buffer removal (closing a buffer that is still shown in a window)
/// is out of scope for this PR (docs/decisions/0015-windows.md
/// "Fora de escopo desta ADR") — `App::buffers` never shrinks or
/// reorders yet, so an index is stable for as long as any `Window`
/// can reference it. If/when closing a buffer needs to remove it
/// from `App::buffers`, this should become a generation-checked id
/// instead of a bare index.
pub type BufferId = usize;

/// A window's identity — monotonic, never recycled, so that closing a
/// window can never leave a dangling reference that happens to alias
/// a freshly created one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WindowId(pub u64);

/// A view over a buffer: its own cursor/selection and its own scroll
/// position. `wrap_override`/`read_only`/the syntax highlighter stay
/// on `Buffer` (per-document, not per-window — nothing in the
/// requirements asks for two windows on the same buffer to wrap
/// differently, and keeping it on `Buffer` is simpler).
#[derive(Debug, Clone)]
pub struct Window {
    pub buffer: BufferId,
    /// Every cursor/selection of this window, one of them primary
    /// (docs/decisions/0018-multiple-selections.md §1).
    pub cursors: Cursors,
    /// The journal group of the multi-cursor session going on in this
    /// window, if any: every edit made with more than one cursor joins
    /// it, until the window is back to one cursor, an undo, or its
    /// buffer changes (docs/decisions/0018-multiple-selections.md §4).
    pub session_group: Option<String>,
    pub scroll: crate::wrap::ScrollAnchor,
    pub scroll_left: usize,
    /// The buffer this window showed before its current one — where
    /// `Alt+b` goes back to (docs/keys.md §5.8). Each window keeps
    /// its own.
    pub previous_buffer: Option<crate::app::BufferUid>,
    /// How a rule used this window
    /// (docs/decisions/0026-placement-notifications-scratchpad.md §2);
    /// `None` once you choose its buffer.
    pub placed: Option<Placed>,
}

/// How a rule used a window: what finds it again, and what closing it
/// gives back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    /// The rule's `share`, to find the window again.
    pub share: Option<String>,
    /// Where focus goes when it closes.
    pub origin: WindowId,
    pub how: Placement,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Placement {
    /// Closing removes the window.
    Created,
    /// Closing gives this buffer back, seen as it was.
    Reused(crate::app::BufferUid, View),
}

/// Where a window was in its buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub cursors: Cursors,
    pub scroll: crate::wrap::ScrollAnchor,
    pub scroll_left: usize,
}

impl View {
    /// The same place, inside `document` as it is now: it may have got
    /// shorter since the view was kept.
    pub fn inside(mut self, document: &ae_text::Document) -> Self {
        self.cursors.clamp(document.len_chars());
        let last_line = document.len_lines().saturating_sub(1);
        self.scroll.line = self.scroll.line.min(last_line);
        self
    }
}

impl Window {
    pub fn new(buffer: BufferId) -> Self {
        Self {
            buffer,
            cursors: Cursors::default(),
            session_group: None,
            scroll: crate::wrap::ScrollAnchor::default(),
            scroll_left: 0,
            previous_buffer: None,
            placed: None,
        }
    }

    pub fn view(&self) -> View {
        View {
            cursors: self.cursors.clone(),
            scroll: self.scroll,
            scroll_left: self.scroll_left,
        }
    }

    pub fn set_view(&mut self, view: View) {
        self.cursors = view.cursors;
        self.scroll = view.scroll;
        self.scroll_left = view.scroll_left;
    }

    /// The cursors this window will give back in the buffer `uid`, which
    /// a rule took from it: they follow the text meanwhile.
    pub fn kept_cursors(&mut self, uid: crate::app::BufferUid) -> Option<&mut Cursors> {
        match &mut self.placed.as_mut()?.how {
            Placement::Reused(had, view) if *had == uid => Some(&mut view.cursors),
            _ => None,
        }
    }
}

/// Which side of a split holds the larger share when growing/
/// shrinking, and which direction `App::focus_window` looks in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// Side by side (left/right) — matches `ratatui::layout::Layout::horizontal`.
    Horizontal,
    /// Stacked (top/bottom) — matches `ratatui::layout::Layout::vertical`.
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// The on-screen arrangement of windows: a leaf is one visible
/// window; a split divides its area into two, `ratio` being the
/// fraction (0.0..=1.0) of the area given to `first`.
#[derive(Debug, Clone, PartialEq)]
pub enum WindowTree {
    Leaf(WindowId),
    Split {
        axis: Axis,
        ratio: f32,
        first: Box<WindowTree>,
        second: Box<WindowTree>,
    },
}

/// Smallest/largest share a split side may be shrunk/grown to — keeps
/// `grow_window`/`shrink_window` from collapsing a window to nothing.
const MIN_RATIO: f32 = 0.1;
const MAX_RATIO: f32 = 1.0 - MIN_RATIO;
const RESIZE_STEP: f32 = 0.05;

impl WindowTree {
    pub fn leaf(id: WindowId) -> Self {
        WindowTree::Leaf(id)
    }

    /// All `(WindowId, ratio-weighted rectangle)` pairs are computed by
    /// `ui::window_rects` (it needs an actual `Rect` to subdivide);
    /// this just lists every window id in the tree, in layout order —
    /// used wherever a `Rect` isn't needed (iterating to sync state,
    /// finding a sibling, counting windows).
    pub fn window_ids(&self) -> Vec<WindowId> {
        let mut ids = Vec::new();
        self.collect_ids(&mut ids);
        ids
    }

    fn collect_ids(&self, out: &mut Vec<WindowId>) {
        match self {
            WindowTree::Leaf(id) => out.push(*id),
            WindowTree::Split { first, second, .. } => {
                first.collect_ids(out);
                second.collect_ids(out);
            }
        }
    }

    /// Replaces the leaf `target` with a `Split` of `target` and a
    /// new leaf `new_window`, which takes `share` (0.0..=1.0) of the
    /// area. `new_window` becomes `first` (left/above) if `new_window_first` is set,
    /// `second` (right/below) otherwise — `split-left`/`split-above`
    /// vs. `split-right`/`split-below` (docs/decisions/0015-windows.md,
    /// amendment 2026-12-12). Does nothing if `target` isn't a leaf of
    /// this tree (shouldn't happen — `target` is always
    /// `active_window`, which always exists).
    pub fn split(
        &mut self,
        target: WindowId,
        axis: Axis,
        new_window: WindowId,
        new_window_first: bool,
        share: f32,
    ) {
        match self {
            WindowTree::Leaf(id) if *id == target => {
                let (first, second) = if new_window_first {
                    (WindowTree::Leaf(new_window), WindowTree::Leaf(target))
                } else {
                    (WindowTree::Leaf(target), WindowTree::Leaf(new_window))
                };
                *self = WindowTree::Split {
                    axis,
                    ratio: if new_window_first { share } else { 1.0 - share },
                    first: Box::new(first),
                    second: Box::new(second),
                };
            }
            WindowTree::Leaf(_) => {}
            WindowTree::Split { first, second, .. } => {
                first.split(target, axis, new_window, new_window_first, share);
                second.split(target, axis, new_window, new_window_first, share);
            }
        }
    }

    /// Removes the leaf `target` from the tree, collapsing its parent
    /// `Split` into just the sibling subtree. Returns `false` (no-op)
    /// if `target` is the tree's only window — closing the last
    /// window is refused by the caller, not here.
    pub fn remove(&mut self, target: WindowId) -> bool {
        match self {
            WindowTree::Leaf(_) => false,
            WindowTree::Split { first, second, .. } => {
                if let WindowTree::Leaf(id) = first.as_ref()
                    && *id == target
                {
                    *self = (**second).clone();
                    return true;
                }
                if let WindowTree::Leaf(id) = second.as_ref()
                    && *id == target
                {
                    *self = (**first).clone();
                    return true;
                }
                first.remove(target) || second.remove(target)
            }
        }
    }

    /// Sets every `ratio` in the tree to `0.5` — "equalize windows",
    /// the whole tree, not just the split nearest the active window
    /// (matches Vim's `Ctrl+w =`).
    pub fn equalize(&mut self) {
        if let WindowTree::Split {
            ratio,
            first,
            second,
            ..
        } = self
        {
            *ratio = 0.5;
            first.equalize();
            second.equalize();
        }
    }

    /// Adjusts the ratio of the nearest ancestor `Split` of `target`
    /// so that `target`'s own share grows (`grow: true`) or shrinks by
    /// `RESIZE_STEP`, clamped to `[MIN_RATIO, MAX_RATIO]`. No-op if
    /// `target` is the tree's only window (no ancestor split exists).
    pub fn resize(&mut self, target: WindowId, grow: bool) {
        self.resize_within(target, grow);
    }

    /// Returns `true` once `target` has been found and (if it was a
    /// direct leaf child of some `Split`) that split's ratio has been
    /// adjusted — recursion stops crediting the resize to any
    /// ancestor further up once the nearest enclosing split handled
    /// it.
    fn resize_within(&mut self, target: WindowId, grow: bool) -> bool {
        match self {
            WindowTree::Leaf(id) => *id == target,
            WindowTree::Split {
                ratio,
                first,
                second,
                ..
            } => {
                if let WindowTree::Leaf(id) = first.as_ref()
                    && *id == target
                {
                    let delta = if grow { RESIZE_STEP } else { -RESIZE_STEP };
                    *ratio = (*ratio + delta).clamp(MIN_RATIO, MAX_RATIO);
                    return true;
                }
                if let WindowTree::Leaf(id) = second.as_ref()
                    && *id == target
                {
                    // `ratio` is `first`'s share, so growing `second`
                    // means shrinking `ratio`, and vice versa.
                    let delta = if grow { -RESIZE_STEP } else { RESIZE_STEP };
                    *ratio = (*ratio + delta).clamp(MIN_RATIO, MAX_RATIO);
                    return true;
                }
                first.resize_within(target, grow) || second.resize_within(target, grow)
            }
        }
    }

    /// Resizes the nearest ancestor `Split` of `target` whose axis is
    /// `axis`, skipping any nearer split of the other axis on the
    /// way up — unlike `resize`, which always stops at the immediate
    /// parent regardless of its axis. Used by the `resize-*` commands
    /// (docs/decisions/0015-windows.md, i3 amendment): `j`/`;`
    /// (shrink/grow width) only ever touch a `Horizontal` border,
    /// `k`/`l` (grow/shrink height) only ever a `Vertical` one,
    /// however deep the nearest one of that axis is. `grow`/the sign
    /// convention match `resize` exactly — same ratio, same meaning.
    /// Returns `false` if no `Split` of that axis encloses `target`
    /// at all (its own area already spans the whole screen on that
    /// axis), so the caller can say so instead of doing nothing
    /// silently.
    pub fn resize_on_axis(&mut self, target: WindowId, axis: Axis, grow: bool) -> bool {
        matches!(self.resize_on_axis_within(target, axis, grow), Some(true))
    }

    /// `None`: `target` isn't in this subtree. `Some(false)`: it is,
    /// but no ancestor `Split` of `axis` has been found yet — the
    /// caller (an enclosing `Split`) checks its own axis before
    /// giving up in turn. `Some(true)`: already resized.
    fn resize_on_axis_within(&mut self, target: WindowId, axis: Axis, grow: bool) -> Option<bool> {
        match self {
            WindowTree::Leaf(id) => (*id == target).then_some(false),
            WindowTree::Split {
                axis: split_axis,
                ratio,
                first,
                second,
            } => {
                if let Some(resolved) = first.resize_on_axis_within(target, axis, grow) {
                    if resolved {
                        return Some(true);
                    }
                    if *split_axis == axis {
                        let delta = if grow { RESIZE_STEP } else { -RESIZE_STEP };
                        *ratio = (*ratio + delta).clamp(MIN_RATIO, MAX_RATIO);
                        return Some(true);
                    }
                    return Some(false);
                }
                if let Some(resolved) = second.resize_on_axis_within(target, axis, grow) {
                    if resolved {
                        return Some(true);
                    }
                    if *split_axis == axis {
                        let delta = if grow { -RESIZE_STEP } else { RESIZE_STEP };
                        *ratio = (*ratio + delta).clamp(MIN_RATIO, MAX_RATIO);
                        return Some(true);
                    }
                    return Some(false);
                }
                None
            }
        }
    }

    /// Flips the axis (`Horizontal` ↔ `Vertical`) of the nearest
    /// enclosing `Split` of `target` — `toggle-split-axis`
    /// (docs/decisions/0015-windows.md, i3 amendment): side-by-side
    /// becomes stacked and back, same two windows, same ratio.
    /// `false` if `target` is the tree's only window (no enclosing
    /// split to flip).
    pub fn toggle_split_axis(&mut self, target: WindowId) -> bool {
        match self {
            WindowTree::Leaf(_) => false,
            WindowTree::Split {
                axis,
                first,
                second,
                ..
            } => {
                let target_is_direct_child = matches!(first.as_ref(), WindowTree::Leaf(id) if *id == target)
                    || matches!(second.as_ref(), WindowTree::Leaf(id) if *id == target);
                if target_is_direct_child {
                    *axis = match axis {
                        Axis::Horizontal => Axis::Vertical,
                        Axis::Vertical => Axis::Horizontal,
                    };
                    return true;
                }
                first.toggle_split_axis(target) || second.toggle_split_axis(target)
            }
        }
    }

    /// A leaf window on the other side of the nearest enclosing
    /// `Split` from `target` — used by the review feature to find
    /// "the window beside the review" (`g h`,
    /// docs/decisions/0015-windows.md §5) without hard-coding a
    /// remembered id, so it still finds the right window even if its
    /// side of the split has since been divided further itself. Same
    /// recursion shape as `resize_within`: only a direct leaf child of
    /// a `Split` counts as found, so a deeper nesting keeps looking
    /// for the *nearest* enclosing split, not the outermost one.
    /// `None` if `target` isn't in the tree, or has no enclosing
    /// split (it's the only window).
    pub fn sibling(&self, target: WindowId) -> Option<WindowId> {
        match self {
            WindowTree::Leaf(_) => None,
            WindowTree::Split { first, second, .. } => {
                if let WindowTree::Leaf(id) = first.as_ref()
                    && *id == target
                {
                    return Some(first_leaf(second));
                }
                if let WindowTree::Leaf(id) = second.as_ref()
                    && *id == target
                {
                    return Some(first_leaf(first));
                }
                first.sibling(target).or_else(|| second.sibling(target))
            }
        }
    }

    /// Every leaf's on-screen `Rect` within `area` — the geometric
    /// realization of the tree, used both to draw each window
    /// (`ui::draw`) and to find "the window to the left/right/below/
    /// above" (`App::focus_window`). No 4-sided border per window
    /// (that would cost 2 columns/2 rows of screen real estate per
    /// window — rejected, docs/decisions/0015-windows.md §4): a
    /// `Horizontal` split reserves exactly 1 column between its two
    /// children for a thin separator line (see `separator_rects`); a
    /// `Vertical` split needs no separator of its own, since each
    /// leaf's own status line (drawn at the bottom of its content)
    /// already visually separates it from the window below.
    pub fn leaf_rects(&self, area: Rect) -> Vec<(WindowId, Rect)> {
        let mut leaves = Vec::new();
        let mut separators = Vec::new();
        self.collect_rects(area, &mut leaves, &mut separators);
        leaves
    }

    /// The 1-column-wide separator strips between side-by-side
    /// (`Horizontal`) windows — `ui::draw` paints a vertical line on
    /// each. Empty wherever every split in the tree is `Vertical`
    /// (stacked windows need no separator of their own).
    pub fn separator_rects(&self, area: Rect) -> Vec<Rect> {
        let mut leaves = Vec::new();
        let mut separators = Vec::new();
        self.collect_rects(area, &mut leaves, &mut separators);
        separators
    }

    fn collect_rects(
        &self,
        area: Rect,
        leaves: &mut Vec<(WindowId, Rect)>,
        separators: &mut Vec<Rect>,
    ) {
        match self {
            WindowTree::Leaf(id) => leaves.push((*id, area)),
            WindowTree::Split {
                axis,
                ratio,
                first,
                second,
            } => match axis {
                Axis::Horizontal => {
                    let separator_width = if area.width > 1 { 1 } else { 0 };
                    let remaining = area.width.saturating_sub(separator_width);
                    let first_width = ((remaining as f32) * ratio).round() as u16;
                    let first_width = first_width.clamp(0, remaining);
                    let second_width = remaining - first_width;
                    let cols = Layout::horizontal([
                        Constraint::Length(first_width),
                        Constraint::Length(separator_width),
                        Constraint::Length(second_width),
                    ])
                    .split(area);
                    first.collect_rects(cols[0], leaves, separators);
                    if separator_width > 0 {
                        separators.push(cols[1]);
                    }
                    second.collect_rects(cols[2], leaves, separators);
                }
                Axis::Vertical => {
                    let first_height = ((area.height as f32) * ratio).round() as u16;
                    let first_height = first_height.clamp(0, area.height);
                    let second_height = area.height - first_height;
                    let rows = Layout::vertical([
                        Constraint::Length(first_height),
                        Constraint::Length(second_height),
                    ])
                    .split(area);
                    first.collect_rects(rows[0], leaves, separators);
                    second.collect_rects(rows[1], leaves, separators);
                }
            },
        }
    }
}

/// Where every window is
/// (docs/decisions/0026-placement-notifications-scratchpad.md, "Data
/// model").
#[derive(Debug, Clone, PartialEq)]
pub struct Arrangement {
    /// The splits. Never empty.
    pub tree: WindowTree,
    /// The columns on the screen's edges, outside the splits.
    pub left: Option<SideWindow>,
    pub right: Option<SideWindow>,
    /// The windows over all of these; the last is on top. The hidden
    /// ones of the scratchpad are here too, and their order is the
    /// line they wait in: the first is the next to show.
    pub floating: Vec<Floating>,
}

/// A column on an edge, as tall as the windows' area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SideWindow {
    pub window: WindowId,
    pub columns: u16,
}

/// A window over the others, outside the splits
/// (docs/decisions/0026-placement-notifications-scratchpad.md §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Floating {
    pub window: WindowId,
    /// Its size, in percent of the windows' area.
    pub width: u8,
    pub height: u8,
    /// Where focus goes when it closes or hides.
    pub origin: WindowId,
    pub kind: FloatKind,
    /// The scratchpad's window it opened over, which closing it shows
    /// again.
    pub over: Option<Covered>,
}

/// A window of the scratchpad that a page took the place of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Covered {
    pub window: WindowId,
    pub had_focus: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatKind {
    /// Opened by a rule: on screen until it closes.
    Rule,
    /// In the scratchpad, where it can also be hidden.
    Scratchpad { shown: bool },
}

/// The size a floating window may have, and how much of it one press
/// changes, in percent of the windows' area.
const FLOATING_SIZE: std::ops::RangeInclusive<u8> = 20..=100;
const FLOATING_STEP: u8 = 5;

/// The columns and rows a floating window keeps while the windows' area
/// has them: a small part of a low screen could be no row at all.
const LEAST_FLOATING: (u16, u16) = (20, 5);

impl Floating {
    /// One step wider and taller, or narrower and shorter.
    pub fn resize(&mut self, grow: bool) {
        for size in [&mut self.width, &mut self.height] {
            let resized = if grow {
                size.saturating_add(FLOATING_STEP)
            } else {
                size.saturating_sub(FLOATING_STEP)
            };
            *size = resized.clamp(*FLOATING_SIZE.start(), *FLOATING_SIZE.end());
        }
    }

    pub fn in_scratchpad(&self) -> bool {
        matches!(self.kind, FloatKind::Scratchpad { .. })
    }

    pub fn is_shown(&self) -> bool {
        self.kind != FloatKind::Scratchpad { shown: false }
    }

    /// Its box, centred within `area`; all of it on a `small` screen.
    fn rect(&self, area: Rect, small: bool) -> Rect {
        if small {
            return area;
        }
        let part = |of: u16, percent: u8| (u32::from(of) * u32::from(percent) / 100) as u16;
        let (columns, rows) = LEAST_FLOATING;
        let width = part(area.width, self.width).max(columns).min(area.width);
        let height = part(area.height, self.height).max(rows).min(area.height);
        Rect {
            x: area.x + (area.width - width) / 2,
            y: area.y + (area.height - height) / 2,
            width,
            height,
        }
    }
}

/// The least the splits keep for a side column to open, and to keep its
/// width when the terminal gets narrower.
const MIN_TREE_COLUMNS: u16 = 40;
/// What a side column keeps in a terminal too narrow for both.
const MIN_SIDE_COLUMNS: u16 = 10;

/// `Arrangement::areas`: an area divided between the splits and the
/// sides.
struct Areas {
    left: Option<(WindowId, Rect)>,
    tree: Rect,
    right: Option<(WindowId, Rect)>,
    separators: Vec<Rect>,
}

impl Arrangement {
    /// Only `window`, taking the whole area.
    pub fn only(window: WindowId) -> Self {
        Arrangement {
            tree: WindowTree::leaf(window),
            left: None,
            right: None,
            floating: Vec::new(),
        }
    }

    /// Every window on screen: the ones in the layout, then the
    /// floating ones from the bottom up. Never a hidden one.
    pub fn window_ids(&self) -> Vec<WindowId> {
        let mut ids = self.tiled_ids();
        let shown = self.floating.iter().filter(|floating| floating.is_shown());
        ids.extend(shown.map(|floating| floating.window));
        ids
    }

    /// Every window in the layout, as `tiled_rects` lists them.
    pub fn tiled_ids(&self) -> Vec<WindowId> {
        let side = |side: &Option<SideWindow>| side.map(|side| side.window);
        side(&self.left)
            .into_iter()
            .chain(self.tree.window_ids())
            .chain(side(&self.right))
            .collect()
    }

    /// Whether `window` is one of the splits, not a side column.
    pub fn in_tree(&self, window: WindowId) -> bool {
        self.tree.window_ids().contains(&window)
    }

    /// The first of the splits: where focus goes with nowhere better.
    pub fn first_in_tree(&self) -> WindowId {
        first_leaf(&self.tree)
    }

    pub fn side_mut(&mut self, edge: Edge) -> &mut Option<SideWindow> {
        match edge {
            Edge::Left => &mut self.left,
            Edge::Right => &mut self.right,
        }
    }

    /// Whether the splits keep a usable width within `area` with a
    /// column this wide on `edge`.
    pub fn side_fits(&self, area: Rect, edge: Edge, columns: u16) -> bool {
        let other = match edge {
            Edge::Left => self.right,
            Edge::Right => self.left,
        };
        // Each column has a separator beside it.
        let taken = columns + 1 + other.map_or(0, |side| side.columns + 1);
        area.width >= taken.saturating_add(MIN_TREE_COLUMNS)
    }

    /// Takes `window` out. `false`, and nothing done, for the tree's
    /// last window.
    pub fn remove(&mut self, window: WindowId) -> bool {
        for side in [&mut self.left, &mut self.right] {
            if side.is_some_and(|side| side.window == window) {
                *side = None;
                return true;
            }
        }
        if self.floating(window).is_some() {
            self.floating.retain(|floating| floating.window != window);
            return true;
        }
        self.tree.remove(window)
    }

    /// `window` as a floating one, hidden or not. `None` if it is in the
    /// layout.
    pub fn floating(&self, window: WindowId) -> Option<&Floating> {
        self.floating.iter().find(|f| f.window == window)
    }

    /// Puts `window`, a floating one, over the others.
    pub fn raise(&mut self, window: WindowId) {
        if let Some(at) = self.floating.iter().position(|f| f.window == window) {
            let floating = self.floating.remove(at);
            self.floating.push(floating);
        }
    }

    /// Hides `window`, one of the scratchpad's: it goes to the end of
    /// the line.
    pub fn hide(&mut self, window: WindowId) {
        if let Some(floating) = self.floating_mut(window) {
            floating.kind = FloatKind::Scratchpad { shown: false };
        }
        self.raise(window);
    }

    /// `window`, a floating one, goes to the scratchpad, hidden: it is
    /// the next to show.
    pub fn send_to_scratchpad(&mut self, window: WindowId) {
        self.hide(window);
        if let Some(at) = self.floating.iter().position(|f| f.window == window) {
            let floating = self.floating.remove(at);
            self.floating.insert(0, floating);
        }
    }

    /// The scratchpad's window that waits first in the line.
    pub fn next_in_scratchpad(&self) -> Option<WindowId> {
        self.hidden_ids().next()
    }

    /// The scratchpad's hidden windows, the next to show first.
    pub fn hidden_ids(&self) -> impl Iterator<Item = WindowId> {
        self.floating
            .iter()
            .filter(|floating| !floating.is_shown())
            .map(|floating| floating.window)
    }

    /// Focus went from `from` to `window`: if that is a floating one,
    /// closing or hiding it will go back to `from`. Not when `from` was
    /// itself reached from it, or the two would only lead to each other.
    pub fn came_from(&mut self, window: WindowId, from: WindowId) {
        let mut before = Some(from);
        while let Some(id) = before {
            if id == window {
                return;
            }
            before = self.floating(id).map(|floating| floating.origin);
        }
        if let Some(floating) = self.floating_mut(window) {
            floating.origin = from;
        }
    }

    pub fn floating_mut(&mut self, window: WindowId) -> Option<&mut Floating> {
        self.floating.iter_mut().find(|f| f.window == window)
    }

    /// The floating windows on screen, with their boxes within `area`,
    /// from the bottom up.
    pub fn floating_rects(&self, area: Rect, small: bool) -> Vec<(WindowId, Rect)> {
        self.floating
            .iter()
            .filter(|floating| floating.is_shown())
            .map(|floating| (floating.window, floating.rect(area, small)))
            .collect()
    }

    /// Every window on screen with its place within `area`.
    pub fn visible_rects(&self, area: Rect, small: bool) -> Vec<(WindowId, Rect)> {
        let mut rects = self.tiled_rects(area);
        rects.extend(self.floating_rects(area, small));
        rects
    }

    /// Every window in the layout, sides included, with its place
    /// within `area`.
    pub fn tiled_rects(&self, area: Rect) -> Vec<(WindowId, Rect)> {
        let areas = self.areas(area);
        areas
            .left
            .into_iter()
            .chain(self.tree.leaf_rects(areas.tree))
            .chain(areas.right)
            .collect()
    }

    /// The strips between side-by-side windows.
    pub fn separator_rects(&self, area: Rect) -> Vec<Rect> {
        let areas = self.areas(area);
        let mut separators = areas.separators;
        separators.extend(self.tree.separator_rects(areas.tree));
        separators
    }

    /// Divides `area`: the sides have the width they asked for, as long
    /// as the splits keep [`MIN_TREE_COLUMNS`]; a terminal that got too
    /// narrow for that takes from the sides first.
    fn areas(&self, area: Rect) -> Areas {
        let wanted = |side: &Option<SideWindow>| side.map_or(0, |side| side.columns);
        let sides = u16::from(self.left.is_some()) + u16::from(self.right.is_some());
        let (left, right) = (wanted(&self.left), wanted(&self.right));
        let without_separators = area.width.saturating_sub(sides);
        let room = without_separators
            .saturating_sub(MIN_TREE_COLUMNS)
            .max(MIN_SIDE_COLUMNS * sides)
            .min(without_separators);
        let (left, right) = if left + right <= room {
            (left, right)
        } else {
            let scaled = u32::from(left) * u32::from(room) / u32::from(left + right);
            (scaled as u16, room - scaled as u16)
        };
        let separator = |side: &Option<SideWindow>| Constraint::Length(u16::from(side.is_some()));
        let columns = Layout::horizontal([
            Constraint::Length(left),
            separator(&self.left),
            Constraint::Fill(1),
            separator(&self.right),
            Constraint::Length(right),
        ])
        .split(area);
        Areas {
            left: self.left.map(|side| (side.window, columns[0])),
            tree: columns[2],
            right: self.right.map(|side| (side.window, columns[4])),
            separators: [(self.left, columns[1]), (self.right, columns[3])]
                .into_iter()
                .filter_map(|(side, rect)| side.map(|_| rect))
                .collect(),
        }
    }

    /// The window geometrically adjacent to `from` in `direction`,
    /// within `area` — `App::focus_window` (`Alt+j`/`;`/`k`/`l`,
    /// docs/keys.md §5.8). Candidates must overlap `from`'s `Rect` on
    /// the perpendicular axis (so a window only reachable diagonally
    /// doesn't count); among those, the closest one wins. `None` if
    /// there's nothing that way, or `from` isn't in the layout at all.
    ///
    /// From a floating window, the nearest one in the layout that way,
    /// measured from the centre of its box
    /// ([`nearest_from_centre`]). None ever leads to a floating one.
    pub fn focus_in_direction(
        &self,
        area: Rect,
        small: bool,
        from: WindowId,
        direction: Direction,
    ) -> Option<WindowId> {
        let windows = self.tiled_rects(area);
        if let Some(floating) = self.floating(from) {
            return nearest_from_centre(floating.rect(area, small), &windows, direction);
        }
        let from_rect = windows.iter().find(|(id, _)| *id == from)?.1;
        windows
            .iter()
            .filter(|(id, _)| *id != from)
            .filter(|(_, rect)| is_adjacent(from_rect, *rect, direction))
            .min_by_key(|(_, rect)| distance(from_rect, *rect, direction))
            .map(|(id, _)| *id)
    }
}

/// The first leaf found in `tree`, in layout order. There always is one:
/// every `Split` has two children, and the only way to build one is
/// `WindowTree::split`, which starts from an existing leaf.
fn first_leaf(tree: &WindowTree) -> WindowId {
    match tree {
        WindowTree::Leaf(id) => *id,
        WindowTree::Split { first, .. } => first_leaf(first),
    }
}

/// The window of `tiled` nearest to the centre of `boxed` in
/// `direction`. A box covers the windows under it, so what counts is
/// where each window's own centre is: the one the box's centre falls in
/// can be on either side. A window centred along with the box is
/// neither way.
fn nearest_from_centre(
    boxed: Rect,
    tiled: &[(WindowId, Rect)],
    direction: Direction,
) -> Option<WindowId> {
    // Twice the centre, to keep to whole numbers.
    let centre = |rect: Rect| {
        let twice = |start: u16, length: u16| 2 * i32::from(start) + i32::from(length);
        (twice(rect.x, rect.width), twice(rect.y, rect.height))
    };
    let from = centre(boxed);
    let to = |rect: Rect| {
        let (x, y) = centre(rect);
        (x - from.0, y - from.1)
    };
    let is_that_way = |rect: Rect| {
        let (x, y) = to(rect);
        let along = match direction {
            Direction::Left => -x,
            Direction::Right => x,
            Direction::Up => -y,
            Direction::Down => y,
        };
        // Centring in whole cells can be half a cell off.
        along > 1
    };
    // From the box's centre to the window's nearest edge, then to its
    // centre.
    let how_far = |rect: Rect| {
        let outside = |at: i32, start: u16, end: u16| {
            (2 * i32::from(start) - at)
                .max(at - 2 * i32::from(end))
                .max(0)
        };
        let (x, y) = to(rect);
        (
            outside(from.0, rect.x, rect.right()) + outside(from.1, rect.y, rect.bottom()),
            x.abs() + y.abs(),
        )
    };
    tiled
        .iter()
        .filter(|(_, rect)| is_that_way(*rect))
        .min_by_key(|(_, rect)| how_far(*rect))
        .map(|(id, _)| *id)
}

/// Whether `candidate` lies in `direction` from `from`, close enough
/// on the perpendicular axis to actually overlap it — purely
/// geometric, no knowledge of the tree's shape (so an L-shaped
/// 3-window layout still resolves "the window above" correctly, not
/// just simple side-by-side/stacked pairs).
fn is_adjacent(from: Rect, candidate: Rect, direction: Direction) -> bool {
    let vertical_overlap =
        candidate.y < from.y + from.height && candidate.y + candidate.height > from.y;
    let horizontal_overlap =
        candidate.x < from.x + from.width && candidate.x + candidate.width > from.x;
    match direction {
        Direction::Left => candidate.x + candidate.width <= from.x && vertical_overlap,
        Direction::Right => candidate.x >= from.x + from.width && vertical_overlap,
        Direction::Up => candidate.y + candidate.height <= from.y && horizontal_overlap,
        Direction::Down => candidate.y >= from.y + from.height && horizontal_overlap,
    }
}

/// How far `candidate` is from `from` along `direction` — smaller is
/// closer; used to pick the nearest adjacent window when more than
/// one qualifies.
fn distance(from: Rect, candidate: Rect, direction: Direction) -> u16 {
    match direction {
        Direction::Left => from.x.saturating_sub(candidate.x + candidate.width),
        Direction::Right => candidate.x.saturating_sub(from.x + from.width),
        Direction::Up => from.y.saturating_sub(candidate.y + candidate.height),
        Direction::Down => candidate.y.saturating_sub(from.y + from.height),
    }
}

/// A flat registry of open windows, keyed by monotonic, never-recycled
/// `WindowId`s — closing a window removes its entry here (and from the
/// `WindowTree`), but never reuses its id. In order, the oldest first:
/// what is done to every window must leave the same every time.
#[derive(Debug, Default)]
pub struct Windows {
    map: BTreeMap<WindowId, Window>,
    next_id: u64,
}

impl Windows {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, window: Window) -> WindowId {
        let id = WindowId(self.next_id);
        self.next_id += 1;
        self.map.insert(id, window);
        id
    }

    pub fn get(&self, id: WindowId) -> Option<&Window> {
        self.map.get(&id)
    }

    pub fn get_mut(&mut self, id: WindowId) -> Option<&mut Window> {
        self.map.get_mut(&id)
    }

    pub fn remove(&mut self, id: WindowId) {
        self.map.remove(&id);
    }

    /// Every window there is. Not "in the layout": the
    /// `Arrangement` answers that.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (WindowId, &mut Window)> {
        self.map.iter_mut().map(|(id, window)| (*id, window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(tree: &WindowTree) -> Vec<u64> {
        tree.window_ids().into_iter().map(|id| id.0).collect()
    }

    #[test]
    fn split_turns_a_leaf_into_a_two_way_split_at_an_even_ratio() {
        let mut tree = WindowTree::leaf(WindowId(0));
        tree.split(WindowId(0), Axis::Horizontal, WindowId(1), false, 0.5);
        assert_eq!(ids(&tree), vec![0, 1]);
        match tree {
            WindowTree::Split { ratio, axis, .. } => {
                assert_eq!(ratio, 0.5);
                assert_eq!(axis, Axis::Horizontal);
            }
            WindowTree::Leaf(_) => panic!("expected a split"),
        }
    }

    #[test]
    fn split_with_new_window_first_puts_it_on_the_left_or_above() {
        // split-left/split-above (docs/decisions/0015-windows.md,
        // amendment 2026-12-12): the new window becomes `first`, the
        // split target becomes `second` — the reverse of
        // split-right/split-below.
        let mut tree = WindowTree::leaf(WindowId(0));
        tree.split(WindowId(0), Axis::Horizontal, WindowId(1), true, 0.5);
        assert_eq!(ids(&tree), vec![1, 0]);
        match tree {
            WindowTree::Split { first, second, .. } => {
                assert_eq!(*first, WindowTree::Leaf(WindowId(1)));
                assert_eq!(*second, WindowTree::Leaf(WindowId(0)));
            }
            WindowTree::Leaf(_) => panic!("expected a split"),
        }
    }

    #[test]
    fn remove_collapses_the_split_into_the_sibling() {
        let mut tree = WindowTree::leaf(WindowId(0));
        tree.split(WindowId(0), Axis::Vertical, WindowId(1), false, 0.5);
        assert!(tree.remove(WindowId(0)));
        assert_eq!(ids(&tree), vec![1]);
    }

    #[test]
    fn remove_of_the_only_window_is_a_no_op() {
        let mut tree = WindowTree::leaf(WindowId(0));
        assert!(!tree.remove(WindowId(0)));
        assert_eq!(ids(&tree), vec![0]);
    }

    #[test]
    fn equalize_resets_every_ratio_in_the_whole_tree() {
        let mut tree = WindowTree::leaf(WindowId(0));
        tree.split(WindowId(0), Axis::Horizontal, WindowId(1), false, 0.5);
        tree.split(WindowId(1), Axis::Vertical, WindowId(2), false, 0.5);
        tree.resize(WindowId(2), true);
        tree.resize(WindowId(2), true);
        tree.equalize();
        fn all_ratios_are_half(tree: &WindowTree) -> bool {
            match tree {
                WindowTree::Leaf(_) => true,
                WindowTree::Split {
                    ratio,
                    first,
                    second,
                    ..
                } => *ratio == 0.5 && all_ratios_are_half(first) && all_ratios_are_half(second),
            }
        }
        assert!(all_ratios_are_half(&tree));
    }

    #[test]
    fn resize_grows_the_target_regardless_of_which_side_it_is_on() {
        // window 1 is `second` of the split with window 0 — growing it
        // must still move the ratio in window 1's favor (ratio is
        // "share of `first`", so growing `second` *decreases* it).
        let mut tree = WindowTree::leaf(WindowId(0));
        tree.split(WindowId(0), Axis::Horizontal, WindowId(1), false, 0.5);
        tree.resize(WindowId(1), true);
        let WindowTree::Split { ratio, .. } = tree else {
            panic!("expected a split")
        };
        assert!(
            ratio < 0.5,
            "growing the second child should shrink ratio, got {ratio}"
        );

        let mut tree2 = WindowTree::leaf(WindowId(0));
        tree2.split(WindowId(0), Axis::Horizontal, WindowId(1), false, 0.5);
        tree2.resize(WindowId(0), true);
        let WindowTree::Split { ratio: ratio2, .. } = tree2 else {
            panic!("expected a split")
        };
        assert!(
            ratio2 > 0.5,
            "growing the first child should grow ratio, got {ratio2}"
        );
    }

    #[test]
    fn sibling_of_a_direct_leaf_child_is_the_other_side() {
        let mut tree = WindowTree::leaf(WindowId(0));
        tree.split(WindowId(0), Axis::Horizontal, WindowId(1), false, 0.5);
        assert_eq!(tree.sibling(WindowId(0)), Some(WindowId(1)));
        assert_eq!(tree.sibling(WindowId(1)), Some(WindowId(0)));
    }

    #[test]
    fn sibling_of_a_nested_window_is_the_nearest_enclosing_splits_other_side() {
        // 0 | (1 / 2): splitting 1 again gives 0 a sibling subtree
        // with two leaves (1 and 2) — 0's sibling should be a leaf
        // from that subtree (the first one), not an ambiguous "both".
        let mut tree = WindowTree::leaf(WindowId(0));
        tree.split(WindowId(0), Axis::Horizontal, WindowId(1), false, 0.5);
        tree.split(WindowId(1), Axis::Vertical, WindowId(2), false, 0.5);
        assert_eq!(tree.sibling(WindowId(0)), Some(WindowId(1)));
        // 1 and 2's nearest enclosing split is each other, not 0.
        assert_eq!(tree.sibling(WindowId(1)), Some(WindowId(2)));
        assert_eq!(tree.sibling(WindowId(2)), Some(WindowId(1)));
    }

    #[test]
    fn sibling_of_the_only_window_is_none() {
        let tree = WindowTree::leaf(WindowId(0));
        assert_eq!(tree.sibling(WindowId(0)), None);
    }

    #[test]
    fn resize_never_crosses_the_min_max_bounds() {
        let mut tree = WindowTree::leaf(WindowId(0));
        tree.split(WindowId(0), Axis::Horizontal, WindowId(1), false, 0.5);
        for _ in 0..100 {
            tree.resize(WindowId(1), true);
        }
        let WindowTree::Split { ratio, .. } = tree else {
            panic!("expected a split")
        };
        assert!((MIN_RATIO..=MAX_RATIO).contains(&ratio));
    }

    #[test]
    fn resize_on_axis_skips_a_nearer_split_of_the_other_axis() {
        // 0's immediate parent is a Vertical split (0 / 2) — the
        // wrong axis for a Horizontal resize. Its grandparent, the
        // outer Horizontal split (that Vertical split / 1), is the
        // one that should actually move.
        let mut tree = WindowTree::leaf(WindowId(0));
        tree.split(WindowId(0), Axis::Horizontal, WindowId(1), false, 0.5);
        tree.split(WindowId(0), Axis::Vertical, WindowId(2), false, 0.5);
        // tree is now: Horizontal { first: Vertical { first: 0, second: 2 }, second: 1 }
        assert!(tree.resize_on_axis(WindowId(0), Axis::Horizontal, true));
        let WindowTree::Split {
            axis, ratio, first, ..
        } = &tree
        else {
            panic!("expected a split")
        };
        assert_eq!(*axis, Axis::Horizontal);
        // 0 lives in `first` of the outer Horizontal split, so
        // growing it grows `ratio` (first's share) — same
        // convention as `resize`.
        assert!(*ratio > 0.5, "expected ratio to grow, got {ratio}");

        // The inner Vertical split — the one skipped — is untouched.
        let WindowTree::Split {
            axis: inner_axis,
            ratio: inner_ratio,
            ..
        } = first.as_ref()
        else {
            panic!("expected the inner split")
        };
        assert_eq!(*inner_axis, Axis::Vertical);
        assert_eq!(*inner_ratio, 0.5);
    }

    #[test]
    fn resize_on_axis_fails_when_no_split_of_that_axis_encloses_the_target() {
        let mut tree = WindowTree::leaf(WindowId(0));
        tree.split(WindowId(0), Axis::Horizontal, WindowId(1), false, 0.5);
        assert!(!tree.resize_on_axis(WindowId(0), Axis::Vertical, true));
    }

    #[test]
    fn toggle_split_axis_flips_only_the_nearest_enclosing_split() {
        let mut tree = WindowTree::leaf(WindowId(0));
        tree.split(WindowId(0), Axis::Horizontal, WindowId(1), false, 0.5);
        tree.split(WindowId(1), Axis::Vertical, WindowId(2), false, 0.5);

        assert!(tree.toggle_split_axis(WindowId(2)));
        let WindowTree::Split { axis, second, .. } = &tree else {
            panic!("expected a split")
        };
        // The outer split (0 | ...) is untouched.
        assert_eq!(*axis, Axis::Horizontal);
        let WindowTree::Split { axis: inner, .. } = second.as_ref() else {
            panic!("expected the inner split")
        };
        assert_eq!(*inner, Axis::Horizontal);

        assert!(tree.toggle_split_axis(WindowId(2)));
        let WindowTree::Split { second, .. } = &tree else {
            unreachable!()
        };
        let WindowTree::Split { axis: inner, .. } = second.as_ref() else {
            panic!("expected the inner split")
        };
        assert_eq!(*inner, Axis::Vertical);
    }

    #[test]
    fn toggle_split_axis_of_the_only_window_is_a_no_op() {
        let mut tree = WindowTree::leaf(WindowId(0));
        assert!(!tree.toggle_split_axis(WindowId(0)));
    }

    fn floating(window: u64, kind: FloatKind) -> Floating {
        Floating {
            window: WindowId(window),
            width: 60,
            height: 50,
            origin: WindowId(0),
            kind,
            over: None,
        }
    }

    #[test]
    fn a_floating_window_is_centred_over_a_layout_it_changes_nothing_in() {
        let area = Rect::new(0, 1, 100, 30);
        let mut arrangement = Arrangement::only(WindowId(0));
        let before = arrangement.tiled_rects(area);
        arrangement.floating.push(floating(5, FloatKind::Rule));
        let hidden = FloatKind::Scratchpad { shown: false };
        arrangement.floating.push(floating(6, hidden));

        assert_eq!(arrangement.tiled_rects(area), before);
        let boxed = (WindowId(5), Rect::new(20, 8, 60, 15));
        assert_eq!(arrangement.floating_rects(area, false), [boxed]);
        assert_eq!(
            arrangement.visible_rects(area, true),
            [(WindowId(0), area), (WindowId(5), area)],
            "a small screen gives it everything"
        );
        assert_eq!(arrangement.window_ids(), [WindowId(0), WindowId(5)]);

        assert!(!arrangement.remove(WindowId(0)), "still the last split");
        assert!(arrangement.remove(WindowId(5)));
        assert!(arrangement.remove(WindowId(6)), "hidden ones close too");
        assert_eq!(arrangement, Arrangement::only(WindowId(0)));
    }

    fn side(window: u64, columns: u16) -> Option<SideWindow> {
        Some(SideWindow {
            window: WindowId(window),
            columns,
        })
    }

    /// Each window's column and width in a `width` wide area.
    fn columns(arrangement: &Arrangement, width: u16) -> Vec<(u64, u16, u16)> {
        arrangement
            .tiled_rects(Rect::new(0, 0, width, 10))
            .into_iter()
            .map(|(id, rect)| (id.0, rect.x, rect.width))
            .collect()
    }

    #[test]
    fn a_side_column_has_its_own_width_whatever_the_splits_do() {
        let mut arrangement = Arrangement::only(WindowId(0));
        arrangement.left = side(8, 20);
        arrangement.right = side(9, 30);
        assert_eq!(
            columns(&arrangement, 120),
            [(8, 0, 20), (0, 21, 68), (9, 90, 30)]
        );
        arrangement
            .tree
            .split(WindowId(0), Axis::Horizontal, WindowId(1), false, 0.5);
        arrangement.tree.resize(WindowId(0), true);
        arrangement.tree.equalize();
        arrangement.tree.toggle_split_axis(WindowId(0));
        let got = columns(&arrangement, 120);
        assert_eq!((got[0], got[3]), ((8, 0, 20), (9, 90, 30)));
        assert_eq!(
            arrangement.separator_rects(Rect::new(0, 0, 120, 10)).len(),
            2
        );

        assert!(arrangement.remove(WindowId(8)));
        assert_eq!(columns(&arrangement, 120)[0], (0, 0, 89));
    }

    #[test]
    fn a_narrower_terminal_takes_from_the_sides_and_never_breaks() {
        let mut arrangement = Arrangement::only(WindowId(0));
        arrangement.left = side(8, 20);
        arrangement.right = side(9, 40);
        assert_eq!(
            columns(&arrangement, 72),
            [(8, 0, 10), (0, 11, 40), (9, 52, 20)]
        );
        for width in 0..72 {
            let got = columns(&arrangement, width);
            let total: u16 = got.iter().map(|(_, _, width)| width).sum();
            assert_eq!(total, width.saturating_sub(2), "{width}: {got:?}");
        }
    }

    #[test]
    fn a_side_fits_while_the_splits_keep_forty_columns() {
        let area = |width| Rect::new(0, 0, width, 10);
        let mut arrangement = Arrangement::only(WindowId(0));
        assert!(arrangement.side_fits(area(71), Edge::Left, 30));
        assert!(!arrangement.side_fits(area(70), Edge::Left, 30));
        arrangement.right = side(9, 20);
        assert!(arrangement.side_fits(area(92), Edge::Left, 30));
        assert!(!arrangement.side_fits(area(91), Edge::Left, 30));
        // The one on the same edge is the one it replaces.
        assert!(arrangement.side_fits(area(71), Edge::Right, 30));
    }

    #[test]
    fn focus_reaches_the_side_columns_from_the_splits() {
        let mut arrangement = Arrangement::only(WindowId(0));
        arrangement
            .tree
            .split(WindowId(0), Axis::Vertical, WindowId(1), false, 0.5);
        arrangement.right = side(9, 30);
        let area = Rect::new(0, 0, 100, 20);
        for from in [0, 1] {
            let to = arrangement.focus_in_direction(area, false, WindowId(from), Direction::Right);
            assert_eq!(to, Some(WindowId(9)));
        }
        let back = arrangement.focus_in_direction(area, false, WindowId(9), Direction::Left);
        assert!(back.is_some_and(|id| arrangement.in_tree(id)));
    }

    /// Where left, right, down and up lead from a box over `arrangement`,
    /// on a 100x30 area and on one odd both ways.
    fn ways_out(arrangement: &Arrangement) -> [Option<u64>; 4] {
        let mut arrangement = arrangement.clone();
        arrangement.floating.push(floating(50, FloatKind::Rule));
        let ways = |width, height, small| {
            let area = Rect::new(0, 0, width, height);
            [
                Direction::Left,
                Direction::Right,
                Direction::Down,
                Direction::Up,
            ]
            .map(|direction| {
                arrangement
                    .focus_in_direction(area, small, WindowId(50), direction)
                    .map(|id| id.0)
            })
        };
        let found = ways(100, 30, false);
        assert_eq!(ways(101, 31, false), found);
        assert_eq!(ways(59, 14, true), found);
        found
    }

    #[test]
    fn a_direction_from_a_floating_window_is_measured_from_its_centre() {
        // One window: it is under the box, not to any side of it.
        let mut arrangement = Arrangement::only(WindowId(0));
        assert_eq!(ways_out(&arrangement), [None; 4]);

        // Two, side by side: 0 | 1.
        let tree = &mut arrangement.tree;
        tree.split(WindowId(0), Axis::Horizontal, WindowId(1), false, 0.5);
        assert_eq!(ways_out(&arrangement), [Some(0), Some(1), None, None]);

        // The box's centre is inside the wide one, and it is still the
        // one on the left.
        for _ in 0..4 {
            arrangement.tree.resize(WindowId(0), true);
        }
        assert_eq!(ways_out(&arrangement), [Some(0), Some(1), None, None]);

        // An L: 0 | (1 / 2).
        arrangement.tree.equalize();
        let tree = &mut arrangement.tree;
        tree.split(WindowId(1), Axis::Vertical, WindowId(2), false, 0.5);
        let [left, right, down, up] = ways_out(&arrangement);
        assert_eq!([left, down, up], [Some(0), Some(2), Some(1)]);
        assert!(matches!(right, Some(1 | 2)));

        // Stacked, then a column on the edge.
        let mut arrangement = Arrangement::only(WindowId(0));
        let tree = &mut arrangement.tree;
        tree.split(WindowId(0), Axis::Vertical, WindowId(1), false, 0.5);
        assert_eq!(ways_out(&arrangement), [None, None, Some(1), Some(0)]);
        let mut arrangement = Arrangement::only(WindowId(0));
        arrangement.right = side(9, 20);
        assert_eq!(ways_out(&arrangement), [Some(0), Some(9), None, None]);
    }

    #[test]
    fn a_direction_never_leads_to_a_floating_window() {
        let mut arrangement = Arrangement::only(WindowId(0));
        arrangement.floating.push(floating(5, FloatKind::Rule));
        let area = Rect::new(0, 0, 100, 30);
        for direction in [
            Direction::Left,
            Direction::Right,
            Direction::Down,
            Direction::Up,
        ] {
            let to = arrangement.focus_in_direction(area, false, WindowId(0), direction);
            assert_eq!(to, None);
        }
    }

    #[test]
    fn two_floating_windows_never_only_lead_to_each_other() {
        let mut arrangement = Arrangement::only(WindowId(0));
        arrangement.floating.push(floating(5, FloatKind::Rule));
        arrangement.floating.push(floating(6, FloatKind::Rule));
        let origin =
            |arrangement: &Arrangement, id| arrangement.floating(WindowId(id)).map(|f| f.origin.0);
        arrangement.came_from(WindowId(6), WindowId(5));
        arrangement.came_from(WindowId(5), WindowId(6));
        assert_eq!(origin(&arrangement, 6), Some(5));
        assert_eq!(origin(&arrangement, 5), Some(0), "as before");
    }
}

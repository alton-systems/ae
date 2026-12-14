//! Several ranges in one window — multiple selections
//! (docs/decisions/0018-multiple-selections.md §1).
//!
//! [`Cursor`] stays one range; [`Cursors`] is the sorted, disjoint set
//! of them a window holds, with one marked primary. Plain data and
//! pure logic, no helix types: `document.rs` converts to a helix
//! `Selection` where a transaction or the undo history needs one.

use crate::document::{Cursor, TextChange};

/// The ranges of one window, sorted by start, never overlapping,
/// never empty, with one primary.
///
/// Invariants, restored by every method that changes the ranges:
///
/// - sorted by start; ranges that overlap are merged (see
///   [`Cursors::normalize`]); ranges that only touch stay separate;
/// - at least one range;
/// - either every range has an anchor or none has — kept by the
///   callers that create ranges (a new range copies the primary's
///   shape), not checked here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursors {
    ranges: Vec<Cursor>,
    primary: usize,
}

impl Default for Cursors {
    fn default() -> Self {
        Self::single(Cursor::at_start())
    }
}

impl From<Cursor> for Cursors {
    fn from(cursor: Cursor) -> Self {
        Self::single(cursor)
    }
}

impl Cursors {
    /// One range.
    pub fn single(cursor: Cursor) -> Self {
        Self {
            ranges: vec![cursor],
            primary: 0,
        }
    }

    /// The set made of `ranges`, with `ranges[primary]` as the primary,
    /// sorted and merged. An empty list gives one cursor at the start.
    pub fn from_ranges(ranges: Vec<Cursor>, primary: usize) -> Self {
        if ranges.is_empty() {
            return Self::default();
        }
        let primary = primary.min(ranges.len() - 1);
        let mut cursors = Self { ranges, primary };
        cursors.normalize();
        cursors
    }

    /// The primary range.
    pub fn primary(&self) -> Cursor {
        self.ranges[self.primary]
    }

    /// The primary range, borrowed.
    pub fn primary_ref(&self) -> &Cursor {
        &self.ranges[self.primary]
    }

    /// Where the primary sits in [`Cursors::ranges`].
    pub fn primary_index(&self) -> usize {
        self.primary
    }

    /// Every range, in document order.
    pub fn ranges(&self) -> &[Cursor] {
        &self.ranges
    }

    /// How many ranges there are — never zero.
    pub fn len(&self) -> usize {
        self.ranges.len()
    }

    /// Always `false` — there is at least one range. Here for
    /// `clippy::len_without_is_empty`.
    pub fn is_empty(&self) -> bool {
        false
    }

    /// More than one range.
    pub fn is_multi(&self) -> bool {
        self.ranges.len() > 1
    }

    /// Whether the ranges are selections (have an anchor). Uniform by
    /// invariant, so the primary answers for all of them.
    pub fn has_selection(&self) -> bool {
        self.primary().selection_anchor.is_some()
    }

    /// Keeps only the primary.
    pub fn collapse(&mut self) {
        let primary = self.primary();
        self.ranges = vec![primary];
        self.primary = 0;
    }

    /// Collapses to the primary and returns it to be changed in place —
    /// for anything that acts on one cursor (a jump, a prompt). With a
    /// single range there is no invariant a change could break.
    pub fn collapsed_mut(&mut self) -> &mut Cursor {
        self.collapse();
        &mut self.ranges[0]
    }

    /// Replaces everything with one range.
    pub fn set_single(&mut self, cursor: Cursor) {
        self.ranges = vec![cursor];
        self.primary = 0;
    }

    /// Changes every range with `f`, then sorts and merges.
    pub fn update(&mut self, mut f: impl FnMut(&mut Cursor)) {
        for range in &mut self.ranges {
            f(range);
        }
        self.normalize();
    }

    /// Adds `cursor` and makes it the primary. If it overlaps an
    /// existing range the two merge, and the merged range is primary.
    pub fn push_primary(&mut self, cursor: Cursor) {
        self.ranges.push(cursor);
        self.primary = self.ranges.len() - 1;
        self.normalize();
    }

    /// Makes the next range (`forward`) or the previous one primary,
    /// wrapping around.
    pub fn rotate_primary(&mut self, forward: bool) {
        let len = self.ranges.len();
        self.primary = if forward {
            (self.primary + 1) % len
        } else {
            (self.primary + len - 1) % len
        };
    }

    /// Removes the primary; the next range (or the previous one, if the
    /// primary was the last) becomes primary. Refuses, returning
    /// `false`, when the primary is the only range.
    pub fn remove_primary(&mut self) -> bool {
        if self.ranges.len() <= 1 {
            return false;
        }
        self.ranges.remove(self.primary);
        if self.primary >= self.ranges.len() {
            self.primary = self.ranges.len() - 1;
        }
        true
    }

    /// Drops every anchor: the ranges become plain cursors at their
    /// heads.
    pub fn clear_anchors(&mut self) {
        self.update(|range| range.selection_anchor = None);
    }

    /// Clamps every position to `len` (a document's new length), then
    /// merges — what a whole-buffer reload does to a window.
    pub fn clamp(&mut self, len: usize) {
        self.update(|range| {
            range.position = range.position.min(len);
            range.selection_anchor = range.selection_anchor.map(|anchor| anchor.min(len));
        });
    }

    /// Maps every range through `changes` — the changes of one edit
    /// made by *another* window, in the sequential coordinates of
    /// `describe_transaction` — with the rule of [`Cursor::after_change`],
    /// then merges. One pass over both sorted lists, not one per change
    /// (docs/decisions/0018-multiple-selections.md §1): the result is
    /// the same as applying `after_change` change by change.
    pub fn after_changes(&mut self, changes: &[TextChange]) {
        if changes.is_empty() {
            return;
        }
        // Every position (head, then anchor if any), with where it goes
        // back, sorted by value.
        let mut slots: Vec<(usize, usize, bool)> = Vec::with_capacity(self.ranges.len() * 2);
        for (index, range) in self.ranges.iter().enumerate() {
            slots.push((range.position, index, false));
            if let Some(anchor) = range.selection_anchor {
                slots.push((anchor, index, true));
            }
        }
        slots.sort_unstable_by_key(|&(value, ..)| value);

        let mut next_change = 0usize;
        let mut delta = 0isize;
        for (value, index, is_anchor) in slots {
            let mapped = loop {
                let current = value.checked_add_signed(delta).unwrap_or(0);
                let Some(change) = changes.get(next_change) else {
                    break current;
                };
                if current <= change.from {
                    break current;
                }
                if current >= change.to {
                    delta += change.inserted.chars().count() as isize
                        - change.removed.chars().count() as isize;
                    next_change += 1;
                    continue;
                }
                break change.from;
            };
            let range = &mut self.ranges[index];
            if is_anchor {
                range.selection_anchor = Some(mapped);
            } else {
                range.position = mapped;
            }
        }
        self.normalize();
    }

    /// Sorts the ranges by start and merges the ones that overlap,
    /// keeping track of the primary
    /// (docs/decisions/0018-multiple-selections.md §1):
    ///
    /// - two selections merge when they overlap; touching ones
    ///   (`[0,3)` and `[3,5)`) stay separate;
    /// - two cursors (or empty selections) merge when they are equal;
    /// - a cursor strictly inside a selection merges into it.
    ///
    /// A merged range is the union, with the direction of the primary
    /// when the primary is one of the two, else of the earlier one.
    fn normalize(&mut self) {
        if self.ranges.len() == 1 {
            return;
        }
        let mut indexed: Vec<(usize, Cursor)> = self.ranges.drain(..).enumerate().collect();
        indexed.sort_by_key(|(_, range)| bounds(range));

        let old_primary = self.primary;
        let mut merged: Vec<Cursor> = Vec::with_capacity(indexed.len());
        let mut merged_is_primary: Vec<bool> = Vec::with_capacity(indexed.len());
        for (index, range) in indexed {
            let is_primary = index == old_primary;
            if let Some(last) = merged.last_mut()
                && overlaps(last, &range)
            {
                let last_is_primary = merged_is_primary.last_mut().expect("same length");
                let keep_direction_of = if is_primary { range } else { *last };
                *last = union(last, &range, &keep_direction_of);
                *last_is_primary |= is_primary;
                continue;
            }
            merged.push(range);
            merged_is_primary.push(is_primary);
        }
        self.primary = merged_is_primary
            .iter()
            .position(|&is_primary| is_primary)
            .unwrap_or(0);
        self.ranges = merged;
    }
}

/// Start and end of a range, `start <= end` — a cursor without an
/// anchor is an empty range at its position.
fn bounds(range: &Cursor) -> (usize, usize) {
    match range.selection_anchor {
        Some(anchor) if anchor < range.position => (anchor, range.position),
        Some(anchor) => (range.position, anchor),
        None => (range.position, range.position),
    }
}

/// Whether `later` (which starts at or after `earlier`) must merge into
/// `earlier` — the rule of [`Cursors::normalize`].
fn overlaps(earlier: &Cursor, later: &Cursor) -> bool {
    let (a_start, a_end) = bounds(earlier);
    let (b_start, b_end) = bounds(later);
    match (a_start == a_end, b_start == b_end) {
        (true, true) => a_start == b_start,
        (false, true) => a_start < b_start && b_start < a_end,
        (true, false) => false,
        (false, false) => b_start < a_end,
    }
}

/// The union of two ranges, pointing the way `direction` points.
fn union(a: &Cursor, b: &Cursor, direction: &Cursor) -> Cursor {
    let (a_start, a_end) = bounds(a);
    let (b_start, b_end) = bounds(b);
    let (start, end) = (a_start.min(b_start), a_end.max(b_end));
    if a.selection_anchor.is_none() && b.selection_anchor.is_none() {
        return Cursor {
            position: start,
            selection_anchor: None,
        };
    }
    let backward = direction
        .selection_anchor
        .is_some_and(|anchor| anchor > direction.position);
    if backward {
        Cursor {
            position: start,
            selection_anchor: Some(end),
        }
    } else {
        Cursor {
            position: end,
            selection_anchor: Some(start),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(position: usize) -> Cursor {
        Cursor {
            position,
            selection_anchor: None,
        }
    }

    fn sel(anchor: usize, position: usize) -> Cursor {
        Cursor {
            position,
            selection_anchor: Some(anchor),
        }
    }

    #[test]
    fn ranges_are_sorted_and_the_primary_follows_its_range() {
        let cursors = Cursors::from_ranges(vec![point(9), point(2), point(5)], 0);
        assert_eq!(cursors.ranges(), &[point(2), point(5), point(9)]);
        assert_eq!(cursors.primary(), point(9));
        assert_eq!(cursors.primary_index(), 2);
    }

    #[test]
    fn equal_points_merge_and_keep_the_primary() {
        let cursors = Cursors::from_ranges(vec![point(3), point(7), point(3)], 2);
        assert_eq!(cursors.ranges(), &[point(3), point(7)]);
        assert_eq!(cursors.primary(), point(3));
    }

    #[test]
    fn overlapping_selections_merge_touching_ones_do_not() {
        let cursors = Cursors::from_ranges(vec![sel(0, 3), sel(3, 5), sel(4, 8)], 0);
        assert_eq!(cursors.ranges(), &[sel(0, 3), sel(3, 8)]);
    }

    #[test]
    fn a_point_strictly_inside_a_selection_merges_but_not_at_its_edges() {
        let inside = Cursors::from_ranges(vec![sel(2, 6), point(4)], 1);
        assert_eq!(inside.ranges(), &[sel(2, 6)]);
        assert_eq!(inside.primary(), sel(2, 6));
        let edge = Cursors::from_ranges(vec![sel(2, 6), point(6)], 0);
        assert_eq!(edge.len(), 2);
    }

    #[test]
    fn a_merged_range_points_the_way_the_primary_did() {
        let cursors = Cursors::from_ranges(vec![sel(0, 4), sel(6, 2)], 1);
        assert_eq!(cursors.ranges(), &[sel(6, 0)]);
        let cursors = Cursors::from_ranges(vec![sel(0, 4), sel(6, 2)], 0);
        assert_eq!(cursors.ranges(), &[sel(0, 6)]);
    }

    #[test]
    fn rotate_wraps_and_remove_primary_keeps_at_least_one() {
        let mut cursors = Cursors::from_ranges(vec![point(1), point(2), point(3)], 2);
        cursors.rotate_primary(true);
        assert_eq!(cursors.primary(), point(1));
        cursors.rotate_primary(false);
        assert_eq!(cursors.primary(), point(3));
        assert!(cursors.remove_primary());
        assert_eq!(cursors.primary(), point(2));
        assert!(cursors.remove_primary());
        assert!(!cursors.remove_primary());
        assert_eq!(cursors.ranges(), &[point(1)]);
    }

    #[test]
    fn collapse_keeps_the_primary_with_its_selection() {
        let mut cursors = Cursors::from_ranges(vec![sel(0, 2), sel(5, 7)], 1);
        cursors.collapse();
        assert_eq!(cursors.ranges(), &[sel(5, 7)]);
    }

    #[test]
    fn push_primary_that_lands_on_a_range_merges_into_it() {
        let mut cursors = Cursors::from_ranges(vec![point(1), point(4)], 0);
        cursors.push_primary(point(4));
        assert_eq!(cursors.len(), 2);
        assert_eq!(cursors.primary(), point(4));
    }

    /// The one-pass mapping gives what `after_change` gives change by
    /// change — over pseudo-random edits and ranges (fixed seed).
    #[test]
    fn after_changes_matches_mapping_one_change_at_a_time() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |bound: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % bound as u64) as usize
        };
        for _ in 0..500 {
            let mut len = 40 + next(40);
            // Changes in sequential coordinates: each starts at or after
            // where the previous one ended, in the text it produced.
            let mut changes = Vec::new();
            let mut at = 0usize;
            while changes.len() < 1 + next(5) {
                let from = at + next(6);
                if from > len {
                    break;
                }
                let to = (from + next(4)).min(len);
                let inserted = "x".repeat(next(3));
                let removed = "y".repeat(to - from);
                len = len - (to - from) + inserted.len();
                at = from + inserted.len();
                changes.push(TextChange {
                    from,
                    to,
                    removed,
                    inserted,
                });
            }
            let mut ranges = Vec::new();
            let mut pos = 0usize;
            while pos < 40 && ranges.len() < 8 {
                let head = pos + next(5);
                if next(2) == 0 {
                    ranges.push(point(head));
                    pos = head + 1;
                } else {
                    let end = head + 1 + next(4);
                    ranges.push(sel(head, end));
                    pos = end + 1;
                }
            }
            let mut one_pass = Cursors::from_ranges(ranges.clone(), 0);
            one_pass.after_changes(&changes);
            let mut naive_ranges = ranges;
            for change in &changes {
                naive_ranges = naive_ranges
                    .into_iter()
                    .map(|range| range.after_change(change))
                    .collect();
            }
            let naive = Cursors::from_ranges(naive_ranges, 0);
            assert_eq!(one_pass.ranges(), naive.ranges(), "changes: {changes:?}");
        }
    }
}

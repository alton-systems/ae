//! The lists ae opens over the windows (docs/keys.md §5.15).
//!
//! [`ListView`] is the one way a list is drawn: the palette, the file
//! selector, the review's checkpoints and the text to read (`* @`) keep
//! a state of their own and fill one in (`ui::draw_open_list`).
//! [`PickList`] is the state of the lists that are just names to choose
//! from: the buffers, the windows and the lists themselves. A new one
//! is a [`ListKind`] and its items.
//!
//! Fuzzy matching with `nucleo`, configured like the palette and the
//! file selector.

use nucleo::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo::{Config, Matcher, Utf32Str};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::BufferUid;
use crate::ui::{HINT_DESTRUCTIVE_COLOR, HINT_KEY_COLOR};
use crate::window::WindowId;

/// Between a list's title and its query. In Rust, not the catalog: a
/// trailing space inside a Fluent message is trimmed.
const PROMPT_MARK: &str = "  »  ";

/// What a list shows, over the whole of the area it is given.
pub(crate) struct ListView<'a> {
    pub title: String,
    /// What was typed, after the title, with the terminal's cursor at
    /// its end. `None`: nothing to type.
    pub query: Option<&'a str>,
    pub len: usize,
    /// Row `n` of `len`. Asked only for the rows that fit.
    pub row: &'a dyn Fn(usize) -> ListRow,
    pub place: Place,
    /// In place of the rows when there are none.
    pub empty: Option<String>,
    /// Right below the rows, always in view: a question or an error
    /// about them.
    pub message: Option<&'a str>,
}

/// Which rows are in view.
pub(crate) enum Place {
    /// As little scrolled as keeps this row, the highlighted one, in
    /// view.
    Selected(usize),
    /// Text to read, scrolled by this many rows.
    Scrolled(usize),
}

pub(crate) struct ListRow {
    /// The keys' column. `None` in a list without one.
    pub key: Option<String>,
    pub text: String,
    pub tone: Tone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Plain,
    Dim,
    /// The which-key's alarm colour, over the whole row.
    Alarm,
}

impl ListRow {
    pub fn plain(text: String) -> Self {
        ListRow {
            key: None,
            text,
            tone: Tone::Plain,
        }
    }
}

pub(crate) fn draw(frame: &mut Frame, area: Rect, view: &ListView) {
    let dim = Style::default().add_modifier(Modifier::DIM);
    let mut title = view.title.clone();
    if let Some(query) = view.query {
        title.push_str(PROMPT_MARK);
        title.push_str(query);
    }
    let cursor = area.x + title.chars().count() as u16;
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let mut lines = vec![Line::from(Span::styled(title, bold))];

    let reserved = 1 + usize::from(view.message.is_some());
    let room = (area.height as usize).saturating_sub(reserved).max(1);
    let start = match view.place {
        Place::Selected(row) => row.saturating_sub(room - 1),
        Place::Scrolled(rows) => rows.min(view.len.saturating_sub(1)),
    };
    let rows: Vec<(bool, ListRow)> = (start..view.len.min(start + room))
        .map(|n| {
            (
                matches!(view.place, Place::Selected(s) if s == n),
                (view.row)(n),
            )
        })
        .collect();
    let key_width = rows
        .iter()
        .filter_map(|(_, row)| row.key.as_ref())
        .map(|key| key.chars().count())
        .max();
    for (selected, row) in rows {
        let mut base = Style::default();
        if selected {
            base = base.add_modifier(Modifier::REVERSED);
        }
        let style = match row.tone {
            Tone::Plain => base,
            Tone::Dim => base.add_modifier(Modifier::DIM),
            Tone::Alarm => base.fg(HINT_DESTRUCTIVE_COLOR),
        };
        let mut spans = Vec::new();
        if let (Some(width), Some(key)) = (key_width, row.key) {
            let pad = width.saturating_sub(key.chars().count()) + 2;
            let key_style = match row.tone {
                Tone::Alarm => style,
                _ => base.fg(HINT_KEY_COLOR),
            };
            spans.push(Span::styled(key, key_style));
            spans.push(Span::styled(" ".repeat(pad), base));
        }
        spans.push(Span::styled(row.text, style));
        lines.push(Line::from(spans));
    }
    if view.len == 0
        && let Some(empty) = &view.empty
    {
        lines.push(Line::from(Span::styled(empty.clone(), dim)));
    }
    if let Some(message) = view.message {
        let alarm = Style::default().fg(HINT_DESTRUCTIVE_COLOR);
        lines.push(Line::from(Span::styled(message.to_string(), alarm)));
    }
    frame.render_widget(Paragraph::new(lines), area);
    if view.query.is_some() {
        let last = area.x + area.width.saturating_sub(1);
        frame.set_cursor_position((cursor.min(last), area.y));
    }
}

/// Which list a [`PickList`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    /// `* b` (§5.8).
    Buffers,
    /// `* #`.
    Windows,
    /// `* *`.
    Lists,
}

/// What `Enter` goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListTarget {
    Buffer(BufferUid),
    Window(WindowId),
    /// A command, by name.
    Command(String),
}

/// One thing to choose.
#[derive(Debug, Clone)]
pub struct ListItem {
    pub target: ListTarget,
    /// What reaches it without the list, in the keys' column.
    pub key: Option<String>,
    /// What is shown, and what the query is matched against.
    pub name: String,
    /// Unsaved changes — shown as "[+]".
    pub modified: bool,
    /// Generated by ae, not a file (`*intro*`, `*review*`, ...): dim.
    pub special: bool,
}

pub struct PickList {
    pub kind: ListKind,
    pub query: String,
    pub selected: usize,
    items: Vec<ListItem>,
    /// Indices into `items`, in display order.
    visible: Vec<usize>,
    matcher: Matcher,
}

impl PickList {
    /// With nothing typed the items stay in this order, and the
    /// selection starts on item `selected`; typing moves it to the best
    /// match.
    pub fn new(kind: ListKind, items: Vec<ListItem>, selected: usize) -> Self {
        PickList {
            kind,
            query: String::new(),
            selected,
            visible: (0..items.len()).collect(),
            items,
            matcher: Matcher::new(Config::DEFAULT),
        }
    }

    /// Takes a new set of items, keeping the query and the selection's
    /// place.
    pub fn refresh(&mut self, items: Vec<ListItem>) {
        let selected = self.selected;
        self.items = items;
        self.rerank();
        self.selected = selected.min(self.visible.len().saturating_sub(1));
    }

    pub fn len(&self) -> usize {
        self.visible.len()
    }

    /// The item shown at `position`.
    pub fn item(&self, position: usize) -> Option<&ListItem> {
        self.visible.get(position).map(|&index| &self.items[index])
    }

    pub fn push_char(&mut self, c: char) {
        self.query.push(c);
        self.rerank();
    }

    pub fn push_str(&mut self, text: &str) {
        self.query.push_str(text);
        self.rerank();
    }

    pub fn backspace(&mut self) {
        self.query.pop();
        self.rerank();
    }

    /// `Tab`: the query becomes the selected item's name.
    pub fn complete(&mut self) {
        if let Some(item) = self.selected_item() {
            self.query = item.name.clone();
            self.rerank();
        }
    }

    /// Moves the selection by `delta`, wrapping at both ends — same
    /// rule as the palette and the file selector.
    pub fn move_selection(&mut self, delta: isize) {
        let len = self.visible.len() as isize;
        if len == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).rem_euclid(len) as usize;
    }

    #[cfg(test)]
    pub fn visible_items(&self) -> impl Iterator<Item = &ListItem> {
        self.visible.iter().map(|&index| &self.items[index])
    }

    pub fn selected_item(&self) -> Option<&ListItem> {
        self.item(self.selected)
    }

    /// Empty query: the items' own order. Otherwise only the matches,
    /// best first; ties keep that order.
    fn rerank(&mut self) {
        self.selected = 0;
        if self.query.is_empty() {
            self.visible = (0..self.items.len()).collect();
            return;
        }
        let pattern = Pattern::new(
            &self.query,
            CaseMatching::Ignore,
            Normalization::Smart,
            AtomKind::Fuzzy,
        );
        // Like the file selector: the file name weighs double, so a
        // buffer whose name matches stays above one that matches only
        // through its directory.
        let mut name_buf = Vec::new();
        let mut path_buf = Vec::new();
        let mut scored: Vec<(usize, u32)> = Vec::new();
        for (index, item) in self.items.iter().enumerate() {
            let file_name = std::path::Path::new(&item.name)
                .file_name()
                .map_or(item.name.as_str(), |name| {
                    name.to_str().unwrap_or(&item.name)
                });
            let name_score =
                pattern.score(Utf32Str::new(file_name, &mut name_buf), &mut self.matcher);
            let path_score =
                pattern.score(Utf32Str::new(&item.name, &mut path_buf), &mut self.matcher);
            let combined = match (name_score, path_score) {
                (Some(name), Some(path)) => Some(name.saturating_mul(2).saturating_add(path)),
                (Some(name), None) => Some(name.saturating_mul(2)),
                (None, Some(path)) => Some(path),
                (None, None) => None,
            };
            if let Some(score) = combined {
                scored.push((index, score));
            }
        }
        scored.sort_by(|&(a, score_a), &(b, score_b)| score_b.cmp(&score_a).then(a.cmp(&b)));
        self.visible = scored.into_iter().map(|(index, _)| index).collect();
    }
}

//! The lists ae opens over the windows (crates/zigen/SPEC.md §5.15).
//!
//! [`ListView`] is the one way a list is drawn: the palette, the file
//! selector, the checkpoints (`* @`, `* h`) and the texts to read keep
//! a state of their own and fill one in (`ui::draw_open_list`).
//! [`PickList`] is the state of the lists that are just names to choose
//! from: the buffers, the windows and the lists themselves. A new one
//! is a [`ListKind`] and its items. [`CheckpointPicker`] is the
//! checkpoints' (`* @`, `* h`), which have a preview.
//!
//! [`draw`] puts the list in a box floating over the text, which stays
//! behind it in the `ui.backdrop` colour. Every colour is a `ui.*` scope
//! of the theme (docs/fossa.md, "The lists"). A terminal smaller than
//! [`MIN_WIDTH`] × [`MIN_HEIGHT`] gets the same parts over the whole
//! screen instead.
//!
//! Fuzzy matching with `nucleo`, configured like the palette and the
//! file selector.

use std::cell::RefCell;

use ae_config::Theme;
use nucleo::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo::{Config, Matcher, Utf32Str};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::Clear;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::{BufferUid, CheckpointPreview};
use crate::margin::{Shapes, Who};
use crate::review_view::DIFF_TINT;
use crate::ui::{faint_background, truncate_left, ui_scope_style};
use crate::window::WindowId;

/// Below this many columns, or [`MIN_HEIGHT`] rows, a list takes the
/// whole screen: a box would leave too little of it.
pub(crate) const MIN_WIDTH: u16 = 60;
pub(crate) const MIN_HEIGHT: u16 = 15;
/// The box's width: this share of the screen, between [`MIN_WIDTH`]
/// and [`MAX_BOX_WIDTH`] columns.
const BOX_SHARE: u32 = 60;
const MAX_BOX_WIDTH: u16 = 100;
/// The box's height: up to this share of the screen.
const BOX_HEIGHT_SHARE: u32 = 60;
/// Narrower than this, a row's text goes on without the area column.
const MIN_TEXT_WIDTH: usize = 16;
/// Narrower than this, without the keys' column either.
const LEAST_TEXT_WIDTH: usize = 8;
/// With fewer rows than this in view, what is around them goes first.
const MIN_ROWS: usize = 3;
/// The most lines a message about the list takes, in place of the keys.
const MAX_MESSAGE_LINES: usize = 3;

/// Between the list's keys, and a name and its count.
const SEPARATOR: &str = " · ";

/// What a list shows.
pub(crate) struct ListView<'a> {
    pub title: String,
    /// What was typed, after the ›, with the terminal's cursor at its
    /// end. `None`: nothing to type, and no prompt line.
    pub query: Option<&'a str>,
    /// Shown dim where the query goes while it is empty.
    pub placeholder: Option<String>,
    pub len: usize,
    /// Row `n` of `len`. Asked only for the rows that fit.
    pub row: &'a dyn Fn(usize) -> ListRow,
    pub place: Place,
    /// In place of the rows when there are none.
    pub empty: Option<String>,
    /// A question or an error about the list, in place of its keys.
    pub message: Option<&'a str>,
    /// How many there are, after the title.
    pub count: Option<String>,
    /// How many rows the list has with nothing filtered: what the box
    /// opens for ([`Room`]).
    pub full_len: usize,
    /// The list's own keys and what they do, for its last line. The last
    /// one, the way out, goes to the right.
    pub keys: Vec<(String, String)>,
    /// What choosing the selected item does, written out. `None` in a
    /// list whose items never have one, and no line.
    pub does: Option<Does>,
    /// What the selected item holds, beside the rows. `None` in a list
    /// whose items have nothing to show.
    pub preview: Option<Vec<PreviewLine>>,
}

/// How many rows the open list's box has room for. It opens with what the
/// list has then, and typing never changes it: the box stays where it is
/// while a filter narrows what is in it.
#[derive(Debug, Default)]
pub(crate) struct Room(RefCell<Option<Opened>>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Opened {
    title: String,
    query: Option<String>,
    selected: usize,
    full_len: usize,
    rows: usize,
    /// Where the box was drawn, and whether a message was in it.
    #[cfg(test)]
    drawn: Option<(Rect, Rect, bool)>,
}

#[cfg(test)]
impl Opened {
    /// The boxes of the two, when typing is all there was between them.
    pub fn after_typing(&self, now: &Opened) -> Option<(Rect, Rect)> {
        let (screen, before, message) = self.drawn?;
        let (screen_now, after, message_now) = now.drawn?;
        let only_typed = self.title == now.title
            && self.query != now.query
            && self.full_len == now.full_len
            && screen == screen_now
            && !message
            && !message_now;
        only_typed.then_some((before, after))
    }
}

impl Room {
    /// No list is open: the next one opens with its own.
    pub fn forget(&self) {
        self.0.take();
    }

    /// The rows for `view`, which would fill `wanted`. More than before
    /// only if there is more to list (the files are still being found), or
    /// if you moved to an item with a longer preview.
    fn rows(&self, view: &ListView, selected: usize, wanted: usize) -> usize {
        let mut opened = self.0.borrow_mut();
        let rows = match &*opened {
            Some(before) if before.title == view.title => {
                let typed = before.query.as_deref() != view.query;
                let moved = !typed && before.selected != selected;
                if moved {
                    before.rows.max(wanted)
                } else if view.full_len > before.full_len {
                    before.rows.max(view.full_len)
                } else {
                    before.rows
                }
            }
            _ => wanted,
        };
        *opened = Some(Opened {
            title: view.title.clone(),
            query: view.query.map(str::to_string),
            selected,
            full_len: view.full_len,
            rows,
            #[cfg(test)]
            drawn: None,
        });
        rows
    }

    #[cfg(test)]
    fn drawn(&self, screen: Rect, outer: Rect, message: bool) {
        if let Some(opened) = &mut *self.0.borrow_mut() {
            opened.drawn = Some((screen, outer, message));
        }
    }

    /// Loses the rows the box opened with.
    #[cfg(test)]
    pub fn squeeze(&self) {
        if let Some(opened) = &mut *self.0.borrow_mut() {
            opened.rows = 1;
        }
    }

    #[cfg(test)]
    pub fn opened(&self) -> Option<Opened> {
        self.0.borrow().clone()
    }
}

/// The line under a list's keys, after its `=`.
pub(crate) enum Does {
    /// The command line that does the same, without its `>`. Empty when
    /// this item has none, and then there is no line.
    Command(String),
    /// What it writes, and where.
    Writes(String, String),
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
    /// The keys' column, on the right. `None` in a list without one.
    pub key: Option<String>,
    /// Before the text, dim: a checkpoint's time.
    pub lead: Option<String>,
    /// Before the text, in a column of its own: who changed a file. Blank
    /// where that isn't known.
    pub bar: Option<(String, Tone)>,
    pub text: String,
    /// After the text, dim: a file's folder. The filter matches the two
    /// as one path.
    pub folder: Option<String>,
    /// A column before the keys, dim unless its tone says otherwise:
    /// a command's area, a checkpoint's author.
    pub area: Option<(String, Tone)>,
    pub tone: Tone,
    /// `text` in pieces, each in its colour: a line of a text to read
    /// that isn't broken in two.
    pub pieces: Option<Vec<(String, Tone)>>,
}

/// What a piece of a list means, and so which scope of the theme draws
/// it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Tone {
    #[default]
    Plain,
    Dim,
    /// Something that destroys or went wrong.
    Error,
    /// Who wrote it.
    You,
    Agent,
    Other,
    External,
    Added,
    AddedByAi,
    Removed,
}

impl Tone {
    /// The authorship colour (docs/fossa.md). A plugin isn't a person:
    /// its edits come from outside, like another program's.
    pub fn of(author: &ae_history::Author) -> Self {
        use ae_history::Author;
        match author {
            Author::User => Tone::You,
            Author::Ai { .. } => Tone::Agent,
            Author::Extension { .. } | Author::External => Tone::External,
        }
    }

    pub fn scope(self) -> &'static str {
        match self {
            Tone::Plain => "ui.list",
            Tone::Dim => "ui.list.dim",
            Tone::Error => "ui.state.error",
            Tone::You => "ui.author.you",
            Tone::Agent => "ui.author.agent",
            Tone::Other => "ui.author.other",
            Tone::External => "ui.author.external",
            Tone::Added => "ui.diff.added",
            Tone::AddedByAi => "ui.diff.ai",
            Tone::Removed => "ui.diff.removed",
        }
    }
}

impl From<Who> for Tone {
    fn from(who: Who) -> Self {
        match who {
            Who::You => Tone::You,
            Who::Agent => Tone::Agent,
            Who::Other => Tone::Other,
            Who::External => Tone::External,
        }
    }
}

impl ListRow {
    pub fn plain(text: String) -> Self {
        ListRow {
            key: None,
            lead: None,
            bar: None,
            text,
            folder: None,
            area: None,
            tone: Tone::Plain,
            pieces: None,
        }
    }

    /// One line of a text to read. Of a single piece, it is broken in as
    /// many as it takes.
    pub fn pieces(pieces: &[(String, Tone)]) -> Self {
        let text = pieces.iter().map(|(text, _)| text.as_str()).collect();
        ListRow {
            tone: pieces.first().map_or(Tone::Plain, |(_, tone)| *tone),
            pieces: (pieces.len() > 1).then(|| pieces.to_vec()),
            ..Self::plain(text)
        }
    }
}

/// A line of a preview.
#[derive(Debug, Clone, Default)]
pub(crate) struct PreviewLine {
    pub left: Vec<(String, Tone)>,
    /// Against the right edge.
    pub right: Option<(String, Tone)>,
    /// A faint background of this tone's colour across the whole line: a
    /// diff line.
    pub tint: Option<Tone>,
    /// A rule across the pane with `left` as its title.
    pub rule: bool,
}

impl PreviewLine {
    pub fn text(text: impl Into<String>, tone: Tone) -> Self {
        PreviewLine {
            left: vec![(text.into(), tone)],
            ..PreviewLine::default()
        }
    }
}

/// Draws the list; returns where the terminal's cursor goes, in a list
/// where you type.
pub(crate) fn draw(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    shapes: Shapes,
    room: &Room,
    view: &ListView,
) -> Option<Position> {
    if !is_small(area) {
        dim_backdrop(frame.buffer_mut(), area, theme);
    }
    draw_list(frame, area, theme, shapes, room, view)
}

/// Whether `screen` is too small for a box over the text.
pub(crate) fn is_small(screen: Rect) -> bool {
    screen.width < MIN_WIDTH || screen.height < MIN_HEIGHT
}

/// The text behind the box: every cell keeps its character and takes
/// the `ui.backdrop` style alone.
fn dim_backdrop(buffer: &mut Buffer, area: Rect, theme: &Theme) {
    let mut backdrop = ui_scope_style(theme, "ui.backdrop");
    if backdrop.fg.is_none() {
        backdrop = backdrop.add_modifier(Modifier::DIM);
    }
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            buffer[(x, y)].set_style(Style::reset()).set_style(backdrop);
        }
    }
}

/// The styles a box draws with, from the theme.
pub(crate) struct Palette {
    pub base: Style,
    pub border: Style,
    pub title: Style,
    pub dim: Style,
    pub key: Style,
    /// The lines around an open list, and its bar on top.
    frame: Style,
    bar: Style,
    /// The bar's two ends, half a cell each, to meet the lines at the
    /// sides. `None` where the bar has no background to draw them in: it
    /// then takes the whole cells.
    bar_ends: Option<Style>,
    /// What a key does.
    label: Style,
    pub selected: Style,
    /// The selected row is light with dark text, so everything on it is
    /// in that text's colour.
    inked: bool,
    pub accent: Style,
    theme_tones: Vec<(Tone, Style)>,
}

impl Palette {
    pub fn new(theme: &Theme) -> Self {
        let base = ui_scope_style(theme, "ui.list");
        let over = |scope: &str| base.patch(ui_scope_style(theme, scope));
        let tones = [
            Tone::Plain,
            Tone::Dim,
            Tone::Error,
            Tone::You,
            Tone::Agent,
            Tone::Other,
            Tone::External,
            Tone::Added,
            Tone::AddedByAi,
            Tone::Removed,
        ];
        let selected = theme.style("ui.list.selected");
        let inked = selected.fg.zip(selected.bg).is_some_and(|(ink, under)| {
            ae_config::fossa::luminance(under) > ae_config::fossa::luminance(ink)
        });
        let bar = over("ui.list.bar");
        let bar_ends = bar
            .bg
            .filter(|_| !bar.add_modifier.contains(Modifier::REVERSED))
            .map(|colour| base.fg(colour));
        Palette {
            base,
            inked,
            border: over("ui.list.border"),
            title: over("ui.list.title"),
            dim: over("ui.list.dim"),
            key: over("ui.list.key"),
            frame: over("ui.list.frame"),
            bar,
            bar_ends,
            label: over("ui.label"),
            selected: over("ui.list.selected"),
            accent: over("ui.cursor"),
            theme_tones: tones
                .into_iter()
                .map(|tone| (tone, over(tone.scope())))
                .collect(),
        }
    }

    /// [`Self::new`] for a list, which without colours has its bar and its
    /// selected row reversed.
    pub fn for_list(theme: &Theme, shapes: Shapes) -> Self {
        let colours = Self::new(theme);
        if shapes == Shapes::Coloured {
            return colours;
        }
        let reversed = Style {
            fg: Some(Color::Reset),
            bg: Some(Color::Reset),
            ..Style::default()
        }
        .add_modifier(Modifier::REVERSED);
        Palette {
            bar: reversed.add_modifier(Modifier::BOLD),
            bar_ends: None,
            selected: reversed,
            inked: true,
            ..colours
        }
    }

    pub fn tone(&self, tone: Tone) -> Style {
        self.theme_tones
            .iter()
            .find(|(t, _)| *t == tone)
            .map_or(self.base, |(_, style)| *style)
    }

    /// `tone` over a row's own style: only what the tone sets, so a
    /// selected row keeps its background.
    pub fn over(&self, row: Style, tone: Tone) -> Style {
        match tone {
            Tone::Plain => row,
            _ => self.on(row, self.tone(tone)),
        }
    }

    /// `piece` drawn on `row`: on the row's background, and in its text's
    /// colour where that is ink.
    pub fn on(&self, row: Style, piece: Style) -> Style {
        let fg = if self.inked && row == self.selected {
            row.fg
        } else {
            piece.fg
        };
        Style {
            fg,
            bg: row.bg,
            ..piece
        }
    }
}

/// Where the parts of the list are, from the top. What there is no room
/// for is `None`.
struct Parts {
    outer: Rect,
    /// The box has lines around it; over the whole screen it has none.
    framed: bool,
    bar: Option<u16>,
    prompt: Option<u16>,
    prompt_rule: Option<u16>,
    /// The rows of the list, and the preview's beside them.
    rows: Rect,
    /// The column of the line between the rows and the preview.
    split: Option<u16>,
    footer_rule: Option<u16>,
    footer: Option<Rect>,
    command: Option<u16>,
}

fn box_width(area: Rect) -> u16 {
    ((area.width as u32 * BOX_SHARE / 100) as u16)
        .clamp(MIN_WIDTH, MAX_BOX_WIDTH)
        .min(area.width)
}

impl Parts {
    /// `len` is how many rows the box has room for.
    fn of(area: Rect, view: &ListView, len: usize, message_lines: usize) -> Self {
        let framed = !is_small(area);
        let most = if framed {
            (area.height as u32 * BOX_HEIGHT_SHARE / 100) as usize
        } else {
            area.height.into()
        };
        let bottom = usize::from(framed);
        let has_prompt = view.query.is_some();
        let mut bar = true;
        let mut rules = true;
        let mut footer = message_lines.clamp(1, MAX_MESSAGE_LINES);
        let mut command = view.does.is_some();
        let around = |bar: bool, rules: bool, footer: usize, command: bool| {
            usize::from(bar)
                + usize::from(has_prompt)
                + usize::from(rules) * (1 + usize::from(has_prompt))
                + footer
                + usize::from(command)
                + bottom
        };
        // A box always has room for the rest of them.
        let least = len.clamp(1, MIN_ROWS);
        if around(bar, rules, footer, command) + least > most {
            command = false;
        }
        if !framed {
            if around(bar, rules, footer, command) + least > most {
                rules = false;
            }
            if around(bar, rules, footer, command) + 1 > most {
                footer = message_lines.min(1);
            }
            if around(bar, rules, footer, command) + 1 > most {
                bar = false;
            }
            if around(bar, rules, footer, command) + 1 > most {
                footer = 0;
            }
        }
        // With nothing after the `=` there is no line for it: the keys are
        // the last one, and the box as high.
        let shows_command =
            command && !matches!(&view.does, Some(Does::Command(command)) if command.is_empty());
        let without_command = around(bar, rules, footer, shows_command);
        let around = around(bar, rules, footer, command);

        let outer = if framed {
            let width = box_width(area);
            let height = (around + len).min(most) as u16;
            Rect {
                x: area.x + (area.width - width) / 2,
                y: area.y + (area.height - height) / 2,
                width,
                height,
            }
        } else {
            area
        };
        let inner = Rect {
            x: outer.x + bottom as u16,
            width: outer.width - 2 * bottom as u16,
            ..outer
        };

        let mut y = outer.y;
        let mut row = |has: bool| {
            let at = has.then_some(y);
            y += u16::from(has);
            at
        };
        let bar = row(bar);
        let prompt = row(has_prompt);
        let prompt_rule = row(has_prompt && rules);
        let rows = Rect {
            y,
            height: (usize::from(outer.height)).saturating_sub(without_command) as u16,
            ..inner
        };
        y += rows.height;
        let mut row = |height: usize| {
            let at = (height > 0).then_some(y);
            y += height as u16;
            at
        };
        let footer_rule = row(usize::from(rules));
        let footer = row(footer).map(|y| Rect {
            y,
            height: footer as u16,
            ..inner
        });
        let command = row(usize::from(shows_command));
        let has_preview = framed && view.preview.is_some();
        Parts {
            outer,
            framed,
            bar,
            prompt,
            prompt_rule,
            rows,
            split: has_preview.then(|| inner.x + inner.width * 2 / 5),
            footer_rule,
            footer,
            command,
        }
    }
}

fn draw_list(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    shapes: Shapes,
    room: &Room,
    view: &ListView,
) -> Option<Position> {
    let colours = Palette::for_list(theme, shapes);
    // A column free at each side, inside the box's own.
    let text_width = if is_small(area) {
        area.width.saturating_sub(2)
    } else {
        box_width(area) - 4
    };
    let text_width = usize::from(text_width);
    let wrapped: Vec<Vec<(String, Tone)>> = match view.place {
        Place::Scrolled(_) => (0..view.len)
            .flat_map(|n| {
                let row = (view.row)(n);
                match row.pieces {
                    Some(pieces) => vec![pieces],
                    None => wrap(&row.text, text_width)
                        .into_iter()
                        .map(|line| vec![(line, row.tone)])
                        .collect(),
                }
            })
            .collect(),
        Place::Selected(_) => Vec::new(),
    };
    let message = view
        .message
        .map(|message| wrap(message, text_width))
        .unwrap_or_default();
    let len = match view.place {
        Place::Selected(selected) => {
            let preview = view.preview.as_ref().map_or(0, Vec::len);
            let wanted = view.len.max(view.full_len).max(preview).max(1);
            room.rows(view, selected, wanted)
        }
        Place::Scrolled(_) => wrapped.len().max(1),
    };
    let parts = Parts::of(area, view, len, message.len());
    #[cfg(test)]
    room.drawn(area, parts.outer, view.message.is_some());
    frame.render_widget(Clear, parts.outer);
    let buffer = frame.buffer_mut();
    buffer.set_style(parts.outer, colours.base);

    draw_frame(buffer, &parts, view, &colours);
    let cursor = parts.prompt.zip(view.query).map(|(y, query)| {
        let x = draw_prompt(buffer, parts.rows, y, query, view, &colours);
        Position { x, y }
    });
    let rows = Rect {
        width: match parts.split {
            Some(split) => split - parts.rows.x,
            None => parts.rows.width,
        },
        ..parts.rows
    };
    match view.place {
        Place::Selected(selected) => draw_rows(buffer, rows, view, selected, &colours),
        Place::Scrolled(scroll) => {
            let start = scroll.min(wrapped.len().saturating_sub(1));
            let lines: Vec<PreviewLine> = wrapped
                .into_iter()
                .skip(start)
                .take(rows.height.into())
                .map(|left| PreviewLine {
                    left,
                    ..PreviewLine::default()
                })
                .collect();
            draw_preview(buffer, rows, &lines, theme, &colours);
        }
    }
    if let (Some(split), Some(preview)) = (parts.split, &view.preview) {
        let pane = Rect {
            x: split + 1,
            width: parts.rows.right() - split - 1,
            ..parts.rows
        };
        draw_preview(buffer, pane, preview, theme, &colours);
    }
    if let Some(footer) = parts.footer {
        draw_footer(buffer, footer, view, &message, &colours);
    }
    if let Some((y, does)) = parts.command.zip(view.does.as_ref()) {
        let x = parts.rows.x + 1;
        let room = parts.rows.width.saturating_sub(5);
        match does {
            Does::Command(command) => {
                put(buffer, x, y, "=", 1, colours.dim);
                put(buffer, x + 2, y, ">", 1, colours.accent);
                let command = clip(command, room.into());
                put(buffer, x + 3, y, &command, room, colours.label);
            }
            Does::Writes(what, place) => {
                put(buffer, x, y, "=", 1, colours.dim);
                let room = parts.rows.width.saturating_sub(4);
                let room = room.saturating_sub(place.width() as u16 + 1);
                let what = clip(what, room.into());
                put(buffer, x + 2, y, &what, room, colours.label);
                let at = x + 2 + what.width() as u16 + 1;
                put(buffer, at, y, place, place.width() as u16, colours.accent);
            }
        }
    }
    cursor
}

/// A box of `outer`'s size: rounded corners and its four lines.
pub(crate) fn draw_border(buffer: &mut Buffer, outer: Rect, style: Style) {
    let (left, right) = (outer.x, outer.right() - 1);
    let (top, bottom) = (outer.y, outer.bottom() - 1);
    for x in left + 1..right {
        buffer[(x, top)].set_symbol("─").set_style(style);
        buffer[(x, bottom)].set_symbol("─").set_style(style);
    }
    for y in top + 1..bottom {
        buffer[(left, y)].set_symbol("│").set_style(style);
        buffer[(right, y)].set_symbol("│").set_style(style);
    }
    let corners = [
        (left, top, "╭"),
        (right, top, "╮"),
        (left, bottom, "╰"),
        (right, bottom, "╯"),
    ];
    for (x, y, corner) in corners {
        buffer[(x, y)].set_symbol(corner).set_style(style);
    }
}

/// [`draw_border`] with square corners, as a list's or a notification's.
pub(crate) fn draw_square_border(buffer: &mut Buffer, outer: Rect, style: Style) {
    draw_border(buffer, outer, style);
    let (left, right) = (outer.x, outer.right() - 1);
    let (top, bottom) = (outer.y, outer.bottom() - 1);
    buffer[(left, top)].set_symbol("┌");
    buffer[(right, top)].set_symbol("┐");
    buffer[(left, bottom)].set_symbol("└");
    buffer[(right, bottom)].set_symbol("┘");
}

/// The bar on top, with the title and the count, the lines around and the
/// ones across. Everything in it is square, as the bar's ends are.
fn draw_frame(buffer: &mut Buffer, parts: &Parts, view: &ListView, colours: &Palette) {
    let outer = parts.outer;
    let rows = parts.rows;
    if parts.framed {
        draw_square_border(buffer, outer, colours.frame);
    }
    if let Some(y) = parts.bar {
        for x in outer.left()..outer.right() {
            buffer[(x, y)].set_symbol(" ").set_style(colours.bar);
        }
        if let Some(ends) = colours.bar_ends.filter(|_| parts.framed) {
            for (x, half) in [(outer.left(), "▐"), (outer.right() - 1, "▌")] {
                // A style only adds to what the cell has, and the bar's
                // bold is there.
                buffer[(x, y)].reset();
                buffer[(x, y)].set_symbol(half).set_style(ends);
            }
        }
        let room = usize::from(rows.width).saturating_sub(2);
        let count = view.count.as_ref();
        let count = count.map(|count| format!("{SEPARATOR}{count}"));
        let count = count.filter(|count| count.width() < room);
        let count = count.unwrap_or_default();
        let title = clip(&view.title, room - count.width());
        let bar = format!("{title}{count}");
        put(buffer, rows.x + 1, y, &bar, room as u16, colours.bar);
    }
    for (y, joint) in [(parts.prompt_rule, "┬"), (parts.footer_rule, "┴")] {
        let Some(y) = y else { continue };
        // A column short of the sides, where the text is too.
        for x in rows.left() + 1..rows.right().saturating_sub(1) {
            let symbol = if parts.split == Some(x) { joint } else { "─" };
            buffer[(x, y)].set_symbol(symbol).set_style(colours.border);
        }
    }
    if let Some(split) = parts.split {
        for y in rows.top()..rows.bottom() {
            buffer[(split, y)].set_symbol("│").set_style(colours.border);
        }
    }
}

/// The › and what was typed, over `rows`; returns the column of the
/// cursor.
fn draw_prompt(
    buffer: &mut Buffer,
    rows: Rect,
    y: u16,
    query: &str,
    view: &ListView,
    colours: &Palette,
) -> u16 {
    put(buffer, rows.x + 1, y, "›", 1, colours.accent);
    let start = rows.x + 3;
    let room = rows.right().saturating_sub(start + 2);
    // A query longer than the line shows its end, where the cursor is.
    let shown = tail(query, room.into());
    put(buffer, start, y, &shown, room, colours.base);
    let cursor = start + shown.width() as u16;
    if query.is_empty()
        && let Some(placeholder) = &view.placeholder
    {
        let at = cursor + 2;
        let room = rows.right().saturating_sub(at + 1);
        put(buffer, at, y, placeholder, room, colours.dim);
    }
    cursor.min(rows.right().saturating_sub(1))
}

fn draw_rows(buffer: &mut Buffer, area: Rect, view: &ListView, selected: usize, colours: &Palette) {
    let room = area.height as usize;
    if area.is_empty() {
        return;
    }
    if view.len == 0 {
        if let Some(empty) = &view.empty {
            let width = area.width.saturating_sub(2);
            put(buffer, area.x + 1, area.y, empty, width, colours.dim);
        }
        return;
    }
    let start = selected.saturating_sub(room - 1);
    let rows: Vec<(usize, ListRow)> = (start..view.len.min(start + room))
        .map(|n| (n, (view.row)(n)))
        .collect();
    let widest = |of: &dyn Fn(&ListRow) -> usize| rows.iter().map(|(_, row)| of(row)).max();
    let key_width = widest(&|row| row.key.as_ref().map_or(0, |key| key.width()));
    let area_width = widest(&|row| row.area.as_ref().map_or(0, |(text, _)| text.width()));
    let (mut key_width, mut area_width) = (key_width.unwrap_or(0), area_width.unwrap_or(0));
    // One column free at each side, and two before each column.
    let gap = |width: usize| if width > 0 { width + 2 } else { 0 };
    let total = usize::from(area.width).saturating_sub(2);
    // What stands before the text takes its room.
    let before = widest(&|row| {
        let bar = if row.bar.is_some() { 2 } else { 0 };
        bar + gap(row.lead.as_ref().map_or(0, |lead| lead.width()))
    });
    let least = before.unwrap_or(0) + MIN_TEXT_WIDTH;
    if total < gap(key_width) + gap(area_width) + least {
        area_width = 0;
    }
    if total < gap(key_width) + LEAST_TEXT_WIDTH {
        key_width = 0;
    }
    let text_room = total.saturating_sub(gap(key_width) + gap(area_width));
    let query = view.query.filter(|query| !query.trim().is_empty());
    let mut matcher = Matcher::new(Config::DEFAULT);

    for (i, (n, row)) in rows.into_iter().enumerate() {
        let y = area.y + i as u16;
        let row_style = if n == selected {
            colours.selected
        } else {
            colours.base
        };
        let line = Rect {
            y,
            height: 1,
            ..area
        };
        buffer.set_style(line, row_style);

        let mut x = area.x + 1;
        let mut left = text_room;
        let mut write = |buffer: &mut Buffer, text: &str, style: Style| -> u16 {
            let at = x;
            put(buffer, at, y, text, left as u16, style);
            x += text.width() as u16;
            left = left.saturating_sub(text.width());
            at
        };
        if let Some((bar, tone)) = &row.bar {
            write(buffer, bar, colours.over(row_style, *tone));
            write(buffer, &" ".repeat(2 - bar.width().min(2)), row_style);
        }
        if let Some(lead) = &row.lead {
            let dim = colours.over(row_style, Tone::Dim);
            write(buffer, &clip(&format!("{lead}  "), text_room), dim);
        }
        let used = usize::from(x - area.x - 1);
        let left = text_room.saturating_sub(used);

        let (marks, folder_marks) = match query {
            Some(query) => matched_in_row(&mut matcher, query, &row),
            None => Default::default(),
        };
        let accent = colours.on(row_style, colours.accent);
        let text_style = colours.over(row_style, row.tone);
        let text = clip(&row.text, left);
        put(buffer, x, y, &text, left as u16, text_style);
        // What was cut has no mark to show, nor has the … in its place.
        let cut = usize::from(text.len() != row.text.len());
        let kept = text.graphemes(true).count().saturating_sub(cut);
        let mut at = x;
        for (grapheme, marked) in text.graphemes(true).take(kept).zip(marks) {
            if marked {
                buffer[(at, y)].set_style(accent);
            }
            at += grapheme.width() as u16;
        }
        let folder_room = left.saturating_sub(text.width() + 2);
        if let Some(folder) = row.folder.as_ref().filter(|_| folder_room > 2) {
            // The end of a path says more than its start.
            let shown = truncate_left(folder, folder_room);
            let mut at = x + text.width() as u16 + 2;
            let dim = colours.over(row_style, Tone::Dim);
            put(buffer, at, y, &shown, folder_room as u16, dim);
            let count = shown.graphemes(true).count();
            let cut = usize::from(shown != *folder);
            let missing = (folder.graphemes(true).count() + cut).saturating_sub(count);
            let marks = folder_marks.into_iter().skip(missing);
            let marks = std::iter::repeat_n(false, cut).chain(marks);
            for (grapheme, marked) in shown.graphemes(true).zip(marks) {
                if marked && at < area.right() {
                    buffer[(at, y)].set_style(accent);
                }
                at += grapheme.width() as u16;
            }
        }

        let mut right = area.right().saturating_sub(1);
        if key_width > 0 {
            if let Some(key) = &row.key {
                let style = match row.tone {
                    Tone::Error => text_style,
                    _ => colours.on(row_style, colours.key),
                };
                let at = right - key.width() as u16;
                put(buffer, at, y, key, key_width as u16, style);
            }
            right -= gap(key_width) as u16;
        }
        if let Some((text, tone)) = row.area.as_ref().filter(|_| area_width > 0) {
            let tone = match tone {
                Tone::Plain => Tone::Dim,
                tone => *tone,
            };
            let width = area_width as u16;
            let style = colours.over(row_style, tone);
            put(buffer, right - width, y, text, width, style);
        }
    }
}

/// Which graphemes of a row's text, and of its folder, the query matches.
/// Where the text alone matches, only those: that is what puts the row
/// first.
fn matched_in_row(matcher: &mut Matcher, query: &str, row: &ListRow) -> (Vec<bool>, Vec<bool>) {
    let of_text = matched(matcher, query, &row.text);
    let Some(folder) = &row.folder else {
        return (of_text, Vec::new());
    };
    if of_text.contains(&true) {
        return (of_text, Vec::new());
    }
    let mut marks = matched(matcher, query, &format!("{folder}/{}", row.text));
    let text_at = (folder.graphemes(true).count() + 1).min(marks.len());
    let of_text = marks.split_off(text_at);
    marks.pop();
    (of_text, marks)
}

fn draw_preview(
    buffer: &mut Buffer,
    pane: Rect,
    lines: &[PreviewLine],
    theme: &Theme,
    colours: &Palette,
) {
    let inner = pane.width.saturating_sub(2) as usize;
    for (i, line) in lines.iter().take(pane.height as usize).enumerate() {
        let y = pane.y + i as u16;
        let mut base = colours.base;
        if let Some(tint) = line
            .tint
            .and_then(|tone| faint_background(theme, tone.scope(), base.bg, DIFF_TINT))
        {
            base = base.bg(tint);
            let row = Rect {
                y,
                height: 1,
                ..pane
            };
            buffer.set_style(row, base);
        }
        if line.rule {
            for x in pane.x + 1..pane.right().saturating_sub(1) {
                buffer[(x, y)].set_symbol("─").set_style(colours.border);
            }
        }
        let mut x = pane.x + 1 + u16::from(line.rule);
        let mut left = inner.saturating_sub(usize::from(line.rule));
        for (text, tone) in &line.left {
            let text = match line.rule {
                true => format!(" {} ", clip_file(text, left.saturating_sub(2))),
                false => text.clone(),
            };
            let shown = clip(&text, left);
            put(buffer, x, y, &shown, left as u16, colours.over(base, *tone));
            x += shown.width() as u16;
            left = left.saturating_sub(shown.width());
        }
        if let Some((text, tone)) = &line.right {
            // What doesn't fit goes from the end, a " · " part at a time.
            let mut text = text.as_str();
            while text.width() + 1 >= left {
                match text.rsplit_once(SEPARATOR) {
                    Some((rest, _)) => text = rest,
                    None => break,
                }
            }
            let width = text.width();
            if width + 1 < left {
                let at = pane.right() - 1 - width as u16;
                put(buffer, at, y, text, width as u16, colours.over(base, *tone));
            }
        }
    }
}

/// The list's keys, or a message in their place.
fn draw_footer(
    buffer: &mut Buffer,
    area: Rect,
    view: &ListView,
    message: &[String],
    colours: &Palette,
) {
    let room = usize::from(area.width).saturating_sub(2);
    if !message.is_empty() {
        let error = colours.tone(Tone::Error);
        for (y, line) in (area.top()..area.bottom()).zip(message) {
            put(buffer, area.x + 1, y, line, room as u16, error);
        }
        return;
    }
    let Some((last, keys)) = view.keys.split_last() else {
        return;
    };
    let pair_width = |(key, label): &(String, String)| key.width() + 1 + label.width();
    let write = |buffer: &mut Buffer, x: u16, pair: &(String, String)| {
        let (key, label) = pair;
        let width = key.width() as u16;
        put(buffer, x, area.y, key, width, colours.key);
        let x = x + width + 1;
        put(
            buffer,
            x,
            area.y,
            label,
            label.width() as u16,
            colours.label,
        );
    };
    let last_width = pair_width(last);
    let between = SEPARATOR.width();
    // The way out always stays, two columns away from the rest.
    let mut left = room.saturating_sub(last_width + 2);
    let mut x = area.x + 1;
    for (n, pair) in keys.iter().enumerate() {
        let gap = if n > 0 { between } else { 0 };
        let width = gap + pair_width(pair);
        if width > left {
            break;
        }
        put(buffer, x, area.y, SEPARATOR, gap as u16, colours.dim);
        write(buffer, x + gap as u16, pair);
        x += width as u16;
        left -= width;
    }
    if last_width <= room {
        write(buffer, area.right() - 1 - last_width as u16, last);
    }
}

/// Which graphemes of `text` the query matches, to light up.
fn matched(matcher: &mut Matcher, query: &str, text: &str) -> Vec<bool> {
    let pattern = Pattern::new(
        query,
        CaseMatching::Ignore,
        Normalization::Smart,
        AtomKind::Fuzzy,
    );
    let mut buf = Vec::new();
    let mut indices = Vec::new();
    let mut marks = vec![false; text.graphemes(true).count()];
    if pattern
        .indices(Utf32Str::new(text, &mut buf), matcher, &mut indices)
        .is_some()
    {
        for index in indices {
            if let Some(mark) = marks.get_mut(index as usize) {
                *mark = true;
            }
        }
    }
    marks
}

pub(crate) fn put(buffer: &mut Buffer, x: u16, y: u16, text: &str, width: u16, style: Style) {
    if width > 0 {
        buffer.set_stringn(x, y, text, width as usize, style);
    }
}

/// `text` cut to `width` columns, with an ellipsis where it was cut.
pub(crate) fn clip(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_string();
    }
    let mut clipped = String::new();
    let mut used = 0;
    for grapheme in text.graphemes(true) {
        let w = grapheme.width();
        if used + w + 1 > width {
            break;
        }
        clipped.push_str(grapheme);
        used += w;
    }
    if width > 0 {
        clipped.push('…');
    }
    clipped
}

/// `file · which hunk` in `width` columns: the file's name and which hunk
/// it is say more than the folder, which is cut first.
fn clip_file(text: &str, width: usize) -> String {
    match text.rsplit_once(SEPARATOR) {
        Some((file, hunk)) if text.width() > width => {
            let room = width.saturating_sub(hunk.width() + SEPARATOR.width());
            match room {
                0..=1 => clip(text, width),
                _ => format!("…{}{SEPARATOR}{hunk}", tail(file, room - 1)),
            }
        }
        _ => text.to_string(),
    }
}

/// The last `width` columns of `text`.
fn tail(text: &str, width: usize) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut used = 0;
    for grapheme in text.graphemes(true).rev() {
        used += grapheme.width();
        if used > width {
            break;
        }
        kept.push(grapheme);
    }
    kept.into_iter().rev().collect()
}

/// `text` in lines of at most `width` columns, broken between words
/// where it can be. An empty text is one empty line.
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let text = text.replace('\t', "    ");
    let mut lines = vec![String::new()];
    for word in text.split_inclusive(' ') {
        let line = lines.last_mut().expect("never empty");
        if line.width() + word.trim_end().width() <= width {
            line.push_str(word);
            continue;
        }
        if !line.is_empty() {
            let done = line.trim_end().to_string();
            *line = done;
            lines.push(String::new());
        }
        for grapheme in word.graphemes(true) {
            let line = lines.last_mut().expect("never empty");
            if line.width() + grapheme.width() > width {
                lines.push(String::new());
            }
            lines.last_mut().expect("never empty").push_str(grapheme);
        }
    }
    lines
        .into_iter()
        .map(|line| line.trim_end().to_string())
        .collect()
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
    /// The command that goes to it, when one does.
    pub command: Option<String>,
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

    /// Every item, matching or not.
    pub fn total(&self) -> usize {
        self.items.len()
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

/// What a list of checkpoints is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointPurpose {
    /// `* h`: `Enter` reviews from the checkpoint.
    Review,
    /// `* @`: `Enter` compares the checkpoint with now, `Alt+Enter`
    /// restores it.
    Browse,
}

/// A list of checkpoints, newest first, to filter and pick from, with a
/// preview of the selected one.
pub struct CheckpointPicker {
    pub purpose: CheckpointPurpose,
    checkpoints: Vec<ae_history::CheckpointManifest>,
    /// What the filter matches, one per checkpoint: its name and author.
    names: Vec<String>,
    pub query: String,
    /// Indices into `checkpoints`, in display order.
    visible: Vec<usize>,
    /// A position in `visible`.
    pub selected: usize,
    /// What has changed since the selected checkpoint, beside the list.
    /// Worked out when the selection moves.
    pub preview: Option<CheckpointPreview>,
    /// The checkpoint `review-open` reviews from, by its id.
    pub default: Option<String>,
}

impl CheckpointPicker {
    /// `names[n]` is what the filter matches for `checkpoints[n]`; the
    /// selection starts on checkpoint `selected`.
    pub fn new(
        purpose: CheckpointPurpose,
        checkpoints: Vec<ae_history::CheckpointManifest>,
        names: Vec<String>,
        selected: usize,
    ) -> Self {
        CheckpointPicker {
            purpose,
            visible: (0..checkpoints.len()).collect(),
            checkpoints,
            names,
            query: String::new(),
            selected,
            preview: None,
            default: None,
        }
    }

    /// Every checkpoint, newest first, matching or not.
    pub fn all(&self) -> &[ae_history::CheckpointManifest] {
        &self.checkpoints
    }

    pub fn len(&self) -> usize {
        self.visible.len()
    }

    /// The checkpoint shown at `position`.
    pub fn checkpoint(&self, position: usize) -> Option<&ae_history::CheckpointManifest> {
        self.visible.get(position).map(|&n| &self.checkpoints[n])
    }

    pub fn selected_checkpoint(&self) -> Option<&ae_history::CheckpointManifest> {
        self.checkpoint(self.selected)
    }

    pub fn push_char(&mut self, c: char) {
        self.query.push(c);
        self.rerank();
    }

    pub fn backspace(&mut self) {
        self.query.pop();
        self.rerank();
    }

    /// Moves the selection by `delta`, wrapping at both ends.
    pub fn move_selection(&mut self, delta: isize) {
        let len = self.visible.len() as isize;
        if len > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(len) as usize;
        }
    }

    /// Empty query: newest first. Otherwise only the matches, best
    /// first; ties stay newest first.
    fn rerank(&mut self) {
        self.selected = 0;
        if self.query.is_empty() {
            self.visible = (0..self.checkpoints.len()).collect();
            return;
        }
        let pattern = Pattern::new(
            &self.query,
            CaseMatching::Ignore,
            Normalization::Smart,
            AtomKind::Fuzzy,
        );
        let mut matcher = Matcher::new(Config::DEFAULT);
        let mut buf = Vec::new();
        let mut scored: Vec<(usize, u32)> = self
            .names
            .iter()
            .enumerate()
            .filter_map(|(n, name)| {
                let score = pattern.score(Utf32Str::new(name, &mut buf), &mut matcher)?;
                Some((n, score))
            })
            .collect();
        scored.sort_by(|&(a, score_a), &(b, score_b)| score_b.cmp(&score_a).then(a.cmp(&b)));
        self.visible = scored.into_iter().map(|(n, _)| n).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hunks_file_loses_its_folder_first() {
        let clipped = |width| clip_file("src/net/client.rs · hunk 1 of 2", width);
        assert_eq!(clipped(31), "src/net/client.rs · hunk 1 of 2");
        assert_eq!(clipped(28), "…net/client.rs · hunk 1 of 2");
        assert_eq!(clipped(10), "src/net/c…");
        for width in 0..40 {
            assert!(clipped(width).width() <= width, "{width}");
        }
    }
}

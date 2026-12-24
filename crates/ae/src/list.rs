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
//! of the theme. A terminal smaller than [`MIN_WIDTH`] × [`MIN_HEIGHT`]
//! gets the list over the whole screen instead.
//!
//! Fuzzy matching with `nucleo`, configured like the palette and the
//! file selector.

use ae_config::Theme;
use nucleo::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo::{Config, Matcher, Utf32Str};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::{BufferUid, CheckpointPreview};
use crate::ui::ui_scope_style;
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
/// The most lines a message about the list takes, in place of the keys.
const MAX_MESSAGE_LINES: usize = 3;

/// Between a list's title and its query, over the whole screen. In
/// Rust, not the catalog: a trailing space inside a Fluent message is
/// trimmed.
const PROMPT_MARK: &str = "  »  ";

/// What a list shows.
pub(crate) struct ListView<'a> {
    pub title: String,
    /// What was typed, after the », with the terminal's cursor at its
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
    /// Shown as "shown/total" in the top border.
    pub count: Option<(usize, usize)>,
    /// How many rows the list has with nothing filtered: the box keeps
    /// the height that takes while a filter narrows it.
    pub full_len: usize,
    /// The list's own keys and what they do, for its last line. The last
    /// one, the way out, goes to the right.
    pub keys: Vec<(String, String)>,
    /// What the selected item holds, beside the rows. `None` in a list
    /// whose items have nothing to show.
    pub preview: Option<Vec<PreviewLine>>,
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
    pub text: String,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Plain,
    Dim,
    /// The border's colour: what frames, not what is read.
    Faint,
    /// Something that destroys or went wrong.
    Error,
    /// Who wrote it.
    You,
    Agent,
    External,
    Added,
    AddedByAi,
    Removed,
}

impl Tone {
    /// The authorship colour (docs/ponto.md). A plugin isn't a person:
    /// its edits come from outside, like another program's.
    pub fn of(author: &ae_history::Author) -> Self {
        use ae_history::Author;
        match author {
            Author::User => Tone::You,
            Author::Ai { .. } => Tone::Agent,
            Author::Extension { .. } | Author::External => Tone::External,
        }
    }

    fn scope(self) -> &'static str {
        match self {
            Tone::Plain => "ui.list",
            Tone::Dim => "ui.list.dim",
            Tone::Faint => "ui.list.border",
            Tone::Error => "ui.state.error",
            Tone::You => "ui.author.you",
            Tone::Agent => "ui.author.agent",
            Tone::External => "ui.author.external",
            Tone::Added => "ui.diff.added",
            Tone::AddedByAi => "ui.diff.ai",
            Tone::Removed => "ui.diff.removed",
        }
    }
}

impl ListRow {
    pub fn plain(text: String) -> Self {
        ListRow {
            key: None,
            lead: None,
            text,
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
    /// Fills the whole line with this tone's background: a diff line.
    pub fill: Option<Tone>,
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
    view: &ListView,
) -> Option<Position> {
    if is_small(area) {
        frame.render_widget(Clear, area);
        return draw_full_screen(frame, area, theme, view);
    }
    dim_backdrop(frame.buffer_mut(), area, theme);
    draw_box(frame, area, theme, view)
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
            Tone::Faint,
            Tone::Error,
            Tone::You,
            Tone::Agent,
            Tone::External,
            Tone::Added,
            Tone::AddedByAi,
            Tone::Removed,
        ];
        let selected = theme.style("ui.list.selected");
        let inked = selected.fg.zip(selected.bg).is_some_and(|(ink, under)| {
            ae_config::ponto::luminance(under) > ae_config::ponto::luminance(ink)
        });
        Palette {
            base,
            inked,
            border: over("ui.list.border"),
            title: over("ui.list.title"),
            dim: over("ui.list.dim"),
            key: over("ui.list.key"),
            selected: over("ui.list.selected"),
            accent: over("ui.cursor"),
            theme_tones: tones
                .into_iter()
                .map(|tone| (tone, over(tone.scope())))
                .collect(),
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

/// Where the parts of the box are, from the top.
struct Frame2 {
    outer: Rect,
    /// The prompt's row, when there is one.
    prompt: Option<u16>,
    /// The rows of the list, and the preview's beside them.
    rows: Rect,
    /// The column of the line between the rows and the preview.
    split: Option<u16>,
    /// The separator above the footer.
    footer_rule: u16,
    footer: Rect,
}

fn layout(area: Rect, view: &ListView, wrapped_len: usize, message_lines: usize) -> Frame2 {
    let width = ((area.width as u32 * BOX_SHARE / 100) as u16)
        .clamp(MIN_WIDTH, MAX_BOX_WIDTH)
        .min(area.width);
    let max_height = (area.height as u32 * BOX_HEIGHT_SHARE / 100) as u16;
    let footer_height = message_lines.clamp(1, MAX_MESSAGE_LINES) as u16;
    let prompt_height = if view.query.is_some() { 2 } else { 0 };
    let chrome = 2 + prompt_height + 1 + footer_height;
    let wanted = if view.preview.is_some() {
        usize::from(u16::MAX)
    } else {
        match view.place {
            Place::Selected(_) => view.len.max(view.full_len).max(1),
            Place::Scrolled(_) => wrapped_len.max(1),
        }
    };
    let height = (chrome as usize + wanted).min(max_height as usize) as u16;
    let outer = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    let inner_x = outer.x + 1;
    let inner_width = width - 2;
    let rows_top = outer.y + 1 + prompt_height;
    let footer_rule = outer.bottom() - 2 - footer_height;
    let rows = Rect {
        x: inner_x,
        y: rows_top,
        width: inner_width,
        height: footer_rule - rows_top,
    };
    let split = view
        .preview
        .is_some()
        .then(|| inner_x + inner_width * 2 / 5);
    Frame2 {
        outer,
        prompt: view.query.is_some().then_some(outer.y + 1),
        rows,
        split,
        footer_rule,
        footer: Rect {
            x: inner_x,
            y: footer_rule + 1,
            width: inner_width,
            height: footer_height,
        },
    }
}

fn draw_box(frame: &mut Frame, area: Rect, theme: &Theme, view: &ListView) -> Option<Position> {
    let colours = Palette::new(theme);
    let text_width = (area.width as u32 * BOX_SHARE / 100)
        .clamp(MIN_WIDTH as u32, MAX_BOX_WIDTH as u32)
        .min(area.width as u32) as usize
        - 2;
    let wrapped: Vec<Vec<(String, Tone)>> = match view.place {
        Place::Scrolled(_) => (0..view.len)
            .flat_map(|n| {
                let row = (view.row)(n);
                match row.pieces {
                    Some(pieces) => vec![pieces],
                    None => wrap(&row.text, text_width - 3)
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
        .map(|message| wrap(message, text_width - 2))
        .unwrap_or_default();
    let parts = layout(area, view, wrapped.len(), message.len());
    let outer = parts.outer;
    frame.render_widget(Clear, outer);
    let buffer = frame.buffer_mut();
    buffer.set_style(outer, colours.base);

    draw_frame(buffer, &parts, view, &colours);
    let cursor = parts.prompt.zip(view.query).map(|(y, query)| {
        let x = draw_prompt(buffer, &parts, y, query, view, &colours);
        Position { x, y }
    });
    let list_width = match parts.split {
        Some(split) => split - parts.rows.x,
        None => parts.rows.width,
    };
    let rows = Rect {
        width: list_width,
        ..parts.rows
    };
    match view.place {
        Place::Selected(selected) => draw_rows(buffer, rows, view, selected, &colours),
        Place::Scrolled(scroll) => {
            let start = scroll.min(wrapped.len().saturating_sub(1));
            for (i, line) in wrapped
                .iter()
                .skip(start)
                .take(rows.height as usize)
                .enumerate()
            {
                let line = PreviewLine {
                    left: line.clone(),
                    ..PreviewLine::default()
                };
                let row = Rect {
                    x: rows.x + 1,
                    y: rows.y + i as u16,
                    width: rows.width - 1,
                    height: 1,
                };
                draw_preview(buffer, row, &[line], &colours);
            }
        }
    }
    if let (Some(split), Some(preview)) = (parts.split, &view.preview) {
        let pane = Rect {
            x: split + 1,
            width: parts.rows.right() - split - 1,
            ..parts.rows
        };
        draw_preview(buffer, pane, preview, &colours);
    }
    draw_footer(buffer, parts.footer, view, &message, &colours);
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

/// The border, with the title and the count in its top, and the lines
/// across.
fn draw_frame(buffer: &mut Buffer, parts: &Frame2, view: &ListView, colours: &Palette) {
    let outer = parts.outer;
    let (left, right) = (outer.x, outer.right() - 1);
    draw_border(buffer, outer, colours.border);
    let across = |buffer: &mut Buffer, y: u16, joint: &str| {
        for x in left + 1..right {
            buffer[(x, y)].set_symbol("─").set_style(colours.border);
        }
        buffer[(left, y)].set_symbol("├").set_style(colours.border);
        buffer[(right, y)].set_symbol("┤").set_style(colours.border);
        if let Some(split) = parts.split {
            buffer[(split, y)]
                .set_symbol(joint)
                .set_style(colours.border);
        }
    };
    if let Some(y) = parts.prompt {
        across(buffer, y + 1, "┬");
    }
    across(buffer, parts.footer_rule, "┴");
    if let Some(split) = parts.split {
        for y in parts.rows.y..parts.rows.bottom() {
            buffer[(split, y)].set_symbol("│").set_style(colours.border);
        }
    }
    let count = view
        .count
        .map(|(shown, total)| format!(" {shown}/{total} "))
        .unwrap_or_default();
    let count_width = count.width() as u16;
    if !count.is_empty() && count_width + 6 < outer.width {
        let x = right - 1 - count_width;
        put(buffer, x, outer.y, &count, count_width, colours.dim);
    }
    let room = outer.width.saturating_sub(count_width + 6);
    let title = format!(" {} ", view.title);
    put(buffer, left + 2, outer.y, &title, room, colours.title);
    // Without a prompt the preview's line starts at the top border,
    // unless the title is in the way.
    if let Some(split) = parts.split
        && parts.prompt.is_none()
        && buffer[(split, outer.y)].symbol() == "─"
    {
        buffer[(split, outer.y)].set_symbol("┬");
    }
}

/// The » and what was typed; returns the column of the cursor.
fn draw_prompt(
    buffer: &mut Buffer,
    parts: &Frame2,
    y: u16,
    query: &str,
    view: &ListView,
    colours: &Palette,
) -> u16 {
    let x = parts.rows.x + 1;
    buffer[(x, y)].set_symbol("»").set_style(colours.accent);
    let start = x + 2;
    let room = (parts.rows.right() - start).saturating_sub(2) as usize;
    // A query longer than the line shows its end, where the cursor is.
    let shown = tail(query, room);
    put(buffer, start, y, &shown, room as u16, colours.base);
    let cursor = start + shown.width() as u16;
    if query.is_empty()
        && let Some(placeholder) = &view.placeholder
    {
        let at = cursor + 2;
        put(
            buffer,
            at,
            y,
            placeholder,
            parts.rows.right().saturating_sub(at + 1),
            colours.tone(Tone::Faint),
        );
    }
    cursor
}

fn draw_rows(buffer: &mut Buffer, area: Rect, view: &ListView, selected: usize, colours: &Palette) {
    let room = area.height as usize;
    if view.len == 0 {
        if let Some(empty) = &view.empty {
            put(
                buffer,
                area.x + 2,
                area.y,
                empty,
                area.width - 2,
                colours.dim,
            );
        }
        return;
    }
    let start = selected.saturating_sub(room - 1);
    let rows: Vec<(usize, ListRow)> = (start..view.len.min(start + room))
        .map(|n| (n, (view.row)(n)))
        .collect();
    let width_of = |text: Option<&str>| text.map_or(0, |text| text.width());
    let key_width = rows
        .iter()
        .map(|(_, row)| width_of(row.key.as_deref()))
        .max();
    let key_width = key_width.unwrap_or(0);
    let mut area_width = rows
        .iter()
        .map(|(_, row)| width_of(row.area.as_ref().map(|(text, _)| text.as_str())))
        .max()
        .unwrap_or(0);
    let gap = |width: usize| if width > 0 { width + 2 } else { 0 };
    let total = area.width as usize;
    let text_room = |area_width: usize| total.saturating_sub(4 + gap(key_width) + gap(area_width));
    if text_room(area_width) < MIN_TEXT_WIDTH {
        area_width = 0;
    }
    let text_room = text_room(area_width);
    let query = view.query.filter(|query| !query.trim().is_empty());
    let mut matcher = Matcher::new(Config::DEFAULT);

    for (i, (n, row)) in rows.into_iter().enumerate() {
        let y = area.y + i as u16;
        let is_selected = n == selected;
        let row_style = if is_selected {
            colours.selected
        } else {
            colours.base
        };
        buffer.set_style(
            Rect {
                y,
                height: 1,
                ..area
            },
            row_style,
        );
        if is_selected {
            let accent = colours.on(row_style, colours.accent);
            buffer[(area.x, y)].set_symbol("▌").set_style(accent);
        }
        let mut x = area.x + 2;
        let mut left = text_room;
        if let Some(lead) = &row.lead {
            let lead = format!("{lead}  ");
            let shown = clip(&lead, left);
            put(
                buffer,
                x,
                y,
                &shown,
                left as u16,
                colours.over(row_style, Tone::Dim),
            );
            x += shown.width() as u16;
            left = left.saturating_sub(shown.width());
        }
        let text_style = colours.over(row_style, row.tone);
        let text = clip(&row.text, left);
        put(buffer, x, y, &text, left as u16, text_style);
        if let Some(query) = query {
            let marks = matched(&mut matcher, query, &text);
            let accent = colours.on(row_style, colours.accent);
            let mut at = x;
            for (grapheme, marked) in text.graphemes(true).zip(marks) {
                if marked {
                    buffer[(at, y)].set_style(accent);
                }
                at += grapheme.width() as u16;
            }
        }
        let right_edge = area.right() - 2;
        let key_left = right_edge - key_width as u16;
        if let Some(key) = &row.key {
            let key_x = right_edge - key.width() as u16;
            let style = match row.tone {
                Tone::Error => text_style,
                _ => colours.on(row_style, colours.key),
            };
            put(buffer, key_x, y, key, key_width as u16, style);
        }
        if let Some((text, tone)) = &row.area
            && area_width > 0
        {
            let tone = if *tone == Tone::Plain {
                Tone::Dim
            } else {
                *tone
            };
            let x = key_left
                - gap(key_width).min(2) as u16 * u16::from(key_width > 0)
                - area_width as u16;
            put(
                buffer,
                x,
                y,
                text,
                area_width as u16,
                colours.over(row_style, tone),
            );
        }
    }
}

fn draw_preview(buffer: &mut Buffer, pane: Rect, lines: &[PreviewLine], colours: &Palette) {
    let inner = pane.width.saturating_sub(2) as usize;
    for (i, line) in lines.iter().take(pane.height as usize).enumerate() {
        let y = pane.y + i as u16;
        let row = Rect {
            y,
            height: 1,
            ..pane
        };
        let base = match line.fill {
            Some(tone) => {
                let style = colours.tone(tone);
                buffer.set_style(
                    row,
                    Style {
                        fg: colours.base.fg,
                        ..style
                    },
                );
                style
            }
            None => colours.base,
        };
        if line.rule {
            for x in pane.x + 1..pane.right() - 1 {
                buffer[(x, y)].set_symbol("─").set_style(colours.border);
            }
        }
        let mut x = pane.x + 1 + u16::from(line.rule);
        let mut left = inner.saturating_sub(usize::from(line.rule));
        for (text, tone) in &line.left {
            let text = if line.rule {
                format!(" {text} ")
            } else {
                text.clone()
            };
            let shown = clip(&text, left);
            let style = if line.fill.is_some() {
                base
            } else {
                colours.over(base, *tone)
            };
            put(buffer, x, y, &shown, left as u16, style);
            x += shown.width() as u16;
            left = left.saturating_sub(shown.width());
        }
        if let Some((text, tone)) = &line.right {
            // What doesn't fit goes from the end, a " · " part at a time.
            let mut text = text.as_str();
            while text.width() + 1 >= left {
                match text.rsplit_once(" · ") {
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
    if !message.is_empty() {
        let error = colours.tone(Tone::Error);
        for (i, line) in message.iter().take(area.height as usize).enumerate() {
            put(
                buffer,
                area.x + 1,
                area.y + i as u16,
                line,
                area.width - 2,
                error,
            );
        }
        return;
    }
    let Some(((last_key, last_label), keys)) = view.keys.split_last() else {
        return;
    };
    let pair_width = |key: &str, label: &str| key.width() + 1 + label.width();
    let room = (area.width as usize).saturating_sub(2);
    let last_width = pair_width(last_key, last_label);
    let mut shown = keys.len();
    let width = |shown: usize| -> usize {
        keys[..shown]
            .iter()
            .map(|(key, label)| pair_width(key, label) + 3)
            .sum::<usize>()
            + last_width
    };
    while shown > 0 && width(shown) > room {
        shown -= 1;
    }
    let mut x = area.x + 1;
    for (key, label) in &keys[..shown] {
        put(buffer, x, area.y, key, key.width() as u16, colours.key);
        x += key.width() as u16 + 1;
        put(buffer, x, area.y, label, label.width() as u16, colours.dim);
        x += label.width() as u16 + 3;
    }
    if last_width <= room {
        let x = area.right() - 1 - last_width as u16;
        put(
            buffer,
            x,
            area.y,
            last_key,
            last_key.width() as u16,
            colours.key,
        );
        let x = x + last_key.width() as u16 + 1;
        put(
            buffer,
            x,
            area.y,
            last_label,
            last_label.width() as u16,
            colours.dim,
        );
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

/// The list over the whole screen, as it was before the box: the title
/// and the query on the first line, the rows under it, the message
/// below them.
fn draw_full_screen(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    view: &ListView,
) -> Option<Position> {
    let error = ui_scope_style(theme, "ui.state.error");
    let colours = Palette::new(theme);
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
        let base = if selected {
            colours.selected
        } else {
            Style::default()
        };
        // DIM would fade the ink on a light row.
        let faded = if selected && colours.inked {
            base
        } else {
            base.add_modifier(Modifier::DIM)
        };
        let style = match row.tone {
            Tone::Dim | Tone::Faint => faded,
            Tone::Error => colours.on(base, error),
            _ => base,
        };
        let mut spans = Vec::new();
        if let (Some(width), Some(key)) = (key_width, row.key) {
            let pad = width.saturating_sub(key.chars().count()) + 2;
            let key_style = match row.tone {
                Tone::Error => style,
                _ => colours.on(base, colours.key),
            };
            spans.push(Span::styled(key, key_style));
            spans.push(Span::styled(" ".repeat(pad), base));
        }
        if let Some(lead) = row.lead {
            spans.push(Span::styled(format!("{lead}  "), style));
        }
        match row.pieces {
            None => spans.push(Span::styled(row.text, style)),
            Some(pieces) => spans.extend(pieces.into_iter().map(|(text, tone)| {
                let style = match tone {
                    Tone::Dim => faded,
                    tone => colours.over(base, tone),
                };
                Span::styled(
                    text,
                    Style {
                        bg: base.bg,
                        ..style
                    },
                )
            })),
        }
        // Without a keys' column there is room for the area after the
        // text.
        if key_width.is_none()
            && let Some((area, _)) = row.area
        {
            spans.push(Span::styled(format!("  {area}"), faded));
        }
        lines.push(Line::from(spans));
    }
    if view.len == 0
        && let Some(empty) = &view.empty
    {
        lines.push(Line::from(Span::styled(empty.clone(), dim)));
    }
    if let Some(message) = view.message {
        lines.push(Line::from(Span::styled(message.to_string(), error)));
    }
    frame.render_widget(Paragraph::new(lines), area);
    view.query.map(|_| Position {
        x: cursor.min(area.x + area.width.saturating_sub(1)),
        y: area.y,
    })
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

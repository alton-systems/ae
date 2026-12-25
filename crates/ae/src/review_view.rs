//! Draws the review's window (docs/fossa.md, "The review"): a line about
//! the session, the hunks in a box, and the selected one in another, at
//! its side or under it.

use ae_config::Theme;
use ae_translations::{Catalog, tr};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use unicode_width::UnicodeWidthStr;

use crate::app::{DiffSign, ReviewCursor, ReviewRow, ReviewScreen, ReviewedHunk, RowState};
use crate::list::{self, Palette, Tone, clip, put};
use crate::margin::{Marker, Shapes, Who};
use crate::ui::{faint_background, truncate_left, ui_scope_style};

/// From this many columns on, the two boxes are side by side.
const SIDE_BY_SIDE: u16 = 80;
/// Smaller than this, there is only the list, with no box.
const MIN_WIDTH: u16 = 24;
const MIN_HEIGHT: u16 = 9;

/// How much of an author's colour is behind an added line, and of the
/// error's behind a removed one.
pub(crate) const DIFF_TINT: f32 = 0.13;

struct View<'a> {
    catalog: &'a Catalog,
    theme: &'a Theme,
    colours: Palette,
    shapes: Shapes,
    /// Whether it is the active window.
    focused: bool,
}

/// Draws the review in `area`. Returns where its cursor goes, if that is
/// in sight.
pub fn draw(
    buffer: &mut Buffer,
    area: Rect,
    catalog: &Catalog,
    theme: &Theme,
    shapes: Shapes,
    screen: &ReviewScreen,
    focused: bool,
) -> Option<Position> {
    if area.is_empty() {
        return None;
    }
    let view = View {
        catalog,
        theme,
        colours: Palette::new(theme),
        shapes,
        focused,
    };
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        return view.list(buffer, area, screen);
    }
    view.header(buffer, area, screen);
    let below = Rect {
        y: area.y + 1,
        height: area.height - 1,
        ..area
    };
    let rows = screen.rows.len().max(1) as u16;
    let hunk_height = screen.hunk.as_ref().map_or(0, |hunk| hunk.lines.len() + 2);
    let hunk_height = u16::try_from(hunk_height).unwrap_or(u16::MAX);
    let (list, hunk) = if area.width >= SIDE_BY_SIDE {
        let width = (area.width * 2 / 5).clamp(40, 64);
        let list = Rect {
            width,
            height: rows.saturating_add(2).min(below.height),
            ..below
        };
        let hunk = Rect {
            x: below.x + width + 1,
            width: below.width - width - 1,
            height: hunk_height.min(below.height),
            ..below
        };
        (list, hunk)
    } else {
        let most = (below.height * 2 / 5).max(3);
        let height = rows.saturating_add(2).min(most);
        let list = Rect { height, ..below };
        let hunk = Rect {
            y: below.y + height,
            height: hunk_height.min(below.height - height),
            ..below
        };
        (list, hunk)
    };
    let count = tr!(
        catalog,
        "review-list-count",
        "count" => screen.rows.len(),
        "files" => screen.files
    );
    let title = tr!(catalog, "review-list-title");
    let title = [(title, view.colours.title)];
    let count = [(count, view.colours.dim)];
    let inner = view.boxed(buffer, list, &title, &count, focused);
    let on_row = view.list(buffer, inner, screen);
    let on_line = screen.hunk.as_ref().and_then(|reviewed| {
        let line = match screen.cursor {
            Some(ReviewCursor::Line(line, column)) => Some((line, column)),
            _ => None,
        };
        view.hunk(buffer, hunk, reviewed, line)
    });
    on_row.or(on_line)
}

impl View<'_> {
    fn header(&self, buffer: &mut Buffer, area: Rect, screen: &ReviewScreen) {
        let muted = ui_scope_style(self.theme, "ui.notice");
        let agent = ui_scope_style(self.theme, Who::Agent.scope());
        let mut pieces = vec![(screen.since.clone(), muted), (screen.time.clone(), muted)];
        if let Some(name) = &screen.agent {
            pieces.push((name.clone(), agent));
        }
        let mut x = area.x + 1;
        for (n, (text, style)) in pieces.into_iter().enumerate() {
            for (text, style) in [(if n > 0 { " · " } else { "" }, muted), (&text, style)] {
                let room = area.right().saturating_sub(x);
                let text = clip(text, room.into());
                put(buffer, x, area.y, &text, room, style);
                x += text.width() as u16;
            }
        }
        if let Some(done) = &screen.done {
            // It matters more than the session: with no room for both,
            // it takes the line.
            let live = Style {
                bg: None,
                ..ui_scope_style(self.theme, "ui.diff.added")
            };
            let width = done.width() as u16;
            let at = area.right().saturating_sub(width.saturating_add(1));
            if x + 2 <= at {
                put(buffer, at, area.y, done, width, live);
            } else {
                let line = Rect { height: 1, ..area };
                ratatui::widgets::Widget::render(ratatui::widgets::Clear, line, buffer);
                let done = clip(done, usize::from(area.width) - 1);
                put(buffer, area.x + 1, area.y, &done, area.width - 1, live);
            }
        }
    }

    /// A box with `title` and `about` on its border; what is inside.
    fn boxed(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        title: &[(String, Style)],
        about: &[(String, Style)],
        has_focus: bool,
    ) -> Rect {
        if area.width < 3 || area.height < 3 {
            return Rect { height: 0, ..area };
        }
        buffer.set_style(area, self.colours.base);
        let border = if has_focus {
            Style {
                fg: self.colours.accent.fg,
                ..self.colours.border
            }
        } else {
            self.colours.border
        };
        list::draw_border(buffer, area, border);
        let width = |pieces: &[(String, Style)]| -> usize {
            pieces.iter().map(|(text, _)| text.width()).sum::<usize>() + 2
        };
        let room = usize::from(area.width) - 4;
        // What doesn't fit beside the start of the title goes.
        let about_width = width(about);
        let title_width = width(title).min(14);
        let about_width = if about_width + title_width < room {
            about_width
        } else {
            0
        };
        let mut write = |mut x: u16, pieces: &[(String, Style)], mut room: usize| {
            let space = (" ".to_string(), border);
            for (text, style) in [&space].into_iter().chain(pieces).chain([&space]) {
                let text = clip(text, room);
                put(buffer, x, area.y, &text, room as u16, *style);
                x += text.width() as u16;
                room -= text.width();
            }
        };
        let title_room = room - about_width - usize::from(about_width > 0);
        write(area.x + 2, title, title_room);
        if about_width > 0 {
            write(area.right() - 2 - about_width as u16, about, about_width);
        }
        Rect {
            x: area.x + 1,
            y: area.y + 1,
            width: area.width - 2,
            height: area.height - 2,
        }
    }

    fn list(&self, buffer: &mut Buffer, area: Rect, screen: &ReviewScreen) -> Option<Position> {
        if area.is_empty() {
            return None;
        }
        if screen.rows.is_empty() {
            let empty = tr!(self.catalog, "review-empty");
            let room = area.width.saturating_sub(1);
            put(buffer, area.x + 1, area.y, &empty, room, self.colours.dim);
            return None;
        }
        let at = match screen.cursor {
            Some(ReviewCursor::Row(row)) => Some(row),
            _ => screen.rows.iter().position(|row| row.selected),
        };
        let height = usize::from(area.height);
        let first = at.unwrap_or(0).saturating_sub(height - 1);
        for (n, row) in screen.rows.iter().enumerate().skip(first).take(height) {
            let y = area.y + (n - first) as u16;
            self.row(
                buffer,
                Rect {
                    y,
                    height: 1,
                    ..area
                },
                row,
            );
        }
        match screen.cursor {
            Some(ReviewCursor::Row(row)) => Some(Position {
                x: area.x + 1.min(area.width - 1),
                y: area.y + (row - first) as u16,
            }),
            _ => None,
        }
    }

    fn row(&self, buffer: &mut Buffer, area: Rect, row: &ReviewRow) {
        let base = if row.selected {
            self.colours.selected
        } else {
            self.colours.base
        };
        buffer.set_style(area, base);
        let (mark, style) = match row.state {
            RowState::ToReview => (
                self.shapes.marker(Marker::Review(row.who)),
                ui_scope_style(self.theme, row.who.scope()),
            ),
            RowState::Accepted => ("✓", self.colours.tone(Tone::Added)),
            RowState::Rejected => ("✗", self.colours.tone(Tone::Error)),
        };
        let width = usize::from(area.width);
        put(
            buffer,
            area.x + 1,
            area.y,
            mark,
            1,
            self.colours.on(base, style),
        );

        let count = |sign: char, lines: usize| (lines > 0).then(|| format!("{sign}{lines}"));
        let counts: Vec<String> = [count('+', row.added), count('-', row.removed)]
            .into_iter()
            .flatten()
            .collect();
        let counts = counts.join(" ");
        let dim = self.colours.over(base, Tone::Dim);
        let mut room = width.saturating_sub(4);
        if counts.width() + 10 <= room {
            let at = area.right() - 1 - counts.width() as u16;
            put(buffer, at, area.y, &counts, counts.width() as u16, dim);
            room -= counts.width() + 1;
        }
        // The end of a path says more than its start.
        let place = truncate_left(&row.place, room);
        put(buffer, area.x + 3, area.y, &place, room as u16, base);
        let left = room - place.width().min(room);
        if let Some(about) = &row.about
            && left > 6
        {
            let about = clip(&format!(" · {about}"), left);
            let at = area.x + 3 + place.width() as u16;
            put(buffer, at, area.y, &about, left as u16, dim);
        }
    }

    fn hunk(
        &self,
        buffer: &mut Buffer,
        area: Rect,
        hunk: &ReviewedHunk,
        cursor: Option<(usize, usize)>,
    ) -> Option<Position> {
        let muted = ui_scope_style(self.theme, "ui.notice");
        let title = match hunk.line {
            Some(line) => format!("{} · {line}", hunk.file),
            None => hunk.file.clone(),
        };
        let author = ui_scope_style(self.theme, hunk.who.scope());
        let mut about = vec![(hunk.who.signed(&hunk.authors), author)];
        if let Some(when) = &hunk.when {
            about.push((format!(" · {when}"), muted));
        }
        let title = [(title, self.colours.title)];
        let inner = self.boxed(buffer, area, &title, &about, false);
        if inner.is_empty() {
            return None;
        }
        let numbers = hunk.lines.iter().map(|line| line.number).max();
        let number_width = numbers.unwrap_or(0).to_string().len();
        let under = self.colours.base.bg;
        let added = match hunk.who {
            Who::Agent => "ui.diff.ai",
            who => who.scope(),
        };
        let height = usize::from(inner.height);
        let first = cursor.map_or(0, |(line, _)| line.saturating_sub(height - 1));
        let sign_at = number_width as u16 + 2;
        let text_at = sign_at + 2;
        for (n, line) in hunk.lines.iter().enumerate().skip(first).take(height) {
            let y = inner.y + (n - first) as u16;
            let (sign, scope) = match line.sign {
                DiffSign::Same => (" ", None),
                DiffSign::Added => ("+", Some(added)),
                DiffSign::Removed => ("-", Some("ui.diff.removed")),
            };
            if let Some(scope) = scope
                && let Some(tint) = faint_background(self.theme, scope, under, DIFF_TINT)
            {
                buffer.set_style(
                    Rect {
                        y,
                        height: 1,
                        ..inner
                    },
                    Style::default().bg(tint),
                );
            }
            let write = |buffer: &mut Buffer, at: u16, text: &str, style: Style| {
                let style = Style { bg: None, ..style };
                let room = inner.width.saturating_sub(at);
                if room > 0 {
                    put(buffer, inner.x + at, y, text, room, style);
                }
            };
            let number = format!("{:>number_width$}", line.number);
            write(buffer, 1, &number, self.colours.dim);
            let style = scope.map_or(self.colours.base, |scope| ui_scope_style(self.theme, scope));
            write(buffer, sign_at, sign, style);
            let text = line.text.replace('\t', "    ");
            write(buffer, text_at, &text, self.colours.base);
        }
        let (line, column) = cursor.filter(|_| self.focused)?;
        // Column 0 is the sign, and there is a space after it.
        let column = if column == 0 { 0 } else { column + 1 };
        let x = usize::from(inner.x + sign_at) + column;
        (x < usize::from(inner.right())).then(|| Position {
            x: x as u16,
            y: inner.y + (line - first) as u16,
        })
    }
}

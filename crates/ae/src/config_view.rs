//! What the config screen (`crate::app::config_screen`) draws besides
//! its buffer's text: where each value comes from, the row the cursor is
//! on, and, in the window of a config file, what was just written or is
//! wrong there and the project's file under yours.

use ae_config::Theme;
use ae_translations::{Catalog, tr};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_width::UnicodeWidthStr;

use crate::app::{ConfigLine, ConfigScreen, LineNote, ProjectFile};
use crate::list::{Palette, clip, put};
use crate::margin::{Change, Shapes, Who};
use crate::ui::{dim_area, faint_background, ui_scope_style};

/// The least between a line's text and what is at its end.
const GAP: u16 = 2;
/// Less than this of a text isn't worth showing.
const LEAST: u16 = 12;
/// How much of a colour is behind a line with a note.
const NOTE_TINT: f32 = 0.18;
/// Around the project's text: the rule, its name, and what it means.
const AROUND_PROJECT: usize = 3;

/// How a window is drawn.
#[derive(Clone, Copy)]
pub(crate) struct Look<'a> {
    pub theme: &'a Theme,
    pub shapes: Shapes,
    pub dim: bool,
}

/// `text` at the right end of row `y`, beside what is there. Cut if it
/// is longer than that, and not there at all if little of it fits.
fn put_at_end(buffer: &mut Buffer, area: Rect, y: u16, text: &str, style: Style) {
    let used = (area.left()..area.right())
        .rev()
        .find(|x| !buffer[(*x, y)].symbol().trim().is_empty())
        .map_or(area.left(), |x| x + buffer[(x, y)].symbol().width() as u16);
    let room = area.right().saturating_sub(used + GAP);
    if room < (text.width() as u16).min(LEAST) {
        return;
    }
    let text = clip(text, room.into());
    let width = text.width() as u16;
    put(buffer, area.right() - width, y, &text, width, style);
}

/// Over the screen's text in `area`, whose rows show `lines`: `selected`
/// is the cursor's.
pub(crate) fn draw_rows(
    buffer: &mut Buffer,
    area: Rect,
    look: Look,
    screen: &ConfigScreen,
    lines: &[usize],
    selected: usize,
) {
    let area = area.intersection(buffer.area);
    if area.is_empty() {
        return;
    }
    let off = screen.problem.is_some();
    for (y, line) in (area.top()..area.bottom()).zip(lines) {
        let Some(ConfigLine::Option(option)) = screen.lines.get(*line) else {
            continue;
        };
        if let Some((origin, is_projects)) = &option.origin {
            let scope = match (off, is_projects) {
                (true, _) => "ui.margin",
                (_, true) => "ui.state.attention",
                (_, false) => "ui.label",
            };
            put_at_end(buffer, area, y, origin, ui_scope_style(look.theme, scope));
        }
        if *line == selected && !off {
            let row = Rect {
                y,
                height: 1,
                ..area
            };
            let style = Palette::for_list(look.theme, look.shapes).selected;
            for position in row.positions() {
                let cell = &mut buffer[position];
                cell.set_style(Style::reset());
                cell.set_style(style.add_modifier(Modifier::BOLD));
            }
            if look.dim {
                dim_area(buffer, row);
            }
        }
    }
}

/// The notes of the lines of a file, over its window: `text` is where
/// the text is, and `area` that and the margin. `lines` is what each row
/// shows, and whether it is the first of its line.
pub(crate) fn draw_notes(
    buffer: &mut Buffer,
    area: Rect,
    text: Rect,
    look: Look,
    notes: &[(usize, LineNote)],
    lines: &[(usize, bool)],
) {
    let area = area.intersection(buffer.area);
    let text = text.intersection(buffer.area);
    if text.is_empty() {
        return;
    }
    for (line, note) in notes {
        let rows = (area.top()..area.bottom()).zip(lines);
        for (y, (_, is_first)) in rows.filter(|(_, (row, _))| row == line) {
            let (scope, message, style) = match note {
                LineNote::Written(message) => ("ui.cursor.line", message, "ui.margin"),
                LineNote::Problem(message) => ("ui.state.error", message, "ui.state.error"),
            };
            if let Some(tint) = faint_background(look.theme, scope, None, NOTE_TINT) {
                let row = Rect {
                    y,
                    height: 1,
                    ..area
                };
                buffer.set_style(row, Style::default().bg(tint));
            }
            if !is_first {
                continue;
            }
            let margin = text.x - area.x;
            match note {
                LineNote::Problem(_) if margin > 0 => {
                    let error = ui_scope_style(look.theme, "ui.state.error");
                    put(buffer, area.x, y, "✗", 1, error);
                }
                // Yours, whatever git knows of the file.
                LineNote::Written(_) if margin > 1 => {
                    let you = ui_scope_style(look.theme, Who::You.scope());
                    let bar = look.shapes.change(Change::Changed(Who::You));
                    put(buffer, text.x - 2, y, bar, 1, you);
                }
                _ => {}
            }
            put_at_end(buffer, text, y, message, ui_scope_style(look.theme, style));
        }
    }
}

/// How many of `height` rows the project's file takes under a text that
/// fills `text` of them: all of it if there is room, never more than
/// half the window's.
pub(crate) fn project_height(project: &ProjectFile, text: usize, height: usize) -> usize {
    let wanted = project.text.lines().count() + AROUND_PROJECT;
    let room = height.saturating_sub(text + 1).max(height / 2);
    if room < AROUND_PROJECT {
        return 0;
    }
    wanted.min(room)
}

/// The project's file under yours: its name, what it says, and that it
/// wins.
pub(crate) fn draw_project(
    buffer: &mut Buffer,
    area: Rect,
    look: Look,
    catalog: &Catalog,
    project: &ProjectFile,
) {
    let area = area.intersection(buffer.area);
    if area.height < AROUND_PROJECT as u16 || area.width < 3 {
        return;
    }
    let style = |scope: &str| ui_scope_style(look.theme, scope);
    let text = style("text");
    let mut y = area.y;
    for x in area.left()..area.right() {
        buffer[(x, y)]
            .set_symbol("─")
            .set_style(style("ui.list.border"));
    }
    let room = area.width - 2;
    let write = |buffer: &mut Buffer, x: u16, y: u16, text: &str, style: Style| {
        let left = area.right().saturating_sub(x + 1);
        let shown = clip(text, left.into());
        put(buffer, x, y, &shown, left, style);
        x + shown.width() as u16
    };
    y += 1;
    let name = text.add_modifier(Modifier::BOLD);
    let x = write(buffer, area.x + 1, y, ".ae/config.toml", name);
    let whose = format!(" · {}", tr!(catalog, "config-project-file"));
    write(buffer, x, y, &whose, style("ui.margin"));
    let lines = usize::from(area.height) - AROUND_PROJECT;
    for line in project.text.lines().take(lines) {
        y += 1;
        let style = match line.trim_start().starts_with('#') {
            true => style("comment"),
            false => text,
        };
        put(
            buffer,
            area.x + 1,
            y,
            &clip(&line.replace('\t', "    "), room.into()),
            room,
            style,
        );
    }
    y += 1;
    let (mark, scope, says) = match &project.problem {
        Some(problem) => ("✗", "ui.state.error", problem.clone()),
        None => (
            "▲",
            "ui.state.attention",
            tr!(catalog, "config-project-wins", "count" => project.options),
        ),
    };
    let x = write(buffer, area.x + 1, y, mark, style(scope));
    write(buffer, x + 1, y, &says, text);
    if look.dim {
        dim_area(buffer, area);
    }
}

//! Renderização pura da tela: não depende do backend real (crossterm), só
//! de `ratatui::Frame` — por isso pode ser testada com `TestBackend` sem
//! abrir um terminal de verdade.

use ae_config::{OptionValue, fossa};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use ae_history::clock;
use ae_keys::{CatalogEntry, Key, KeyCode};
use ae_translations::tr;

use crate::app::{
    AnswerPart, App, CheckpointPreview, ConfigPicker, PaintedPiece, checkpoint_label,
};
use crate::config_view;
use crate::echo;
use crate::list::{
    self, CheckpointPicker, CheckpointPurpose, Does, ListKind, ListRow, ListView, PickList, Place,
    PreviewLine, Tone,
};
use crate::margin::{Change, Marker, Who};
use crate::modeline;
use crate::palette::{Palette, PalettePurpose};
use crate::replace::{MarkKind, PreviewMark, ReplaceField, ReplaceTone};
use crate::review_view;

pub fn draw(frame: &mut Frame, app: &mut App) {
    draw_at(frame, app, clock::now());
}

/// [`draw`], with "now" given: what the notifications' time runs
/// against.
pub(crate) fn draw_at(frame: &mut Frame, app: &mut App, now: std::time::Instant) {
    draw_all(frame, app, now);
    // With `NO_COLOR` crossterm writes a change of colour as an empty one,
    // which a terminal takes for the end of bold and reversed too: with no
    // colour in the frame there is none to write.
    if app.shows_no_colour() {
        for cell in &mut frame.buffer_mut().content {
            (cell.fg, cell.bg) = (Color::Reset, Color::Reset);
        }
    }
}

fn draw_all(frame: &mut Frame, app: &mut App, now: std::time::Instant) {
    app.notices.tick(now);
    app.tick_spinner(now);
    // Mantém o destaque de sintaxe de todo buffer em sincronia com
    // as últimas edições (docs/decisions/0010) antes de qualquer
    // outra coisa ser desenhada — não só o ativo (revisão do PR #47:
    // um buffer de fundo editado entre dois frames não pode acumular
    // uma fila sem limite). `sync_highlighters` é barato quando não
    // há nada pendente.
    app.sync_highlighters();
    app.sync_margins();

    let root = frame.area();

    // An open list floats over the windows, which are drawn as usual
    // behind it. Its messages are in it, so the echo area keeps still.
    let list_open = list_is_open(app);
    if !list_open {
        app.list_room.forget();
    }
    let echo_lines = if list_open {
        vec![Line::default()]
    } else {
        app.expire_status_message_if_needed();
        let mut lines = echo::lines(app, root.width as usize);
        // No room for boxes: a notification has the echo area while
        // nothing else needs it.
        if lines.is_empty() && list::is_small(root) {
            let width = usize::from(root.width).saturating_sub(echo::INDENT.len());
            let mut line = crate::notice_view::line(app, width, now);
            if let Some(line) = &mut line {
                line.spans.insert(0, Span::raw(echo::INDENT));
            }
            lines.extend(line);
        }
        if lines.is_empty() {
            // The hint is one line, so the windows have the rest.
            let windows = Rect {
                height: root.height.saturating_sub(1),
                ..root
            };
            let told = crate::notice_view::in_boxes(app, root, windows, now);
            lines.extend(echo::hint(app, root.width as usize, &told));
        }
        lines
    };
    let echo_height = (echo_lines.len() as u16).max(1);

    // The old single root split was [text_area, status_area,
    // echo_area]; it generalizes to [windows_area, echo_area] — the
    // echo area stays global, one, at the very bottom (docs/
    // decisions/0015-windows.md §4); everything above it is now a
    // tree of windows, each drawing its own status line at the
    // bottom of its own area (what used to be the single global
    // status_area).
    let rows = Layout::vertical([Constraint::Min(1), Constraint::Length(echo_height)]).split(root);
    let windows_area = rows[0];
    let echo_area = rows[1];

    app.set_last_window_area(windows_area);
    app.small_screen = list::is_small(root);
    app.fit_config_screen();

    // The layers, from the bottom: the layout (or the zoomed window),
    // the floating windows, the echo area, a list, the notifications.
    //
    // While zoomed (docs/decisions/0015-windows.md, i3 amendment),
    // the active window alone fills `windows_area` and no separator
    // is drawn — `app.arrangement` itself is never touched, so unzooming
    // just goes back to drawing it normally.
    let small = app.small_screen;
    let mut drawn = match app.zoomed {
        Some(zoomed) => vec![(zoomed, windows_area)],
        None => {
            for separator in app.arrangement.separator_rects(windows_area) {
                draw_window_separator(frame, separator);
            }
            app.arrangement.tiled_rects(windows_area)
        }
    };
    let mut active_content = None;
    for (window_id, area) in &drawn {
        let content = draw_window(frame, app, *window_id, *area);
        if *window_id == app.active_window {
            active_content = Some(content);
        }
    }
    // A zoomed floating window has the whole area, with none over it.
    let floating = match app.zoomed {
        Some(zoomed) if app.arrangement.floating(zoomed).is_some() => Vec::new(),
        _ => app.arrangement.floating_rects(windows_area, small),
    };
    for (window_id, outer) in floating {
        let inner = draw_floating_box(frame, app, window_id, outer, small);
        let content = draw_window(frame, app, window_id, inner);
        if window_id == app.active_window {
            active_content = Some(content);
        }
        drawn.push((window_id, outer));
    }

    echo::draw(frame, echo_area, &echo_lines);

    // A lone window has no other to pick by number: no label over its
    // text (it used to clear a box in the middle of the start screen).
    if !list_open && app.modal.pending_window_labels() && app.arrangement.window_ids().len() > 1 {
        draw_window_labels(frame, app, &drawn);
    }

    let cursor = if list_open {
        draw_open_list(frame, root, app)
    } else if app.command_line.is_some() {
        echo::command_line_cursor(echo_area, app)
    } else if app.replace_prompt.is_some() && !app.replace_stepping() {
        Some(replace_cursor(echo_area, app))
    } else if app.prompt.is_some() {
        echo::prompt_cursor(echo_area, app)
    } else if let Some(content) = active_content {
        // O terminal só tem um cursor de verdade — fica sempre na
        // janela ativa (docs/decisions/0015-windows.md §4).
        let content_area = content.area;
        let cursor = match content.composed_cursor {
            Some(Some((col, row))) if col < content_area.width as usize => Some(Position {
                x: content_area.x + col as u16,
                y: content_area.y + row as u16,
            }),
            Some(_) => None,
            None => text_cursor(content_area, app, &content.rows),
        };
        // Not over a floating window that covers it.
        let above = drawn
            .iter()
            .skip_while(|(id, _)| *id != app.active_window)
            .skip(1);
        cursor.filter(|cursor| !above.into_iter().any(|(_, area)| area.contains(*cursor)))
    } else {
        None
    };
    if let Some(cursor) = cursor {
        frame.set_cursor_position(cursor);
    }
    // Last, over everything, and out of the cursor's way.
    crate::notice_view::draw(frame, windows_area, app, cursor, now);
}

/// Where a window's text was drawn, and what of it.
struct WindowContent {
    area: Rect,
    rows: Vec<crate::wrap::VisualRow>,
    /// Where the cursor falls among the rows the replace preview
    /// composed (`composed_preview_rows`), when it did.
    composed_cursor: Option<Option<(usize, usize)>>,
}

/// One window in `window_area`, whichever layer it is on: its text, the
/// line numbers, and its status line under them.
fn draw_window(
    frame: &mut Frame,
    app: &mut App,
    window_id: crate::window::WindowId,
    window_area: Rect,
) -> WindowContent {
    let is_active = window_id == app.active_window;
    // Text/syntax/gutter dimming follows the config option
    // (docs/decisions/0015-windows.md, active-window-style
    // amendment); the status line's own dark bar, in
    // `draw_status`, does not — it stays the only signal when
    // the option is off.
    let dim = !is_active && app.config().dim_inactive_windows;

    // A linha de status desta janela fica embaixo do seu próprio
    // conteúdo — não há mais uma status_area global.
    let panes = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(window_area);
    let text_area = panes[0];
    let status_area = panes[1];

    // Under your config file, beside the config screen, the project's.
    let (text_area, project_area) = with_project_under(app, window_id, text_area);

    let is_review = app.is_review_buffer_for_window(window_id);
    let is_config = app.shows_config(window_id);
    let gutter = Gutter::of(app, window_id);
    let gutter_width = if is_review || is_config {
        0
    } else {
        gutter.width()
    };
    let cols = Layout::horizontal([Constraint::Length(gutter_width as u16), Constraint::Min(1)])
        .split(text_area);
    let gutter_area = cols[0];
    let content_area = cols[1];

    app.ensure_cursor_visible_for_window(
        window_id,
        content_area.width as usize,
        content_area.height as usize,
    );

    if is_review && let Some(screen) = app.review_screen() {
        // On a tiny screen the layout can go past it.
        let text_area = text_area.intersection(frame.area());
        let (catalog, theme) = (app.catalog(), app.theme());
        let shapes = app.margin_shapes();
        let buffer = frame.buffer_mut();
        let cursor = review_view::draw(
            buffer, text_area, catalog, theme, shapes, &screen, is_active,
        );
        if dim {
            dim_area(buffer, text_area);
        }
        modeline::draw(frame.buffer_mut(), status_area, app, window_id, is_active);
        return WindowContent {
            area: text_area,
            rows: Vec::new(),
            composed_cursor: Some(cursor.map(|at| {
                let row = usize::from(at.y - text_area.y);
                (usize::from(at.x - text_area.x), row)
            })),
        };
    }

    // Uma lista só de linhas visuais, base de régua/conteúdo/cursor
    // — os três têm que concordar sobre onde cada linha lógica cai
    // na tela, nunca quebrar a mesma linha duas vezes com
    // resultado diferente no mesmo frame (docs/decisions/0011-
    // quebra-de-linha.md) — agora por janela, não só a ativa.
    let visual_rows = app.visible_visual_rows_for_window(
        window_id,
        content_area.width as usize,
        content_area.height as usize,
    );

    let composed = draw_content(frame, content_area, app, window_id, &visual_rows, dim);
    let gutter_rows: Vec<(usize, bool)> = match &composed {
        Some(composed) => composed.gutter.clone(),
        None => visual_rows
            .iter()
            .map(|row| (row.logical_line, row.segment.is_first))
            .collect(),
    };
    draw_gutter(
        frame,
        gutter_area,
        gutter,
        app,
        window_id,
        &gutter_rows,
        dim,
    );
    let look = config_view::Look {
        theme: app.theme(),
        shapes: app.margin_shapes(),
        dim,
    };
    if let Some(screen) = app.config_screen.as_ref().filter(|_| is_config) {
        let lines: Vec<usize> = visual_rows.iter().map(|row| row.logical_line).collect();
        let cursor = app.cursor_for_window(window_id);
        let selected = app.document_for_window(window_id).cursor_position(cursor);
        let buffer = frame.buffer_mut();
        config_view::draw_rows(buffer, content_area, look, screen, &lines, selected.line);
    }
    let notes = app.config_notes(window_id);
    if !notes.is_empty() {
        let buffer = frame.buffer_mut();
        config_view::draw_notes(buffer, text_area, content_area, look, &notes, &gutter_rows);
    }
    if let Some((area, project)) = project_area.zip(app.project_config_under(window_id)) {
        config_view::draw_project(frame.buffer_mut(), area, look, app.catalog(), project);
    }
    if is_active && !is_config && !app.shows_intro(window_id) {
        draw_cursor_line(frame, app, text_area, content_area, &gutter_rows);
    }
    modeline::draw(frame.buffer_mut(), status_area, app, window_id, is_active);

    // *intro*: the start screen, drawn over its empty buffer in
    // whichever window shows it (docs/keys.md §5.13).
    if app.shows_intro(window_id) && app.document_for_window(window_id).len_chars() == 0 {
        let pending = app
            .start_screen
            .as_ref()
            .and_then(|screen| screen.pending.as_ref());
        let tilde_area = if app.config().line_numbers {
            gutter_area
        } else {
            content_area
        };
        let style = ui_scope_style(app.theme(), "ui.margin");
        draw_empty_line_tildes(frame, tilde_area, gutter_width.max(2) - 1, style);
        crate::start_screen::draw(frame, content_area, app, pending);
    }

    WindowContent {
        area: content_area,
        rows: visual_rows,
        composed_cursor: composed.map(|composed| composed.cursor),
    }
}

/// `area` without the rows the project's config file takes under the
/// window's text, and those rows, if it has any there.
fn with_project_under(
    app: &App,
    window_id: crate::window::WindowId,
    area: Rect,
) -> (Rect, Option<Rect>) {
    let Some(project) = app.project_config_under(window_id) else {
        return (area, None);
    };
    let height = usize::from(area.height);
    let text = app.text_height(window_id, area.width.into(), height);
    let under = config_view::project_height(project, text, height);
    if under == 0 {
        return (area, None);
    }
    let own = height - under;
    // Right under the text, or at the bottom of a longer one.
    let at = own.min(text + 1) as u16;
    let project = Rect {
        y: area.y + at,
        height: under as u16,
        ..area
    };
    let own = Rect { height: at, ..area };
    (own, Some(project))
}

/// Dims what is drawn in `area`, for an inactive window.
pub(crate) fn dim_area(buffer: &mut ratatui::buffer::Buffer, area: Rect) {
    // `positions` has one even in an area with no width.
    if area.is_empty() {
        return;
    }
    for position in area.positions() {
        let cell = &mut buffer[position];
        let style = dim_style(cell.style());
        cell.set_style(style.bg(dim_toward_background(cell.bg)));
    }
}

/// A floating window's box (docs/decisions/
/// 0026-placement-notifications-scratchpad.md §4), with its buffer's
/// name on top: the lists' own, dimmed like the window while it isn't
/// the active one. Returns what is left inside. A `small` screen has no
/// room for a box.
fn draw_floating_box(
    frame: &mut Frame,
    app: &App,
    window_id: crate::window::WindowId,
    outer: Rect,
    small: bool,
) -> Rect {
    frame.render_widget(ratatui::widgets::Clear, outer);
    if small || outer.width < 3 || outer.height < 3 {
        return outer;
    }
    let colours = list::Palette::new(app.theme());
    let dim = window_id != app.active_window && app.config().dim_inactive_windows;
    let style = |style: Style| if dim { dim_style(style) } else { style };
    let buffer = frame.buffer_mut();
    buffer.set_style(outer, colours.base);
    list::draw_border(buffer, outer, style(colours.border));
    let room = outer.width.saturating_sub(6);
    let name = app.buffer_display_name_for_window(window_id);
    let title = format!(" {} ", truncate_left(&name, usize::from(room)));
    let title_style = style(colours.title);
    list::put(buffer, outer.x + 2, outer.y, &title, room + 2, title_style);
    Rect {
        x: outer.x + 1,
        y: outer.y + 1,
        width: outer.width - 2,
        height: outer.height - 2,
    }
}

/// A linha vertical fina entre duas janelas lado a lado
/// (`Axis::Horizontal`, docs/decisions/0015-windows.md §4) — nenhuma
/// caixa de 4 lados por janela (custaria 2 colunas/2 linhas por
/// janela); janelas empilhadas não precisam de separador próprio, a
/// linha de status de cada uma já separa.
fn draw_window_separator(frame: &mut Frame, area: Rect) {
    let lines: Vec<Line> = (0..area.height)
        .map(|_| Line::styled("│", Style::default().add_modifier(Modifier::DIM)))
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

/// Whether a list is open over the windows.
fn list_is_open(app: &App) -> bool {
    app.overlay.is_some()
        || app.palette.is_some()
        || app.file_selector.is_some()
        || app.pick_list.is_some()
        || app.checkpoint_picker.is_some()
        || app.config_picker.is_some()
}

/// One key of a list's footer: the keys, named as everywhere
/// (`ae_keys::key_label`), and what they do, from the catalog. Several
/// keys do the same thing in two directions, so they read as one
/// (`↑↓`).
fn list_key(catalog: &ae_translations::Catalog, keys: &[Key], what: &str) -> (String, String) {
    let keys: String = keys.iter().map(|key| key_text(*key, false)).collect();
    (keys, catalog.get(&format!("list-key-{what}")))
}

/// A list's count, for its title bar: the total, or how many of it a
/// filter leaves.
fn list_count(catalog: &ae_translations::Catalog, shown: usize, total: usize) -> Option<String> {
    Some(if shown == total {
        total.to_string()
    } else {
        tr!(catalog, "list-count-filtered", "shown" => shown, "total" => total)
    })
}

/// The arrows that move through every list.
const UP_DOWN: [Key; 2] = [Key::new(KeyCode::Up), Key::new(KeyCode::Down)];

/// Draws the list that is open over the windows. They all go through
/// [`list::draw`]: here is only what each one puts in it.
/// Returns where the terminal's cursor goes, in a list where you type.
fn draw_open_list(frame: &mut Frame, area: Rect, app: &App) -> Option<Position> {
    let catalog = app.catalog();
    let message = app.status_message();
    let theme = app.theme();
    let shapes = app.margin_shapes();
    let close = list_key(catalog, &[Key::escape()], "close");
    let moves = list_key(catalog, &UP_DOWN, "move");
    if let Some(overlay) = &app.overlay {
        let view = ListView {
            title: overlay.title.clone(),
            query: None,
            placeholder: None,
            len: overlay.lines.len(),
            row: &|n| ListRow::pieces(&overlay.lines[n]),
            place: Place::Scrolled(overlay.scroll as usize),
            empty: None,
            message,
            count: None,
            full_len: overlay.lines.len(),
            keys: vec![list_key(catalog, &UP_DOWN, "scroll"), close],
            does: None,
            preview: None,
        };
        list::draw(frame, area, theme, shapes, &app.list_room, &view)
    } else if let Some(palette) = &app.palette {
        draw_palette(frame, area, app, palette)
    } else if let Some(selector) = &app.file_selector {
        let paths: Vec<&std::path::Path> = selector.visible_entries().collect();
        let files = app.listed_files();
        let row = |n: usize| {
            let path = paths[n];
            let name = path.file_name().map(|name| name.to_string_lossy());
            let folder = path.parent().map(|folder| folder.display().to_string());
            let is = files.about(path);
            // The margin's bar, in its colours.
            let bar = is.changed_by.map(|who| {
                let tone = match who {
                    Who::External => Tone::Dim,
                    who => Tone::from(who),
                };
                (shapes.change(Change::Changed(who)).to_string(), tone)
            });
            ListRow {
                bar: Some(bar.unwrap_or_default()),
                folder: folder.filter(|folder| !folder.is_empty()),
                area: is.to_review.who.map(|who| {
                    let marker = shapes.marker(Marker::Review(who));
                    (format!("{marker} {}", is.to_review.count), Tone::from(who))
                }),
                ..ListRow::plain(name.map_or(path.display().to_string(), |name| name.into()))
            }
        };
        let view = ListView {
            title: tr!(catalog, "file-selector-prompt"),
            query: Some(&selector.query),
            placeholder: Some(tr!(catalog, "list-filter")),
            len: paths.len(),
            row: &row,
            place: Place::Selected(selector.selected),
            // Still scanning, an empty list isn't "no files" yet.
            empty: Some(if selector.is_scanning() {
                tr!(catalog, "file-selector-scanning")
            } else {
                tr!(catalog, "file-selector-empty")
            }),
            message,
            count: list_count(catalog, paths.len(), selector.total()),
            full_len: selector.total(),
            keys: vec![list_key(catalog, &[Key::enter()], "open"), moves, close],
            // No command opens a file by its name.
            does: None,
            preview: None,
        };
        list::draw(frame, area, theme, shapes, &app.list_room, &view)
    } else if let Some(picked) = &app.pick_list {
        draw_pick_list(frame, area, app, picked)
    } else if let Some(picker) = &app.checkpoint_picker {
        draw_checkpoint_picker(frame, area, app, picker)
    } else if let Some(picker) = &app.config_picker {
        draw_config_picker(frame, area, app, picker)
    } else {
        None
    }
}

/// `* @` and `* h`: the checkpoints, newest first, with the selected
/// one's preview beside them.
fn draw_checkpoint_picker(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    picker: &CheckpointPicker,
) -> Option<Position> {
    let catalog = app.catalog();
    let all = picker.all();
    let now = ae_history::now_unix();
    let row = |n: usize| {
        let Some(checkpoint) = picker.checkpoint(n) else {
            return ListRow::plain(String::new());
        };
        let author = crate::app::format_author(catalog, &checkpoint.author);
        ListRow {
            lead: Some(ae_history::format_short_timestamp(
                checkpoint.created_at,
                now,
            )),
            area: Some((author, Tone::of(&checkpoint.author))),
            ..ListRow::plain(checkpoint_label(catalog, checkpoint, all))
        }
    };
    let preview = picker
        .selected_checkpoint()
        .zip(picker.preview.as_ref())
        .filter(|(checkpoint, preview)| preview.checkpoint == checkpoint.id)
        .map(|(checkpoint, preview)| checkpoint_preview(app, checkpoint, preview));
    let moves = list_key(catalog, &UP_DOWN, "move");
    let close = list_key(catalog, &[Key::escape()], "close");
    let (title, keys) = match picker.purpose {
        CheckpointPurpose::Review => (
            tr!(catalog, "list-title-list-hunks"),
            vec![list_key(catalog, &[Key::enter()], "review"), moves, close],
        ),
        CheckpointPurpose::Browse => (
            tr!(catalog, "list-title-list-checkpoints"),
            vec![
                list_key(catalog, &[Key::enter()], "compare"),
                list_key(catalog, &[Key::with_alt(KeyCode::Enter)], "restore"),
                moves,
                close,
            ],
        ),
    };
    // `review-open` reviews from the default checkpoint; no command takes
    // another one, nor compares one with now.
    let command = match picker.purpose {
        CheckpointPurpose::Review => {
            let selected = picker.selected_checkpoint().map(|c| c.id.as_str());
            let is_default = selected.is_some() && selected == picker.default.as_deref();
            Some(if is_default { "review-open" } else { "" }.to_string())
        }
        CheckpointPurpose::Browse => None,
    };
    let view = ListView {
        title,
        query: Some(&picker.query),
        placeholder: Some(tr!(catalog, "list-filter")),
        len: picker.len(),
        row: &row,
        place: Place::Selected(picker.selected),
        empty: Some(tr!(catalog, "checkpoint-list-no-match")),
        message: app.status_message(),
        count: list_count(catalog, picker.len(), all.len()),
        full_len: all.len(),
        keys,
        does: command.map(Does::Command),
        preview,
    };
    list::draw(
        frame,
        area,
        app.theme(),
        app.margin_shapes(),
        &app.list_room,
        &view,
    )
}

/// Beside a checkpoint to review from: who made it and when, the files
/// changed since, and the first hunk in the authorship colours.
fn checkpoint_preview(
    app: &App,
    checkpoint: &ae_history::CheckpointManifest,
    preview: &CheckpointPreview,
) -> Vec<PreviewLine> {
    let catalog = app.catalog();
    let kind = if checkpoint.automatic {
        tr!(catalog, "checkpoint-kind-automatic")
    } else {
        tr!(catalog, "checkpoint-kind-named")
    };
    let author = crate::app::format_author(catalog, &checkpoint.author);
    let when = ae_history::format_short_timestamp(checkpoint.created_at, ae_history::now_unix());
    let mut lines = vec![
        PreviewLine {
            left: vec![(kind, Tone::Dim)],
            right: Some((format!("{author} · {when}"), Tone::of(&checkpoint.author))),
            ..PreviewLine::default()
        },
        PreviewLine::default(),
    ];
    if preview.files.is_empty() {
        lines.push(PreviewLine::text(
            tr!(catalog, "review-preview-nothing"),
            Tone::Dim,
        ));
        return lines;
    }
    const FILES_SHOWN: usize = 5;
    for (file, added, removed) in preview.files.iter().take(FILES_SHOWN) {
        lines.push(PreviewLine {
            left: vec![(file.clone(), Tone::Plain)],
            right: Some((format!("+{added} -{removed}"), Tone::Dim)),
            ..PreviewLine::default()
        });
    }
    if preview.files.len() > FILES_SHOWN {
        lines.push(PreviewLine::text(
            tr!(catalog, "review-preview-more", "count" => preview.files.len() - FILES_SHOWN),
            Tone::Dim,
        ));
    }
    let Some(hunk) = &preview.first else {
        return lines;
    };
    lines.push(PreviewLine::default());
    lines.push(PreviewLine {
        left: vec![(
            tr!(
                catalog,
                "review-preview-hunk",
                "file" => hunk.file.clone(),
                "number" => hunk.number,
                "of" => hunk.of
            ),
            Tone::Dim,
        )],
        rule: true,
        ..PreviewLine::default()
    });
    let author = Tone::from(hunk.who);
    lines.push(PreviewLine::text(hunk.who.signed(&hunk.authors), author));
    let last = (hunk.before_start_line + hunk.before.lines().count())
        .max(hunk.after_start_line + hunk.after.lines().count());
    let width = last.to_string().len();
    let diff_line = |sign: &str, number: usize, text: &str, tone: Tone| PreviewLine {
        left: vec![
            (format!("{number:>width$} "), Tone::Dim),
            (format!("{sign} "), tone),
            (text.replace('\t', "    "), Tone::Plain),
        ],
        tint: Some(tone),
        ..PreviewLine::default()
    };
    for (i, text) in hunk.before.lines().enumerate() {
        lines.push(diff_line(
            "-",
            hunk.before_start_line + i,
            text,
            Tone::Removed,
        ));
    }
    let added = match hunk.who {
        Who::Agent => Tone::AddedByAi,
        who => Tone::from(who),
    };
    for (i, text) in hunk.after.lines().enumerate() {
        lines.push(diff_line("+", hunk.after_start_line + i, text, added));
    }
    lines
}

/// The values an option of the config screen can have. Over the screen's
/// own window, if it fits there: the file beside it, where the value
/// goes, stays as it was.
fn draw_config_picker(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    picker: &ConfigPicker,
) -> Option<Position> {
    let catalog = app.catalog();
    let option = app.config_options.get(picker.option)?;
    let row = |n: usize| {
        let Some(value) = picker.values.get(n) else {
            return ListRow::plain(String::new());
        };
        let marked = picker.marked.as_ref().map(|marked| match marked.get(n) {
            Some(true) => ("✓".to_string(), Tone::Added),
            _ => Default::default(),
        });
        let is_current = matches!(option.value(), OptionValue::Str(is) if is == value);
        let current = is_current.then(|| tr!(catalog, "config-current-value"));
        let about: Vec<String> = current
            .into_iter()
            .chain(app.about_value(option, value))
            .collect();
        ListRow {
            bar: marked,
            folder: (!about.is_empty()).then(|| about.join(" · ")),
            ..ListRow::plain(value.clone())
        }
    };
    let mut keys = vec![list_key(catalog, &UP_DOWN, "move")];
    let enter = [Key::enter()];
    if picker.marked.is_some() {
        keys.insert(0, list_key(catalog, &[Key::char(' ')], "mark"));
        keys.insert(0, list_key(catalog, &enter, "write"));
    } else {
        keys.insert(0, list_key(catalog, &enter, "choose"));
    }
    keys.push(list_key(catalog, &[Key::escape()], "close"));
    let count = picker.values.len();
    let view = ListView {
        title: app.option_label(option),
        query: None,
        placeholder: None,
        len: count,
        row: &row,
        place: Place::Selected(picker.selected),
        empty: None,
        message: app.status_message(),
        count: Some(count.to_string()),
        full_len: count,
        keys,
        does: app
            .config_picker_writes()
            .map(|(what, place)| Does::Writes(what, place)),
        preview: None,
    };
    let window = app
        .arrangement
        .visible_rects(app.last_window_area, app.small_screen)
        .into_iter()
        .find(|(id, _)| *id == app.active_window && app.zoomed.is_none())
        .map(|(_, rect)| rect)
        .filter(|rect| !list::is_small(*rect));
    let area = window.unwrap_or(area);
    list::draw(
        frame,
        area,
        app.theme(),
        app.margin_shapes(),
        &app.list_room,
        &view,
    )
}

/// The buffers, the windows or the lists: names to choose from.
fn draw_pick_list(frame: &mut Frame, area: Rect, app: &App, picked: &PickList) -> Option<Position> {
    let catalog = app.catalog();
    let (title, empty, enter) = match picked.kind {
        ListKind::Buffers => (
            tr!(catalog, "list-title-list-buffers"),
            tr!(catalog, "buffer-list-empty"),
            "open",
        ),
        ListKind::Windows => (
            tr!(catalog, "list-title-list-windows"),
            tr!(catalog, "window-list-empty"),
            "go",
        ),
        ListKind::Lists => (
            tr!(catalog, "list-title-list-lists"),
            tr!(catalog, "list-list-empty"),
            "open",
        ),
    };
    let row = |n: usize| {
        let Some(item) = picked.item(n) else {
            return ListRow::plain(String::new());
        };
        let modified = if item.modified { " [+]" } else { "" };
        ListRow {
            key: item.key.clone(),
            tone: if item.special { Tone::Dim } else { Tone::Plain },
            ..ListRow::plain(format!("{}{modified}", item.name))
        }
    };
    // Where the line is short, the keys at its end go first: `Tab` before
    // `Delete`.
    let mut keys = vec![
        list_key(catalog, &[Key::enter()], enter),
        list_key(catalog, &UP_DOWN, "move"),
    ];
    if picked.kind == ListKind::Buffers {
        keys.push(list_key(
            catalog,
            &[Key::new(KeyCode::Delete)],
            "close-buffer",
        ));
    }
    keys.push(list_key(catalog, &[Key::new(KeyCode::Tab)], "name"));
    keys.push(list_key(catalog, &[Key::escape()], "close"));
    let selected = picked.selected_item();
    let command = selected.and_then(|item| item.command.clone());
    let command = match picked.kind {
        // No command goes to a buffer by its name.
        ListKind::Buffers => None,
        ListKind::Windows | ListKind::Lists => Some(command.unwrap_or_default()),
    };
    let view = ListView {
        title,
        query: Some(&picked.query),
        placeholder: Some(tr!(catalog, "list-filter")),
        len: picked.len(),
        row: &row,
        place: Place::Selected(picked.selected),
        empty: Some(empty),
        message: app.status_message(),
        count: list_count(catalog, picked.len(), picked.total()),
        full_len: picked.total(),
        keys,
        does: command.map(Does::Command),
        preview: None,
    };
    list::draw(
        frame,
        area,
        app.theme(),
        app.margin_shapes(),
        &app.list_room,
        &view,
    )
}

/// The command palette (`* Space`, docs/keys.md §5.9). With an empty
/// search, a title row opens each section
/// (`Palette::section_title_at`) and the rows leave their area out, but
/// for the recent ones; with a search, there are no titles and each
/// row shows its area dim (`Palette::shows_area_at`). On the right,
/// each command shows its keys, or its command-line form when it has none
/// (`shortcut_label`); a destructive one takes the error colour, and a
/// `!` for where the colour doesn't stand out.
///
/// Once the command takes an argument there is nothing left to choose:
/// what is typed is the argument, over its signature
/// (docs/decisions/0013-linha-de-comando.md).
fn draw_palette(frame: &mut Frame, area: Rect, app: &App, palette: &Palette) -> Option<Position> {
    let catalog = app.catalog();
    let (title, enter) = match palette.purpose {
        PalettePurpose::Run => (tr!(catalog, "list-title-list-commands"), "run"),
        PalettePurpose::Explain => (tr!(catalog, "palette-explain-prompt"), "explain"),
    };
    let message = app.status_message();
    let close = list_key(catalog, &[Key::escape()], "close");
    if let Some((command_name, argument)) = palette.argument_state() {
        let view = ListView {
            title,
            query: Some(&format!("{command_name} {argument}")),
            placeholder: None,
            len: 0,
            row: &|_| ListRow::plain(String::new()),
            place: Place::Selected(0),
            empty: app.command_line_signature(),
            message,
            count: None,
            full_len: palette.total(),
            keys: vec![
                list_key(catalog, &[Key::enter()], "run"),
                list_key(catalog, &[Key::new(KeyCode::Tab)], "complete"),
                list_key(catalog, &UP_DOWN, "history"),
                close,
            ],
            does: Some(Does::Command(
                format!("{command_name} {argument}").trim_end().to_string(),
            )),
            preview: None,
        };
        return list::draw(
            frame,
            area,
            app.theme(),
            app.margin_shapes(),
            &app.list_room,
            &view,
        );
    }

    let mut rows = Vec::new();
    let mut selected_row = 0;
    let mut shown = 0;
    for (position, entry) in palette.visible_entries().enumerate() {
        if let Some(title) = palette.section_title_at(position) {
            rows.push(PaletteRow::Title(title));
        }
        if position == palette.selected {
            selected_row = rows.len();
        }
        rows.push(PaletteRow::Entry(entry, palette.shows_area_at(position)));
        shown += 1;
    }
    let row = |n: usize| match &rows[n] {
        PaletteRow::Title(key) => ListRow {
            tone: Tone::Dim,
            ..ListRow::plain(catalog.get(key))
        },
        PaletteRow::Entry(entry, shows_area) => {
            let warning = if entry.destructive { "! " } else { "" };
            let description = with_aliases(&entry.description, &entry.aliases);
            let area = entry.group.as_ref().filter(|_| *shows_area).map(|group| {
                (
                    catalog.get(&format!("palette-group-{}", group.name)),
                    Tone::Dim,
                )
            });
            ListRow {
                key: Some(shortcut_label(entry)),
                area,
                tone: if entry.destructive {
                    Tone::Error
                } else {
                    Tone::Plain
                },
                ..ListRow::plain(format!("{warning}{description}"))
            }
        }
    };
    let command = match palette.purpose {
        PalettePurpose::Run => {
            let entry = palette.selected_entry();
            Some(entry.map(|entry| entry.name.clone()).unwrap_or_default())
        }
        // No command explains another.
        PalettePurpose::Explain => None,
    };
    let view = ListView {
        title,
        query: Some(&palette.query),
        placeholder: Some(tr!(catalog, "list-filter")),
        len: rows.len(),
        row: &row,
        place: Place::Selected(selected_row),
        empty: Some(tr!(catalog, "palette-empty")),
        message,
        count: list_count(catalog, shown, palette.total()),
        full_len: palette.total(),
        keys: vec![
            list_key(catalog, &[Key::enter()], enter),
            list_key(catalog, &UP_DOWN, "move"),
            list_key(catalog, &[Key::new(KeyCode::Tab)], "name"),
            close,
        ],
        does: command.map(Does::Command),
        preview: None,
    };
    list::draw(
        frame,
        area,
        app.theme(),
        app.margin_shapes(),
        &app.list_room,
        &view,
    )
}

/// One row of the palette's list: a section's title (a catalog key), or
/// a command and whether it shows its area (`Palette::shows_area_at`).
enum PaletteRow<'a> {
    Title(String),
    Entry(&'a CatalogEntry, bool),
}

/// Acrescenta os apelidos (`CatalogEntry::aliases`, docs/decisions/
/// 0013-linha-de-comando.md) à descrição de uma linha da paleta —
/// "descrição  ·  apelido1, apelido2" — nunca no lugar da descrição
/// (que já é como a linha identifica o comando pro usuário; a paleta
/// nunca mostra o nome técnico, `CatalogEntry::name`, direto). Sem
/// apelido, devolve `description` sem mudança.
fn with_aliases(description: &str, aliases: &[String]) -> String {
    if aliases.is_empty() {
        description.to_string()
    } else {
        format!("{description}  ·  {}", aliases.join(", "))
    }
}

/// How to reach a command of the catalog, for display: its keys, or
/// what to type on the command line (`> intro`) when it has none (see
/// `CatalogEntry::keys`). `Ctrl+` only on the first key
/// (`CatalogEntry::ctrl`): today every Ctrl shortcut is a single key.
fn shortcut_label(entry: &CatalogEntry) -> String {
    if entry.keys.is_empty() {
        return format!("{}{}", echo::COMMAND_LINE_PROMPT, entry.name);
    }
    keys_text(&entry.keys, entry.ctrl)
}

/// A sequence of keys as the lists and the answers write it. `ctrl`
/// says whether the first one takes Ctrl.
pub(crate) fn keys_text(keys: &[Key], ctrl: bool) -> String {
    ae_keys::keys_label(keys, ctrl)
}

pub(crate) fn key_text(key: Key, ctrl: bool) -> String {
    ae_keys::key_label(key, ctrl)
}

const fn rgb((r, g, b): ae_config::fossa::Rgb) -> Color {
    Color::Rgb(r, g, b)
}

/// The background every inactive window's text and gutter colors blend
/// toward (`dim_toward_background`): fossa's `bg`, which ae never
/// paints. docs/decisions/0015-windows.md, active-window-style
/// amendment.
const BACKGROUND: Color = rgb(fossa::BG);

/// Blends `color` toward [`BACKGROUND`], landing around 55-60% of its
/// normal distance from it — enough to read as dimmed while keeping
/// each scope's color distinct from every other (a linear blend
/// preserves relative differences, so syntax highlighting stays
/// legible in an inactive window, just quieter). Only blends
/// `Color::Rgb` — every color this dims is either resolved from the
/// theme (always `Rgb`, `ae_config::Theme::style` only ever stores
/// an `(u8, u8, u8)` triple) or one of this file's own `Rgb`
/// constants; a named or
/// indexed `Color` passes through unchanged — `dim_style`, below, is
/// what callers actually want when the color in hand might be one of
/// those, or none.
fn dim_toward_background(color: Color) -> Color {
    const FACTOR: f32 = 0.58;
    let Color::Rgb(r, g, b) = color else {
        return color;
    };
    let Color::Rgb(br, bg, bb) = BACKGROUND else {
        unreachable!("BACKGROUND is always Color::Rgb")
    };
    let blend = |c: u8, bg_c: u8| (bg_c as f32 + (c as f32 - bg_c as f32) * FACTOR).round() as u8;
    Color::Rgb(blend(r, br), blend(g, bg), blend(b, bb))
}

/// The background a scope lays faintly under a line: its own `bg` if it
/// has one, or its colour, this much of it, over `under` (or over the
/// terminal's). `None` for a scope with no colour.
pub(crate) fn faint_background(
    theme: &ae_config::Theme,
    scope: &str,
    under: Option<Color>,
    amount: f32,
) -> Option<Color> {
    let style = ui_scope_style(theme, scope);
    if style.bg.is_some() {
        return style.bg;
    }
    let (Some(Color::Rgb(r, g, b)), Color::Rgb(ur, ug, ub)) =
        (style.fg, under.unwrap_or(BACKGROUND))
    else {
        return None;
    };
    Some(rgb(fossa::blend((r, g, b), (ur, ug, ub), amount)))
}

/// Dims `style` for an inactive window: blends its foreground toward
/// the background when it's an explicit `Color::Rgb`
/// (`dim_toward_background`); otherwise — no foreground at all (a
/// theme with no `"text"` scope), or a named/indexed color
/// `dim_toward_background` can't blend — falls back to
/// `Modifier::DIM`, the same fallback tmux's own `window-style`/
/// `window-active-style` uses for a color it can't dim numerically.
fn dim_style(style: Style) -> Style {
    match style.fg {
        Some(Color::Rgb(r, g, b)) => style.fg(dim_toward_background(Color::Rgb(r, g, b))),
        _ => style.add_modifier(Modifier::DIM),
    }
}

/// The columns at the left of a window's text (docs/fossa.md, "The
/// margin"): the marker's and the change's only beside a file, and the
/// line numbers unless `line_numbers` turned them off.
#[derive(Clone, Copy)]
struct Gutter {
    /// How many digits the line numbers have.
    numbers: Option<usize>,
    marks: bool,
}

impl Gutter {
    fn of(app: &App, window_id: crate::window::WindowId) -> Self {
        let lines = app.document_for_window(window_id).len_lines().max(1);
        Gutter {
            numbers: app.config().line_numbers.then(|| number_width(lines)),
            marks: app.window_has_marks(window_id),
        }
    }

    /// The marker and a space, the number and a space, the change and a
    /// space.
    fn width(self) -> usize {
        let marks = if self.marks { 4 } else { 0 };
        marks + self.numbers.map_or(0, |digits| digits + 1)
    }
}

/// Draws the margin beside `rows`: each one's line, from 0, and whether
/// it is the first of that line.
fn draw_gutter(
    frame: &mut Frame,
    area: Rect,
    gutter: Gutter,
    app: &App,
    window_id: crate::window::WindowId,
    rows: &[(usize, bool)],
    dim: bool,
) {
    let theme = app.theme();
    let shapes = app.margin_shapes();
    let current = (window_id == app.active_window).then(|| cursor_line(app));
    let shade = |style: Style| if dim { dim_style(style) } else { style };
    let marks = app.marks_for_window(window_id);
    let line = |&(line, is_first): &(usize, bool)| {
        let marks = marks.get(&line).filter(|_| gutter.marks);
        let quiet = if current == Some(line) {
            QUIET_ON_CURSOR_LINE
        } else {
            "ui.margin"
        };
        let quiet = ui_scope_style(theme, quiet);
        let mut spans = Vec::new();
        if gutter.marks {
            let marker = marks.and_then(|marks| marks.marker).filter(|_| is_first);
            spans.push(match marker {
                Some(marker @ Marker::Review(who)) => {
                    let style = shade(ui_scope_style(theme, who.scope()));
                    Span::styled(format!("{} ", shapes.marker(marker)), style)
                }
                None => Span::raw("  "),
            });
        }
        if let Some(digits) = gutter.numbers {
            let (number, style) = if !is_first {
                ("↪".to_string(), quiet)
            } else if current == Some(line) {
                let style = ui_scope_style(theme, "ui.margin.current");
                ((line + 1).to_string(), style)
            } else {
                ((line + 1).to_string(), quiet)
            };
            spans.push(Span::styled(format!("{number:>digits$} "), shade(style)));
        }
        let change = marks.and_then(|marks| marks.change);
        // What is gone was before the line's first row.
        let change = change.filter(|change| is_first || matches!(change, Change::Changed(_)));
        if let Some(change) = change {
            let (Change::Changed(who) | Change::DeletedBefore(who)) = change;
            let style = match who {
                Who::External => quiet,
                who => ui_scope_style(theme, who.scope()),
            };
            spans.push(Span::styled(shapes.change(change), shade(style)));
        }
        Line::from(spans)
    };
    let lines: Vec<Line> = rows.iter().map(line).collect();
    frame.render_widget(Paragraph::new(lines), area);
}

/// The line of the active window's cursor, from 0.
fn cursor_line(app: &App) -> usize {
    app.document().cursor_position(app.cursor()).line
}

/// What is quiet on the cursor's line, in place of `ui.margin`: that
/// isn't readable enough on the line's background (docs/fossa.md, "The
/// margin").
const QUIET_ON_CURSOR_LINE: &str = "ui.label";

/// The faint background of the active window's cursor line, and at its
/// end, if it fits, who changed it. Where something already has a
/// background, as a selection does, that one stays. `gutter_rows` is
/// what each row in `text_area` shows.
fn draw_cursor_line(
    frame: &mut Frame,
    app: &App,
    text_area: Rect,
    content_area: Rect,
    gutter_rows: &[(usize, bool)],
) {
    // On a tiny screen the layout can go past it.
    let screen = frame.area();
    let text_area = text_area.intersection(screen);
    let content_area = content_area.intersection(screen);
    let line = cursor_line(app);
    let rows = |n: &usize| gutter_rows[*n].0 == line;
    let height = usize::from(text_area.height);
    let rows: Vec<u16> = (0..gutter_rows.len().min(height))
        .filter(rows)
        .map(|n| n as u16)
        .collect();
    let window = app.active_window;
    let buffer = frame.buffer_mut();
    if let Some(&first) = rows.first().filter(|n| gutter_rows[usize::from(**n)].1) {
        draw_line_label(buffer, app, line, content_area, content_area.y + first);
    }
    let boxed = app.arrangement.floating(window).is_some() && !app.small_screen;
    let under = if boxed && app.zoomed != Some(window) {
        list::Palette::new(app.theme()).base.bg
    } else {
        None
    };
    let Some(tint) = faint_background(
        app.theme(),
        "ui.cursor.line",
        under,
        fossa::CURSOR_LINE_TINT,
    ) else {
        return;
    };
    for y in rows.into_iter().map(|row| text_area.y + row) {
        for x in text_area.left()..text_area.right() {
            let cell = &mut buffer[(x, y)];
            if cell.bg == under.unwrap_or(Color::Reset) {
                cell.set_bg(tint);
            }
        }
    }
}

/// "◆ claude-code · session a1b2 · 4 min ago · ● not reviewed" at the
/// right end of row `y`, when all of it fits two columns away from the
/// text.
fn draw_line_label(
    buffer: &mut ratatui::buffer::Buffer,
    app: &App,
    line: usize,
    content: Rect,
    y: u16,
) {
    use unicode_width::UnicodeWidthStr;
    const GAP: usize = 2;
    let Some(label) = app.line_label(line) else {
        return;
    };
    let who = ui_scope_style(app.theme(), label.who.scope());
    let rest = ui_scope_style(app.theme(), QUIET_ON_CURSOR_LINE);
    let mut pieces = vec![(label.who.signed(&label.name), who)];
    pieces.extend(label.about.into_iter().map(|about| (about, rest)));
    if label.to_review {
        let marker = app.margin_shapes().marker(Marker::Review(label.who));
        let text = tr!(app.catalog(), "line-label-to-review");
        pieces.push((format!("{marker} {text}"), who));
    }
    let width: usize = pieces.iter().map(|(text, _)| text.width()).sum();
    let width = width + (pieces.len() - 1) * " · ".width();

    let is_used = |x: &u16| buffer[(*x, y)].symbol().trim() != "";
    let text_end = (content.left()..content.right())
        .rev()
        .find(is_used)
        .map_or(0, |x| {
            usize::from(x - content.x) + buffer[(x, y)].symbol().width()
        });
    // Past the end of the text there may be spaces, and the cursor.
    let document = app.document();
    let start = document.line_start_offset(line);
    let length = document
        .line(line)
        .trim_end_matches(['\n', '\r'])
        .chars()
        .count();
    let line_width = document.visual_width_between(start, start + length);
    let text_end = text_end.max(line_width.saturating_sub(app.scroll_left()) + 1);
    let Some(at) = usize::from(content.width).checked_sub(width) else {
        return;
    };
    if at < text_end + GAP {
        return;
    }
    let mut x = content.x + at as u16;
    for (n, (text, style)) in pieces.iter().enumerate() {
        for (text, style) in [
            (if n > 0 { " · " } else { "" }, &rest),
            (text.as_str(), style),
        ] {
            list::put(
                buffer,
                x,
                y,
                text,
                content.right().saturating_sub(x),
                *style,
            );
            x += text.width() as u16;
        }
    }
}

/// The "~" on every row past the buffer's only line, while the start
/// screen shows (docs/keys.md, "Start screen") — right-aligned in a
/// column `width` wide, like the line numbers, and in their colour.
fn draw_empty_line_tildes(frame: &mut Frame, area: Rect, width: usize, style: Style) {
    if area.height <= 1 || area.width == 0 {
        return;
    }
    let lines: Vec<Line> = (1..area.height)
        .map(|_| Line::from(format!("{:>width$}", "~")))
        .collect();
    let rows = Rect {
        y: area.y + 1,
        height: area.height - 1,
        width: area.width.min(width as u16),
        ..area
    };
    frame.render_widget(Paragraph::new(lines).style(style), rows);
}

fn draw_content(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    window_id: crate::window::WindowId,
    rows: &[crate::wrap::VisualRow],
    dim: bool,
) -> Option<ComposedRows> {
    let document = app.document_for_window(window_id);
    // Cursor and selection only ever show in the active window
    // (docs/decisions/0015-windows.md, active-window-style
    // amendment) — a window that lost focus mid-selection (no `Esc`,
    // just `Ctrl+w <direction>`) keeps a live `selection_anchor` on
    // its own `Cursor`, so this has to be an explicit `None` here,
    // not just "nothing else sets it".
    // Every selection and every secondary cursor on screen — the
    // primary's head is the terminal's own cursor
    // (docs/decisions/0018-multiple-selections.md §5).
    let selection = if dim || rows.is_empty() {
        Vec::new()
    } else {
        let first_line = rows[0].logical_line;
        let last_line = rows[rows.len() - 1].logical_line;
        let from = document.line_start_offset(first_line);
        let to = document.line_start_offset(last_line) + document.line(last_line).chars().count();
        selection_marks(app.cursors_for_window(window_id), from, to)
    };
    let selection = selection.as_slice();
    // Uma consulta só, cobrindo a tela inteira (item 2 do roadmap da
    // ADR 0010: "destaque só das linhas visíveis") — nunca uma por
    // linha, e nunca o arquivo inteiro.
    let highlights = if app.config().syntax && !rows.is_empty() {
        let source = document.full_text();
        let first_line = rows[0].logical_line;
        let last_line = rows[rows.len() - 1].logical_line;
        let start_byte = document.line_to_byte(first_line) as u32;
        let end_byte = if last_line + 1 >= document.len_lines() {
            document.len_bytes() as u32
        } else {
            document.line_to_byte(last_line + 1) as u32
        };
        app.highlighter_for_window(window_id)
            .highlights(&source, start_byte..end_byte)
    } else {
        Vec::new()
    };

    // The replace preview (docs/decisions/0017-search-and-replace.md
    // §4) — only the matches touching what's on screen, and only in
    // the active window (`replace_marks_for_window` decides).
    let marks = if !rows.is_empty() {
        let first_line = rows[0].logical_line;
        let last_line = rows[rows.len() - 1].logical_line;
        let from = document.line_start_offset(first_line);
        let to = document.line_start_offset(last_line) + document.line(last_line).chars().count();
        app.replace_marks_for_window(window_id, from, to)
    } else {
        Vec::new()
    };

    if !marks.is_empty() && app.effective_wrap_for_window(window_id) {
        let composed = composed_preview_rows(
            app,
            window_id,
            rows,
            &highlights,
            selection,
            &marks,
            area.width as usize,
            area.height as usize,
            dim,
        );
        frame.render_widget(Paragraph::new(composed.lines.clone()), area);
        return Some(composed);
    }

    let lines: Vec<Line> = rows
        .iter()
        .map(|row| render_visual_row(app, window_id, row, &highlights, selection, &marks, dim))
        .collect();
    frame.render_widget(
        Paragraph::new(lines).scroll((0, app.scroll_left_for_window(window_id) as u16)),
        area,
    );
    None
}

/// Desenha uma linha visual — o trecho (`row.segment`) da linha
/// lógica, com destaque de sintaxe e seleção
/// (`styled_line`, já genérico sobre "um trecho de texto com sua
/// posição global", não sabe se é uma linha inteira ou um segmento
/// de uma quebra — `dim` just passes straight through to it), mais a
/// indentação preservada (docs/decisions/0011-quebra-de-linha.md §2)
/// na frente de toda continuação.
fn render_visual_row(
    app: &App,
    window_id: crate::window::WindowId,
    row: &crate::wrap::VisualRow,
    highlights: &[ae_syntax::HighlightSpan],
    selection: &[SelectionMark],
    marks: &[PreviewMark],
    dim: bool,
) -> Line<'static> {
    let document = app.document_for_window(window_id);
    let line_text = document.line(row.logical_line);
    let line_len_chars = line_text.chars().count();
    let seg = row.segment;
    let seg_text: String = line_text
        .chars()
        .skip(seg.start_char)
        .take(seg.end_char - seg.start_char)
        .collect();

    let line_start_char = document.line_start_offset(row.logical_line);
    let line_start_byte = document.line_to_byte(row.logical_line);
    let seg_start_char = line_start_char + seg.start_char;
    let seg_start_byte = line_start_byte + crate::app::char_to_byte_in(&line_text, seg.start_char);
    drop(line_text);

    let painted = app.painted_for_window(window_id);
    let first = painted.partition_point(|piece| piece.to <= seg_start_char);
    let last = painted.partition_point(|piece| piece.from < line_start_char + seg.end_char);
    let mut painted = painted[first..last.max(first)].to_vec();
    if window_id == app.active_window && row.logical_line == cursor_line(app) {
        for piece in &mut painted {
            if piece.scope == "ui.margin" {
                piece.scope = QUIET_ON_CURSOR_LINE;
            }
        }
    }
    let mut line = styled_line(
        seg_text,
        seg_start_char,
        seg_start_byte,
        highlights,
        &painted,
        app.theme(),
        selection,
        seg.end_char == line_len_chars,
        dim,
    );
    if !marks.is_empty() {
        line = apply_preview_marks(
            line,
            seg_start_char,
            line_start_char + seg.end_char,
            seg.end_char == line_len_chars,
            marks,
            app.theme(),
        );
    }
    if !seg.is_first && seg.indent_cols > 0 {
        line.spans.insert(0, Span::raw(" ".repeat(seg.indent_cols)));
    }
    if seg.end_char == line_len_chars
        && let Some(value) = app.evaluated_note_for(window_id, row.logical_line)
    {
        let style = dim_style(resolved_style(app.theme(), None, false));
        line.spans.push(Span::styled(evaluated_note(value), style));
    }
    line
}

/// How `,`'s value reads after its line: `  ⇒ value`, on one line and
/// cut short past [`EVALUATED_NOTE_WIDTH`]: the whole of it is in the
/// echo area, or in `*ashilla*`.
fn evaluated_note(value: &str) -> String {
    let one_line = value.replace('\n', " ");
    let mut note = String::from("  ⇒ ");
    let mut width = 0;
    for c in one_line.chars() {
        width += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if width > EVALUATED_NOTE_WIDTH {
            note.push('…');
            return note;
        }
        note.push(c);
    }
    note
}

/// The most columns `,`'s note takes after its line.
const EVALUATED_NOTE_WIDTH: usize = 60;

/// O estilo ratatui de um escopo de destaque (`None` = texto normal)
/// — sempre a partir do escopo `"text"` do tema: cor ausente (ex.:
/// `heading`/`link`, que só mudam negrito/sublinhado) herda a cor
/// normal do texto. A theme with no `"text"` scope at all
/// (`Theme::style` then returns `Style::default()`, no color) can
/// still end up with none, though — which is exactly why `dim`
/// (docs/decisions/0015-windows.md, active-window-style amendment)
/// goes through `dim_style`, not `dim_toward_background` directly:
/// it still dims an inactive window via `Modifier::DIM` even then,
/// not only when there's an RGB color to blend.
fn resolved_style(theme: &ae_config::Theme, scope_key: Option<&str>, dim: bool) -> Style {
    let text = theme.style("text");
    let scope = scope_key.map(|key| theme.style(key)).unwrap_or_default();

    let mut style = Style::default();
    if let Some((r, g, b)) = scope.fg.or(text.fg) {
        style = style.fg(Color::Rgb(r, g, b));
    }
    if text.bold || scope.bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    if text.italic || scope.italic {
        style = style.add_modifier(Modifier::ITALIC);
    }
    if text.underline || scope.underline {
        style = style.add_modifier(Modifier::UNDERLINED);
    }
    if text.reverse || scope.reverse {
        style = style.add_modifier(Modifier::REVERSED);
    }
    if dim {
        style = dim_style(style);
    }
    style
}

/// What a [`SelectionMark`] draws, lowest priority first: where marks
/// overlap, the later kind wins (docs/decisions/0018-multiple-selections.md
/// §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SelectionKind {
    /// Any selection but the primary's — `ui.selection.secondary`.
    Secondary,
    /// The primary's selection — `ui.selection`.
    Primary,
    /// The cell at a secondary cursor's head — `ui.cursor.secondary`.
    Cursor,
}

impl SelectionKind {
    fn scope(self) -> &'static str {
        match self {
            SelectionKind::Secondary => "ui.selection.secondary",
            SelectionKind::Primary => "ui.selection",
            SelectionKind::Cursor => "ui.cursor.secondary",
        }
    }
}

/// A character range (document offsets) drawn as a selection or a
/// secondary cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SelectionMark {
    start: usize,
    end: usize,
    kind: SelectionKind,
}

/// The selections and secondary cursors of `cursors` that touch
/// `from..=to` — found by binary search, since the ranges are sorted
/// and disjoint, so a frame only looks at what's visible.
fn selection_marks(cursors: &ae_text::Cursors, from: usize, to: usize) -> Vec<SelectionMark> {
    let bounds = |range: &ae_text::Cursor| match range.selection_anchor {
        Some(anchor) => (anchor.min(range.position), anchor.max(range.position)),
        None => (range.position, range.position),
    };
    let ranges = cursors.ranges();
    let first = ranges.partition_point(|range| bounds(range).1 < from);
    let mut marks = Vec::new();
    for (index, range) in ranges.iter().enumerate().skip(first) {
        let (start, end) = bounds(range);
        if start > to {
            break;
        }
        let is_primary = index == cursors.primary_index();
        if start < end {
            marks.push(SelectionMark {
                start,
                end,
                kind: if is_primary {
                    SelectionKind::Primary
                } else {
                    SelectionKind::Secondary
                },
            });
        }
        if !is_primary {
            marks.push(SelectionMark {
                start: range.position,
                end: range.position + 1,
                kind: SelectionKind::Cursor,
            });
        }
    }
    marks
}

/// Builds a line from syntax highlighting and selections — each
/// selection mark's `ui.*` style laid over the syntax's
/// (docs/decisions/0018-multiple-selections.md §5): in fossa its `fg`
/// takes the colour's place, and the weight stays (docs/fossa.md, "The
/// code").
/// `line_start_char`/`line_start_byte` are where `text` starts in the
/// document, in the two units the layers use (selections in
/// characters, highlights in bytes). `ends_line`: `text` runs to the
/// end of its logical line, so a secondary cursor sitting there (past
/// the last character) is drawn as one extra cell.
#[allow(clippy::too_many_arguments)]
fn styled_line(
    text: String,
    line_start_char: usize,
    line_start_byte: usize,
    highlights: &[ae_syntax::HighlightSpan],
    painted: &[PaintedPiece],
    theme: &ae_config::Theme,
    selection: &[SelectionMark],
    ends_line: bool,
    dim: bool,
) -> Line<'static> {
    let line_len_chars = text.chars().count();
    let line_end_char = line_start_char + line_len_chars;
    let trailing_cursor = ends_line
        && selection
            .iter()
            .any(|mark| mark.kind == SelectionKind::Cursor && mark.start == line_end_char);
    let line_len_bytes = text.len();
    if line_len_bytes == 0 {
        let mut line = Line::styled(text, resolved_style(theme, None, dim));
        if trailing_cursor {
            line.spans.push(Span::styled(
                " ",
                ui_scope_style(theme, SelectionKind::Cursor.scope()),
            ));
        }
        return line;
    }
    let line_end_byte = line_start_byte + line_len_bytes;

    // Pontos de corte (bytes locais à linha): início/fim de cada
    // destaque que toca esta linha, mais início/fim de cada seleção
    // que tocar. Os escopos nunca se sobrepõem (cada `highlights.scm`
    // deste crate cobre nós-folha disjuntos — ver ae-syntax), então
    // basta achar, pra cada sub-trecho, o único destaque que o cobre.
    let mut cuts = vec![0usize, line_len_bytes];
    let mut scoped: Vec<(usize, usize, ae_syntax::Scope)> = Vec::new();
    for h in highlights {
        let (hs, he) = (h.start_byte as usize, h.end_byte as usize);
        if hs < line_end_byte && he > line_start_byte {
            let local_start = hs.saturating_sub(line_start_byte).min(line_len_bytes);
            let local_end = he.saturating_sub(line_start_byte).min(line_len_bytes);
            if local_start < local_end {
                cuts.push(local_start);
                cuts.push(local_end);
                scoped.push((local_start, local_end, h.scope));
            }
        }
    }

    let char_byte = |n: usize| {
        text.char_indices()
            .nth(n)
            .map(|(byte, _)| byte)
            .unwrap_or(line_len_bytes)
    };
    let mut colours: Vec<(usize, usize, Style)> = Vec::new();
    for piece in painted {
        let local = |at: usize| char_byte(at.saturating_sub(line_start_char));
        let (start, end) = (local(piece.from), local(piece.to));
        if start < end {
            cuts.push(start);
            cuts.push(end);
            let mut style = ui_scope_style(theme, piece.scope);
            style.bg = None;
            if piece.bold {
                style = style.add_modifier(Modifier::BOLD);
            }
            let style = if dim { dim_style(style) } else { style };
            colours.push((start, end, style));
        }
    }
    let mut selected: Vec<(usize, usize, SelectionKind)> = Vec::new();
    for mark in selection {
        if mark.end <= line_start_char || mark.start >= line_end_char {
            continue;
        }
        let local_start = mark
            .start
            .saturating_sub(line_start_char)
            .min(line_len_chars);
        let local_end = mark.end.saturating_sub(line_start_char).min(line_len_chars);
        let (start, end) = (char_byte(local_start), char_byte(local_end));
        if start < end {
            cuts.push(start);
            cuts.push(end);
            selected.push((start, end, mark.kind));
        }
    }

    cuts.sort_unstable();
    cuts.dedup();

    let mut spans = Vec::new();
    for window in cuts.windows(2) {
        let (start, end) = (window[0], window[1]);
        let Some(chunk) = text.get(start..end).filter(|c| !c.is_empty()) else {
            continue;
        };
        let scope = scoped
            .iter()
            .find(|(s, e, _)| *s <= start && end <= *e)
            .map(|(.., scope)| scope.key());
        let mut style = resolved_style(theme, scope, dim);
        if let Some((.., colour)) = colours.iter().find(|(s, e, _)| *s <= start && end <= *e) {
            style = style.patch(*colour);
        }
        if let Some(kind) = selected
            .iter()
            .filter(|(s, e, _)| *s <= start && end <= *e)
            .map(|&(.., kind)| kind)
            .max()
        {
            let mut over = ui_scope_style(theme, kind.scope());
            // An inactive window's marked text is as quiet as the rest.
            if dim && kind != SelectionKind::Cursor && over.fg.is_some() {
                over = dim_style(over);
            }
            style = style.patch(over);
        }
        spans.push(Span::styled(chunk.to_string(), style));
    }
    if trailing_cursor {
        spans.push(Span::styled(
            " ",
            ui_scope_style(theme, SelectionKind::Cursor.scope()),
        ));
    }
    Line::from(spans)
}

/// A `ui.*` theme scope as a ratatui style to lay **over** the text's
/// own (syntax) style — only what the scope declares, nothing
/// inherited from `"text"`, unlike [`resolved_style`].
pub(crate) fn ui_scope_style(theme: &ae_config::Theme, key: &str) -> Style {
    let scope = theme.style(key);
    let mut style = Style::default();
    if let Some((r, g, b)) = scope.fg {
        style = style.fg(Color::Rgb(r, g, b));
    }
    if let Some((r, g, b)) = scope.bg {
        style = style.bg(Color::Rgb(r, g, b));
    }
    if scope.bold {
        style = style.add_modifier(Modifier::BOLD);
    }
    if scope.italic {
        style = style.add_modifier(Modifier::ITALIC);
    }
    if scope.underline {
        style = style.add_modifier(Modifier::UNDERLINED);
    }
    if scope.reverse {
        style = style.add_modifier(Modifier::REVERSED);
    }
    style
}

/// How replacement text is shown inline: a line break as `⏎`, so a
/// replacement with `\n` stays inside its logical line instead of
/// inventing a line the document doesn't have yet (§4).
fn preview_text(text: &str) -> String {
    text.chars()
        .filter(|c| *c != '\r')
        .map(|c| if c == '\n' { '⏎' } else { c })
        .collect()
}

/// One drawn character of a row under the replace preview: its style,
/// and where it came from in the document — `None` for inserted
/// (replacement) text, which has no position there.
type PreviewCell = (char, Style, Option<usize>);

/// Draws the replace preview over one visual row (docs/decisions/
/// 0017-search-and-replace.md §4), on top of the row's syntax and
/// selection styles: a pending match's old text struck through and
/// dim with the new text right after it (`ui.replace.new`), the
/// current match in `ui.replace.current`; in the confirm step an
/// accepted match shows only the new text, a skipped one only the
/// old. `seg_start..seg_end` are the row's characters in the
/// document; new text is inserted where its match ends, and at
/// `seg_end` only on the line's last row (`at_line_end`) — otherwise
/// the next row starts there and draws it. Display only. With wrap
/// off the row may grow past the window's edge, like any long line;
/// with wrap on, [`composed_preview_rows`] wraps the composed line
/// instead of calling this per row.
fn apply_preview_marks(
    line: Line<'static>,
    seg_start: usize,
    seg_end: usize,
    at_line_end: bool,
    marks: &[PreviewMark],
    theme: &ae_config::Theme,
) -> Line<'static> {
    if !marks.iter().any(|m| mark_touches(m, seg_start, seg_end)) {
        return line;
    }
    cells_to_line(&preview_cells(
        &line,
        seg_start,
        seg_end,
        at_line_end,
        marks,
        theme,
    ))
}

/// Whether `mark` shows anything in the characters `start..end` (its
/// new text included, drawn where it ends).
fn mark_touches(mark: &PreviewMark, start: usize, end: usize) -> bool {
    mark.from < end.max(start + 1) && mark.to >= start
}

/// The cells [`apply_preview_marks`] draws, before they become spans.
fn preview_cells(
    line: &Line<'static>,
    seg_start: usize,
    seg_end: usize,
    at_line_end: bool,
    marks: &[PreviewMark],
    theme: &ae_config::Theme,
) -> Vec<PreviewCell> {
    let new_style = ui_scope_style(theme, "ui.replace.new");
    let current_style = ui_scope_style(theme, "ui.replace.current");
    let cells: Vec<(char, Style)> = line
        .spans
        .iter()
        .flat_map(|span| span.content.chars().map(move |c| (c, span.style)))
        .collect();

    let mut out: Vec<PreviewCell> = Vec::with_capacity(cells.len());
    for i in 0..=cells.len() {
        let pos = seg_start + i;
        if pos < seg_end || at_line_end {
            for mark in marks
                .iter()
                .filter(|m| m.to == pos && matches!(m.kind, MarkKind::Pending | MarkKind::Accepted))
            {
                let style = if mark.current {
                    // Still the colour of new text, on the match.
                    current_style.patch(new_style)
                } else {
                    new_style
                };
                out.extend(preview_text(&mark.text).chars().map(|c| (c, style, None)));
            }
        }
        let Some(&(c, base)) = cells.get(i) else {
            break;
        };
        let style = match marks.iter().find(|m| m.from <= pos && pos < m.to) {
            None => Some(base),
            Some(mark) => match mark.kind {
                MarkKind::Highlight if mark.current => Some(base.patch(current_style)),
                MarkKind::Highlight => Some(base.add_modifier(Modifier::UNDERLINED)),
                MarkKind::Pending => {
                    let struck = base.add_modifier(Modifier::CROSSED_OUT | Modifier::DIM);
                    // A deletion has no new text to carry the "current"
                    // style, so the old text does.
                    Some(if mark.current && mark.text.is_empty() {
                        struck.patch(current_style)
                    } else {
                        struck
                    })
                }
                MarkKind::Accepted => None,
                MarkKind::Skipped if mark.current => Some(base.patch(current_style)),
                MarkKind::Skipped => Some(base),
            },
        };
        if let Some(style) = style {
            out.push((c, style, Some(pos)));
        }
    }
    out
}

/// Cells back into spans, one per run of the same style.
fn cells_to_line(cells: &[PreviewCell]) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for &(c, style, _) in cells {
        match spans.last_mut() {
            Some(last) if last.style == style => last.content.to_mut().push(c),
            _ => spans.push(Span::styled(c.to_string(), style)),
        }
    }
    Line::from(spans)
}

/// The rows of a window drawn under the replace preview when wrap is
/// on (docs/decisions/0017-search-and-replace.md §4): every logical
/// line a mark touches is composed whole — old text struck through,
/// new text after it — and the composed text is wrapped with the same
/// `wrap_line` as any other line, so nothing the replacement adds is
/// clipped at the window's edge. Lines no mark touches keep their own
/// rows. Display only: the window's scroll and the cursor's movement
/// still follow the real text; when the composed rows push the
/// cursor (the confirm step's current match) past the bottom, the top
/// rows are dropped so it stays in view.
struct ComposedRows {
    /// `(logical line, is the line's first row)` per row, for the gutter.
    gutter: Vec<(usize, bool)>,
    lines: Vec<Line<'static>>,
    /// Where the document cursor falls, `(column, row)`, if on screen.
    cursor: Option<(usize, usize)>,
}

#[allow(clippy::too_many_arguments)]
fn composed_preview_rows(
    app: &App,
    window_id: crate::window::WindowId,
    rows: &[crate::wrap::VisualRow],
    highlights: &[ae_syntax::HighlightSpan],
    selection: &[SelectionMark],
    marks: &[PreviewMark],
    width: usize,
    height: usize,
    dim: bool,
) -> ComposedRows {
    use unicode_width::UnicodeWidthStr;

    let document = app.document_for_window(window_id);
    let markdown = crate::wrap::is_markdown(document.path());
    let cursor_position = app.cursor_for_window(window_id).position;
    let mut gutter = Vec::new();
    let mut lines = Vec::new();
    let mut cursor = None;

    let mut index = 0;
    while index < rows.len() {
        let logical_line = rows[index].logical_line;
        let group_end = rows[index..]
            .iter()
            .position(|row| row.logical_line != logical_line)
            .map_or(rows.len(), |n| index + n);
        let group = &rows[index..group_end];
        index = group_end;

        let line_text = document.line(logical_line).into_owned();
        let line_len = line_text.chars().count();
        let line_start = document.line_start_offset(logical_line);
        let line_end = line_start + line_len;
        if !marks.iter().any(|m| mark_touches(m, line_start, line_end)) {
            for row in group {
                gutter.push((logical_line, row.segment.is_first));
                lines.push(render_visual_row(
                    app,
                    window_id,
                    row,
                    highlights,
                    selection,
                    &[],
                    dim,
                ));
            }
            continue;
        }

        let base = styled_line(
            line_text,
            line_start,
            document.line_to_byte(logical_line),
            highlights,
            &[],
            app.theme(),
            selection,
            true,
            dim,
        );
        let cells = preview_cells(&base, line_start, line_end, true, marks, app.theme());
        let composed: String = cells.iter().map(|&(c, ..)| c).collect();
        let segments = crate::wrap::wrap_line(&composed, width, markdown);
        // The top line may start scrolled past some of its own rows;
        // skip as many composed ones (never all of them).
        let skip = if gutter.is_empty() && !group[0].segment.is_first {
            let real = crate::wrap::segments_for_line(document, true, width, logical_line);
            real.iter()
                .position(|s| s.start_char == group[0].segment.start_char)
                .unwrap_or(0)
                .min(segments.len() - 1)
        } else {
            0
        };

        let cursor_cell = (line_start..=line_end).contains(&cursor_position).then(|| {
            cells
                .iter()
                .position(|&(.., src)| src == Some(cursor_position))
                .unwrap_or(cells.len())
        });
        let cursor_segment =
            cursor_cell.map(|cell| crate::wrap::segment_index_for_char(&segments, cell));

        for (n, segment) in segments.iter().enumerate().skip(skip) {
            if cursor_segment == Some(n) {
                let cell = cursor_cell.expect("set with cursor_segment");
                let before: String = composed
                    .chars()
                    .skip(segment.start_char)
                    .take(cell.saturating_sub(segment.start_char))
                    .collect();
                cursor = Some((
                    crate::wrap::screen_column(segment, before.width()),
                    lines.len(),
                ));
            }
            let mut line = cells_to_line(&cells[segment.start_char..segment.end_char]);
            if !segment.is_first && segment.indent_cols > 0 {
                line.spans
                    .insert(0, Span::raw(" ".repeat(segment.indent_cols)));
            }
            gutter.push((logical_line, segment.is_first));
            lines.push(line);
        }
    }

    // Keep the cursor's row on screen, then fit the window.
    if let Some((_, row)) = cursor.as_mut()
        && *row >= height
    {
        let drop = *row + 1 - height;
        gutter.drain(..drop);
        lines.drain(..drop);
        *row -= drop;
    }
    gutter.truncate(height);
    lines.truncate(height);
    ComposedRows {
        gutter,
        lines,
        cursor,
    }
}

pub(crate) fn replace_tone_style(theme: &ae_config::Theme, tone: ReplaceTone) -> Style {
    match tone {
        ReplaceTone::Count => Style::default(),
        ReplaceTone::Warning => ui_scope_style(theme, "ui.state.attention"),
        ReplaceTone::Error => ui_scope_style(theme, "ui.state.error"),
    }
}

/// The first line of the replace prompt, as plain text up to the end
/// of the focused field — what `place_replace_cursor` measures.
fn replace_fields_prefix(app: &App, up_to_focus: bool) -> String {
    let Some(prompt) = &app.replace_prompt else {
        return String::new();
    };
    let label = replace_prompt_label(app.catalog(), prompt.purpose);
    if !prompt.replaces() || (up_to_focus && prompt.field == ReplaceField::Search) {
        return format!("{}{label}  {}", echo::INDENT, prompt.search);
    }
    format!(
        "{}{label}  {}  →  {}",
        echo::INDENT,
        prompt.search,
        prompt.replacement
    )
}

/// The prompt's first word: what it does.
fn replace_prompt_label(
    catalog: &ae_translations::Catalog,
    purpose: crate::replace::PromptPurpose,
) -> String {
    use crate::replace::PromptPurpose as P;
    match purpose {
        P::Replace => tr!(catalog, "replace-prompt-label"),
        P::SelectMatches => tr!(catalog, "selections-prompt-select"),
        P::KeepMatching => tr!(catalog, "selections-prompt-keep"),
        P::RemoveMatching => tr!(catalog, "selections-prompt-remove"),
    }
}

/// The replace prompt in the echo area (docs/decisions/
/// 0017-search-and-replace.md §1/§4): the two fields and the count on
/// the first line; the options under it — each with the key that
/// toggles it, as the keymap has it now, and highlighted when on — or,
/// in the confirm step, the `[replace_step]` which-key hint.
pub(crate) fn replace_prompt_lines(app: &App, width: usize) -> Vec<Line<'static>> {
    use ae_keys::ReplaceAction as A;
    use unicode_width::UnicodeWidthStr;

    let Some(prompt) = &app.replace_prompt else {
        return Vec::new();
    };
    let catalog = app.catalog();
    let stepping = app.replace_stepping();
    let focused = Style::default().add_modifier(Modifier::BOLD);
    let field_style = |field: ReplaceField| {
        if !stepping && prompt.field == field {
            focused
        } else {
            Style::default()
        }
    };

    let label = replace_prompt_label(catalog, prompt.purpose);
    let mut first = vec![
        Span::raw(echo::INDENT),
        Span::styled(label, ui_scope_style(app.theme(), "ui.label")),
        Span::raw("  "),
        Span::styled(prompt.search.clone(), field_style(ReplaceField::Search)),
    ];
    if prompt.replaces() {
        first.push(Span::raw("  →  "));
        first.push(Span::styled(
            prompt.replacement.clone(),
            field_style(ReplaceField::Replacement),
        ));
    }
    if let Some((status, tone)) = app.replace_status() {
        let used = replace_fields_prefix(app, false).width();
        let gap = width.saturating_sub(used + status.width()).max(3);
        first.push(Span::raw(" ".repeat(gap)));
        first.push(Span::styled(status, replace_tone_style(app.theme(), tone)));
    }
    let mut lines = vec![Line::from(first)];

    if stepping {
        lines.extend(echo::which_key_lines(
            app,
            app.modal.replace_step_hint(catalog),
            width,
        ));
        return lines;
    }

    let case_mode = match prompt.case {
        ae_text::CaseMode::Smart => tr!(catalog, "replace-case-smart"),
        ae_text::CaseMode::Sensitive => tr!(catalog, "replace-case-sensitive"),
        ae_text::CaseMode::Insensitive => tr!(catalog, "replace-case-insensitive"),
    };
    let confirm_label = match (prompt.purpose, prompt.field) {
        (crate::replace::PromptPurpose::Replace, ReplaceField::Search) => {
            tr!(catalog, "replace-option-next-field")
        }
        (crate::replace::PromptPurpose::Replace, ReplaceField::Replacement) => {
            tr!(catalog, "replace-option-all")
        }
        (purpose, _) => replace_prompt_label(catalog, purpose),
    };
    let scope_count = app
        .replace_preview
        .as_ref()
        .and_then(|preview| preview.scopes.as_ref())
        .map_or(0, Vec::len);
    let scope_label = if scope_count > 1 {
        tr!(catalog, "replace-option-in-selections", "count" => scope_count)
    } else {
        tr!(catalog, "replace-option-in-selection")
    };
    let options = [
        (
            Some(A::ToggleRegex),
            tr!(catalog, "replace-option-regex"),
            prompt.regex,
        ),
        (
            Some(A::CycleCase),
            tr!(catalog, "replace-option-case", "mode" => case_mode),
            prompt.case != ae_text::CaseMode::Smart,
        ),
        (
            Some(A::ToggleWholeWord),
            tr!(catalog, "replace-option-word"),
            prompt.whole_word,
        ),
        (None, scope_label, scope_count > 0),
        (Some(A::Confirm), confirm_label, false),
        (
            prompt.replaces().then_some(A::Step),
            tr!(catalog, "replace-option-step"),
            false,
        ),
    ];
    let mut second: Vec<Span<'static>> = vec![Span::raw(echo::INDENT)];
    for (action, text, on) in options {
        // "in selection" has no key: it's shown only when it applies.
        let key = match action {
            Some(action) => match app.modal.replace_key(action) {
                Some(key) => Some(key),
                None => continue,
            },
            None if on => None,
            None => continue,
        };
        if second.len() > 1 {
            second.push(Span::raw("  "));
        }
        if let Some(key) = key {
            second.push(Span::styled(key_text(key, false), key_style(app.theme())));
            second.push(Span::raw(" "));
        }
        let style = if on {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            ui_scope_style(app.theme(), "ui.label")
        };
        second.push(Span::styled(text, style));
    }
    lines.push(Line::from(second));
    lines
}

/// The terminal cursor at the end of the focused field, on the
/// prompt's first line.
fn replace_cursor(echo_area: Rect, app: &App) -> Position {
    use unicode_width::UnicodeWidthStr;
    let text_width = replace_fields_prefix(app, true).width();
    let x = echo_area.x + (text_width as u16).min(echo_area.width.saturating_sub(1));
    Position { x, y: echo_area.y }
}

/// The answer to "what is this?" (docs/keys.md §5.16): its parts in a
/// row, the keys in the which-key's colour, on as many lines as it
/// takes. A part that doesn't fit goes to the next line whole, so a key
/// stays with its meaning; only one wider than the screen breaks.
pub(crate) fn answer_lines(
    theme: &ae_config::Theme,
    answer: &[AnswerPart],
    width: usize,
) -> Vec<Line<'static>> {
    const BETWEEN: &str = " · ";
    let length = |text: &str| text.chars().count();
    let mut lines: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    let mut used = 0;
    for part in answer {
        let space = usize::from(!part.keys.is_empty() && !part.text.is_empty());
        let part_width = length(&part.keys) + space + length(&part.text);
        if used > 0 {
            if used + length(BETWEEN) + part_width <= width {
                push_span(&mut lines, Span::raw(BETWEEN));
                used += length(BETWEEN);
            } else {
                lines.push(Vec::new());
                used = 0;
            }
        }
        let keys = key_style(theme);
        push_span(&mut lines, Span::styled(part.keys.clone(), keys));
        used += length(&part.keys);
        for (i, word) in part.text.split(' ').enumerate() {
            if i > 0 || space > 0 {
                if used + 1 + length(word) > width {
                    lines.push(Vec::new());
                    used = 0;
                } else {
                    push_span(&mut lines, Span::raw(" "));
                    used += 1;
                }
            }
            push_span(&mut lines, Span::raw(word.to_string()));
            used += length(word);
        }
    }
    lines.into_iter().map(Line::from).collect()
}

fn push_span(lines: &mut [Vec<Span<'static>>], span: Span<'static>) {
    if let Some(line) = lines.last_mut() {
        line.push(span);
    }
}

/// A key in a hint, as in the lists.
pub(crate) fn key_style(theme: &ae_config::Theme) -> Style {
    ui_scope_style(theme, "ui.list.key")
}

/// Corta `s` pela esquerda para caber em `max_width` caracteres, marcando
/// o corte com "…". Usa contagem de caracteres, não largura visual — o
/// caminho de um arquivo é, na prática, quase sempre ASCII.
pub(crate) fn truncate_left(s: &str, max_width: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_width {
        return s.to_string();
    }
    if max_width == 0 {
        return String::new();
    }
    if max_width == 1 {
        return "…".to_string();
    }
    let start = chars.len() - (max_width - 1);
    std::iter::once('…')
        .chain(chars[start..].iter().copied())
        .collect()
}

/// Where the terminal's cursor goes: na linha visual onde o cursor do
/// documento cai — `rows` (a mesma lista que `draw_gutter`/
/// `draw_content` acabaram de desenhar) já diz em que linha da tela
/// cada linha visual está; só falta achar qual delas é a do cursor e
/// a coluna de tela dentro dela (`wrap::screen_column`, que soma a
/// indentação de volta numa continuação).
fn text_cursor(content_area: Rect, app: &App, rows: &[crate::wrap::VisualRow]) -> Option<Position> {
    let position = app.document().cursor_position(app.cursor());
    let cursor_global = app.cursor().position;
    let line_start = app.document().line_start_offset(position.line);
    let local_char = cursor_global - line_start;

    let wrap = app.effective_wrap();
    let segments = crate::wrap::segments_for_line(
        app.document(),
        wrap,
        content_area.width as usize,
        position.line,
    );
    let target_idx = crate::wrap::segment_index_for_char(&segments, local_char);
    let target_start_char = segments[target_idx].start_char;

    // Fora da janela visível — não deveria acontecer,
    // `App::ensure_cursor_visible` já corrige isso antes de
    // `rows` ser calculado, mas não há cursor pra desenhar se
    // acontecer mesmo assim.
    let row_index = rows.iter().position(|row| {
        row.logical_line == position.line && row.segment.start_char == target_start_char
    })?;

    let seg = rows[row_index].segment;
    let local_visual = app
        .document()
        .visual_width_between(line_start + seg.start_char, cursor_global);
    let screen_col = crate::wrap::screen_column(&seg, local_visual);
    let scroll_left = app.scroll_left();

    let within_col =
        screen_col >= scroll_left && screen_col - scroll_left < content_area.width as usize;
    within_col.then(|| Position {
        x: content_area.x + (screen_col - scroll_left) as u16,
        y: content_area.y + row_index as u16,
    })
}

fn number_width(n: usize) -> usize {
    n.to_string().len()
}

/// The digits of the window labels, 3 cells wide and 5 tall, drawn
/// doubled across (6 × 5) so they read as square.
const LABEL_DIGITS: [[&str; 5]; 10] = [
    ["###", "# #", "# #", "# #", "###"],
    ["  #", "  #", "  #", "  #", "  #"],
    ["###", "  #", "###", "#  ", "###"],
    ["###", "  #", "###", "  #", "###"],
    ["# #", "# #", "###", "  #", "  #"],
    ["###", "#  ", "###", "  #", "###"],
    ["###", "#  ", "###", "# #", "###"],
    ["###", "  #", "  #", "  #", "  #"],
    ["###", "# #", "###", "# #", "###"],
    ["###", "# #", "###", "  #", "###"],
];

/// A window's label: the 6×5 digit plus one cell of margin on every
/// side.
const LABEL_BOX: (u16, u16) = (8, 7);

/// The largest part of `area` that nothing in `above` covers, one the
/// label's box fits in before any other. `None` if they cover all of it.
fn largest_uncovered(area: Rect, above: impl Iterator<Item = Rect>) -> Option<Rect> {
    let mut free = vec![area];
    for cover in above {
        free = free
            .into_iter()
            .flat_map(|area| {
                let hidden = area.intersection(cover);
                if hidden.is_empty() {
                    return vec![area];
                }
                let across = |y, bottom: u16| Rect::new(area.x, y, area.width, bottom - y);
                let down = |x, right: u16| Rect::new(x, area.y, right - x, area.height);
                vec![
                    across(area.y, hidden.y),
                    across(hidden.bottom(), area.bottom()),
                    down(area.x, hidden.x),
                    down(hidden.right(), area.right()),
                ]
            })
            .filter(|part| !part.is_empty())
            .collect();
    }
    let (width, height) = LABEL_BOX;
    let fits = |part: &Rect| part.width >= width && part.height >= height;
    // The first of two alike: `max_by_key` alone gives the last.
    free.into_iter()
        .rev()
        .max_by_key(|part| (fits(part), part.area()))
}

/// While a prefix that closes windows by number is pending (the close
/// prefix, docs/keys.md §5.8), each drawn window shows its number large
/// in its centre, on a cleared box, like tmux's display-panes. Only with
/// more than one window: alone, there is nothing to pick. Numbers
/// come from `App::window_label_order`, so they don't depend on what
/// is drawn: zoomed, the one window still shows its own number. A
/// window too small for the big digit gets a one-cell label. `drawn` goes
/// from the bottom layer up: a window partly under a floating one has
/// its number in the largest part that shows.
fn draw_window_labels(frame: &mut Frame, app: &App, drawn: &[(crate::window::WindowId, Rect)]) {
    let order = app.window_label_order();
    let style = Style::default().add_modifier(Modifier::BOLD);
    for (layer, (window_id, area)) in drawn.iter().enumerate() {
        let above = drawn[layer + 1..].iter().map(|(_, area)| *area);
        let Some(area) = largest_uncovered(*area, above) else {
            continue;
        };
        let Some(index) = order.iter().position(|(id, _)| id == window_id) else {
            continue;
        };
        let number = index + 1;
        if number > 9 {
            continue;
        }
        let (box_width, box_height) = LABEL_BOX;
        if area.width < box_width || area.height < box_height {
            let cell = Rect {
                x: area.x + area.width.saturating_sub(1) / 2,
                y: area.y + area.height.saturating_sub(1) / 2,
                width: 1.min(area.width),
                height: 1.min(area.height),
            };
            frame.render_widget(
                Paragraph::new(Span::styled(number.to_string(), style)),
                cell,
            );
            continue;
        }
        let label_box = Rect {
            x: area.x + (area.width - box_width) / 2,
            y: area.y + (area.height - box_height) / 2,
            width: box_width,
            height: box_height,
        };
        let mut lines = vec![Line::from("")];
        for row in LABEL_DIGITS[number] {
            let cells: String = row
                .chars()
                .map(|c| if c == '#' { "██" } else { "  " })
                .collect();
            lines.push(Line::from(Span::styled(format!(" {cells} "), style)));
        }
        lines.push(Line::from(""));
        frame.render_widget(ratatui::widgets::Clear, label_box);
        frame.render_widget(Paragraph::new(lines), label_box);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::app::{App, Said};
    use ae_keys::Layout;
    use ae_text::Document;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn render_to_string(app: &mut App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("terminal de teste");
        terminal.draw(|frame| draw(frame, app)).expect("desenhar");

        let buffer = terminal.backend().buffer();
        let mut rendered = String::new();
        for y in 0..height {
            for x in 0..width {
                rendered.push_str(buffer[(x, y)].symbol());
            }
            rendered.push('\n');
        }
        rendered
    }

    #[test]
    fn with_aliases_acrescenta_sem_substituir_a_descricao() {
        assert_eq!(with_aliases("salvar", &[]), "salvar");
        assert_eq!(with_aliases("salvar", &["w".to_string()]), "salvar  ·  w");
        assert_eq!(
            with_aliases("salvar", &["w".to_string(), "sv".to_string()]),
            "salvar  ·  w, sv"
        );
    }

    #[test]
    fn tela_com_acentos_emoji_e_cjk() {
        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "café 🙂日本語".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_end(cursor);
        }

        let rendered = render_to_string(&mut app, 30, 6);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn tela_com_caminho_longo_trunca_pela_esquerda() {
        let long_path =
            "/um/caminho/bastante/longo/para/testar/o/truncamento/da/barra/de/status/arquivo.txt";
        let document = Document::open(long_path).expect("abrir caminho inexistente não falha");
        let mut app = App::with_layout(document, Layout::Qwerty);

        let rendered = render_to_string(&mut app, 40, 4);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn tela_com_prompt_de_busca_ativo() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "ola mundo".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_end(cursor);
        }

        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE));
        for c in "mun".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }

        let rendered = render_to_string(&mut app, 30, 4);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn tela_com_dica_de_verbo_pendente() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "ola mundo".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_end(cursor);
        }

        app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));

        let rendered = render_to_string(&mut app, 60, 14);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn which_key_hint_of_the_time_prefix_shows_every_option() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "ola mundo".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_end(cursor);
        }

        app.handle_key(KeyEvent::new(KeyCode::Char('@'), KeyModifiers::ALT));

        let rendered = render_to_string(&mut app, 80, 12);
        insta::assert_snapshot!(rendered);
    }

    // --- ADR 0008 (modo de revisão): snapshots da tela ---

    /// Monta um projeto com um checkpoint automático de sessão de IA
    /// (`before`) e o conteúdo atual em disco (`after`), um por
    /// arquivo em `files` — sem abrir a revisão ainda (quem chama
    /// decide `@ h`/`* h`).
    pub(crate) fn setup_review_project(
        files: &[(&str, &str, &str)],
    ) -> (tempfile::TempDir, tempfile::TempDir, App) {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);

        let project =
            ae_history::ProjectId::discover(project_dir.path()).expect("descobrir projeto");
        let history_dir = project
            .ensure_history_dir(state_home.path())
            .expect("criar pasta de histórico");
        let journal = ae_history::Journal::open(&history_dir).expect("abrir journal");
        app.attach_history(std::sync::Arc::new(std::sync::Mutex::new(Some(journal))));
        app.attach_project(project, state_home.path().to_path_buf());

        let mut checkpoint_files = Vec::new();
        for (name, before, _) in files {
            let path = project_dir.path().join(name);
            std::fs::write(&path, before).expect("escrever antes");
            checkpoint_files.push((
                path.to_string_lossy().into_owned(),
                before.as_bytes().to_vec(),
            ));
        }
        let author = ae_history::Author::Ai {
            agent: "claude-code".to_string(),
            session: "sessao-1".to_string(),
        };
        ae_history::create_checkpoint(
            &history_dir,
            "antes da sessão de claude-code (teste)",
            author,
            100,
            true,
            &checkpoint_files,
        )
        .expect("criar checkpoint");
        for (name, _, after) in files {
            std::fs::write(project_dir.path().join(name), after).expect("escrever depois");
        }

        (project_dir, state_home, app)
    }

    /// O caminho do projeto é um diretório temporário, com um nome
    /// aleatório a cada execução — sem normalizar, o snapshot nunca
    /// seria estável entre rodadas. Troca o caminho de verdade por um
    /// fixo, só pra exibição no snapshot.
    fn normalize_project_path(rendered: String, project: &tempfile::TempDir) -> String {
        // And the checkpoint's day is the machine's own.
        let day = ae_history::format_short_timestamp(100, ae_history::now_unix());
        rendered
            .replace(project.path().to_str().expect("caminho utf-8"), "/projeto")
            .replace(&day, "1970-01-01")
    }

    #[test]
    fn tela_de_revisao_com_dois_arquivos_e_varios_trechos() {
        let (project, _state, mut app) = setup_review_project(&[
            (
                "a.txt",
                "um\ndois\ntres\nquatro\ncinco\n",
                "um\nDOIS\ntres\nquatro\nCINCO\n",
            ),
            ("b.txt", "b original\n", "b editado pela ia\n"),
        ]);

        app.press_keys("M-@ h");

        let rendered = normalize_project_path(render_to_string(&mut app, 80, 24), &project);
        insta::assert_snapshot!(rendered);
    }

    /// Opens the review of `files` and presses `keys` in it.
    fn reviewed_screen(files: &[(&str, &str, &str)], language: &str, keys: &str) -> String {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let (project, _state, mut app) = setup_review_project(files);
        app.attach_catalog(ae_translations::Catalog::load(language, None).0);
        app.press_keys("M-@ h");
        // Only the review window: its summary needs the whole width.
        app.press_keys("# q !");
        for key in keys.chars() {
            let code = match key {
                '\n' => KeyCode::Enter,
                other => KeyCode::Char(other),
            };
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        }
        // Any key clears the last action's message, uncovering the hint.
        app.handle_key(KeyEvent::new(KeyCode::Char('L'), KeyModifiers::SHIFT));
        normalize_project_path(render_to_string(&mut app, 80, 12), &project)
    }

    /// Rejecting the only hunk used to leave "Review — no files, no
    /// hunks" and "Nothing to review.", as if nothing had happened, with
    /// the hunk keys still on offer.
    #[test]
    fn a_review_with_everything_rejected_says_so_and_offers_only_the_exit() {
        let files = [("a.txt", "before\n", "after\n")];
        insta::assert_snapshot!(reviewed_screen(&files, "en", "hku"));
        let portuguese = reviewed_screen(&files, "pt-BR", "hku");
        assert!(
            portuguese.contains("1 trecho rejeitado — nada mais pra revisar"),
            "{portuguese}"
        );
    }

    /// Accepted hunks stay listed, so their keys stay on offer too.
    #[test]
    fn the_done_summary_counts_both_decisions_of_this_session() {
        let files = [
            ("a.txt", "a\n", "A\n"),
            ("b.txt", "b\n", "B\n"),
            ("c.txt", "c\n", "C\n"),
        ];
        // It opens on the first hunk, and deciding goes to the next: "u"
        // rejects, Enter accepts.
        let screen = reviewed_screen(&files, "en", "u");
        assert!(screen.contains("✗ a.txt:1"), "{screen}");
        assert!(screen.contains("● b.txt:1"), "{screen}");
        assert!(!screen.contains("nothing left"), "{screen}");

        let screen = reviewed_screen(&files, "en", "uu\n");
        assert!(
            screen.contains("1 hunk accepted, 2 rejected — nothing left to review"),
            "{screen}"
        );
        assert!(screen.contains("u reject"), "{screen}");
    }

    /// A hunk's ● becomes ✗ or ✓ where it was, and the one shown beside
    /// is the selected one.
    #[test]
    fn the_review_list_says_what_was_decided() {
        let files = [
            ("a.txt", "a\n", "A\n"),
            (
                "b.txt",
                "one\ntwo\nthree\nfour\nfive\n",
                "one\ntwo\nTHREE\nmore\nfour\nfive\n",
            ),
            ("c.txt", "c\n", ""),
        ];
        insta::assert_snapshot!(reviewed_screen(&files, "en", "u\nhl"));
        insta::assert_snapshot!(reviewed_screen(&files, "pt-BR", "u\n"));
    }

    #[test]
    fn tela_de_revisao_com_trecho_misto() {
        use ae_history::clock::SetClock;
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use std::time::{Duration, UNIX_EPOCH};

        let clock = SetClock::at(UNIX_EPOCH + Duration::from_secs(1_790_000_000));
        let (project, state, mut app) = setup_review_project(&[(
            "a.txt",
            "linha1\nlinha2\nlinha3\n",
            "linha1\nlinha2\nlinha3\n",
        )]);
        let path = project.path().join("a.txt");

        // A sessão de IA edita o arquivo via o registro de comandos de
        // verdade — mesmo caminho que journala com Author::Ai.
        let history_dir = {
            let proj = ae_history::ProjectId::discover(project.path()).unwrap();
            proj.ensure_history_dir(state.path()).unwrap()
        };
        let mut registry = ae_commands::Registry::new();
        ae_commands::register_all(&mut registry);
        let journal = ae_history::Journal::open(&history_dir).unwrap();
        let mut workspace = ae_commands::Workspace::new(project.path())
            .with_history_dir(history_dir.clone())
            .with_journal(journal);
        let mut ctx = ae_commands::CommandContext {
            workspace: &mut workspace,
            author: ae_history::Author::Ai {
                agent: "claude-code".to_string(),
                session: "sessao-1".to_string(),
            },
            approved_effects: [ae_commands::Effect::WriteFile].into_iter().collect(),
            warnings: Vec::new(),
        };
        let path_str = path.to_string_lossy().into_owned();
        registry
            .run(
                "open_file",
                &mut ctx,
                serde_json::json!({ "path": path_str }),
            )
            .unwrap();
        registry
            .run(
                "edit",
                &mut ctx,
                serde_json::json!({ "path": path_str, "old_text": "linha2", "new_text": "LINHA2" }),
            )
            .unwrap();
        registry
            .run(
                "save_file",
                &mut ctx,
                serde_json::json!({ "path": path_str }),
            )
            .unwrap();

        // O usuário edita por cima, na mesma linha.
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        for c in path.to_str().unwrap().chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.goto_line(cursor, 2);
        }
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_line_end(cursor);
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)); // Visual -> Insert
        app.handle_key(KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::ALT)); // Insert -> Visual
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        app.flush_history();

        app.press_keys("M-@ h");

        // Another year: the header has dates, the same in any time zone.
        clock.advance(Duration::from_secs(400 * 24 * 60 * 60));
        let rendered = normalize_project_path(render_to_string(&mut app, 80, 20), &project);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn tela_de_revisao_com_trecho_ja_aceito() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let (project, _state, mut app) =
            setup_review_project(&[("a.txt", "antes\n", "depois da ia\n")]);

        app.press_keys("M-@ h");
        // "h k" leva ao único trecho.
        app.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)); // aceita

        let rendered = normalize_project_path(render_to_string(&mut app, 80, 20), &project);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn echo_area_da_revisao_e_persistente_mesmo_sem_nada_pendente() {
        let (project, _state, mut app) =
            setup_review_project(&[("a.txt", "antes\n", "depois da ia\n")]);

        app.press_keys("M-@ h");

        let rendered = normalize_project_path(render_to_string(&mut app, 80, 14), &project);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn the_review_picker_lists_selectable_checkpoints() {
        let (project, state, mut app) =
            setup_review_project(&[("a.txt", "antes\n", "depois da ia\n")]);

        // Um segundo checkpoint, nomeado pelo usuário, pra ter mais de
        // uma opção na lista.
        let proj = ae_history::ProjectId::discover(project.path()).unwrap();
        let history_dir = proj.ensure_history_dir(state.path()).unwrap();
        ae_history::create_checkpoint(
            &history_dir,
            "marco manual",
            ae_history::Author::User,
            200,
            false,
            &[],
        )
        .unwrap();

        app.press_keys("* h");

        // Times are shown in the machine's own zone; the snapshot uses
        // UTC's.
        let now = ae_history::now_unix();
        let rendered = render_to_string(&mut app, 80, 10)
            .replace(&ae_history::format_short_timestamp(100, now), "1970-01-01")
            .replace(&ae_history::format_short_timestamp(200, now), "1970-01-01");
        insta::assert_snapshot!(rendered);
    }

    /// A screen of text for a list to float over.
    fn app_on_some_text() -> App {
        let text: String = (1..=60)
            .map(|n| format!("line {n} of the text behind the box, which stays there\n"))
            .collect();
        let mut document = Document::empty();
        let mut cursor = ae_text::Cursor::at_start();
        document.replace_all(&mut cursor, &text);
        document.set_cursor(&mut cursor, 0);
        App::with_layout(document, Layout::Qwerty)
    }

    #[test]
    fn every_list_floats_in_a_box_over_the_text() {
        for (width, height) in [(80, 24), (160, 44)] {
            let mut app = app_on_some_text();
            app.run_command("split-right");
            for (name, keys) in [
                ("palette", "* SPC"),
                ("palette_filtered", "* SPC w i n"),
                ("palette_arguments", "* SPC g o t o - l i n e SPC"),
                ("explain", "? SPC"),
                ("buffers", "* b"),
                ("windows", "* #"),
                ("lists", "* *"),
            ] {
                app.press_keys(keys);
                insta::assert_snapshot!(
                    format!("list_box_{name}_{width}x{height}"),
                    render_to_string(&mut app, width, height)
                );
                app.press_keys("ESC");
            }
        }
    }

    #[test]
    fn the_checkpoints_to_review_show_a_preview() {
        let (project, state, mut app) = setup_review_project(&[
            ("a.txt", "one\ntwo\nthree\n", "one\n2\nthree\nfour\n"),
            ("b.txt", "bee\n", "bee\nhive\n"),
        ]);
        let proj = ae_history::ProjectId::discover(project.path()).unwrap();
        let history_dir = proj.ensure_history_dir(state.path()).unwrap();
        ae_history::create_checkpoint(
            &history_dir,
            "by hand",
            ae_history::Author::User,
            200,
            false,
            &[],
        )
        .unwrap();
        app.press_keys("* h");
        // Times are shown in the machine's own zone.
        let now = ae_history::now_unix();
        let rendered = |app: &mut App, width, height| {
            render_to_string(app, width, height)
                .replace(&ae_history::format_short_timestamp(100, now), "1970-01-01")
                .replace(&ae_history::format_short_timestamp(200, now), "1970-01-01")
        };
        insta::assert_snapshot!("checkpoint_preview_100x30", rendered(&mut app, 100, 30));
        insta::assert_snapshot!("checkpoint_preview_80x24", rendered(&mut app, 80, 24));
        app.press_keys("<up>");
        insta::assert_snapshot!(
            "checkpoint_preview_nothing_changed",
            rendered(&mut app, 100, 30)
        );
    }

    /// `* @` is the same list, to compare or restore, and filters.
    #[test]
    fn the_checkpoint_list_is_a_list_with_a_preview() {
        let (project, state, mut app) =
            setup_review_project(&[("a.txt", "one\ntwo\nthree\n", "one\n2\nthree\nfour\n")]);
        let proj = ae_history::ProjectId::discover(project.path()).unwrap();
        let history_dir = proj.ensure_history_dir(state.path()).unwrap();
        ae_history::create_checkpoint(
            &history_dir,
            "by hand",
            ae_history::Author::User,
            200,
            false,
            &[],
        )
        .unwrap();
        let now = ae_history::now_unix();
        let rendered = |app: &mut App, width, height| {
            render_to_string(app, width, height)
                .replace(&ae_history::format_short_timestamp(100, now), "1970-01-01")
                .replace(&ae_history::format_short_timestamp(200, now), "1970-01-01")
        };
        app.press_keys("* @ <down>");
        insta::assert_snapshot!("checkpoint_list_100x30", rendered(&mut app, 100, 30));
        app.press_keys("b y");
        insta::assert_snapshot!(
            "checkpoint_list_filtered_100x30",
            rendered(&mut app, 100, 30)
        );
    }

    /// The text read in a box wraps instead of being cut.
    #[test]
    fn a_text_to_read_wraps_in_the_box() {
        let mut app = app_on_some_text();
        app.overlay = Some(crate::app::Overlay {
            title: "a text".to_string(),
            lines: ["word ".repeat(30), String::new(), "the end".to_string()]
                .map(|line| vec![(line, Tone::Plain)])
                .to_vec(),
            scroll: 0,
        });
        insta::assert_snapshot!(render_to_string(&mut app, 80, 24));
    }

    #[test]
    fn a_small_terminal_gets_the_list_over_the_whole_screen() {
        for (width, height) in [(59, 24), (80, 14)] {
            let mut app = app_on_some_text();
            app.press_keys("* SPC");
            let screen = render_to_string(&mut app, width, height);
            assert!(
                screen.starts_with(" commands · 132 "),
                "{width}x{height}:\n{screen}"
            );
            for part in ["\n › ", "esc close", "\n = >move-line-end"] {
                assert!(screen.contains(part), "{width}x{height}, {part}:\n{screen}");
            }
            // It has no sides, and the lines across are the same.
            assert!(!screen.contains(['└', '┘', '├', '┤', '│']), "{screen}");
            let across = "─".repeat(usize::from(width) - 2);
            assert_eq!(
                screen.lines().filter(|line| line.trim() == across).count(),
                2
            );
            assert!(!screen.contains("line 1 of"), "nothing behind it");
        }
        let mut app = app_on_some_text();
        app.press_keys("* SPC");
        let screen = render_to_string(&mut app, 60, 15);
        assert!(
            screen.contains('└') && screen.contains("line 1 of"),
            "{screen}"
        );
    }

    /// Every list you type in: its box opens at the height of what it
    /// has, its keys are the last row in it, and typing doesn't move it.
    #[test]
    fn a_box_keeps_the_height_it_opened_at() {
        let (_project, _state, mut app) =
            setup_review_project(&[("a.txt", "one\ntwo\nthree\n", "one\n2\nthree\nfour\n")]);
        app.run_command("split-right");
        // The frame's rows, and what is on the last one inside it.
        let frame = |app: &mut App| {
            let screen = screen_of(app, 100, 40);
            let (left, bottom) = find(&screen, "└");
            let top = (0..bottom).rfind(|y| screen[(left, *y)].symbol() == "▐");
            (top.unwrap(), bottom, row_of(&screen, bottom - 1))
        };
        for (keys, most) in [
            ("* SPC", true),
            ("? SPC", true),
            ("* b", false),
            ("* #", false),
            ("* *", false),
            ("* h", true),
            ("* @", true),
        ] {
            app.press_keys(keys);
            let (top, bottom, _) = frame(&mut app);
            assert_eq!(bottom - top + 1 == 24, most, "{keys}: {top} to {bottom}");
            for typed in ["a", "~", "~", "DEL", "DEL", "DEL"] {
                app.press_keys(typed);
                for _ in 0..2 {
                    let (now, end, last) = frame(&mut app);
                    assert_eq!((now, end), (top, bottom), "{keys} {typed}");
                    let is_last = last.contains("esc close") || last.contains("= >");
                    assert!(is_last, "{keys} {typed}: {last}");
                }
            }
            app.press_keys("ESC");
        }
    }

    /// The checkpoints have a preview, so their box opens with all the
    /// room there is, however few they are.
    #[test]
    fn moving_to_a_longer_preview_keeps_the_box() {
        let (project, state, mut app) =
            setup_review_project(&[("a.txt", "one\ntwo\nthree\n", "one\n2\nthree\nfour\n")]);
        let proj = ae_history::ProjectId::discover(project.path()).unwrap();
        let history_dir = proj.ensure_history_dir(state.path()).unwrap();
        let you = ae_history::Author::User;
        ae_history::create_checkpoint(&history_dir, "by hand", you, 200, false, &[]).unwrap();
        app.press_keys("* @");
        for moved in ["", "<down>", "<up>"] {
            app.press_keys(moved);
            let screen = screen_of(&mut app, 100, 40);
            let height = find(&screen, "└").1 - find(&screen, "▐").1 + 1;
            assert_eq!(height, 24, "{moved}");
        }
    }

    /// The screen of `app`, and where `text` is on it.
    fn screen_of(app: &mut App, width: u16, height: u16) -> ratatui::buffer::Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| draw(frame, app)).unwrap();
        terminal.backend().buffer().clone()
    }

    fn row_of(screen: &ratatui::buffer::Buffer, y: u16) -> String {
        (0..screen.area.width)
            .map(|x| screen[(x, y)].symbol())
            .collect()
    }

    fn find(screen: &ratatui::buffer::Buffer, text: &str) -> (u16, u16) {
        for y in 0..screen.area.height {
            let row = row_of(screen, y);
            if let Some(at) = row.find(text) {
                return (row[..at].chars().count() as u16, y);
            }
        }
        panic!("{text:?} not on screen");
    }

    /// The list over the text, in the theme's colours: the text behind
    /// dimmed, the bar and the lines around in accent, the matched
    /// letters too, the selected row yellow and everything on it in dark
    /// ink.
    #[test]
    fn the_box_takes_its_colours_from_the_theme() {
        let (ink, accent) = (rgb(fossa::BG), rgb(fossa::ACCENT));
        let mut app = app_on_some_text();
        app.press_keys("* SPC w i n");
        let screen = screen_of(&mut app, 100, 30);
        let bold = |x: u16, y: u16| screen[(x, y)].modifier.contains(Modifier::BOLD);

        // Behind: the same characters, in the backdrop colour.
        assert_eq!(screen[(3, 0)].symbol(), "l");
        assert_eq!(screen[(3, 0)].fg, rgb(fossa::LINE));

        let (left, bottom) = find(&screen, "└");
        let (right, _) = find(&screen, "┘");
        assert_eq!(screen[(left, bottom)].fg, accent);
        assert_eq!(screen[(right, bottom)].fg, accent);
        let (x, y) = find(&screen, "commands · ");
        assert_eq!(x, left + 2);
        for x in left + 1..right {
            let cell = &screen[(x, y)];
            assert_eq!((cell.fg, cell.bg), (ink, accent), "the bar at {x}");
            assert!(bold(x, y));
        }
        // It ends in the middle of the border's cells, as the lines do.
        for (x, half) in [(left, "▐"), (right, "▌")] {
            let cell = &screen[(x, y)];
            assert_eq!((cell.symbol(), cell.fg), (half, accent));
            assert_eq!(cell.bg, screen[(x, y + 1)].bg);
        }
        let (x, query) = find(&screen, "› win");
        assert_eq!(screen[(x, query)].fg, accent);
        assert_eq!(screen[(x + 2, query)].fg, rgb(fossa::FG));
        assert_eq!(screen[(x, query + 1)].symbol(), "─");
        assert_eq!(screen[(x, query + 1)].fg, rgb(fossa::LINE));
        // Both lines across stop a column before the sides.
        let (_, keys) = find(&screen, "enter run · ");
        for y in [query + 1, keys - 1] {
            for x in [left, right] {
                let cell = &screen[(x, y)];
                assert_eq!((cell.symbol(), cell.fg), ("│", accent));
            }
            for x in [left + 1, right - 1] {
                assert_eq!(screen[(x, y)].symbol(), " ");
            }
            for x in left + 2..right - 1 {
                let cell = &screen[(x, y)];
                assert_eq!((cell.symbol(), cell.fg), ("─", rgb(fossa::LINE)));
            }
        }

        let y = query + 2;
        for x in left + 1..right {
            let cell = &screen[(x, y)];
            assert_eq!((cell.fg, cell.bg), (ink, rgb(fossa::SELECTED)), "at {x}");
        }
        // The matched letters still stand out there, by their weight.
        let row = row_of(&screen, y);
        let at = row.find("win").expect("a window command first");
        let w = row[..at].chars().count() as u16;
        assert!(bold(w, y) && !bold(w + 3, y));
        let lit = |x: &u16| screen[(*x, y + 1)].symbol() == "w" && screen[(*x, y + 1)].fg == accent;
        assert!((left..right).any(|x| lit(&x)), "the next row's letters");

        let (x, y) = find(&screen, "enter run · ");
        assert_eq!(screen[(x, y)].fg, rgb(fossa::FG));
        assert_eq!(screen[(x + 6, y)].fg, rgb(fossa::MUTED));
        assert_eq!(screen[(x + 10, y)].fg, rgb(fossa::DIM));
        assert_eq!(row_of(&screen, y).find("esc close │").map(|_| ()), Some(()));
        let (x, y) = find(&screen, "= >");
        assert_eq!(screen[(x, y)].fg, rgb(fossa::DIM));
        assert_eq!(screen[(x + 2, y)].fg, accent);
        assert_eq!(screen[(x + 3, y)].fg, rgb(fossa::MUTED));

        app.press_keys("DEL DEL DEL");
        let screen = screen_of(&mut app, 100, 30);
        assert_eq!(screen[find(&screen, "type to")].fg, rgb(fossa::DIM));
        assert_eq!(screen[find(&screen, "movement")].fg, rgb(fossa::DIM));
    }

    /// On a dark selected row of your own each piece keeps its colour.
    #[test]
    fn a_dark_selected_row_keeps_the_colours_on_it() {
        let theme = "[\"ui.list.selected\"]\nfg = \"#E6E8EB\"\nbg = \"#1C2330\"\n";
        let mut app = app_on_some_text();
        app.attach_theme(ae_config::Theme::over_default(theme).unwrap());
        app.press_keys("* SPC w i n");
        for (width, height) in [(100, 30), (50, 12)] {
            let screen = screen_of(&mut app, width, height);
            let on_it = |colour| {
                let selected = Color::Rgb(0x1C, 0x23, 0x30);
                let mut cells = screen.content.iter();
                cells.any(|cell| (cell.fg, cell.bg) == (colour, selected))
            };
            assert!(on_it(rgb(fossa::ACCENT)), "the matched letters");
            assert!(on_it(rgb(fossa::FG)), "the key");
        }
    }

    /// Without colours, by the theme or by `NO_COLOR`, the bar and the
    /// selected row are reversed whole, and nothing else is.
    #[test]
    fn without_colours_the_bar_and_the_selected_row_are_reversed() {
        let console = include_str!("../../../contrib/themes/console.toml");
        for (width, height) in [(100, 30), (50, 12)] {
            for no_colour in [false, true] {
                let mut app = app_on_some_text();
                match no_colour {
                    true => app.watch_commits(true),
                    false => app.attach_theme(ae_config::Theme::over_default(console).unwrap()),
                }
                app.press_keys("* SPC w i n");
                let screen = screen_of(&mut app, width, height);
                let (x, bar) = find(&screen, "commands · ");
                let (_, query) = find(&screen, "› win");
                let is_reversed = |x: u16, y: u16| {
                    let cell = &screen[(x, y)];
                    (cell.fg, cell.bg) == (Color::Reset, Color::Reset)
                        && cell.modifier.contains(Modifier::REVERSED)
                };
                let rows: Vec<u16> = (bar..height - 1).filter(|y| is_reversed(x, *y)).collect();
                let selected = rows[1];
                assert_eq!(rows, [bar, selected]);
                assert!(selected == query + 1 || selected == query + 2);
                let end = if width == 100 { 79 } else { 50 };
                // The bar has the border's columns too: it has no half cells.
                let edges = if width == 100 { (x - 2, end) } else { (0, 49) };
                assert!(is_reversed(edges.0, bar) && is_reversed(edges.1, bar));
                for x in x..end {
                    assert!(is_reversed(x, bar) && is_reversed(x, selected), "at {x}");
                }
            }
        }
    }

    /// The "=" line is what choosing the item does: typed on the command
    /// line it ends in the same place.
    #[test]
    fn the_line_under_the_keys_follows_the_selection() {
        let said = |app: &mut App| {
            let screen = screen_of(app, 100, 30);
            let rows = (0..30).map(|y| row_of(&screen, y));
            let mut said = rows.filter_map(|row| {
                let (_, line) = row.split_once("= >")?;
                Some(line.split('│').next()?.trim_end().to_string())
            });
            said.next()
        };
        let three = || {
            let mut app = app_on_some_text();
            app.run_command("split-right");
            app.run_command("split-below");
            screen_of(&mut app, 100, 30);
            app
        };
        for downs in 0..3 {
            let mut app = three();
            app.press_keys("* #");
            (0..downs).for_each(|_| app.press_keys("<down>"));
            let command = said(&mut app).expect("a window's command");
            app.press_keys("RET");
            let mut other = three();
            other.press_keys("* # ESC");
            other.run_command(&command);
            assert_eq!(app.active_window, other.active_window, "{command}");
        }
        for (keys, command) in [
            ("* * c o m m a n d s", Some("list-commands")),
            ("* * m e s s a g e s", Some("list-messages")),
            ("* SPC g o t o - l i n e", Some("goto-line")),
            ("* SPC g o t o - l i n e SPC 1 2", Some("goto-line 12")),
            ("* SPC z z z z z z", None),
            ("? SPC", None),
            ("* b", None),
        ] {
            let mut app = app_on_some_text();
            app.press_keys(keys);
            assert_eq!(said(&mut app).as_deref(), command, "{keys}");
        }
    }

    /// `review-open` reviews from the agent's session, so only that one
    /// has a command.
    #[test]
    fn only_the_default_checkpoint_has_a_command() {
        let (project, state, mut app) = setup_review_project(&[("a.txt", "one\n", "two\n")]);
        let proj = ae_history::ProjectId::discover(project.path()).unwrap();
        let history_dir = proj.ensure_history_dir(state.path()).unwrap();
        let you = ae_history::Author::User;
        ae_history::create_checkpoint(&history_dir, "by hand", you, 200, false, &[]).unwrap();
        app.press_keys("* h");
        assert!(render_to_string(&mut app, 100, 30).contains("= >review-open"));
        app.press_keys("<up>");
        assert!(!render_to_string(&mut app, 100, 30).contains("= >"));
        app.press_keys("ESC * @");
        assert!(!render_to_string(&mut app, 100, 30).contains("= >"));
    }

    /// No size is too small for a list, with or without a message.
    #[test]
    fn a_list_is_drawn_in_any_size() {
        let (_project, _state, mut app) = setup_review_project(&[("a.txt", "one\n", "two\n")]);
        for keys in ["* SPC", "* SPC w i n", "* b", "* h", "* @", "* *"] {
            for says in [None, Some("a message that takes more than a line")] {
                app.press_keys("ESC");
                app.press_keys(keys);
                if let Some(message) = says {
                    app.say(Said::Note, message);
                }
                for width in [1, 2, 3, 5, 9, 20, 59, 60, 61, 90] {
                    for height in 1..=18 {
                        render_to_string(&mut app, width, height);
                    }
                }
            }
        }
    }

    /// On a small screen too, whatever is on the yellow is in dark ink.
    #[test]
    fn the_small_list_has_dark_ink_on_the_selected_row() {
        let mut app = app_on_some_text();
        app.press_keys("* SPC");
        let mut terminal = Terminal::new(TestBackend::new(50, 12)).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let cells = &terminal.backend().buffer().content;
        let yellow: Vec<_> = cells
            .iter()
            .filter(|cell| cell.bg == rgb(fossa::SELECTED))
            .collect();
        assert!(!yellow.is_empty());
        for cell in yellow {
            assert_eq!(cell.fg, rgb(fossa::BG), "{:?}", cell.symbol());
            assert!(!cell.modifier.contains(Modifier::DIM));
        }
    }

    #[test]
    fn each_author_has_its_colour() {
        use ae_history::Author;
        let theme = ae_config::Theme::default();
        let colours = list::Palette::new(&theme);
        let of = |author| colours.tone(Tone::of(&author)).fg;
        assert_eq!(of(Author::User), Some(rgb(fossa::ACCENT)));
        let agent = Author::Ai {
            agent: "claude-code".to_string(),
            session: "s".to_string(),
        };
        assert_eq!(of(agent), Some(rgb(fossa::AGENT)));
        assert_eq!(of(Author::External), Some(rgb(fossa::MUTED)));
        let name = "fmt".to_string();
        assert_eq!(of(Author::Extension { name }), Some(rgb(fossa::MUTED)));
    }

    /// Esc leaves the screen as it was before the list opened.
    #[test]
    fn esc_brings_back_the_screen_as_it_was() {
        for keys in ["* SPC", "* b", "* #", "* *", "? SPC"] {
            let mut app = app_on_some_text();
            app.press_keys("k k k k");
            let before = render_to_string(&mut app, 80, 24);
            app.press_keys(keys);
            assert_ne!(render_to_string(&mut app, 80, 24), before, "{keys}");
            app.press_keys("ESC");
            assert_eq!(render_to_string(&mut app, 80, 24), before, "{keys}");
        }
    }

    #[test]
    fn tela_com_mensagem_longa_cortada() {
        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "ola mundo".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_end(cursor);
        }

        // A message far longer than any reasonable terminal (the old
        // Ctrl+b prompt's "no buffer found" message, kept as the text).
        app.say(
            Said::Done,
            format!("No buffer found for \"{}\".", "x".repeat(80)),
        );

        let full_message = app
            .status_message()
            .expect("deveria ter uma mensagem")
            .to_string();
        assert!(
            full_message.len() > 40,
            "a mensagem precisa ser mais longa que a largura do terminal do teste"
        );

        let rendered = render_to_string(&mut app, 40, 4);
        insta::assert_snapshot!(rendered);

        assert_eq!(
            app.message_history().last().map(|m| &m.notice.text),
            Some(&full_message),
            "a mensagem inteira (não cortada) deveria estar no histórico"
        );
    }

    #[test]
    fn tela_com_selecao_ativa() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "ola mundo".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_end(cursor);
        }

        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        for _ in 0..3 {
            app.handle_key(KeyEvent::new(KeyCode::Char(';'), KeyModifiers::NONE));
        }

        // o texto é o mesmo com ou sem seleção — o destaque (estilo
        // reverso) não aparece no dump de caracteres; ver o teste
        // seguinte, que confere o estilo de cada célula.
        let rendered = render_to_string(&mut app, 30, 4);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn selecao_aplica_estilo_reverso_so_no_trecho_selecionado() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "ola mundo".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_end(cursor);
        }

        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE));
        for _ in 0..3 {
            app.handle_key(KeyEvent::new(KeyCode::Char(';'), KeyModifiers::NONE));
        }
        assert_eq!(app.document().selection_range(app.cursor()), Some((0, 3)));

        let backend = TestBackend::new(30, 3);
        let mut terminal = Terminal::new(backend).expect("terminal de teste");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("desenhar");
        let buffer = terminal.backend().buffer();

        let gutter_width = 2; // "1 " para um documento de 1 linha
        for col in 0..9usize {
            let is_selected = col < 3; // "ola" são as 3 primeiras colunas
            let cell = &buffer[((gutter_width + col) as u16, 0)];
            assert_eq!(
                cell.bg == rgb(fossa::REGION),
                is_selected,
                "coluna {col} ({:?}) deveria{} estar destacada",
                cell.symbol(),
                if is_selected { "" } else { " não" }
            );
        }
    }

    #[test]
    fn syntax_colore_comentario_e_segue_a_cor_normal_fora_dele() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("a.rs");
        std::fs::write(&path, "// nota\nx\n").unwrap();

        let mut app = App::with_layout(Document::open(&path).expect("abrir a.rs"), Layout::Qwerty);

        // Altura 4: 1 linha de status + 1 de echo area deixam 2 linhas
        // de conteúdo — as duas do arquivo (`len_lines` conta 3, pela
        // quebra final, mas só as duas primeiras têm texto).
        let backend = TestBackend::new(30, 4);
        let mut terminal = Terminal::new(backend).expect("terminal de teste");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("desenhar");
        let buffer = terminal.backend().buffer();

        let gutter_width = 6; // the marker's 2, "1 ", the change's 2
        let comment_cell = &buffer[(gutter_width as u16, 0)]; // a primeira "/"
        let comment = ae_config::Theme::default().style("comment").fg.unwrap();
        assert_eq!(comment_cell.fg, rgb(comment));
        assert!(
            comment_cell.modifier.contains(Modifier::ITALIC),
            "comentário deveria ser itálico"
        );

        let plain_cell = &buffer[(gutter_width as u16, 1)]; // o "x" solto
        assert_eq!(plain_cell.fg, rgb(fossa::FG));
        assert!(!plain_cell.modifier.contains(Modifier::ITALIC));
    }

    #[test]
    fn syntax_false_desliga_o_destaque_mas_mantem_a_cor_normal_do_texto() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("a.rs");
        std::fs::write(&path, "// nota\n").unwrap();

        let mut app = App::with_layout(Document::open(&path).expect("abrir a.rs"), Layout::Qwerty);
        app.attach_config(
            ae_config::Config {
                syntax: false,
                ..ae_config::Config::default()
            },
            None,
            None,
        );

        let backend = TestBackend::new(30, 4);
        let mut terminal = Terminal::new(backend).expect("terminal de teste");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("desenhar");
        let buffer = terminal.backend().buffer();

        let comment_cell = &buffer[(2u16, 0)];
        assert_eq!(
            comment_cell.fg,
            rgb(fossa::FG),
            "com syntax=false, o comentário não deveria ganhar a cor de `comment`"
        );
        assert!(!comment_cell.modifier.contains(Modifier::ITALIC));
    }

    /// `ae_syntax::Scope::key()` e as chaves que `ae-config` aceita
    /// em `theme.toml` (`crate::theme::SCOPE_KEYS`, privado) precisam
    /// combinar — um nome digitado errado de um lado faria
    /// `Theme::style` devolver silenciosamente `Style::default()`
    /// (nenhum destaque) em vez de um erro. Os escopos do tema
    /// padrão (ADR 0010, item 3) todos têm um estilo não-padrão
    /// declarado, então essa comparação pega a divergência.
    #[test]
    fn escopos_de_ae_syntax_tem_estilo_no_tema_padrao() {
        let theme = ae_config::Theme::default();
        for scope in [
            ae_syntax::Scope::Comment,
            ae_syntax::Scope::Keyword,
            ae_syntax::Scope::String,
            ae_syntax::Scope::Number,
            ae_syntax::Scope::Constant,
            ae_syntax::Scope::Type,
            ae_syntax::Scope::Definition,
            ae_syntax::Scope::Punctuation,
            ae_syntax::Scope::Operator,
            ae_syntax::Scope::Builtin,
            ae_syntax::Scope::Heading,
            ae_syntax::Scope::Code,
            ae_syntax::Scope::Link,
        ] {
            assert_ne!(
                theme.style(scope.key()),
                ae_config::Style::default(),
                "o escopo {scope:?} não tem nenhum estilo no tema padrão — chave {:?} \
                 incompatível entre ae-syntax e ae-config?",
                scope.key()
            );
        }
    }

    // docs/decisions/0011-quebra-de-linha.md

    fn app_with_wrap_on(content: &str) -> App {
        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in content.chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_end(cursor);
        }
        app.attach_config(
            ae_config::Config {
                wrap: ae_config::AutoSwitch::On,
                ..ae_config::Config::default()
            },
            None,
            None,
        );
        app
    }

    #[test]
    fn margem_mostra_numero_na_primeira_linha_visual_e_marcador_na_continuacao() {
        let mut app = app_with_wrap_on("0123456789 abcdefghij");

        // Régua de 1 dígito (gutter_width = 2) + 10 colunas de
        // conteúdo = 12; altura 4 = 2 linhas de conteúdo (status +
        // echo area levam as outras duas).
        let backend = TestBackend::new(12, 4);
        let mut terminal = Terminal::new(backend).expect("terminal de teste");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("desenhar");
        let buffer = terminal.backend().buffer();

        assert_eq!(buffer[(0u16, 0)].symbol(), "1");
        assert_eq!(buffer[(0u16, 1)].symbol(), "↪");
        assert_eq!(buffer[(0u16, 1)].fg, rgb(fossa::MUTED), "the cursor's line");

        assert_eq!(buffer[(2u16, 0)].symbol(), "0");
        assert_eq!(buffer[(2u16, 1)].symbol(), "a");
    }

    #[test]
    fn indentacao_pendurada_de_lista_markdown_alinha_a_continuacao() {
        // ADR 0011 §1: num .md, a continuação de um item de lista
        // alinha com o texto depois do marcador ("- "), não repete o
        // marcador — só a largura dele (2 colunas) vira recuo.
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("livro.md");
        std::fs::write(
            &path,
            "- item de lista bem longo que precisa quebrar a linha",
        )
        .unwrap();

        let mut app = App::with_layout(
            Document::open(&path).expect("abrir livro.md"),
            Layout::Qwerty,
        );
        assert!(app.effective_wrap(), "livro.md deveria quebrar (wrap=auto)");

        let backend = TestBackend::new(21, 4); // margin (6) + 15 of text
        let mut terminal = Terminal::new(backend).expect("terminal de teste");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("desenhar");
        let buffer = terminal.backend().buffer();

        assert_eq!(buffer[(6u16, 0)].symbol(), "-");
        assert_eq!(buffer[(6u16, 1)].symbol(), " ");
        assert_eq!(buffer[(7u16, 1)].symbol(), " ");
        assert_ne!(
            buffer[(8u16, 1)].symbol(),
            " ",
            "o texto da continuação deveria começar logo depois do recuo"
        );
    }

    #[test]
    fn cursor_no_limite_entre_dois_segmentos_fica_no_inicio_do_segundo() {
        let mut app = app_with_wrap_on("0123456789 abcdefghij");
        // Char 11 é o início de "abcdefghij" — exatamente a fronteira
        // entre os dois segmentos (o espaço, char 10, é descartado da
        // quebra).
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.set_cursor(cursor, 11);
        }

        let backend = TestBackend::new(12, 4);
        let mut terminal = Terminal::new(backend).expect("terminal de teste");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("desenhar");

        let cursor = terminal.get_cursor_position().expect("cursor desenhado");
        assert_eq!(
            (cursor.x, cursor.y),
            (2, 1),
            "deveria estar na coluna 0 do conteúdo (x=2, depois da régua), segunda linha visual"
        );
    }

    #[test]
    fn cursor_no_espaco_descartado_fica_no_inicio_da_proxima_linha_visual() {
        // ADR 0011 §2 (decisão): o espaço que não cabe e é descartado
        // da quebra (`wrap::wrap_line`) não pertence a nenhum dos dois
        // segmentos — o cursor sentado exatamente nele é tratado como
        // se já estivesse no início da continuação, nunca numa coluna
        // depois do fim da primeira linha visual.
        let mut app = app_with_wrap_on("0123456789 abcdefghij");
        // Char 10 é o próprio espaço descartado: "0123456789" termina
        // em 10, "abcdefghij" começa em 11.
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.set_cursor(cursor, 10);
        }

        let backend = TestBackend::new(12, 4);
        let mut terminal = Terminal::new(backend).expect("terminal de teste");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("desenhar");

        let cursor = terminal
            .get_cursor_position()
            .expect("cursor deveria estar visível mesmo no espaço descartado");
        assert!(
            cursor.x < 12,
            "coluna do cursor ({}) nunca pode passar da largura do terminal",
            cursor.x
        );
        assert_eq!(
            (cursor.x, cursor.y),
            (2, 1),
            "início da segunda linha visual — mesma posição de um cursor no char 11"
        );
    }

    #[test]
    fn selecao_atravessando_a_quebra_fica_reversa_nas_duas_linhas_visuais() {
        let mut app = app_with_wrap_on("0123456789 abcdefghij");
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.select_all(cursor);
        }

        let backend = TestBackend::new(12, 4);
        let mut terminal = Terminal::new(backend).expect("terminal de teste");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("desenhar");
        let buffer = terminal.backend().buffer();

        assert_eq!(buffer[(2u16, 0)].bg, rgb(fossa::REGION));
        assert_eq!(buffer[(2u16, 1)].bg, rgb(fossa::REGION));
    }

    #[test]
    fn destaque_de_sintaxe_continua_atraves_da_quebra() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("a.rs");
        let comment = format!("// {}", "palavra ".repeat(10));
        std::fs::write(&path, &comment).unwrap();

        let mut app = App::with_layout(Document::open(&path).expect("abrir a.rs"), Layout::Qwerty);
        app.attach_config(
            ae_config::Config {
                wrap: ae_config::AutoSwitch::On,
                ..ae_config::Config::default()
            },
            None,
            None,
        );

        let backend = TestBackend::new(16, 4);
        let mut terminal = Terminal::new(backend).expect("terminal de teste");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("desenhar");
        let buffer = terminal.backend().buffer();

        let comment = ae_config::Theme::default().style("comment").fg.unwrap();
        let comment_color = rgb(comment);
        assert_eq!(
            buffer[(6u16, 0)].fg,
            comment_color,
            "primeira linha visual deveria estar na cor de comentário"
        );
        assert_eq!(
            buffer[(6u16, 1)].fg,
            comment_color,
            "a continuação da quebra também é parte do mesmo comentário"
        );
    }

    #[test]
    fn line_numbers_desligado_remove_a_coluna_da_regua() {
        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "ola".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_end(cursor);
        }
        app.attach_config(
            ae_config::Config {
                line_numbers: false,
                ..ae_config::Config::default()
            },
            None,
            None,
        );

        let backend = TestBackend::new(30, 3);
        let mut terminal = Terminal::new(backend).expect("terminal de teste");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("desenhar");
        let buffer = terminal.backend().buffer();

        // sem régua, "ola" começa direto na coluna 0.
        let line: String = (0..3u16)
            .map(|col| buffer[(col, 0)].symbol().chars().next().unwrap_or(' '))
            .collect();
        assert_eq!(line, "ola");
    }

    #[test]
    fn paleta_rola_a_lista_pra_manter_a_selecao_visivel() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC");

        // terminal baixo o bastante pra caber bem menos que o
        // catálogo inteiro (dezenas de comandos) — move a seleção além
        // do que a primeira janela mostraria.
        for _ in 0..15 {
            app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        }
        let selected_name = app
            .palette
            .as_ref()
            .unwrap()
            .selected_entry()
            .unwrap()
            .description
            .clone();

        let rendered = render_to_string(&mut app, 50, 6);
        assert!(
            rendered.contains(&selected_name),
            "a linha selecionada ({selected_name:?}) deveria estar na janela visível:\n{rendered}"
        );
    }

    #[test]
    fn tela_com_paleta_de_comandos_vazia() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC");

        let rendered = render_to_string(&mut app, 50, 10);
        insta::assert_snapshot!(rendered);
    }

    /// The whole list: sections, keys in order, and `> name` on the
    /// commands without a key — never an empty key column.
    #[test]
    fn the_whole_palette_by_section() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC");
        let rendered = render_to_string(&mut app, 170, 240);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn tela_com_paleta_de_comandos_com_busca() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC");
        for c in "line".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }

        let rendered = render_to_string(&mut app, 50, 6);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn tela_com_paleta_de_comandos_com_marcador_destrutivo() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC");
        // "delete project history" (@ z) é o único comando
        // destrutivo do keymap padrão — busca restrita a ele.
        for c in "delete project history".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }

        let rendered = render_to_string(&mut app, 60, 6);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn tela_com_paleta_de_comandos_no_layout_abnt2() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        // move-right é "j k l ;" -> ";" no qwerty, "ç" no ABNT2
        // (docs/keys.md, "paleta de comandos": "no ABNT2, ç e não ;").
        let mut app = App::with_layout(Document::empty(), Layout::QwertyAbnt);
        app.press_keys("* SPC");
        for c in "next character".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }

        let rendered = render_to_string(&mut app, 50, 6);
        insta::assert_snapshot!(rendered);
    }

    /// The terminal cursor sits right after the typed text, past the
    /// space drawn after `>`, which the input itself doesn't have.
    #[test]
    fn the_command_line_cursor_accounts_for_the_space_after_the_prompt() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let mut terminal = Terminal::new(TestBackend::new(40, 6)).expect("test terminal");
        let mut cursor_after = |app: &mut App, key: char| {
            app.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
            terminal.draw(|frame| draw(frame, app)).expect("draw");
            terminal.get_cursor_position().expect("cursor").x
        };
        assert_eq!(cursor_after(&mut app, '>'), 3);
        assert_eq!(cursor_after(&mut app, 'g'), 4);
        assert_eq!(app.command_line.as_ref().unwrap().typed(), Some("g"));
    }

    /// docs/decisions/0014-linha-de-comando-direta.md (emenda da
    /// tecla de divisão: ">" substitui "/", que virou a divisão de
    /// janelas, docs/decisions/0015-windows.md) — ">" abre a linha de
    /// comando direta na echo area, sem tela cheia: o texto do buffer
    /// continua visível por cima (ao contrário da paleta).
    #[test]
    fn tela_com_linha_de_comando_direta_vazia() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "ola mundo".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_end(cursor);
        }
        app.handle_key(KeyEvent::new(KeyCode::Char('>'), KeyModifiers::NONE));

        let rendered = render_to_string(&mut app, 50, 6);
        insta::assert_snapshot!(rendered);
    }

    /// A lista de candidatos do último `Tab` (modo `Name`, mais de um
    /// candidato) aparece **acima** da linha de entrada, no estilo
    /// Helix — a linha de entrada sempre fica por último, encostada
    /// embaixo.
    #[test]
    fn tela_com_linha_de_comando_direta_e_candidatos_do_tab() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(KeyEvent::new(KeyCode::Char('>'), KeyModifiers::NONE));
        for c in "check".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));

        let rendered = render_to_string(&mut app, 50, 10);
        insta::assert_snapshot!(rendered);
    }

    /// Modo de argumentos com um erro de validação (`goto-line` com
    /// um texto que não é número) — mostra o erro na mesma linha, sem
    /// fechar a linha de comando (docs/decisions/0013-linha-de-
    /// comando.md item 1, reaproveitado pela linha de comando direta).
    #[test]
    fn tela_com_linha_de_comando_direta_em_modo_de_argumentos_com_erro() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "um\ndois\ntres".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_end(cursor);
        }
        app.handle_key(KeyEvent::new(KeyCode::Char('>'), KeyModifiers::NONE));
        for c in "goto-line abc".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        let rendered = render_to_string(&mut app, 50, 6);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn tela_com_seletor_de_arquivos_procurando() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        // Sem nenhum buffer aberto, nenhum recente e a varredura
        // ainda não entregou nada (acabou de começar numa thread
        // separada) — "procurando…" é o único estado determinístico
        // de desenhar logo depois de `Ctrl+o`, sem esperar o disco.
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));

        let rendered = render_to_string(&mut app, 50, 6);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn tela_com_seletor_de_arquivos_com_busca() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use std::time::Duration;

        let dir = tempfile::tempdir().expect("diretório temporário");
        std::fs::write(dir.path().join("widget.rs"), "").unwrap();
        std::fs::write(dir.path().join("outro.rs"), "").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.attach_project(
            ae_history::ProjectId::discover(dir.path()).expect("descobrir projeto"),
            tempfile::tempdir().unwrap().keep(),
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));

        let deadline = clock::now() + Duration::from_secs(10);
        while app.file_selector_is_scanning() {
            app.poll_file_selector();
            assert!(clock::now() < deadline, "varredura não terminou a tempo");
            std::thread::sleep(Duration::from_millis(2));
        }
        for c in "widget".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }

        let rendered = render_to_string(&mut app, 50, 6);
        insta::assert_snapshot!(rendered);
    }

    // docs/decisions/0015-windows.md §4 — rendering every window, not
    // just the active one.

    #[test]
    fn screen_with_two_windows_side_by_side() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "ola mundo".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_end(cursor);
        }

        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)); // "/": split prefix
        app.handle_key(KeyEvent::new(KeyCode::Char(';'), KeyModifiers::NONE)); // ;: split-right

        let rendered = render_to_string(&mut app, 30, 5);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn screen_with_three_windows_in_an_l_shape() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);

        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)); // "/": split prefix
        app.handle_key(KeyEvent::new(KeyCode::Char(';'), KeyModifiers::NONE)); // ;: split-right
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)); // "/": split prefix
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)); // k: split-below

        let rendered = render_to_string(&mut app, 30, 7);
        insta::assert_snapshot!(rendered);
    }

    /// Visual confirmation for docs/decisions/0015-windows.md §5 (PR
    /// 2, item 4) — `App::tests::
    /// closing_a_buffer_shown_in_two_windows_falls_every_window_back_to_another_buffer`
    /// already covers the logic; this renders the result, so both
    /// windows ending up on the fallback buffer is visible, not just
    /// asserted on `window.buffer`.
    #[test]
    fn closing_a_buffer_shown_in_two_windows_falls_both_back_to_the_other_buffer() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        // Built directly on the `Document` (not typed through
        // `handle_key`): plain letters self-insert only in `Insert`
        // state, and `App::with_layout` starts in `Visual`, the same
        // reason `screen_with_two_windows_side_by_side` above does
        // this too.
        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "buffer um".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);

        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)); // "/": split prefix
        app.handle_key(KeyEvent::new(KeyCode::Char(';'), KeyModifiers::NONE)); // ;: split-right
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)); // "/": split prefix
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE)); // k: split-below

        // A second buffer, opened into the third window, then that
        // window closed again — the buffer stays open (closing a
        // window never closes the buffer it showed), just not shown
        // anywhere, which is exactly the fallback both remaining
        // windows should land on below.
        let dir = tempfile::tempdir().expect("diretório temporário");
        let other_path = dir.path().join("outro.txt");
        std::fs::write(&other_path, "buffer dois").unwrap();
        app.attach_project(
            ae_history::ProjectId::discover(dir.path()).expect("descobrir projeto"),
            tempfile::tempdir().unwrap().keep(),
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
        for ch in other_path.to_str().unwrap().chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        app.press_keys("# q q");

        app.run_command("close-buffer"); // close-buffer: unsaved, asks to confirm first
        app.run_command("close-buffer"); // close-buffer again: closes without saving

        let rendered = render_to_string(&mut app, 30, 6);
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn only_the_active_windows_line_says_the_mode_and_the_other_is_dim() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)); // "/": split prefix
        app.handle_key(KeyEvent::new(KeyCode::Char(';'), KeyModifiers::NONE)); // ;: split-right

        let backend = TestBackend::new(20, 4);
        let mut terminal = Terminal::new(backend).expect("terminal de teste");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("desenhar");
        let buffer = terminal.backend().buffer();

        // width 20, ratio 0.5: left window is columns 0..10, a
        // 1-column separator at 10, the right (active) window is
        // columns 11..20 — see WindowTree::collect_rects. Row 2 is
        // each window's own status line (content gets rows 0..2 of a
        // 3-row-tall windows_area; the 4th row is the echo area).
        let status_row = 2;
        let left_status = &buffer[(0u16, status_row)];
        let right_status = &buffer[(11u16, status_row)];
        assert_eq!(
            left_status.bg,
            rgb(fossa::PANEL),
            "the inactive window's status line should have the dark bar background"
        );
        assert_eq!(left_status.fg, rgb(fossa::DIM));
        assert_eq!(right_status.bg, rgb(fossa::ACCENT), "the mode's block");
    }

    /// Review finding on the active-window-style amendment (PR 63):
    /// `dim_toward_background` only blends `Color::Rgb`, so a style
    /// with no foreground at all, or a named/indexed one, used to
    /// come out of `dim_style` completely undimmed. Can't build an
    /// actual `ae_config::Theme` with no `"text"` scope through the
    /// public loader to exercise `resolved_style` end to end — the
    /// embedded default always seeds `"text"`'s `fg`, and a user
    /// theme only overrides it field by field, never removes it —
    /// but a theme like that is exactly what would make
    /// `resolved_style` produce the no-fg `Style` this test builds
    /// directly.
    #[test]
    fn dim_style_without_an_rgb_fg_falls_back_to_modifier_dim() {
        let no_fg = dim_style(Style::default());
        assert_eq!(no_fg.fg, None);
        assert!(
            no_fg.add_modifier.contains(Modifier::DIM),
            "no fg at all (a theme with no \"text\" scope) should dim via Modifier::DIM"
        );

        let named = dim_style(Style::default().fg(Color::Red));
        assert_eq!(
            named.fg,
            Some(Color::Red),
            "a named color can't be blended, so it's left as is"
        );
        assert!(
            named.add_modifier.contains(Modifier::DIM),
            "a named color should dim via Modifier::DIM"
        );

        let normal_text = rgb(fossa::FG);
        let rgb = dim_style(Style::default().fg(normal_text));
        assert_eq!(rgb.fg, Some(dim_toward_background(normal_text)));
        assert!(
            !rgb.add_modifier.contains(Modifier::DIM),
            "an Rgb color blends instead of falling back to Modifier::DIM"
        );
    }

    /// docs/decisions/0015-windows.md, active-window-style amendment
    /// — `dim_inactive_windows` defaults to `true`: the inactive
    /// (left) window's text and gutter number both blend toward
    /// `BACKGROUND`; the active (right) window's don't change at
    /// all.
    #[test]
    fn inactive_window_text_and_gutter_are_dimmed_the_active_one_is_not() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        document.insert_char(&mut scratch_cursor, 'x');
        let mut app = App::with_layout(document, Layout::Qwerty);
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)); // "/": split prefix
        app.handle_key(KeyEvent::new(KeyCode::Char(';'), KeyModifiers::NONE)); // ;: split-right

        let backend = TestBackend::new(20, 4);
        let mut terminal = Terminal::new(backend).expect("terminal de teste");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("desenhar");
        let buffer = terminal.backend().buffer();

        let normal_text = rgb(fossa::FG);
        let gutter_width = 2u16; // "1 " — a single-line document, one digit

        // Content: the "x", at local column `gutter_width` of each
        // window — left window starts at screen column 0, right at
        // 11 (see the status-line test above for the split layout).
        let left_text = &buffer[(gutter_width, 0)];
        let right_text = &buffer[(11 + gutter_width, 0)];
        assert_eq!(
            left_text.fg,
            dim_toward_background(normal_text),
            "the inactive window's text should be dimmed"
        );
        assert_eq!(
            right_text.fg, normal_text,
            "the active window's text should render exactly as always"
        );

        // Gutter: the "1" at local column 0 of each window.
        let left_gutter = &buffer[(0u16, 0)];
        let right_gutter = &buffer[(11u16, 0)];
        assert_eq!(
            left_gutter.fg,
            dim_toward_background(rgb(fossa::DIM)),
            "the inactive window's gutter should be dimmed"
        );
        assert_eq!(
            right_gutter.fg,
            rgb(fossa::FG),
            "the active window's, on the cursor's line"
        );
    }

    /// Same amendment — `dim_inactive_windows = false` turns off the
    /// text/gutter dimming, but the status line's own dark bar
    /// (`only_the_active_windows_line_says_the_mode_and_the_other_is_dim`)
    /// is unconditional: it's the one signal left telling windows
    /// apart when this option is off.
    #[test]
    fn dim_inactive_windows_false_keeps_text_normal_but_keeps_the_dark_bar() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        document.insert_char(&mut scratch_cursor, 'x');
        let mut app = App::with_layout(document, Layout::Qwerty);
        app.attach_config(
            ae_config::Config {
                dim_inactive_windows: false,
                ..ae_config::Config::default()
            },
            None,
            None,
        );
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE)); // "/": split prefix
        app.handle_key(KeyEvent::new(KeyCode::Char(';'), KeyModifiers::NONE)); // ;: split-right

        let backend = TestBackend::new(20, 4);
        let mut terminal = Terminal::new(backend).expect("terminal de teste");
        terminal
            .draw(|frame| draw(frame, &mut app))
            .expect("desenhar");
        let buffer = terminal.backend().buffer();

        let normal_text = rgb(fossa::FG);
        let gutter_width = 2u16;

        let left_text = &buffer[(gutter_width, 0)];
        assert_eq!(
            left_text.fg, normal_text,
            "with the option off, the inactive window's text stays undimmed"
        );

        let status_row = 2;
        let left_status = &buffer[(0u16, status_row)];
        assert_eq!(
            left_status.bg,
            rgb(fossa::PANEL),
            "the dark bar stays even with dim_inactive_windows = false"
        );
    }

    // --- docs/decisions/0017-search-and-replace.md ---

    fn replace_screen_app(content: &str) -> App {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in content.chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        app
    }

    fn press(app: &mut App, code: ratatui::crossterm::event::KeyCode) {
        use ratatui::crossterm::event::{KeyEvent, KeyModifiers};
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn press_alt(app: &mut App, code: ratatui::crossterm::event::KeyCode) {
        use ratatui::crossterm::event::{KeyEvent, KeyModifiers};
        app.handle_key(KeyEvent::new(code, KeyModifiers::ALT));
    }

    fn type_in(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, ratatui::crossterm::event::KeyCode::Char(c));
        }
    }

    /// docs/decisions/0018-multiple-selections.md §2: `| f` shows only
    /// the search field, its own label and count, and no step option.
    #[test]
    fn screen_with_the_select_matches_prompt() {
        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "foo bar foo\nbaz foo".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        type_in(&mut app, "|f");
        type_in(&mut app, "foo");
        insta::assert_snapshot!(render_to_string(&mut app, 60, 7));
    }

    /// ADR 0018 §6: `Space r` over several selections says how many.
    #[test]
    fn screen_with_the_replace_prompt_over_several_selections() {
        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "foo bar foo\nbaz foo".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        *app.document_and_cursors_mut().1 = ae_text::Cursors::from_ranges(
            vec![
                ae_text::Cursor {
                    position: 7,
                    selection_anchor: Some(0),
                },
                ae_text::Cursor {
                    position: 19,
                    selection_anchor: Some(12),
                },
            ],
            0,
        );
        type_in(&mut app, " r");
        type_in(&mut app, "foo");
        let screen = render_to_string(&mut app, 80, 7);
        assert!(screen.contains("in 2 selections"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    #[test]
    fn what_comma_evaluated_shows_dimmed_after_its_line_until_an_edit() {
        use ratatui::crossterm::event::KeyCode;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("try.ashl");
        std::fs::write(&path, "(* 6 7)\n(list 1 2)").unwrap();
        let mut app = App::with_layout(
            ae_text::Document::open(&path).unwrap(),
            ae_keys::Layout::Qwerty,
        );
        type_in(&mut app, ",,");
        let screen = render_to_string(&mut app, 40, 4);
        assert!(screen.contains("(* 6 7)  ⇒ 42"), "{screen}");
        assert!(!screen.contains("(list 1 2)  ⇒"), "{screen}");
        press(&mut app, KeyCode::Char('k'));
        type_in(&mut app, ":,,");
        let screen = render_to_string(&mut app, 40, 4);
        assert!(screen.contains("(list 1 2)  ⇒ (1 2)"), "{screen}");
        assert!(
            !screen.contains("(* 6 7)  ⇒"),
            "one note at a time: {screen}"
        );
        type_in(&mut app, "d-");
        let screen = render_to_string(&mut app, 40, 4);
        assert!(!screen.contains("⇒"), "{screen}");
    }

    #[test]
    fn a_long_value_after_its_line_is_cut_short() {
        assert_eq!(evaluated_note("42"), "  ⇒ 42");
        let long = evaluated_note(&"x".repeat(100));
        assert!(long.ends_with('…'));
        assert_eq!(long.chars().count(), 4 + EVALUATED_NOTE_WIDTH + 1);
        assert_eq!(evaluated_note("\"a\nb\""), "  ⇒ \"a b\"");
    }

    #[test]
    fn screen_with_the_replace_prompt_and_its_preview() {
        use ratatui::crossterm::event::KeyCode;
        let mut app = replace_screen_app("foo bar foo\nbaz foo");
        type_in(&mut app, "foo");
        press(&mut app, KeyCode::Tab);
        type_in(&mut app, "qux");
        insta::assert_snapshot!(render_to_string(&mut app, 60, 7));
    }

    #[test]
    fn screen_with_the_replace_prompt_before_the_replacement_only_highlights() {
        let mut app = replace_screen_app("foo bar foo");
        type_in(&mut app, "foo");
        insta::assert_snapshot!(render_to_string(&mut app, 60, 5));
    }

    #[test]
    fn screen_with_the_replace_confirm_step() {
        use ratatui::crossterm::event::KeyCode;
        let mut app = replace_screen_app("foo bar foo\nbaz foo");
        type_in(&mut app, "foo");
        press(&mut app, KeyCode::Tab);
        type_in(&mut app, "qux");
        press_alt(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter); // accept the first
        press(&mut app, KeyCode::Char('u')); // skip the second
        insta::assert_snapshot!(render_to_string(&mut app, 70, 8));
    }

    #[test]
    fn screen_with_an_invalid_replace_regex() {
        use ratatui::crossterm::event::KeyCode;
        let mut app = replace_screen_app("foo");
        press_alt(&mut app, KeyCode::Char('r'));
        type_in(&mut app, "(");
        insta::assert_snapshot!(render_to_string(&mut app, 70, 5));
    }

    #[test]
    fn screen_with_replace_on_the_command_line() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "foo bar foo".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        app.handle_key(KeyEvent::new(KeyCode::Char('>'), KeyModifiers::NONE));
        type_in(&mut app, "replace /foo/qux/");
        insta::assert_snapshot!(render_to_string(&mut app, 60, 5));
    }

    /// docs/fossa.md, "The code": in a match and in marked text a
    /// token's colour gives way to `fg`, and its weight stays.
    #[test]
    fn marked_text_and_a_match_are_drawn_in_fg() {
        let source = "fn f() {} // why";
        let path = std::path::PathBuf::from("a.rs");
        let highlights = ae_syntax::Highlighter::new(Some(&path), true, source)
            .highlights(source, 0..source.len() as u32);
        let whole = [SelectionMark {
            start: 0,
            end: source.len(),
            kind: SelectionKind::Primary,
        }];
        let line = |theme: &ae_config::Theme, marks: &[SelectionMark], dim: bool| {
            let text = source.to_string();
            styled_line(text, 0, 0, &highlights, &[], theme, marks, false, dim)
        };
        for name in ae_config::ThemeName::NAMES {
            let name = ae_config::ThemeName::from_name(name).unwrap();
            let theme = ae_config::Theme::built_in(name);
            let marked = line(&theme, &whole, false);
            for span in &marked.spans {
                assert_eq!(span.style.fg, Some(rgb(fossa::FG)), "{span:?}");
                assert_eq!(span.style.bg, Some(rgb(fossa::REGION)), "{span:?}");
            }
            assert!(marked.spans[0].style.add_modifier.contains(Modifier::BOLD));

            let matched = PreviewMark {
                from: 0,
                to: source.len(),
                text: String::new(),
                kind: MarkKind::Highlight,
                current: true,
            };
            let plain = line(&theme, &[], false);
            let end = source.len();
            for (c, style, _) in preview_cells(&plain, 0, end, true, &[matched], &theme) {
                assert_eq!(style.fg, Some(rgb(fossa::FG)), "{c:?}");
                assert_eq!(style.bg, Some(rgb(fossa::MATCH)), "{c:?}");
            }
            // A window that isn't active stays quiet.
            let quiet = Some(dim_toward_background(rgb(fossa::FG)));
            let away = line(&theme, &whole, true);
            assert!(away.spans.iter().all(|span| span.style.fg == quiet));
        }
        // console reverses the token's own colour.
        let console = include_str!("../../../contrib/themes/console.toml");
        let console = ae_config::Theme::over_default(console).unwrap();
        let colours = |marks: &[SelectionMark]| -> Vec<Option<Color>> {
            let line = line(&console, marks, false);
            line.spans.iter().map(|span| span.style.fg).collect()
        };
        assert_eq!(colours(&whole), colours(&[]));
    }

    /// Snapshots only show symbols; this checks the styles §4 asks for:
    /// old text struck through and dim, new text in `ui.replace.new`,
    /// the current match in `ui.replace.current`.
    #[test]
    fn the_preview_strikes_the_old_text_and_styles_the_new() {
        use ratatui::crossterm::event::KeyCode;
        let mut app = replace_screen_app("ab ab");
        type_in(&mut app, "ab");
        press(&mut app, KeyCode::Tab);
        type_in(&mut app, "X");

        let backend = TestBackend::new(30, 4);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal.draw(|frame| draw(frame, &mut app)).expect("draw");
        let buffer = terminal.backend().buffer();
        let gutter = 2; // "1 "
        let row: String = (0..10)
            .map(|x| buffer[(gutter + x, 0)].symbol().to_string())
            .collect();
        assert!(row.starts_with("abX abX"), "{row:?}");

        let old = buffer[(gutter, 0)].style();
        assert!(old.add_modifier.contains(Modifier::CROSSED_OUT));
        assert!(old.add_modifier.contains(Modifier::DIM));
        let current_new = buffer[(gutter + 2, 0)].style();
        assert_eq!(current_new.fg, Some(rgb(fossa::LIVE)), "still new text");
        assert_eq!(current_new.bg, Some(rgb(fossa::MATCH)), "current match");
        let other_new = buffer[(gutter + 6, 0)].style();
        assert_ne!(other_new.bg, Some(rgb(fossa::MATCH)));
        assert_eq!(other_new.fg, Some(rgb(fossa::LIVE)));
        assert!(
            !buffer[(gutter + 3, 0)]
                .style()
                .add_modifier
                .contains(Modifier::CROSSED_OUT)
        );
    }

    #[test]
    fn the_preview_shows_only_in_the_active_window() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut document = Document::empty();
        let mut scratch_cursor = ae_text::Cursor::at_start();
        for ch in "foo".chars() {
            document.insert_char(&mut scratch_cursor, ch);
        }
        let mut app = App::with_layout(document, Layout::Qwerty);
        app.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE));
        type_in(&mut app, "foo");
        press(&mut app, KeyCode::Tab);
        type_in(&mut app, "bar");
        insta::assert_snapshot!(render_to_string(&mut app, 40, 9));
    }

    /// With wrap on, a replacement longer than the window wraps with
    /// its line instead of being clipped (docs/decisions/
    /// 0017-search-and-replace.md §4): the struck old text and the new
    /// text are wrapped together, and the gutter follows.
    #[test]
    fn screen_with_a_wrapped_replace_preview() {
        use ratatui::crossterm::event::KeyCode;
        let mut app = app_with_wrap_on("say hi to everyone\nnext line");
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_start(cursor);
        }
        app.handle_key(ratatui::crossterm::event::KeyEvent::new(
            KeyCode::Char(' '),
            ratatui::crossterm::event::KeyModifiers::NONE,
        ));
        press(&mut app, KeyCode::Char('r'));
        type_in(&mut app, "hi");
        press(&mut app, KeyCode::Tab);
        type_in(&mut app, "hello there, wonderful");
        insta::assert_snapshot!(render_to_string(&mut app, 30, 8));

        // In the confirm step the cursor sits on the current match's
        // old text, on its composed row.
        press_alt(&mut app, KeyCode::Enter);
        let backend = TestBackend::new(30, 8);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal.draw(|frame| draw(frame, &mut app)).expect("draw");
        let gutter = 2;
        terminal
            .backend_mut()
            .assert_cursor_position((gutter + 4, 0));
    }

    /// A composed line that pushes the current match below the window
    /// drops rows at the top so it stays in view.
    #[test]
    fn a_wrapped_preview_keeps_the_current_match_on_screen() {
        use ratatui::crossterm::event::KeyCode;
        let mut app = app_with_wrap_on("x x x x x\ny\nz\nx");
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_start(cursor);
        }
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Char('r'));
        type_in(&mut app, "x");
        press(&mut app, KeyCode::Tab);
        type_in(&mut app, "a long replacement");
        press_alt(&mut app, KeyCode::Enter);
        for _ in 0..5 {
            press(&mut app, KeyCode::Char('k')); // to the last x, line 4
        }
        let screen = render_to_string(&mut app, 30, 13);
        assert!(screen.contains("4 xa long"), "{screen}");
        insta::assert_snapshot!(screen);
    }

    /// docs/decisions/0018-multiple-selections.md §5: the primary
    /// selection on the region's background, another selection on a
    /// darker one, a secondary cursor as one accent cell, and "2 sel" in the
    /// status line.
    #[test]
    fn primary_and_secondary_selections_and_the_count_in_the_status_line() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        use ratatui::style::Modifier as StyleModifier;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "foo x\nfoo y\n").unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        app.press_keys("| TAB TAB");
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.cursors().len(), 2);

        let backend = TestBackend::new(30, 5);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let x0 = (0..30u16)
            .find(|&x| buffer[(x, 0)].symbol() == "f")
            .expect("the first line is drawn");

        let scope = |key: &str| ui_scope_style(app.theme(), key);

        // Line 1: the secondary selection "foo", then its head's cell.
        for x in x0..x0 + 3 {
            assert_eq!(Some(buffer[(x, 0)].bg), scope("ui.selection.secondary").bg);
            assert!(!buffer[(x, 0)].modifier.contains(StyleModifier::REVERSED));
            assert!(!buffer[(x, 0)].modifier.contains(StyleModifier::UNDERLINED));
        }
        assert_eq!(buffer[(x0 + 3, 0)].bg, rgb(fossa::ACCENT));
        // Line 2: the primary selection.
        for x in x0..x0 + 3 {
            assert_eq!(buffer[(x, 1)].bg, rgb(fossa::REGION));
        }
        let screen = render_to_string(&mut app, 30, 5);
        let status = screen.lines().nth(3).unwrap();
        assert!(status.ends_with("2 sel  2:4 "), "{status}");
    }

    /// The close prefix (docs/keys.md §5.8): while `# q` is pending,
    /// every window shows its number large in its centre; the labels
    /// go away once the prefix resolves.
    #[test]
    fn window_number_labels_while_the_close_prefix_is_pending() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let plain = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        for c in "/;/k".chars() {
            app.handle_key(plain(c));
        }
        let before = render_to_string(&mut app, 60, 20);
        assert!(!before.contains('█'), "no labels before the prefix");

        app.press_keys("# q");
        let labelled = render_to_string(&mut app, 60, 20);
        insta::assert_snapshot!(labelled);

        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(!render_to_string(&mut app, 60, 20).contains('█'));
    }

    /// `#` alone labels them too: the digits go to a window. Not once it
    /// is re-armed, when a digit is no longer read there.
    #[test]
    fn window_number_labels_while_the_windows_prefix_is_pending() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.run_command("split-right");
        app.run_command("split-below");
        app.press_keys("#");
        insta::assert_snapshot!(render_to_string(&mut app, 60, 20));
        app.press_keys("+");
        assert!(!render_to_string(&mut app, 60, 20).contains('█'));
    }

    #[test]
    fn screen_with_an_explanation() {
        for (name, width, keys) in [
            ("wide", 70, "? d w ;"),
            ("narrow", 34, "? d w ;"),
            ("abnt", 70, "? M-/ ç"),
            ("nothing", 70, "? d z"),
            ("asking", 70, "? #"),
        ] {
            let layout = if name == "abnt" {
                Layout::QwertyAbnt
            } else {
                Layout::Qwerty
            };
            let mut app = App::with_layout(Document::empty(), layout);
            app.press_keys(keys);
            insta::assert_snapshot!(
                format!("screen_with_an_explanation_{name}"),
                render_to_string(&mut app, width, 14)
            );
        }
    }

    /// ADR 0026 §2: one window along the bottom, for the messages, long
    /// values and long answers.
    #[test]
    fn screen_with_the_bottom_window() {
        let mut app = app_on_some_text();
        render_to_string(&mut app, 60, 20);
        app.say(Said::Done, "Saved.");
        app.press_keys("* >");
        insta::assert_snapshot!(
            "screen_with_the_messages_at_the_bottom",
            render_to_string(&mut app, 60, 20)
        );
        app.press_keys("M-l");
        app.open_special_buffer("ashilla", "first line\nsecond line");
        insta::assert_snapshot!(
            "screen_with_a_value_at_the_bottom",
            render_to_string(&mut app, 60, 20)
        );
        render_to_string(&mut app, 20, 20);
        app.press_keys("? d w ;");
        insta::assert_snapshot!(
            "screen_with_a_long_answer_at_the_bottom",
            render_to_string(&mut app, 20, 20)
        );
    }

    /// ADR 0026 §2: a column on the edge, alone and beside splits, and
    /// the split it becomes where there is no room for it.
    #[test]
    fn screens_with_a_side_column() {
        let source = "[[window_rule]]\nkind = \"page\"\nopen = \"side\"\nedge = \"right\"\n\
                      columns = 24\n";
        let rules = ae_config::parse_window_rules("config.toml".as_ref(), source).unwrap();
        let config = ae_config::Config {
            window_rules: rules.rules,
            ..ae_config::Config::default()
        };
        for (name, width, keys) in [
            ("alone", 80, None),
            ("beside_splits", 80, Some("/ k / ;")),
            ("without_room", 62, None),
        ] {
            let mut app = app_on_some_text();
            app.attach_config(config.clone(), None, None);
            render_to_string(&mut app, width, 14);
            if let Some(keys) = keys {
                app.press_keys(keys);
            }
            app.open_special_buffer("sponsor", "a page\nof text");
            insta::assert_snapshot!(
                format!("screen_with_a_side_column_{name}"),
                render_to_string(&mut app, width, 14)
            );
            // Much narrower than it opened in: still drawn.
            render_to_string(&mut app, 12, 4);
        }
    }

    #[test]
    fn screen_with_a_command_explained() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("? SPC");
        for c in "history-delete".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        insta::assert_snapshot!(
            "screen_choosing_a_command_to_explain",
            render_to_string(&mut app, 70, 6)
        );
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        insta::assert_snapshot!(render_to_string(&mut app, 70, 6));
    }

    #[test]
    fn screens_with_the_list_of_lists_and_the_windows() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.run_command("split-right");
        render_to_string(&mut app, 60, 10);
        app.press_keys("* *");
        insta::assert_snapshot!(
            "screen_with_the_list_of_lists",
            render_to_string(&mut app, 60, 10)
        );
        app.press_keys("ESC * #");
        insta::assert_snapshot!(
            "screen_with_the_window_list",
            render_to_string(&mut app, 60, 6)
        );
    }

    /// The question about unsaved changes shows under the list.
    #[test]
    fn screen_asking_before_closing_from_the_buffer_list() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("RET a M-SPC * b <delete>");
        insta::assert_snapshot!(render_to_string(&mut app, 80, 6));
    }

    /// A list longer than the screen keeps both the highlighted row and
    /// the message in view.
    #[test]
    fn a_long_list_leaves_room_for_its_message() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC <up>");
        app.say(Said::Done, "a message");
        let drawn = render_to_string(&mut app, 60, 8);
        let rows: Vec<&str> = drawn.lines().collect();
        assert!(rows[5].contains("> sponsor"), "{drawn}");
        assert!(rows[7].contains("a message"), "{drawn}");
    }

    /// The palette lists the new keys: the close prefix's (`# q j`,
    /// `# q 1`) and the multiple-selections prefix's (`| k`).
    #[test]
    fn the_palette_shows_the_close_and_selections_keys() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        for (query, expected) in [
            ("close the window to the left", "# q j"),
            ("close window 1", "# q 1"),
            ("add a cursor below", "| k"),
        ] {
            let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
            app.press_keys("* SPC");
            for c in query.chars() {
                app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
            }
            let rendered = render_to_string(&mut app, 60, 10);
            assert!(
                rendered
                    .lines()
                    .any(|line| line.trim_end().ends_with(expected) && line.contains(query)),
                "{query}:\n{rendered}"
            );
        }
    }

    /// A generated read-only buffer (the `sponsor` page) never shows
    /// "+", and isn't drawn as a review diff: its "- " list items
    /// stay in the normal text colour, not the removal red.
    #[test]
    fn the_sponsor_page_is_plain_text_with_no_modified_marker() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(KeyEvent::new(KeyCode::Char('>'), KeyModifiers::NONE));
        for c in "sponsor".chars() {
            app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        let backend = TestBackend::new(100, 12);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal.draw(|frame| draw(frame, &mut app)).expect("draw");
        let buffer = terminal.backend().buffer();
        let row = |y: u16| {
            (0..100u16)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        };
        let status = (0..12).map(row).find(|r| r.starts_with(" VISUAL")).unwrap();
        assert!(status.contains("*sponsor*"), "{status}");
        assert!(!status.contains('+'), "{status}");
        let removed = rgb(fossa::ERROR);
        for y in 0..12u16 {
            for x in 0..100u16 {
                assert_ne!(buffer[(x, y)].fg, removed, "removed at {x},{y}: {}", row(y));
            }
        }
    }

    #[test]
    fn screen_with_the_buffer_list() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let press = |app: &mut App, code: KeyCode, modifiers: KeyModifiers| {
            app.handle_key(KeyEvent::new(code, modifiers));
        };

        let dir = tempfile::tempdir().expect("temp dir");
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.start_on_intro();
        for name in ["notes.md", "main.rs"] {
            let path = dir.path().join(name);
            std::fs::write(&path, "x\n").unwrap();
            press(&mut app, KeyCode::Char('o'), KeyModifiers::CONTROL);
            for c in path.to_str().unwrap().chars() {
                press(&mut app, KeyCode::Char(c), KeyModifiers::NONE);
            }
            press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        }
        press(&mut app, KeyCode::Enter, KeyModifiers::NONE); // Insert
        press(&mut app, KeyCode::Char('y'), KeyModifiers::NONE); // unsaved
        press(&mut app, KeyCode::Char(' '), KeyModifiers::ALT); // Visual
        app.press_keys("* b");

        // Trailing spaces trimmed: their count depends on how long the
        // temporary directory's path is.
        let rendered = render_to_string(&mut app, 50, 6)
            .replace(dir.path().to_str().unwrap(), "/project")
            .lines()
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("\n");
        insta::assert_snapshot!(rendered);
    }

    #[test]
    fn the_largest_uncovered_part_is_beside_a_centred_box() {
        let area = Rect::new(0, 0, 100, 30);
        let part = |covers: &[Rect]| largest_uncovered(area, covers.iter().copied());
        assert_eq!(part(&[]), Some(area));
        assert_eq!(
            part(&[Rect::new(20, 6, 60, 18)]),
            Some(Rect::new(0, 0, 20, 30)),
            "the whole height at its left, not the strip above it"
        );
        assert_eq!(
            part(&[Rect::new(10, 0, 90, 30), Rect::new(0, 0, 10, 15)]),
            Some(Rect::new(0, 15, 10, 15))
        );
        assert_eq!(part(&[area]), None);
    }

    /// ae with `/ ;` and *scratch*, on some Ashilla, over the splits.
    fn app_with_the_scratchpad() -> App {
        let mut document = Document::empty();
        let text: String = (1..=40)
            .map(|n| format!("line {n:02} {}\n", "of the text ".repeat(4)))
            .collect();
        document.replace_all(&mut ae_text::Cursor::at_start(), &text);
        let mut app = App::with_layout(document, Layout::Qwerty);
        app.set_last_window_area(Rect::new(0, 0, 80, 23));
        app.press_keys("/ ;");
        app.run_command("scratch");
        app.press_keys("RET ( + SPC 1 SPC 2 ) M-SPC");
        app
    }

    /// Where the terminal's cursor is, if anywhere: it stays at the
    /// origin, which no window's text uses, when nothing places it.
    fn terminal_cursor(app: &mut App, width: u16, height: u16) -> Option<Position> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
        terminal.draw(|frame| draw(frame, app)).expect("draw");
        let position = terminal.get_cursor_position().expect("a position");
        (position != Position::ORIGIN).then_some(position)
    }

    #[test]
    fn screens_with_the_scratchpad() {
        let mut app = app_with_the_scratchpad();
        let mut screen = |name: &str, keys: &str, (width, height)| {
            app.press_keys(keys);
            insta::assert_snapshot!(name, render_to_string(&mut app, width, height));
        };
        screen("scratchpad_over_splits", "", (80, 24));
        // Inactive; then the numbers: one that is half covered moves.
        screen("scratchpad_inactive", "M-j", (80, 24));
        screen("scratchpad_numbers", "#", (80, 24));
        screen("scratchpad_zoomed", "3 # RET", (80, 24));
        // Under 60 columns or 15 rows, all of the windows' area.
        screen("scratchpad_small", "# RET", (59, 24));
        screen("scratchpad_under_a_list", "* b", (80, 24));
        screen("scratchpad_hidden", "ESC # s", (80, 24));
    }

    #[test]
    fn a_floating_window_is_dimmed_like_any_other_when_inactive() {
        let mut app = app_with_the_scratchpad();
        let mut cells = |keys: &str| {
            app.press_keys(keys);
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
            terminal.draw(|frame| draw(frame, &mut app)).expect("draw");
            let buffer = terminal.backend().buffer();
            let outer = Rect::new(16, 5, 48, 13);
            assert_eq!(buffer[(outer.x, outer.y)].symbol(), "╭");
            let status = &buffer[(outer.x + 1, outer.bottom() - 2)];
            (buffer[(outer.x, outer.y)].style(), status.style())
        };
        let active = cells("");
        let inactive = cells("M-j");
        assert_ne!(active.0, inactive.0, "the border");
        assert_eq!(active.1.bg, Some(rgb(fossa::ACCENT)));
        assert_eq!(inactive.1.bg, Some(rgb(fossa::PANEL)));
    }

    #[test]
    fn the_cursor_is_in_the_active_window_and_never_over_what_covers_it() {
        let mut app = app_with_the_scratchpad();
        let boxed = Rect::new(16, 5, 48, 13);
        let cursor = terminal_cursor(&mut app, 80, 24);
        assert!(cursor.is_some_and(|cursor| boxed.contains(cursor)));

        // The split on the left has its cursor in the corner, in sight.
        app.press_keys("M-j");
        let cursor = terminal_cursor(&mut app, 80, 24);
        assert!(cursor.is_some_and(|cursor| !boxed.contains(cursor)));
        // Then under the box, and in sight again once that hides.
        app.press_keys("k k k k k k k k w ; w ; w ; w ; w ; w ;");
        assert_eq!(terminal_cursor(&mut app, 80, 24), None);
        app.press_keys("# s # s");
        assert!(terminal_cursor(&mut app, 80, 24).is_some());
    }
}

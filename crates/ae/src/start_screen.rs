//! The start screen (docs/keys.md §5.13): plain text drawn over the
//! empty, read-only `*intro*` buffer, in whichever window shows it, in
//! the spirit of Vim's intro screen. It is drawn, never buffer text;
//! entering Insert on `*intro*` starts a new `[no name]` buffer
//! (`App::handle_key`).
//!
//! Every word comes from the catalog; every key comes from the keymap
//! through `Machine::command_catalog`, so a remap (or the ABNT2 layout)
//! shows on the screen. The one live line — unreviewed AI hunks —
//! comes from the history and the review, computed by
//! `App::pending_ai_review`.

use std::time::SystemTime;

use ae_keys::CatalogEntry;
use ae_translations::tr;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::app::App;
use crate::ui::ui_scope_style;

/// The start screen's live-line cache, kept while `*intro*` is open.
/// Only the live line needs state; everything else is read from the catalog and the keymap at
/// draw time.
pub struct StartScreen {
    pub(crate) pending: Option<PendingReview>,
    /// `journal.jsonl`'s `mtime`/size when `pending` was computed —
    /// `App::refresh_start_screen` recomputes only when it changed.
    pub(crate) journal_stat: (Option<SystemTime>, Option<u64>),
}

/// Unreviewed hunks since the review checkpoint — what `@ h` would
/// open on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingReview {
    pub agent: String,
    pub hunks: usize,
    /// How many of `hunks` are known to be the agent's. The rest have
    /// unknown or mixed authorship (a `git pull`, another program), and
    /// the live line never presents those as the agent's.
    pub by_agent: usize,
}

impl PendingReview {
    /// The scope of its ●: whose the hunks are (docs/ponto.md). Not the
    /// agent's unless all of them are known to be.
    fn author_scope(&self) -> &'static str {
        if self.by_agent == self.hunks {
            "ui.author.agent"
        } else {
            "ui.author.external"
        }
    }

    fn text(&self, catalog: &ae_translations::Catalog) -> String {
        let key = if self.by_agent == 0 {
            "start-screen-pending-unknown"
        } else if self.by_agent < self.hunks {
            "start-screen-pending-partly"
        } else {
            "start-screen-pending"
        };
        catalog.get_args(
            key,
            Some(&ae_translations::args_from(vec![
                ("agent", self.agent.clone().into()),
                ("count", self.hunks.into()),
                ("by_agent", self.by_agent.into()),
            ])),
        )
    }
}

/// One "type <key> <description>" row: the key as styled spans (bold,
/// "<Enter>" dim) and its plain width.
struct TypeRow {
    key: Vec<Span<'static>>,
    key_width: usize,
    description: String,
}

/// How a key sequence reads on the start screen: as everywhere else
/// (`ae_keys::keys_label`), a key the layout types as itself showing as
/// itself (`Machine::display_key`).
pub(crate) fn key_label(app: &App, entry: &CatalogEntry) -> String {
    let keys: Vec<_> = entry
        .keys
        .iter()
        .map(|key| app.modal.display_key(*key))
        .collect();
    ae_keys::keys_label(&keys, entry.ctrl)
}

fn centered(spans: Vec<Span<'static>>, width: usize, area_width: usize) -> Line<'static> {
    let pad = area_width.saturating_sub(width) / 2;
    let mut all = vec![Span::raw(" ".repeat(pad))];
    all.extend(spans);
    Line::from(all)
}

fn plain_centered(text: String, style: Style, area_width: usize) -> (Line<'static>, usize) {
    let width = text.width();
    (
        centered(vec![Span::styled(text, style)], width, area_width),
        width,
    )
}

/// The full screen's lines, each already padded to its centered
/// column for `area_width`, and the widest line's width — so `draw`
/// only has to decide whether it fits.
fn full_lines(
    app: &App,
    pending: Option<&PendingReview>,
    area_width: usize,
) -> (Vec<Line<'static>>, usize) {
    let catalog = app.catalog();
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let dim = Style::default().add_modifier(Modifier::DIM);

    let entries = app.modal.command_catalog(catalog);
    let key_of = |name: &str| {
        entries
            .iter()
            .find(|entry| entry.name == name && !entry.keys.is_empty())
            .map(|entry| key_label(app, entry))
    };
    let row = |name: &str, description_key: &str| {
        key_of(name).map(|label| TypeRow {
            key_width: label.width(),
            key: vec![Span::styled(label, bold)],
            description: catalog.get(description_key),
        })
    };

    // ">sponsor<Enter>": the command line's own key, then the command.
    let typed_row = |command: &str, description_key: &str| {
        key_of("open-command-line").map(|label| {
            let typed = format!("{label}{command}");
            let enter = tr!(catalog, "start-screen-enter");
            TypeRow {
                key_width: typed.width() + enter.width(),
                key: vec![Span::styled(typed, bold), Span::styled(enter, dim)],
                description: catalog.get(description_key),
            }
        })
    };
    let sponsor_row = typed_row("sponsor", "start-screen-sponsor");
    let command_rows: Vec<TypeRow> = [
        row("open-file", "start-screen-open-file"),
        row("list-commands", "start-screen-palette"),
        row("open-command-line", "start-screen-command-line"),
        typed_row("scratch", "start-screen-scratch"),
        row("split-right", "start-screen-split"),
        row("review-open", "start-screen-review"),
        row("quit", "start-screen-quit"),
    ]
    .into_iter()
    .flatten()
    .collect();

    // One fixed width for every "type" row, so the three columns line
    // up: "type" plus two spaces, the longest key plus two spaces, the
    // description.
    let type_word = tr!(catalog, "start-screen-type");
    let type_column = type_word.width() + 2;
    let key_column = sponsor_row
        .iter()
        .chain(&command_rows)
        .map(|row| row.key_width)
        .max()
        .unwrap_or(0)
        + 2;
    let block_width = type_column
        + key_column
        + sponsor_row
            .iter()
            .chain(&command_rows)
            .map(|row| row.description.width())
            .max()
            .unwrap_or(0);
    let block_pad = area_width.saturating_sub(block_width) / 2;
    let type_line = |row: TypeRow| {
        let mut spans = vec![
            Span::raw(" ".repeat(block_pad)),
            Span::raw(format!("{type_word:<width$}", width = type_column)),
        ];
        spans.extend(row.key);
        spans.push(Span::raw(" ".repeat(key_column - row.key_width)));
        spans.push(Span::raw(row.description));
        Line::from(spans)
    };

    let mut widest = block_width;
    let mut lines = Vec::new();
    let mut push = |(line, width): (Line<'static>, usize), lines: &mut Vec<Line<'static>>| {
        widest = widest.max(width);
        lines.push(line);
    };
    push(
        plain_centered(tr!(catalog, "start-screen-title"), bold, area_width),
        &mut lines,
    );
    lines.push(Line::default());
    push(
        plain_centered(version_text(app), Style::default(), area_width),
        &mut lines,
    );
    push(
        plain_centered(
            tr!(catalog, "start-screen-author"),
            Style::default(),
            area_width,
        ),
        &mut lines,
    );
    push(
        plain_centered(
            tr!(catalog, "start-screen-license"),
            Style::default(),
            area_width,
        ),
        &mut lines,
    );
    lines.push(Line::default());
    push(
        plain_centered(
            tr!(catalog, "start-screen-sponsor-heading"),
            Style::default(),
            area_width,
        ),
        &mut lines,
    );
    if let Some(row) = sponsor_row {
        lines.push(type_line(row));
    }
    lines.push(Line::default());
    for row in command_rows {
        lines.push(type_line(row));
    }
    if let Some(pending) = pending {
        lines.push(Line::default());
        push(
            plain_centered(
                pending.text(catalog),
                ui_scope_style(app.theme(), pending.author_scope()),
                area_width,
            ),
            &mut lines,
        );
    }
    (lines, widest)
}

fn version_text(app: &App) -> String {
    tr!(
        app.catalog(),
        "start-screen-version",
        "version" => env!("CARGO_PKG_VERSION")
    )
}

/// Draws the start screen over `area`, the active window's content
/// area. Row 0 stays free for line 1 and its cursor; the block is
/// centered in the rest. When the terminal is too small for the whole
/// block, only the title and the version show.
pub fn draw(frame: &mut Frame, area: Rect, app: &App, pending: Option<&PendingReview>) {
    let width = area.width as usize;
    let height = area.height as usize;
    let (lines, widest) = full_lines(app, pending, width);
    let lines = if widest <= width && lines.len() < height {
        lines
    } else {
        let bold = Style::default().add_modifier(Modifier::BOLD);
        vec![
            plain_centered(tr!(app.catalog(), "start-screen-title"), bold, width).0,
            plain_centered(version_text(app), Style::default(), width).0,
        ]
    };
    let block_height = lines.len().min(height.saturating_sub(1));
    if block_height == 0 {
        return;
    }
    let top = ((height - block_height) / 2).max(1);
    let block_area = Rect {
        x: area.x,
        y: area.y + top as u16,
        width: area.width,
        height: block_height as u16,
    };
    frame.render_widget(Paragraph::new(lines), block_area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use ae_keys::Layout;
    use ae_text::Document;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyCode as TermKeyCode, KeyEvent, KeyModifiers};

    fn render(app: &mut App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| crate::ui::draw(frame, app))
            .expect("draw");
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

    /// With the windows prefix pending, a lone window has nothing to pick
    /// by number, so no big label is drawn over the screen: it used to
    /// clear a box over the sponsor lines (">sponsor<En").
    #[test]
    fn the_windows_prefix_leaves_the_start_screen_whole() {
        let mut app = app_with_start_screen(Layout::Qwerty);
        app.press_keys("#");
        let rendered = render(&mut app, 200, 50);
        assert!(rendered.contains(">sponsor<Enter>"), "{rendered}");
        assert!(rendered.contains("Sponsor ae development!"), "{rendered}");
        assert!(!rendered.contains('█'), "{rendered}");
        insta::assert_snapshot!(rendered);
    }

    fn app_with_start_screen(layout: Layout) -> App {
        let mut app = App::with_layout(Document::empty(), layout);
        app.start_on_intro();
        app
    }

    fn pending(hunks: usize, by_agent: usize) -> PendingReview {
        PendingReview {
            agent: "claude-code".to_string(),
            hunks,
            by_agent,
        }
    }

    fn with_pending(app: &mut App, hunks: usize, by_agent: usize) {
        app.start_screen.as_mut().expect("start screen").pending = Some(pending(hunks, by_agent));
    }

    fn pt_br(app: &mut App) {
        app.attach_catalog(ae_translations::Catalog::load("pt-BR", None).0);
    }

    #[test]
    fn screen_in_english() {
        let mut app = app_with_start_screen(Layout::QwertyAbnt);
        insta::assert_snapshot!(render(&mut app, 80, 26));
    }

    #[test]
    fn screen_in_english_with_the_live_line() {
        let mut app = app_with_start_screen(Layout::QwertyAbnt);
        with_pending(&mut app, 394, 12);
        insta::assert_snapshot!(render(&mut app, 80, 26));
    }

    #[test]
    fn screen_in_portuguese() {
        let mut app = app_with_start_screen(Layout::QwertyAbnt);
        pt_br(&mut app);
        insta::assert_snapshot!(render(&mut app, 80, 26));
    }

    #[test]
    fn screen_in_portuguese_with_the_live_line() {
        let mut app = app_with_start_screen(Layout::QwertyAbnt);
        pt_br(&mut app);
        with_pending(&mut app, 394, 12);
        insta::assert_snapshot!(render(&mut app, 80, 26));
    }

    #[test]
    fn a_small_terminal_shows_only_the_name_and_the_version() {
        let mut app = app_with_start_screen(Layout::Qwerty);
        insta::assert_snapshot!(render(&mut app, 30, 8));
    }

    #[test]
    fn the_split_key_follows_the_layout() {
        let mut qwerty = app_with_start_screen(Layout::Qwerty);
        assert!(render(&mut qwerty, 80, 26).contains("/ ;"));
        let mut abnt = app_with_start_screen(Layout::QwertyAbnt);
        assert!(render(&mut abnt, 80, 26).contains("/ ç"));
    }

    #[test]
    fn a_remapped_key_shows_its_new_binding() {
        let mut app = app_with_start_screen(Layout::Qwerty);
        let keymap = ae_keys::Keymap::from_toml_str(
            &zigen::KEYMAP.replace("o = \"open-file\"\n", "e = \"open-file\"\n"),
        )
        .expect("valid keymap with open-file on e");
        app.modal.set_keymap(keymap);
        let rendered = render(&mut app, 80, 26);
        assert!(rendered.contains("ctrl+e "), "{rendered}");
        assert!(!rendered.contains("ctrl+o "), "{rendered}");
    }

    #[test]
    fn keys_are_bold_enter_is_dim_and_the_live_line_is_the_agents() {
        let mut app = app_with_start_screen(Layout::Qwerty);
        with_pending(&mut app, 2, 2);
        let backend = TestBackend::new(80, 26);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| crate::ui::draw(frame, &mut app))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        let find = |needle: &str| {
            (0..26u16)
                .find_map(|y| {
                    let row: String = (0..80u16).map(|x| buffer[(x, y)].symbol()).collect();
                    row.find(needle)
                        .map(|byte| (row[..byte].chars().count() as u16, y))
                })
                .unwrap_or_else(|| panic!("{needle:?} not on screen"))
        };
        let (x, y) = find("ctrl+o");
        assert!(buffer[(x, y)].modifier.contains(Modifier::BOLD));
        let (x, y) = find("<Enter>");
        assert!(buffer[(x, y)].modifier.contains(Modifier::DIM));
        let (x, y) = find("claude-code");
        let agent = ui_scope_style(app.theme(), "ui.author.agent").fg;
        assert_eq!(Some(buffer[(x, y)].fg), agent);
    }

    #[test]
    fn hunks_of_unknown_or_mixed_authorship_are_not_in_the_agents_colour() {
        assert_eq!(pending(3, 3).author_scope(), "ui.author.agent");
        assert_eq!(pending(394, 12).author_scope(), "ui.author.external");
        assert_eq!(pending(1, 0).author_scope(), "ui.author.external");
    }

    #[test]
    fn the_live_line_names_the_agent_only_for_its_own_hunks() {
        let lines = |language: &str| {
            let catalog = ae_translations::Catalog::load(language, None).0;
            [(1, 1), (3, 3), (394, 12), (1, 0), (394, 0)]
                .map(|(hunks, by_agent)| pending(hunks, by_agent).text(&catalog))
        };
        assert_eq!(
            lines("en"),
            [
                "● claude-code · 1 hunk to review",
                "● claude-code · 3 hunks to review",
                "● 394 hunks to review · 12 by claude-code",
                "● 1 hunk to review",
                "● 394 hunks to review",
            ]
        );
        assert_eq!(
            lines("pt-BR"),
            [
                "● claude-code · 1 trecho para revisar",
                "● claude-code · 3 trechos para revisar",
                "● 394 trechos para revisar · 12 de claude-code",
                "● 1 trecho para revisar",
                "● 394 trechos para revisar",
            ]
        );
    }

    #[test]
    fn a_command_key_runs_on_intro() {
        let mut app = app_with_start_screen(Layout::Qwerty);
        app.handle_key(KeyEvent::new(TermKeyCode::Char('o'), KeyModifiers::CONTROL));
        assert!(app.file_selector.is_some(), "Ctrl+o still opens a file");
    }
}

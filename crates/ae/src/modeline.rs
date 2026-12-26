//! The line under each window (docs/fossa.md, "The modeline"): what it
//! says, and how that fits in the window's width. What each part knows
//! comes from `App`.

use std::time::{Duration, Instant};

use ae_translations::tr;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::app::{AgentState, App, Segment, ToReview};
use crate::margin::{Marker, Shapes, Who};
use crate::ui::ui_scope_style;
use crate::window::WindowId;

/// Powerline's: a block's end, and the start of one that points left.
const RIGHT_ARROW: &str = "\u{e0b0}";
const LEFT_ARROW: &str = "\u{e0b2}";

const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const FRAME: Duration = Duration::from_millis(120);
/// The spinner when it doesn't move.
const STILL: &str = "⣿";

/// The sign of an agent at work.
#[derive(Debug, Clone, Copy)]
pub struct Spinner {
    started: Instant,
    now: Instant,
    pub moves: bool,
}

impl Spinner {
    pub fn new(now: Instant) -> Self {
        Spinner {
            started: now,
            now,
            moves: true,
        }
    }

    pub fn tick(&mut self, now: Instant, moves: bool) {
        self.now = now;
        self.moves = moves;
    }

    fn frame(&self) -> &'static str {
        if !self.moves {
            return STILL;
        }
        let elapsed = self.now.saturating_duration_since(self.started);
        FRAMES[(elapsed.as_millis() / FRAME.as_millis()) as usize % FRAMES.len()]
    }

    /// How long after `now` the next frame is.
    pub fn next_frame(&self, now: Instant) -> Duration {
        let elapsed = now.saturating_duration_since(self.started).as_millis();
        let into = elapsed % FRAME.as_millis();
        FRAME - Duration::from_millis(into as u64)
    }
}

/// Whether `modeline_arrow = "auto"` draws the arrows: Kitty draws the
/// glyphs itself, whatever the font. Its variable is there inside tmux
/// too.
pub fn terminal_has_arrows() -> bool {
    std::env::var_os("KITTY_WINDOW_ID").is_some()
        || std::env::var("TERM").is_ok_and(|term| term == "xterm-kitty")
}

/// What the line says.
struct Modeline {
    /// `None` in a window that isn't the active one.
    mode: Option<String>,
    branch: Option<String>,
    name: String,
    unsaved: bool,
    agents: Vec<Agent>,
    to_review: ToReview,
    /// What you turned on: do not disturb, then the zoom and how many
    /// selections.
    quiet: Option<String>,
    view: Option<String>,
    position: String,
}

struct Agent {
    name: String,
    state: AgentState,
    /// "asks", "stopped": what it says beside the name.
    word: String,
}

/// How it is drawn.
struct Look<'a> {
    theme: &'a ae_config::Theme,
    arrows: bool,
    shapes: Shapes,
    spinner: &'static str,
}

/// What is left of the line in a narrow window.
#[derive(Clone, Copy)]
struct Keep {
    branch: bool,
    agent_names: bool,
    mode_word: bool,
    yours: bool,
    agents: bool,
    whole_name: bool,
    to_review: bool,
    position: bool,
}

const ALL: Keep = Keep {
    branch: true,
    agent_names: true,
    mode_word: true,
    yours: true,
    agents: true,
    whole_name: true,
    to_review: true,
    position: true,
};

/// What goes first as the window gets narrower. The last three are for
/// one where nothing else is left to drop.
const STEPS: [Keep; 9] = {
    let mut steps = [ALL; 9];
    let mut n = 1;
    while n < steps.len() {
        steps[n] = steps[n - 1];
        match n {
            1 => steps[n].branch = false,
            2 => steps[n].agent_names = false,
            3 => steps[n].mode_word = false,
            4 => steps[n].yours = false,
            5 => steps[n].agents = false,
            6 => steps[n].whole_name = false,
            7 => steps[n].to_review = false,
            _ => steps[n].position = false,
        }
        n += 1;
    }
    steps
};

/// The least between the two sides.
const GAP: usize = 2;
/// More of a file's name than this isn't worth dropping anything else.
const LONGEST_NAME: usize = 24;

type Pieces = Vec<(String, Style)>;

fn width_of(pieces: &Pieces) -> usize {
    pieces.iter().map(|(text, _)| text.width()).sum()
}

impl Modeline {
    fn of(app: &App, window: WindowId, is_active: bool) -> Self {
        let catalog = app.catalog();
        let position = app
            .document_for_window(window)
            .cursor_position(app.cursor_for_window(window));
        let mut line = Modeline {
            mode: None,
            branch: None,
            name: app.buffer_display_name_for_window(window),
            unsaved: app.buffer_unsaved_for_window(window),
            agents: Vec::new(),
            to_review: app.to_review_in(window),
            quiet: None,
            view: None,
            position: format!("{}:{}", position.line + 1, position.column + 1),
        };
        if !is_active {
            return line;
        }
        let shown = app.already_shown_in(window);
        line.mode = Some(match app.modal.state() {
            _ if app.is_typing_a_number() => tr!(catalog, "mode-insert"),
            ae_keys::ModalState::Visual => tr!(catalog, "mode-visual"),
            ae_keys::ModalState::Insert => tr!(catalog, "mode-insert"),
            ae_keys::ModalState::Review => tr!(catalog, "mode-review"),
            ae_keys::ModalState::Sequential => tr!(catalog, "mode-sequential"),
        });
        line.branch = app.branch().map(str::to_string);
        let word = |state| match state {
            AgentState::Asks => tr!(catalog, "agent-state-asks"),
            AgentState::Stopped => tr!(catalog, "agent-state-stopped"),
            AgentState::Working | AgentState::Idle => String::new(),
        };
        let agents = app.agents_now().into_iter();
        line.agents = agents
            .map(|(name, state)| Agent {
                name: name.to_string(),
                state,
                word: word(state),
            })
            .collect();
        line.to_review = match shown.contains(&Segment::ToReview) {
            true => ToReview::default(),
            false => app.to_review(),
        };
        line.quiet = app.quiet_label();
        let zoomed = (app.zoomed == Some(window)).then(|| tr!(catalog, "status-zoom"));
        let count = app.cursors_for_window(window).len();
        let selections = (count > 1).then(|| tr!(catalog, "status-selections", "count" => count));
        let view: Vec<String> = zoomed.into_iter().chain(selections).collect();
        line.view = (!view.is_empty()).then(|| view.join(" · "));
        line
    }

    /// The least of the name a window drops the rest for: the file's own,
    /// without its folders.
    fn least_name(&self, keep: Keep) -> usize {
        if !keep.whole_name {
            return 1;
        }
        let own = self.name.rsplit('/').next().unwrap_or(&self.name);
        let cut = usize::from(own.len() < self.name.len());
        (own.width() + cut).min(self.name.width()).min(LONGEST_NAME)
    }

    /// Both sides of the line, in `width` columns.
    fn fit(&self, look: &Look, width: usize) -> (Pieces, Pieces) {
        for keep in STEPS {
            let right = self.right(look, keep);
            let around = width_of(&self.left(look, keep, 0)) + width_of(&right) + GAP;
            let room = width.saturating_sub(around);
            if room >= self.least_name(keep) {
                return (self.left(look, keep, room), right);
            }
        }
        let keep = STEPS[STEPS.len() - 1];
        let around = width_of(&self.left(look, keep, 0));
        (
            self.left(look, keep, width.saturating_sub(around)),
            Vec::new(),
        )
    }

    fn left(&self, look: &Look, keep: Keep, name_room: usize) -> Pieces {
        let mut left = Pieces::new();
        if let Some(word) = &self.mode {
            let word = match keep.mode_word {
                true => word.as_str(),
                false => word.graphemes(true).next().unwrap_or_default(),
            };
            match look.shapes {
                Shapes::Plain => left.push((format!("[{word}]"), look.of("ui.modeline.mode"))),
                Shapes::Coloured => {
                    left.push((format!(" {word} "), look.of("ui.modeline.mode")));
                    left.extend(look.arrow(RIGHT_ARROW, "ui.modeline.mode", "ui.modeline"));
                }
            }
        }
        if let Some(branch) = self.branch.as_ref().filter(|_| keep.branch) {
            let on_chip = look.on("ui.modeline.chip", "ui.label");
            match look.shapes {
                Shapes::Plain => left.push((format!(" ⎇ {branch}"), on_chip)),
                Shapes::Coloured => {
                    left.push((format!(" ⎇ {branch} "), on_chip));
                    left.extend(look.arrow(RIGHT_ARROW, "ui.modeline.chip", "ui.modeline"));
                }
            }
        }
        let name = match self.mode {
            Some(_) if look.shapes == Shapes::Coloured => {
                look.of("ui.modeline").add_modifier(Modifier::BOLD)
            }
            Some(_) => look.of("ui.modeline"),
            None => look.of("ui.modeline.inactive"),
        };
        left.push((format!(" {}", end_of(&self.name, name_room)), name));
        if self.unsaved {
            let style = match self.mode {
                Some(_) => look.on("ui.modeline", "ui.cursor"),
                None => look.of("ui.modeline.inactive"),
            };
            left.push((" +".to_string(), style));
        }
        left
    }

    fn right(&self, look: &Look, keep: Keep) -> Pieces {
        let is_active = self.mode.is_some();
        let to_review = self.to_review.who.filter(|_| keep.to_review).map(|who| {
            let marker = look.shapes.marker(Marker::Review(who));
            (format!("{marker} {}", self.to_review.count), who)
        });
        let position = keep.position.then(|| format!(" {} ", self.position));
        let mut right = Pieces::new();
        if !is_active {
            if let Some((text, who)) = to_review {
                let style = look.on("ui.modeline.inactive", who.scope());
                right.push((format!(" {text} "), style.add_modifier(Modifier::DIM)));
            }
            right.extend(position.map(|at| (at, look.of("ui.modeline.inactive"))));
            return right;
        }

        // What is on a chip until an agent's block, and on the line after
        // it: the ● is never inside a block.
        let mut run = Vec::new();
        let mut chip = true;
        for agent in self.agents.iter().filter(|_| keep.agents) {
            let block = match agent.state {
                AgentState::Asks => "ui.modeline.agent",
                AgentState::Stopped => "ui.modeline.error",
                AgentState::Working => {
                    let text = match keep.agent_names {
                        true => format!("{} {}", look.spinner, agent.name),
                        false => look.spinner.to_string(),
                    };
                    // With no names, one spinner says as much as two.
                    if keep.agent_names || run.is_empty() {
                        run.push((text, "ui.state.ai"));
                    }
                    continue;
                }
                AgentState::Idle => {
                    if keep.agent_names {
                        run.push((agent.name.clone(), "ui.label"));
                    }
                    continue;
                }
            };
            let text = match keep.agent_names {
                true => format!(" {} {} ", agent.name, agent.word),
                false => format!(" {} ", agent.word),
            };
            let under = match chip && !run.is_empty() {
                true => "ui.modeline.chip",
                false => "ui.modeline",
            };
            look.end_run(&mut right, &mut run, chip);
            right.extend(look.arrow(LEFT_ARROW, block, under));
            right.push((text, look.of(block)));
            chip = false;
        }
        run.extend(to_review.map(|(text, who): (String, Who)| (text, who.scope())));
        if keep.yours {
            run.extend(self.quiet.clone().map(|text| (text, "ui.state.attention")));
            run.extend(self.view.clone().map(|text| (text, "ui.label")));
        }
        look.end_run(&mut right, &mut run, chip);
        right.extend(position.map(|at| (at, look.on("ui.modeline", "ui.label"))));
        right
    }
}

impl Look<'_> {
    fn of(&self, scope: &str) -> Style {
        match self.shapes {
            // Without colours the whole line is reversed, as one.
            Shapes::Plain if scope != "ui.modeline.inactive" => {
                Style::default().add_modifier(Modifier::REVERSED)
            }
            _ => ui_scope_style(self.theme, scope),
        }
    }

    /// The colour of `ink` over the background of `under`.
    fn on(&self, under: &str, ink: &str) -> Style {
        let mut style = self.of(under);
        if self.shapes == Shapes::Coloured {
            style.fg = ui_scope_style(self.theme, ink).fg.or(style.fg);
        }
        style
    }

    /// The end of the block `from`, over `under`. None with the arrows
    /// off, or where the theme gives the block no background.
    fn arrow(&self, glyph: &str, from: &str, under: &str) -> Option<(String, Style)> {
        let block = self.of(from).bg.filter(|_| self.arrows)?;
        let mut style = Style::default().fg(block);
        style.bg = self.of(under).bg.or(self.of("ui.modeline").bg);
        Some((glyph.to_string(), style))
    }

    /// Adds what is in `run` to `line`, on a chip or not.
    fn end_run(&self, line: &mut Pieces, run: &mut Vec<(String, &str)>, chip: bool) {
        if run.is_empty() {
            return;
        }
        let under = if chip {
            line.extend(self.arrow(LEFT_ARROW, "ui.modeline.chip", "ui.modeline"));
            "ui.modeline.chip"
        } else {
            "ui.modeline"
        };
        for (n, (text, scope)) in run.drain(..).enumerate() {
            let before = if n == 0 { " " } else { "  " };
            line.push((before.to_string(), self.of(under)));
            line.push((text, self.on(under, scope)));
        }
        line.push((" ".to_string(), self.of(under)));
    }
}

/// `text`, or its end after a "…" when it is wider than `room`: of a
/// path, the end says the most.
fn end_of(text: &str, room: usize) -> String {
    if text.width() <= room {
        return text.to_string();
    }
    if room == 0 {
        return String::new();
    }
    let mut used = 1;
    let mut start = text.len();
    for (at, grapheme) in text.grapheme_indices(true).rev() {
        used += grapheme.width();
        if used > room {
            break;
        }
        start = at;
    }
    format!("…{}", &text[start..])
}

pub fn draw(buffer: &mut Buffer, area: Rect, app: &App, window: WindowId, is_active: bool) {
    let area = area.intersection(buffer.area);
    if area.is_empty() {
        return;
    }
    let shapes = app.margin_shapes();
    let look = Look {
        theme: app.theme(),
        arrows: app.has_arrows() && shapes == Shapes::Coloured,
        shapes,
        spinner: app.spinner.frame(),
    };
    draw_line(buffer, area, &Modeline::of(app, window, is_active), &look);
}

fn draw_line(buffer: &mut Buffer, area: Rect, line: &Modeline, look: &Look) {
    let base = look.of(match line.mode {
        Some(_) => "ui.modeline",
        None => "ui.modeline.inactive",
    });
    let width = usize::from(area.width);
    buffer.set_stringn(area.x, area.y, " ".repeat(width), width, base);
    let (left, right) = line.fit(look, width);
    let mut put = |mut x: u16, pieces: Pieces| {
        for (text, style) in pieces {
            let room = area.right().saturating_sub(x);
            if room == 0 {
                break;
            }
            (x, _) = buffer.set_stringn(x, area.y, text, room.into(), base.patch(style));
        }
    };
    let right_width = width_of(&right).min(width) as u16;
    put(area.x, left);
    put(area.right() - right_width, right);
}

/// What is wrong with a window's line drawn in `width` columns.
#[cfg(test)]
pub(crate) fn wrong_at(app: &App, window: WindowId, width: u16) -> Option<String> {
    let whole = Rect::new(0, 0, width + 4, 1);
    let mut buffer = Buffer::filled(whole, ratatui::buffer::Cell::new("!"));
    let is_active = app.active_window == window;
    let area = Rect::new(0, 0, width, 1);
    draw(&mut buffer, area, app, window, is_active);
    let line: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
    let says = Modeline::of(app, window, is_active);
    wrong_in(&line, width, &says.position, says.to_review.count)
}

/// The same of `line`, which has four "!" after its `width` columns.
#[cfg(test)]
pub(crate) fn wrong_in(line: &str, width: u16, position: &str, count: usize) -> Option<String> {
    let Some(line) = line.strip_suffix("!!!!") else {
        return Some(format!("past its {width} columns: {line:?}"));
    };
    // In fewer there may be no room for them.
    let has = |what: &str| width < 30 || line.contains(&format!(" {what} "));
    let stays = has(position) && (count == 0 || has(&count.to_string()));
    (!stays).then(|| format!("no {position} or {count} in {line:?}"))
}

#[cfg(test)]
pub(crate) mod tests {
    use ae_config::{Theme, fossa};
    use ratatui::style::Color;

    use super::*;

    const CONSOLE: &str = include_str!("../../../contrib/themes/console.toml");

    fn line() -> Modeline {
        Modeline {
            mode: Some("VISUAL".into()),
            branch: None,
            name: "registry.rs".into(),
            unsaved: false,
            agents: Vec::new(),
            to_review: ToReview::default(),
            quiet: None,
            view: None,
            position: "41:9".into(),
        }
    }

    fn agent(name: &str, state: AgentState) -> Agent {
        let word = match state {
            AgentState::Asks => "pede",
            AgentState::Stopped => "parou",
            AgentState::Working | AgentState::Idle => "",
        };
        Agent {
            name: name.into(),
            state,
            word: word.into(),
        }
    }

    fn waiting(count: usize, who: Who) -> ToReview {
        ToReview {
            count,
            who: Some(who),
        }
    }

    /// A line as drawn, with one cell on each side of it that has to stay
    /// as it was.
    fn drawn(line: &Modeline, width: u16, look: &Look) -> Vec<ratatui::buffer::Cell> {
        let whole = Rect::new(0, 0, width + 2, 1);
        let mut buffer = Buffer::filled(whole, ratatui::buffer::Cell::new("!"));
        draw_line(&mut buffer, Rect::new(1, 0, width, 1), line, look);
        assert_eq!(buffer[(0, 0)].symbol(), "!");
        assert_eq!(buffer[(width + 1, 0)].symbol(), "!", "past the edge");
        (1..=width).map(|x| buffer[(x, 0)].clone()).collect()
    }

    /// The text of `cells`, and under it the role of each one's
    /// background and of its ink: a letter, or "." for a panel and for the
    /// text's own colour. The background's row only if there is one.
    pub(crate) fn board(cells: &[ratatui::buffer::Cell]) -> String {
        let role = |colour: Color| {
            let roles = [
                (fossa::PANEL, '.'),
                (fossa::FG, '.'),
                (fossa::BG, 'i'),
                (fossa::CHIP, 'c'),
                (fossa::ACCENT, 'A'),
                (fossa::AGENT, 'G'),
                (fossa::ERROR, 'E'),
                (fossa::ATTENTION, 'T'),
                (fossa::OTHER, 'O'),
                (fossa::LIVE, 'L'),
                (fossa::MUTED, 'm'),
                (fossa::DIM, 'd'),
            ];
            let is = |(r, g, b)| colour == Color::Rgb(r, g, b);
            let known = roles.into_iter().find(|(role, _)| is(*role));
            known.map_or(
                if colour == Color::Reset { '.' } else { '?' },
                |(_, letter)| letter,
            )
        };
        let mut rows = vec![cells.iter().map(|cell| cell.symbol()).collect::<String>() + "|"];
        if cells.iter().any(|cell| cell.bg != Color::Reset) {
            rows.push(cells.iter().map(|cell| role(cell.bg)).collect());
        }
        let ink = |cell: &ratatui::buffer::Cell| match cell.symbol() {
            " " => ' ',
            _ => role(cell.fg),
        };
        let ink: String = cells.iter().map(ink).collect();
        rows.push(ink.trim_end().to_string());
        rows.join("\n")
    }

    fn look(theme: &Theme) -> Look<'_> {
        Look {
            theme,
            arrows: false,
            shapes: Shapes::of(theme, false),
            spinner: "⠹",
        }
    }

    /// Each state of the approved board (PontoAeModeline-v2).
    fn states() -> Vec<(&'static str, Modeline)> {
        use AgentState::*;
        let claude = |state| vec![agent("claude-code", state)];
        vec![
            ("nothing to say", line()),
            (
                "off the default branch, unsaved, an idle agent",
                Modeline {
                    branch: Some("fix/retry".into()),
                    unsaved: true,
                    agents: claude(Idle),
                    to_review: waiting(2, Who::Agent),
                    ..line()
                },
            ),
            (
                "an agent at work",
                Modeline {
                    mode: Some("INSERIR".into()),
                    agents: claude(Working),
                    to_review: waiting(2, Who::Agent),
                    ..line()
                },
            ),
            (
                "asks for permission",
                Modeline {
                    agents: claude(Asks),
                    to_review: waiting(6, Who::Agent),
                    ..line()
                },
            ),
            (
                "stopped on an error",
                Modeline {
                    agents: claude(Stopped),
                    to_review: waiting(6, Who::Agent),
                    ..line()
                },
            ),
            (
                "two agents, one at work",
                Modeline {
                    agents: vec![agent("claude-code", Idle), agent("codex", Working)],
                    to_review: waiting(3, Who::External),
                    ..line()
                },
            ),
            (
                "two agents, the second asks",
                Modeline {
                    agents: vec![agent("claude-code", Working), agent("codex", Asks)],
                    to_review: waiting(3, Who::Agent),
                    ..line()
                },
            ),
            (
                "what you turned on",
                Modeline {
                    mode: Some("REVISÃO".into()),
                    to_review: waiting(1, Who::Other),
                    quiet: Some("dnd".into()),
                    view: Some("zoom · 3 sel".into()),
                    ..line()
                },
            ),
            (
                "another window",
                Modeline {
                    mode: None,
                    name: "retry.rs".into(),
                    to_review: waiting(2, Who::Agent),
                    ..line()
                },
            ),
        ]
    }

    #[test]
    fn every_state_with_and_without_arrows() {
        let theme = Theme::default();
        for (arrows, name) in [(true, "arrows"), (false, "no_arrows")] {
            let look = Look {
                arrows,
                ..look(&theme)
            };
            let rows = states().into_iter().map(|(what, line)| {
                // An arrow is of the font's private part: not in a file.
                let row = board(&drawn(&line, 72, &look));
                let row = row.replace(RIGHT_ARROW, "▶").replace(LEFT_ARROW, "◀");
                format!("# {what}\n{row}\n")
            });
            insta::assert_snapshot!(name, rows.collect::<String>());
        }
    }

    #[test]
    fn without_colours_the_line_is_reversed() {
        let theme = Theme::over_default(CONSOLE).unwrap();
        let look = Look {
            arrows: true,
            ..look(&theme)
        };
        let mut rows = String::new();
        for (what, line) in states() {
            let cells = drawn(&line, 72, &look);
            let is_reversed = |cell: &ratatui::buffer::Cell| {
                let plain = (cell.fg, cell.bg) == (Color::Reset, Color::Reset);
                plain && cell.modifier == Modifier::REVERSED
            };
            assert_eq!(cells.iter().all(is_reversed), line.mode.is_some(), "{what}");
            let text: String = cells.iter().map(|cell| cell.symbol()).collect();
            rows.push_str(&format!("# {what}\n{text}|\n"));
        }
        insta::assert_snapshot!(rows);
    }

    /// The branch, then the agents' names, then the mode's word, and only
    /// then what isn't among what always stays.
    #[test]
    fn a_narrow_window_drops_the_least_first() {
        let theme = Theme::default();
        let line = Modeline {
            branch: Some("fix/retry".into()),
            name: "crates/ae/src/registry.rs".into(),
            unsaved: true,
            agents: vec![agent("claude-code", AgentState::Working)],
            to_review: waiting(2, Who::Agent),
            quiet: Some("dnd".into()),
            ..line()
        };
        let look = look(&theme);
        let mut rows = String::new();
        let mut before = 0;
        for width in (1..=100).rev() {
            let cells = drawn(&line, width, &look);
            let text: String = cells.iter().map(|cell| cell.symbol()).collect();
            // Only the widths where something goes: the name shrinks
            // with each one.
            let shape = text.split_whitespace().count();
            if shape != before || width == 1 {
                rows.push_str(&format!("{width:3} {text}|\n"));
                before = shape;
            }
        }
        insta::assert_snapshot!(rows);
    }

    #[test]
    fn nothing_is_drawn_past_any_width() {
        let theme = Theme::default();
        let wide = Modeline {
            name: "日本語/ファイル.txt".into(),
            agents: vec![agent("エージェント", AgentState::Asks)],
            to_review: waiting(120, Who::Agent),
            view: Some("zoom · 12 sel".into()),
            branch: Some("機能/再試行".into()),
            ..line()
        };
        let mut lines: Vec<Modeline> = states().into_iter().map(|(_, line)| line).collect();
        lines.push(wide);
        for arrows in [true, false] {
            let look = Look {
                arrows,
                ..look(&theme)
            };
            for line in &lines {
                for width in 0..90 {
                    drawn(line, width, &look);
                }
            }
        }
    }

    #[test]
    fn a_position_is_whole_or_not_there() {
        let theme = Theme::default();
        for (_, line) in states() {
            for width in 1..90 {
                let cells = drawn(&line, width, &look(&theme));
                let text: String = cells.iter().map(|cell| cell.symbol()).collect();
                assert_eq!(text.contains('4'), text.ends_with(" 41:9 "), "{text}");
            }
        }
    }

    #[test]
    fn the_spinner_moves_about_eight_times_a_second_or_stands_still() {
        let start = ae_history::clock::now();
        let mut spinner = Spinner::new(start);
        let mut frame_at = |ms: u64, moves: bool| {
            spinner.tick(start + Duration::from_millis(ms), moves);
            spinner.frame()
        };
        assert_eq!(frame_at(0, true), "⠋");
        assert_eq!(frame_at(119, true), "⠋");
        assert_eq!(frame_at(120, true), "⠙");
        assert_eq!(frame_at(1200, true), "⠋");
        assert_eq!(frame_at(1300, false), STILL);
        let next = |ms| Spinner::new(start).next_frame(start + Duration::from_millis(ms));
        assert_eq!(next(0), FRAME);
        assert_eq!(next(130), Duration::from_millis(110));
    }

    /// What the terminal is sent for a frame of the spinner.
    #[test]
    fn a_frame_of_the_spinner_changes_one_cell() {
        let files = [("a.txt", "a\n", "A\n")];
        let (project, state, mut app) = crate::ui::tests::setup_review_project(&files);
        let history = ae_history::ProjectId::discover(project.path()).unwrap();
        let history = history.ensure_history_dir(state.path()).unwrap();
        for event in [
            ae_history::AgentEventKind::SessionStart,
            ae_history::AgentEventKind::PostToolUse,
        ] {
            let event = ae_history::AgentEvent {
                ts: ae_history::now_unix(),
                agent: "claude-code".into(),
                session: "s".into(),
                event,
                error: None,
                by: None,
                waits_for: None,
                tool: None,
                terminal: None,
            };
            ae_history::append_agent_event(&history, &event).unwrap();
        }
        let start = ae_history::clock::now();
        app.check_agents(start);
        let backend = ratatui::backend::TestBackend::new(100, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        let mut frame_at = |ms| {
            let now = start + Duration::from_millis(ms);
            terminal
                .draw(|frame| crate::ui::draw_at(frame, &mut app, now))
                .unwrap();
            terminal.backend().buffer().clone()
        };
        let (one, next) = (frame_at(0), frame_at(120));
        let changed = one.diff(&next);
        let changed: Vec<&str> = changed.iter().map(|(_, _, cell)| cell.symbol()).collect();
        assert_eq!(changed.len(), 1, "{changed:?}");
        assert!(FRAMES.contains(&changed[0]));
    }
}

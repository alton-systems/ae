//! The echo line, at the bottom (docs/fossa.md, "The echo line"): what
//! ae answers, asks and hints. A symbol's colour says what a line is,
//! the text stays as text, and a key is always bold with what it does
//! beside it, quieter.

use ae_config::Theme;
use ae_keys::{Key, PendingHint};
use ae_translations::tr;
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::app::{AgentState, App, PromptKind, Said, Segment, StatusMessage};
use crate::command_line::{CommandLine, CommandLineMode};
use crate::list;
use crate::notices::Notice;
use crate::ui::{
    answer_lines, key_style, key_text, replace_prompt_lines, replace_tone_style, truncate_left,
    ui_scope_style,
};

/// Where the line's text starts, under the modeline's.
pub(crate) const INDENT: &str = " ";
/// Between a key and the next.
const BETWEEN: &str = "  ";

fn label_style(theme: &Theme) -> Style {
    ui_scope_style(theme, "ui.label")
}

/// The style of a symbol that is ae's own: the prompt, a pending key.
fn accent_style(theme: &Theme) -> Style {
    ui_scope_style(theme, "ui.cursor")
}

type Spans = Vec<Span<'static>>;

fn width_of(spans: &Spans) -> usize {
    spans.iter().map(|span| span.content.width()).sum()
}

/// A key and what it does.
fn key_spans(theme: &Theme, key: String, what: &str) -> Spans {
    vec![
        Span::styled(key, key_style(theme)),
        Span::styled(format!(" {what}"), label_style(theme)),
    ]
}

/// The way out of what is pending, which goes on the right.
fn way_out(app: &App, what: &str) -> Spans {
    let key = key_text(Key::escape(), false);
    key_spans(app.theme(), key, &app.catalog().get(what))
}

/// `left` with `right` at the end of the line, a column before the edge.
/// Without `right` when there isn't room for both.
fn with_right(mut left: Spans, right: Spans, width: usize) -> Line<'static> {
    let used = width_of(&left) + width_of(&right) + 1;
    if let Some(gap) = width.checked_sub(used).filter(|gap| *gap >= BETWEEN.len()) {
        left.push(Span::raw(" ".repeat(gap)));
        left.extend(right);
    }
    Line::from(left)
}

/// O que a echo area mostra agora — linha de comando direta, prompt,
/// mensagem ou dica de verbo/prefixo/unidade pendente, nessa ordem de
/// prioridade; vazia (nenhuma linha) se não há nada a dizer, o que
/// `draw` interpreta como uma linha em branco (docs/keys.md regra 8).
/// `width` é o que `which_key_lines` usa pra decidir se cabe numa
/// linha só ou precisa crescer em colunas.
pub(crate) fn lines(app: &App, width: usize) -> Vec<Line<'static>> {
    let theme = app.theme();
    if let Some(command_line) = &app.command_line {
        return command_line_lines(app, command_line, width);
    }

    if app.replace_prompt.is_some() {
        return replace_prompt_lines(app, width);
    }

    if let Some(prompt) = &app.prompt {
        return vec![Line::from(vec![
            Span::styled(prompt_label(app, prompt.kind, width), label_style(theme)),
            Span::raw(prompt.input.clone()),
        ])];
    }

    if let Some(message) = app.said() {
        return vec![message_line(app, message, width)];
    }

    if let Some(answer) = app.answer() {
        let mut lines = answer_lines(theme, answer, width.saturating_sub(INDENT.len()));
        for line in &mut lines {
            line.spans.insert(0, Span::raw(INDENT));
        }
        return lines;
    }

    if let Some(hint) = app.modal.pending_hint(app.catalog()) {
        return which_key_lines(app, hint, width);
    }

    // The keys of a sequence so far, which nothing else shows.
    let sequence = app.modal.pending_sequence();
    if !sequence.is_empty() {
        let keys: Vec<String> = sequence.iter().map(|key| key_text(*key, false)).collect();
        let keys = Span::styled(format!("{INDENT}{}", keys.join(" ")), accent_style(theme));
        return vec![with_right(vec![keys], way_out(app, "hint-cancel"), width)];
    }

    // The review's keys stay in sight while it has the focus
    // (docs/decisions/0008-modo-de-revisao.md §4).
    if app.modal.state() == ae_keys::ModalState::Review {
        return vec![review_keys_line(app, width)];
    }

    Vec::new()
}

/// What the line shows on the right when it has nothing else to say: an
/// agent that waits for you, or else the key to what waits for review.
/// Not what the notifications on the screen, `told`, already say, and
/// nothing if it doesn't fit.
pub(crate) fn hint(app: &App, width: usize, told: &[&Notice]) -> Option<Line<'static>> {
    let (theme, catalog) = (app.theme(), app.catalog());
    let shown = app.already_shown_in(app.active_window);
    let is_visual = app.modal.state() == ae_keys::ModalState::Visual;
    // The screen says what is wrong; the line, the key that goes there.
    if let Some(problem) = app
        .config_problem()
        .filter(|_| shown.contains(&Segment::ConfigProblem))
        && is_visual
    {
        let key = key_text(Key::enter(), false);
        let what = match problem.line {
            Some(line) => tr!(catalog, "echo-open-line", "line" => line.to_string()),
            None => tr!(catalog, "echo-open-file"),
        };
        let hint = key_spans(theme, key, &what);
        return (width_of(&hint) + BETWEEN.len() < width)
            .then(|| with_right(Vec::new(), hint, width));
    }
    let agents = app.agents_now();
    let is_told = |agent: &str| {
        let mut told = told.iter().filter(|notice| notice.ai);
        told.any(|notice| notice.waits_since.is_some() && notice.source == agent)
    };
    let asks = agents
        .iter()
        .find(|(agent, state)| *state == AgentState::Asks && !is_told(agent));
    let review = "review-open";
    let review_is_told = told.iter().any(|notice| notice.action == Some(review));
    let hints = if let Some((agent, _)) = asks {
        let waits = Span::styled(
            tr!(catalog, "echo-agent-waits", "agent" => *agent),
            ui_scope_style(theme, "ui.state.ai"),
        );
        let place = tr!(catalog, "echo-answer-there");
        let place = Span::styled(format!(" · {place}"), label_style(theme));
        vec![vec![waits.clone(), place], vec![waits]]
    } else if app.to_review().count > 0
        && is_visual
        && !shown.contains(&Segment::ToReview)
        && !review_is_told
    {
        // In Insert the key would type.
        let key = app.command_key_label(review);
        vec![key_spans(theme, key, &tr!(catalog, "echo-review"))]
    } else {
        return None;
    };
    let hint = hints
        .into_iter()
        .find(|hint| width_of(hint) + BETWEEN.len() < width)?;
    Some(with_right(Vec::new(), hint, width))
}

/// What was done, or why not. Text that doesn't fit is cut; the whole of
/// it is in `* >`.
pub(crate) fn message_line(app: &App, message: &StatusMessage, width: usize) -> Line<'static> {
    let theme = app.theme();
    let mut left = vec![Span::raw(INDENT)];
    let symbol = match message.kind {
        Said::Done => Some(("✓ ", "ui.state.ok")),
        Said::Error => Some(("✗ ", "ui.state.error")),
        Said::Note => None,
    };
    left.extend(symbol.map(|(symbol, scope)| Span::styled(symbol, ui_scope_style(theme, scope))));
    // On one line, whatever it has: a value can have several.
    let mut text = message.text.replace(['\n', '\r', '\t'], " ");
    let room = width.saturating_sub(width_of(&left));
    let mut name = message.name.clone();
    if let Some(name) = &mut name
        && let Some(around) = text.width().checked_sub(name.width())
        && around < room
    {
        let shorter = truncate_left(name, room - around);
        text = text.replacen(name.as_str(), &shorter, 1);
        *name = shorter;
    }
    let text = list::clip(&text, room);
    let parts = name.and_then(|name| {
        let (before, after) = text.split_once(&name)?;
        Some((before, name, after))
    });
    match parts {
        Some((before, name, after)) => {
            let bold = Style::default().add_modifier(Modifier::BOLD);
            left.push(Span::raw(before.to_string()));
            left.push(Span::styled(name, bold));
            left.push(Span::raw(after.to_string()));
        }
        None => left.push(Span::raw(text)),
    }
    if message.can_undo {
        let key = app.command_key_label("undo");
        let undo = key_spans(theme, key, &tr!(app.catalog(), "echo-undo"));
        if width_of(&left) + BETWEEN.len() + width_of(&undo) <= width {
            left.push(Span::raw(BETWEEN));
            left.extend(undo);
        }
    }
    Line::from(left)
}

/// The review's keys, on one line. Of the ones that don't fit the last go
/// first, but how to go to the hunk and the way out always stay. With no
/// hunk, only the way out does something.
fn review_keys_line(app: &App, width: usize) -> Line<'static> {
    const COMMANDS: [(&str, &str); 7] = [
        ("review-accept", "accept"),
        ("review-reject", "reject"),
        ("review-next-hunk", "next-hunk"),
        ("review-prev-hunk", "prev-hunk"),
        ("review-accept-rest", "accept-rest"),
        ("review-reject-rest", "reject-rest"),
        ("review-next-file", "next-file"),
    ];
    let entry = |command: &str, what: &str| {
        let what = app.catalog().get(&format!("review-key-{what}"));
        key_spans(app.theme(), app.command_key_label(command), &what)
    };
    let exit = way_out(app, "review-key-exit");
    let mut left = vec![Span::raw(INDENT)];
    if app.review_has_hunks() {
        let goto = entry("goto-hunk", "goto");
        let fixed = width_of(&left) + width_of(&goto) + BETWEEN.len() + width_of(&exit) + 1;
        let mut room = width.saturating_sub(fixed);
        for (command, what) in COMMANDS {
            let entry = entry(command, what);
            let Some(rest) = room.checked_sub(width_of(&entry) + BETWEEN.len()) else {
                break;
            };
            room = rest;
            left.extend(entry);
            left.push(Span::raw(BETWEEN));
        }
        left.extend(goto);
    }
    with_right(left, exit, width)
}

/// Desenha a echo area já computada por [`lines`] — nunca
/// decide o conteúdo, só a apresenta; `area.height` já reflete
/// `lines.len()` (calculado por `draw` antes de montar o layout). It has
/// no background of its own.
pub(crate) fn draw(frame: &mut Frame, area: Rect, lines: &[Line<'static>]) {
    frame.render_widget(Paragraph::new(lines.to_vec()), area);
}

/// Uma dica de verbo/prefixo/unidade pendente (docs/keys.md regra 8),
/// no estilo which-key: the keys pressed so far, then each key that can
/// follow, on one line if they fit in `width`; if not, the first line
/// says what was pressed and the options go in columns under it, none of
/// them cut — a echo area cresce temporariamente pra caber. The way out
/// is on the right. A destructive option comes last, in the colour of an
/// error, on a line of its own once there are several.
///
/// The entries are sorted here, as they are shown.
pub(crate) fn which_key_lines(
    app: &App,
    mut hint: PendingHint,
    width: usize,
) -> Vec<Line<'static>> {
    let theme = app.theme();
    hint.entries
        .sort_by_key(|(key, _, destructive)| (*destructive, key_text(*key, false)));
    let entry = |(key, what, destructive): &(Key, String, bool)| {
        let key = key_text(*key, false);
        if *destructive {
            let style = ui_scope_style(theme, "ui.state.error");
            return vec![
                Span::styled(key, style.add_modifier(Modifier::BOLD)),
                Span::styled(format!(" {what}"), style),
            ];
        }
        key_spans(theme, key, what)
    };
    let pressed = Span::styled(format!("{INDENT}{}", hint.keys), accent_style(theme));
    let cancel = way_out(app, "hint-cancel");

    let mut one = vec![pressed.clone()];
    for option in &hint.entries {
        one.push(Span::raw(BETWEEN));
        one.extend(entry(option));
    }
    if width_of(&one) + BETWEEN.len() + width_of(&cancel) < width {
        return vec![with_right(one, cancel, width)];
    }

    let before = if hint.keys.is_empty() { "" } else { BETWEEN };
    let label = Span::styled(format!("{before}{}", hint.label), label_style(theme));
    let mut lines = vec![with_right(vec![pressed, label], cancel, width)];
    let (destructive, normal): (Vec<_>, Vec<_>) = hint
        .entries
        .iter()
        .partition(|(_, _, destructive)| *destructive);
    let normal: Vec<Spans> = normal.into_iter().map(entry).collect();
    let widest = normal.iter().map(width_of).max().unwrap_or(0) + BETWEEN.len();
    let columns = (width.saturating_sub(INDENT.len()) / widest).max(1);
    for row in normal.chunks(columns) {
        let mut spans = vec![Span::raw(INDENT)];
        for (n, option) in row.iter().enumerate() {
            spans.extend(option.iter().cloned());
            if n + 1 < row.len() {
                spans.push(Span::raw(" ".repeat(widest - width_of(option))));
            }
        }
        lines.push(Line::from(spans));
    }
    for option in destructive {
        let mut spans = vec![Span::raw(INDENT)];
        spans.extend(entry(option));
        lines.push(Line::from(spans));
    }
    lines
}

/// A linha de comando direta (`/`, docs/decisions/0014-linha-de-
/// comando-direta.md) na echo area — nunca em tela cheia, ao
/// contrário da paleta: o texto do buffer continua visível por cima.
/// A lista de candidatos do `Tab` (modo `Name`, mais de um candidato)
/// vem **antes** da linha de entrada — ela sempre fica por último,
/// encostada embaixo, no estilo Helix — e um erro/aviso
/// (`App::status_message`, ex.: "comando desconhecido" ou "Número de
/// linha inválido.") entra entre os dois quando houver algum.
fn command_line_lines(app: &App, command_line: &CommandLine, width: usize) -> Vec<Line<'static>> {
    let theme = app.theme();
    let mut lines: Vec<Line<'static>> = Vec::new();
    match command_line.mode() {
        CommandLineMode::Name { completions, .. } => {
            let names = completions.iter();
            lines.extend(names.map(|name| Line::from(format!("{INDENT}{name}"))));
        }
        CommandLineMode::Arguments(args) => {
            if let Some(signature) = args.signature(app.catalog()) {
                let signature = format!("{INDENT}{signature}");
                let mut spans = vec![Span::styled(signature, label_style(theme))];
                // `>replace` shows the same count/error as the prompt
                // (docs/decisions/0017-search-and-replace.md §4/§8).
                if args.command_name() == "replace"
                    && let Some((status, tone)) = app.replace_status()
                {
                    spans.push(Span::raw("  ·  "));
                    spans.push(Span::styled(status, replace_tone_style(theme, tone)));
                }
                lines.push(Line::from(spans));
            }
        }
        CommandLineMode::Ashilla(_) | CommandLineMode::Shell(_) | CommandLineMode::Ai(_) => {}
    }
    if let Some(message) = app.said() {
        lines.push(message_line(app, message, width));
    }
    lines.push(Line::from(vec![
        Span::raw(INDENT),
        Span::styled(COMMAND_LINE_PROMPT, accent_style(theme)),
        Span::raw(typed_text(command_line)),
    ]));
    lines
}

/// O texto da linha de entrada em si, without the `>` that opened it
/// (split-key amendment, docs/decisions/0014-linha-de-
/// comando-direta.md and docs/decisions/0015-windows.md: this was
/// `/` before that key became the window-split prefix instead),
/// mesmo que o sinal de cada submodo (`(`/`!`/`?`) já tenha sido
/// digitado e decidido o modo (`CommandLine::push_char` não guarda o
/// sinal, só o texto depois dele — ver o comentário de
/// `CommandLineMode`). Reaproveitado por [`command_line_cursor`]
/// pra medir onde o cursor cai.
fn typed_text(command_line: &CommandLine) -> String {
    match command_line.mode() {
        CommandLineMode::Name { typed, .. } => typed.clone(),
        CommandLineMode::Arguments(args) => {
            format!("{} {}", args.command_name(), args.arg_input())
        }
        CommandLineMode::Ashilla(text) => format!("({text}"),
        CommandLineMode::Shell(text) => format!("!{text}"),
        CommandLineMode::Ai(text) => format!("?{text}"),
    }
}

/// What the direct command line shows before the typed text. Only drawn:
/// it's never part of the input, the history or what completion sees.
pub(crate) const COMMAND_LINE_PROMPT: &str = "> ";

/// Mesmo papel de [`prompt_cursor`], pra linha de comando direta
/// — só que `echo_area` pode ter mais de uma linha agora (a lista de
/// candidatos do `Tab`, acima), então o cursor mira a **última**
/// linha (`echo_area.y + echo_area.height - 1`), não `echo_area.y`
/// fixo.
pub(crate) fn command_line_cursor(echo_area: Rect, app: &App) -> Option<Position> {
    let typed = typed_text(app.command_line.as_ref()?);
    let before = INDENT.width() + COMMAND_LINE_PROMPT.width() + typed.width();
    let y = echo_area.y + echo_area.height.saturating_sub(1);
    Some(after(echo_area, before, y))
}

/// The column after `width` of text, or the last one.
fn after(area: Rect, width: usize, y: u16) -> Position {
    let last = usize::from(area.width.saturating_sub(1));
    Position {
        x: area.x + width.min(last) as u16,
        y,
    }
}

/// Where the terminal's cursor goes: no fim do texto digitado na linha de
/// entrada, na echo area — não no documento, que fica em segundo
/// plano enquanto o prompt está ativo. Um prompt sempre ocupa só a
/// primeira linha da echo area (nunca cresce como a dica which-key),
/// então `echo_area.y` é sempre a linha certa.
pub(crate) fn prompt_cursor(echo_area: Rect, app: &App) -> Option<Position> {
    let prompt = app.prompt.as_ref()?;
    let label = prompt_label(app, prompt.kind, usize::from(echo_area.width));
    let before = label.width() + prompt.input.width();
    Some(after(echo_area, before, echo_area.y))
}

/// Rótulo exibido na echo area enquanto um prompt está ativo, up to where
/// the answer starts. A folder is cut so that the question, and room for
/// an answer, fit in `width`.
fn prompt_label(app: &App, kind: PromptKind, width: usize) -> String {
    let label = match kind {
        PromptKind::Search => tr!(app.catalog(), "prompt-search"),
        PromptKind::GotoLine => tr!(app.catalog(), "prompt-goto-line"),
        PromptKind::CheckpointName => tr!(app.catalog(), "prompt-checkpoint-name"),
        PromptKind::RestoreCheckpoint => tr!(app.catalog(), "prompt-restore-checkpoint"),
        PromptKind::DeleteHistoryConfirm => {
            let word = crate::app::history_delete_confirm_word(app.catalog());
            tr!(app.catalog(), "prompt-delete-history-confirm", "word" => word)
        }
        PromptKind::CreateFolder => {
            let label =
                |folder: String| tr!(app.catalog(), "prompt-create-folder", "folder" => folder);
            let around = INDENT.width() + label(String::new()).width() + BETWEEN.width();
            let room = width.saturating_sub(around + "yes ".width());
            label(truncate_left(&app.folder_asked().unwrap_or_default(), room))
        }
    };
    format!("{INDENT}{label}{BETWEEN}")
}

#[cfg(test)]
mod tests {
    use ae_history::{AgentEvent, AgentEventKind};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::modeline::tests::board;
    use crate::ui::tests::setup_review_project;

    /// The last `rows` rows of the screen, with their colours.
    fn last_rows(app: &mut App, width: u16, rows: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, 24)).unwrap();
        terminal.draw(|frame| crate::ui::draw(frame, app)).unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y| -> Vec<_> { (0..width).map(|x| buffer[(x, y)].clone()).collect() };
        let rows = (24 - rows..24).map(|y| board(&row(y)) + "\n");
        rows.collect()
    }

    /// The project of [`setup_review_project`], in Portuguese as the
    /// approved board, with a hunk to review.
    fn with_a_hunk() -> (tempfile::TempDir, tempfile::TempDir, App) {
        let (project, state, mut app) = setup_review_project(&[("a.txt", "a\n", "A\n")]);
        app.attach_catalog(ae_translations::Catalog::load("pt-BR", None).0);
        (project, state, app)
    }

    fn an_agent_asks(project: &tempfile::TempDir, state: &tempfile::TempDir, app: &mut App) {
        let history = ae_history::ProjectId::discover(project.path()).unwrap();
        let history = history.ensure_history_dir(state.path()).unwrap();
        let event = AgentEvent {
            ts: ae_history::now_unix(),
            agent: "claude-code".into(),
            session: "s".into(),
            event: AgentEventKind::Notification,
            error: None,
            by: None,
            waits_for: Some("permission_prompt".into()),
            tool: None,
            terminal: None,
        };
        ae_history::append_agent_event(&history, &event).unwrap();
        app.check_agents(ae_history::clock::now());
    }

    /// Each case of the approved board (PontoAeEco-v2).
    #[test]
    fn every_case_of_the_line() {
        let mut rows = String::new();
        let mut case = |what: &str, app: &mut App, count: u16| {
            rows.push_str(&format!("# {what}\n{}", last_rows(app, 118, count)));
        };
        let nothing = [("a.txt", "a\n", "a\n")];
        let (_project, _state, mut app) = setup_review_project(&nothing);
        case("nothing to say, nothing to review", &mut app, 1);

        let (project, state, mut app) = with_a_hunk();
        case("nothing to say, a hunk to review", &mut app, 1);
        app.press_keys("RET");
        case("the same in Insert, where the key would type", &mut app, 1);
        app.press_keys("f o o M-SPC > r e v");
        case("the command line", &mut app, 1);
        app.press_keys("ESC > z z z RET");
        case("it went wrong", &mut app, 2);
        app.press_keys("ESC");
        app.say(Said::Done, "Salvo.");
        case("it was done", &mut app, 1);
        app.press_keys("> r e p l a c e SPC / o / 0 / RET");
        case("it was done, and u undoes it", &mut app, 1);
        app.say(Said::Note, "42");
        case("a value", &mut app, 1);
        app.press_keys("@");
        case("a pending prefix that needs more lines", &mut app, 5);
        app.press_keys("ESC g");
        case("a pending prefix", &mut app, 1);
        app.press_keys("ESC @ n");
        case("a question", &mut app, 1);
        app.press_keys("ESC SPC SPC j");
        case("a sequence", &mut app, 1);
        app.press_keys("ESC @ h");
        case("the review", &mut app, 1);
        app.press_keys("ESC");
        an_agent_asks(&project, &state, &mut app);
        app.press_keys("! >"); // while it is there, it says so
        case("an agent asks: before what there is to review", &mut app, 1);
        insta::assert_snapshot!(rows);
    }

    /// What a terminal gets with `NO_COLOR`: weight and reversed, and no
    /// colour that would end them.
    #[test]
    fn no_colour_leaves_only_weight_and_reversed() {
        let (_project, _state, mut app) = with_a_hunk();
        app.watch_commits(true);
        app.press_keys("@");
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| crate::ui::draw(frame, &mut app))
            .unwrap();
        let cells = &terminal.backend().buffer().content;
        let reset = ratatui::style::Color::Reset;
        assert!(cells.iter().all(|c| (c.fg, c.bg) == (reset, reset)));
        let has = |modifier| cells.iter().any(|cell| cell.modifier.contains(modifier));
        assert!(has(Modifier::BOLD) && has(Modifier::REVERSED));
    }

    #[test]
    fn the_hint_is_whole_or_shorter_or_not_there() {
        let (project, state, mut app) = with_a_hunk();
        last_rows(&mut app, 80, 1); // counts the hunks
        let text = |app: &App, width| {
            let line = hint(app, width, &[]);
            line.map(|line| line.to_string().trim_start().to_string())
        };
        assert_eq!(text(&app, 14).as_deref(), Some("@ h revisar"));
        assert_eq!(text(&app, 13), None);
        an_agent_asks(&project, &state, &mut app);
        let whole = "claude-code espera · responda no terminal dele";
        assert_eq!(text(&app, 49).as_deref(), Some(whole));
        assert_eq!(text(&app, 48).as_deref(), Some("claude-code espera"));
        assert_eq!(text(&app, 21).as_deref(), Some("claude-code espera"));
        assert_eq!(text(&app, 20), None);
    }

    /// While the notification is there the line is for something else; the
    /// modeline's chip stays all along.
    #[test]
    fn what_a_notification_says_isnt_said_again() {
        let (project, state, mut app) = with_a_hunk();
        app.attach_catalog(ae_translations::Catalog::load("en", None).0);
        let screen = |app: &mut App| -> String {
            let mut terminal = Terminal::new(TestBackend::new(100, 16)).unwrap();
            terminal.draw(|frame| crate::ui::draw(frame, app)).unwrap();
            let buffer = terminal.backend().buffer();
            let row = |y| -> String { (0..100).map(|x| buffer[(x, y)].symbol()).collect() };
            (0..16)
                .map(|y| row(y).trim_end().to_string() + "\n")
                .collect()
        };
        let mut steps = String::new();
        let mut step = |what: &str, app: &mut App| {
            let screen = screen(app);
            assert!(screen.contains("claude-code asks"), "the chip: {screen}");
            steps.push_str(&format!("# {what}\n{screen}"));
        };
        an_agent_asks(&project, &state, &mut app);
        step("the notification says it", &mut app);
        app.press_keys("! >");
        step("it was dismissed, so the line does", &mut app);
        let hunks = Notice::info("claude-code", "finished · ● 1 hunk").by_ai();
        app.notify(hunks.action("review-open"));
        step("the one there is about something else", &mut app);
        insta::assert_snapshot!(steps);

        let asks = Notice {
            waits_since: Some(1),
            ..Notice::alarm("claude-code", "asks").by_ai()
        };
        let hint = |told: &Notice| hint(&app, 100, &[told]).map(|line| line.to_string());
        let hint = |told: &Notice| hint(told).unwrap_or_default().trim().to_string();
        let waits = "claude-code waits · answer in its own terminal";
        assert_eq!(hint(&asks), "@ h review");
        let other = Notice {
            source: "other".into(),
            ..asks.clone()
        };
        assert_eq!(hint(&other), waits);
        let stopped = Notice::error("claude-code", "stopped").by_ai();
        assert_eq!(hint(&stopped), waits);
    }

    /// Held, or past what the screen has room for, it isn't on the screen.
    #[test]
    fn a_notification_out_of_sight_leaves_the_line_to_say_it() {
        let (project, state, mut app) = with_a_hunk();
        let waits = |app: &mut App| last_rows(app, 118, 1).contains("claude-code espera");
        an_agent_asks(&project, &state, &mut app);
        assert!(!waits(&mut app));
        for n in 0..3 {
            app.notify(Notice::alarm("biji", format!("{n}")));
        }
        assert!(waits(&mut app), "it is the one in \"+1 more\"");
        app.press_keys("! >");
        assert!(waits(&mut app));

        let (project, state, mut app) = with_a_hunk();
        an_agent_asks(&project, &state, &mut app);
        app.notices.start_quiet(None, ae_history::clock::now());
        assert!(waits(&mut app));
    }

    #[test]
    fn the_key_to_the_review_is_said_once() {
        let (_project, _state, mut app) = with_a_hunk();
        assert!(last_rows(&mut app, 118, 1).contains("revisar"));
        let hunks = Notice::info("claude-code", "● 1").by_ai();
        app.notify(hunks.action("review-open"));
        assert!(!last_rows(&mut app, 118, 1).contains("revisar"));
        app.press_keys("! >");
        assert!(last_rows(&mut app, 118, 1).contains("revisar"));
    }

    /// What was typed stands out in an error about it.
    #[test]
    fn a_message_keeps_to_one_line_and_its_width() {
        let (_project, _state, mut app) = with_a_hunk();
        app.say(Said::Error, "one\ntwo ".repeat(20));
        for width in 0..60 {
            let line = message_line(&app, app.said().unwrap(), width);
            assert!(line.width() <= width.max(3), "{width}: {line}");
            assert!(!line.to_string().contains('\n'));
        }
    }

    /// Whatever opened the submode, the sign it was opened with is in the
    /// text, and the prompt isn't.
    #[test]
    fn the_typed_text_has_its_submodes_sign() {
        let typed = |keys: &str| {
            let mut line = CommandLine::new();
            keys.chars().for_each(|c| line.push_char(c));
            typed_text(&line)
        };
        for text in ["goto", "(+", "!l", "?q"] {
            assert_eq!(typed(text), text);
        }
        let mut arguments = CommandLine::new();
        arguments.enter_arguments("goto-line".to_string(), "5".to_string());
        assert_eq!(typed_text(&arguments), "goto-line 5");
    }
}

//! `*config*`, the config screen (docs/config.md, "The config screen"):
//! every option of `config.toml` in a buffer, with your file beside it.
//! What an option takes, and writing it, is `ae_config`'s; drawing what
//! isn't the buffer's own text, `crate::config_view`'s.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ae_config::{
    ConfigError, ConfigOption, OptionGroup, OptionKind, OptionValue, Unit, config_options,
    set_option,
};
use ae_history::Author;
use ae_text::{Cursor, Cursors, Document, TextChange};
use ae_translations::tr;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::UnicodeWidthStr;

use super::{
    App, Buffer, BufferUid, ConfigPaths, PaintedPiece, Said, buffer_name, error_text, history_key,
    notify, open_error_text, translate_key,
};
use crate::list::wrap;
use crate::window::{Placement, WindowId};

/// The screen's buffer.
pub(crate) const CONFIG_SCREEN: &str = "config";
const FILE_NAME: &str = "config.toml";
/// A list's value longer than this doesn't widen the others' rows.
const WIDEST_VALUE: usize = 16;

/// What a line of the buffer is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConfigLine {
    /// What is wrong with the files, above everything.
    Problem,
    /// A group's name, or nothing.
    Between,
    Option(ConfigRow),
}

/// An option's line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConfigRow {
    /// Which of `App::config_options`.
    pub option: usize,
    /// The file its value comes from, for the end of the line, and
    /// whether that is the project's. `None` for a default.
    pub origin: Option<(String, bool)>,
    /// Where the value ends, in characters from the line's start.
    value_end: usize,
}

/// Why the config files don't load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConfigProblem {
    file: PathBuf,
    pub line: Option<usize>,
    pub message: String,
    /// The buffer the line is in and its revision then: it is shown
    /// there until you edit it.
    at: Option<(BufferUid, u64)>,
}

/// A number being typed in its row.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NumberEdit {
    option: usize,
    text: String,
    /// Nothing was typed yet: the first digit replaces the value.
    untouched: bool,
}

/// A change the screen wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Written {
    buffer: BufferUid,
    /// The file's undo revision right after.
    undo_revision: usize,
    revision: u64,
    option: usize,
    /// Its line in the file, from 1, and when it was written.
    line: usize,
    when: u64,
}

#[derive(Debug, Default)]
pub(crate) struct ConfigScreen {
    pub lines: Vec<ConfigLine>,
    pub problem: Option<ConfigProblem>,
    /// The problem `lines` says.
    written_problem: Option<String>,
    edit: Option<NumberEdit>,
    /// The option the cursor was last on.
    selected: usize,
    /// How wide the window was when `lines` was written.
    width: usize,
    /// Your `config.toml`'s buffer.
    file: Option<BufferUid>,
    /// The window `>config` made for your file. It closes with the screen.
    file_window: Option<WindowId>,
    /// The changes `undo` can take back, oldest first.
    written: Vec<Written>,
    /// The project's file, when it sets something or has an error.
    project: Option<ProjectFile>,
    /// The files as they were when last read.
    stamps: Vec<Option<(SystemTime, u64)>>,
}

/// The project's `.ae/config.toml`, as shown under your file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectFile {
    pub text: String,
    /// How many options it sets.
    pub options: usize,
    /// Why it isn't used.
    pub problem: Option<String>,
}

/// The list of values to choose from, open over the screen.
#[derive(Debug, Clone)]
pub(crate) struct ConfigPicker {
    pub option: usize,
    pub values: Vec<String>,
    pub selected: usize,
    /// Which are in the list, for an option that is one.
    pub marked: Option<Vec<bool>>,
}

impl ConfigPicker {
    /// What choosing now would write.
    pub fn value(&self) -> Option<OptionValue> {
        let Some(marked) = &self.marked else {
            let value = self.values.get(self.selected)?;
            return Some(OptionValue::Str(value.clone()));
        };
        let marked = self
            .values
            .iter()
            .zip(marked)
            .filter(|(_, marked)| **marked);
        Some(OptionValue::List(
            marked.map(|(value, _)| value.clone()).collect(),
        ))
    }
}

/// What the config screen has to say of a line of a file beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LineNote {
    /// You changed it from the screen, and when.
    Written(String),
    Problem(String),
}

/// `ae_config::config_options` of the files, or `None` with an error in
/// yours.
pub(super) fn read_options(paths: &ConfigPaths) -> Option<Vec<ConfigOption>> {
    let read = |path: Option<PathBuf>| {
        path.and_then(|path| std::fs::read_to_string(path).ok())
            .unwrap_or_default()
    };
    let project = paths.project_root.as_deref();
    let project = read(project.map(ae_config::project_config_path));
    config_options(&read(paths.user_file()), &project).ok()
}

impl ConfigPaths {
    fn user_file(&self) -> Option<PathBuf> {
        Some(self.user_dir.as_ref()?.join(FILE_NAME))
    }

    /// Every file `ae_config::load` reads.
    pub(super) fn files(&self) -> Vec<PathBuf> {
        let of_yours = [FILE_NAME, "keymap.toml", "theme.toml"];
        let user = self.user_dir.iter();
        let user = user.flat_map(|dir| of_yours.map(|name| dir.join(name)));
        let project = self.project_root.as_deref();
        user.chain(project.map(ae_config::project_config_path))
            .collect()
    }

    fn stamps(&self) -> Vec<Option<(SystemTime, u64)>> {
        let stamp = |path: PathBuf| {
            let metadata = std::fs::metadata(path).ok()?;
            Some((metadata.modified().ok()?, metadata.len()))
        };
        self.files().into_iter().map(stamp).collect()
    }
}

fn is_same_file(one: &Path, other: &Path) -> bool {
    one == other
        || matches!(
            (std::fs::canonicalize(one), std::fs::canonicalize(other)),
            (Ok(one), Ok(other)) if one == other
        )
}

/// A buffer's text as it is written, piece by piece, with its colours.
#[derive(Default)]
struct Painter {
    text: String,
    painted: Vec<PaintedPiece>,
    at: usize,
}

impl Painter {
    fn write(&mut self, piece: &str, scope: Option<&'static str>, bold: bool) {
        let from = self.at;
        self.at += piece.chars().count();
        self.text.push_str(piece);
        if let Some(scope) = scope.filter(|_| self.at > from) {
            self.painted.push(PaintedPiece {
                from,
                to: self.at,
                scope,
                bold,
            });
        }
    }
}

fn group_key(group: OptionGroup) -> &'static str {
    match group {
        OptionGroup::Editor => "config-group-editor",
        OptionGroup::Screen => "config-group-screen",
        OptionGroup::Agents => "config-group-agents",
        OptionGroup::Keyboard => "config-group-keyboard",
    }
}

/// An option's name in a catalog key: `tab_width` is `tab-width` there.
fn in_catalog(name: &str) -> String {
    name.replace('_', "-").to_lowercase()
}

impl App {
    /// `>config`: the screen, and your `config.toml` in a window beside
    /// it. The window rules say where both go.
    pub(super) fn open_config(&mut self) {
        let is_new = self.config_screen.is_none();
        self.config_screen.get_or_insert_default();
        // What it shows is what is in use, whoever wrote the files.
        if self.config_file().is_some() {
            let _ = self.reload_config();
        }
        self.write_config_screen();
        let Some(index) = self.config_screen_index() else {
            return;
        };
        if is_new {
            self.put_config_cursor(index);
        }
        // The screen says it now.
        if self.config_problem().is_some() {
            self.notices.withdraw(notify::CONFIG);
        }
        let Some(opened) = self.open_buffer(self.buffers[index].uid) else {
            return;
        };
        self.open_config_file_beside(opened.window);
    }

    fn open_config_file_beside(&mut self, screen: WindowId) {
        let Some(path) = self.config_file() else {
            return;
        };
        let file = match self.config_buffer(&path) {
            Ok(index) => index,
            Err(error) => {
                self.say(Said::Error, error);
                return;
            }
        };
        if let Some(screen) = &mut self.config_screen {
            screen.file = Some(self.buffers[file].uid);
        }
        let (screen_buffer, before) =
            (self.buffer_index_for(screen), self.arrangement.window_ids());
        let had = self
            .windows
            .get(screen)
            .map(|window| (window.placed.clone(), window.previous_buffer));
        let Some(opened) = self.open_buffer(self.buffers[file].uid) else {
            return;
        };
        if opened.window == screen {
            // No room beside it: the screen matters more.
            self.set_window_buffer(screen, screen_buffer);
            if let Some((window, (placed, previous))) = self.windows.get_mut(screen).zip(had) {
                window.placed = placed;
                window.previous_buffer = previous;
            }
        } else if !before.contains(&opened.window)
            && let Some(screen) = &mut self.config_screen
        {
            screen.file_window = Some(opened.window);
        }
    }

    /// Your `config.toml`; `None` without one to have (`--no-config`).
    fn config_file(&self) -> Option<PathBuf> {
        self.config_paths.as_ref()?.user_file()
    }

    /// Whether the buffer at `index` is your `config.toml`.
    pub(super) fn is_config_file(&self, index: usize) -> bool {
        let path = self.buffers[index].document.path();
        path.zip(self.config_file())
            .is_some_and(|(path, file)| is_same_file(path, &file))
    }

    /// The buffer of one of the config files, opened if it wasn't. It
    /// isn't one of your recent files: ae opened it.
    fn config_buffer(&mut self, path: &Path) -> Result<usize, String> {
        let open = |buffer: &Buffer| {
            let open = buffer.document.path();
            open.is_some_and(|open| is_same_file(open, path))
        };
        if let Some(index) = self.buffers.iter().position(open) {
            return Ok(index);
        }
        let document = Document::open(path)
            .map_err(|error| open_error_text(&self.catalog, &path.display().to_string(), &error))?;
        self.buffers.push(Buffer::new(document));
        Ok(self.buffers.len() - 1)
    }

    fn config_screen_index(&self) -> Option<usize> {
        self.config_screen.as_ref()?;
        let is_screen = |buffer: &Buffer| buffer.special.as_deref() == Some(CONFIG_SCREEN);
        self.buffers.iter().position(is_screen)
    }

    /// Whether `window` shows the screen.
    pub(crate) fn shows_config(&self, window: WindowId) -> bool {
        let buffer = &self.buffers[self.buffer_index_for(window)];
        self.config_screen.is_some() && buffer.special.as_deref() == Some(CONFIG_SCREEN)
    }

    /// Why nothing can be changed now.
    pub(crate) fn config_problem(&self) -> Option<&ConfigProblem> {
        self.config_screen.as_ref()?.problem.as_ref()
    }

    /// Whether a number is being typed, which takes every key.
    pub(crate) fn is_typing_a_number(&self) -> bool {
        let screen = self.config_screen.as_ref();
        screen.is_some_and(|screen| screen.edit.is_some())
    }

    /// The config files were read again: `errors` is why they don't
    /// load, and `warnings` what was left out.
    pub(super) fn follow_config(&mut self, errors: &[ConfigError], warnings: &[ConfigError]) {
        let Some(paths) = self.config_paths.clone() else {
            return;
        };
        let project_path = paths.project_root.as_deref();
        let project_path = project_path.map(ae_config::project_config_path);
        let problem = errors.first().map(|error| {
            let buffer = self.buffers.iter().find(|buffer| {
                let path = buffer.document.path();
                !buffer.document.is_modified()
                    && path.is_some_and(|path| is_same_file(path, &error.file))
            });
            ConfigProblem {
                file: error.file.clone(),
                line: error.line,
                message: crate::config_render::config_message(&self.catalog, error),
                at: buffer.map(|buffer| (buffer.uid, buffer.document.revision())),
            }
        });
        let of_project = |error: &&ConfigError| Some(&error.file) == project_path.as_ref();
        let project_problem = warnings.iter().find(of_project).map(|error| {
            let message = crate::config_render::config_message(&self.catalog, error);
            format!("{} {message}", location(&error.file, error.line))
        });
        let options = self.config_options.iter();
        let set = options.filter(|option| option.project.is_some()).count();
        let text = project_path.and_then(|path| std::fs::read_to_string(path).ok());
        let project = text
            .filter(|_| set > 0 || project_problem.is_some())
            .map(|text| ProjectFile {
                text,
                options: set,
                problem: project_problem,
            });
        let Some(screen) = &mut self.config_screen else {
            return;
        };
        screen.stamps = paths.stamps();
        screen.project = project;
        // What was being chosen may not be there to choose any more.
        let own = |option: usize| {
            let option = self.config_options.get(option);
            problem.is_none() && option.is_some_and(|option| option.project.is_none())
        };
        if screen.edit.as_ref().is_some_and(|edit| !own(edit.option)) {
            screen.edit = None;
        }
        if self.config_picker.as_ref().is_some_and(|p| !own(p.option)) {
            self.config_picker = None;
        }
        screen.problem = problem;
        if self.config_screen_index().is_some() {
            self.write_config_screen();
        }
    }

    /// While the screen is open, a config file changed by anything else
    /// is read again too, not only one saved here.
    pub(super) fn check_config_files(&mut self) {
        let (Some(screen), Some(paths)) = (&self.config_screen, &self.config_paths) else {
            return;
        };
        if self.config_file().is_some() && screen.stamps != paths.stamps() {
            let _ = self.reload_config();
        }
    }

    /// Before a frame: the rows fit the window they are in.
    pub(crate) fn fit_config_screen(&mut self) {
        let Some(screen) = &self.config_screen else {
            return;
        };
        let area = self.last_window_area;
        let rects = match self.zoomed {
            Some(zoomed) => vec![(zoomed, area)],
            None => self.arrangement.visible_rects(area, self.small_screen),
        };
        let mut showing = rects.iter().filter(|(id, _)| self.shows_config(*id));
        let Some((window, rect)) = showing.next() else {
            return;
        };
        let boxed = self.arrangement.floating(*window).is_some() && !self.small_screen;
        let border = if boxed { 2 } else { 0 };
        let width = usize::from(rect.width.saturating_sub(border));
        if width != screen.width {
            if let Some(screen) = &mut self.config_screen {
                screen.width = width;
            }
            self.write_config_screen();
        }
    }

    /// Writes the buffer again, each window's cursor staying on its
    /// option.
    fn write_config_screen(&mut self) {
        let Some(screen) = &self.config_screen else {
            return;
        };
        let (painter, lines) = self.config_text(screen);
        let index = self.config_screen_index().unwrap_or_else(|| {
            let buffer = Buffer::new_special(Document::empty(), CONFIG_SCREEN);
            self.buffers.push(buffer);
            self.buffers.len() - 1
        });
        let Some(screen) = &mut self.config_screen else {
            return;
        };
        let had = std::mem::replace(&mut screen.lines, lines);
        let problem = screen.problem.as_ref().map(|p| p.message.clone());
        let had_problem = std::mem::replace(&mut screen.written_problem, problem.clone());
        // With an error a cursor may be on any line. A new one is to be
        // seen: it goes to the top.
        let any_line = problem.is_some() && problem == had_problem;
        let buffer = &mut self.buffers[index];
        buffer.painted = painter.painted;
        if buffer.document.full_text() == painter.text {
            return;
        }
        // Each cursor's line and option, and its column.
        let place = |cursor: &Cursor, document: &Document| {
            let at = document.cursor_position(cursor);
            let option = match had.get(at.line) {
                Some(ConfigLine::Option(row)) => Some(row.option),
                _ => None,
            };
            (at.line, option, at.column)
        };
        let resumed = place(&buffer.last_cursor, &buffer.document);
        let mut places = Vec::new();
        let mut kept = Vec::new();
        for (id, window) in self.windows.iter_mut() {
            if window.buffer == index {
                let place = place(window.cursors.primary_ref(), &buffer.document);
                places.push((id, place));
            } else if let Some(cursors) = window.kept_cursors(buffer.uid) {
                // A page is over it, and closing that gives it back.
                kept.push((id, place(cursors.primary_ref(), &buffer.document)));
            }
        }
        let text = painter.text;
        buffer.document.replace_all(&mut Cursor::at_start(), &text);
        let again = |app: &App, (line, option, column)| {
            if any_line {
                app.same_config_line(index, &had, line, column)
            } else {
                app.config_cursor(index, (option, column))
            }
        };
        self.buffers[index].last_cursor = again(self, resumed);
        for (id, place) in places {
            let cursor = again(self, place);
            if let Some(window) = self.windows.get_mut(id) {
                window.cursors.set_single(cursor);
                window.session_group = None;
            }
        }
        let uid = self.buffers[index].uid;
        for (id, place) in kept {
            let cursor = again(self, place);
            let window = self.windows.get_mut(id);
            if let Some(cursors) = window.and_then(|window| window.kept_cursors(uid)) {
                cursors.set_single(cursor);
            }
        }
        self.clamp_windows_on_buffer(index);
    }

    /// A cursor on the line of `option`, or of the last one selected.
    /// With a problem it goes to the top, where that is.
    fn config_cursor(&self, index: usize, (option, column): (Option<usize>, usize)) -> Cursor {
        let mut cursor = Cursor::at_start();
        let Some(screen) = self.config_screen.as_ref().filter(|s| s.problem.is_none()) else {
            return cursor;
        };
        let wanted = option.unwrap_or(screen.selected);
        let row =
            |line: &ConfigLine| matches!(line, ConfigLine::Option(row) if row.option == wanted);
        if let Some(line) = screen.lines.iter().position(row) {
            self.put_on_line(index, &mut cursor, line, column);
        }
        cursor
    }

    fn put_on_line(&self, index: usize, cursor: &mut Cursor, line: usize, column: usize) {
        let document = &self.buffers[index].document;
        let length = document.line(line).trim_end_matches('\n').chars().count();
        cursor.position = document.line_start_offset(line) + column.min(length.saturating_sub(1));
    }

    /// A new screen starts on its first option.
    /// The line that was `line` when the screen's were `had`. They are the
    /// same but for the problem's, which wrap: those count from the top (in
    /// a wider window there may be fewer, and it is the last), and the
    /// others from the bottom.
    fn same_config_line(
        &self,
        index: usize,
        had: &[ConfigLine],
        line: usize,
        column: usize,
    ) -> Cursor {
        let mut cursor = Cursor::at_start();
        let lines = match &self.config_screen {
            Some(screen) => &screen.lines,
            None => return cursor,
        };
        let line = if had.get(line) == Some(&ConfigLine::Problem) {
            let problem = lines.iter().take_while(|is| **is == ConfigLine::Problem);
            line.min(problem.count().saturating_sub(1))
        } else {
            lines.len().saturating_sub(had.len().saturating_sub(line))
        };
        self.put_on_line(index, &mut cursor, line, column);
        cursor
    }

    fn put_config_cursor(&mut self, index: usize) {
        self.buffers[index].last_cursor = self.config_cursor(index, (None, 0));
    }

    fn config_text(&self, screen: &ConfigScreen) -> (Painter, Vec<ConfigLine>) {
        let mut painter = Painter::default();
        let mut lines = Vec::new();
        let off = screen.problem.is_some();
        if let Some(problem) = &screen.problem {
            // Under the text, not the mark.
            let room = match screen.width {
                0 => usize::MAX,
                width => width.saturating_sub(3),
            };
            let place = location(&problem.file, problem.line);
            let what = wrap(&format!("{place} {}", problem.message), room);
            let note = wrap(&tr!(self.catalog, "config-problem-note"), room);
            painter.write("✗", Some("ui.state.error"), true);
            painter.write(&format!(" {}\n", what.join("\n  ")), None, false);
            let shown = note.join("\n  ");
            painter.write(&format!("  {shown}\n\n"), Some("ui.label"), false);
            lines.resize(what.len() + note.len() + 1, ConfigLine::Problem);
        }

        let rows: Vec<_> = self
            .config_options
            .iter()
            .enumerate()
            .map(|(n, option)| {
                let typed = screen.edit.as_ref().filter(|edit| edit.option == n);
                let value = match typed {
                    Some(edit) => edit.text.clone(),
                    None => self.shown_value(option, option.value()),
                };
                (
                    option,
                    self.option_label(option),
                    value,
                    self.origin(option),
                )
            })
            .collect();
        let widest = |widths: &mut dyn Iterator<Item = usize>| widths.max().unwrap_or(0);
        let labels = widest(&mut rows.iter().map(|(_, label, ..)| label.width()));
        let keys = widest(&mut rows.iter().map(|(option, ..)| option.name.width()));
        // Between a name and what it is, the key is what can go.
        let fits = rows.iter().all(|(_, _, value, origin)| {
            let origin = origin.as_ref();
            let origin = origin.map_or(0, |(origin, _)| origin.width() + 2);
            let value = value.width().min(WIDEST_VALUE);
            let width = 1 + labels + 2 + keys + 2 + "= ".len() + value + origin;
            width <= screen.width
        });
        let shows_keys = screen.width == 0 || fits;

        let mut group = None;
        for (n, (option, label, value, origin)) in rows.into_iter().enumerate() {
            if group != Some(option.group) {
                if group.is_some() {
                    painter.write("\n\n", None, false);
                    lines.push(ConfigLine::Between);
                }
                let title = self.catalog.get(group_key(option.group));
                painter.write(&title, Some("ui.label"), true);
                lines.push(ConfigLine::Between);
                group = Some(option.group);
            }
            painter.write("\n", None, false);
            let start = painter.at;
            let quiet = off.then_some("ui.margin");
            let pad = |text: &str, width: usize| " ".repeat(width - text.width() + 2);
            painter.write(&format!(" {label}"), quiet, false);
            painter.write(&pad(&label, labels), None, false);
            if shows_keys {
                painter.write(option.name, Some("ui.margin"), false);
                painter.write(&pad(option.name, keys), None, false);
            }
            painter.write("= ", Some("ui.margin"), false);
            let is_set = !off && !option.is_default();
            let scope = quiet.or(is_set.then_some("text"));
            painter.write(&value, scope, is_set);
            lines.push(ConfigLine::Option(ConfigRow {
                option: n,
                origin,
                value_end: painter.at - start,
            }));
        }
        (painter, lines)
    }

    pub(crate) fn option_label(&self, option: &ConfigOption) -> String {
        let key = format!("config-label-{}", in_catalog(option.name));
        self.catalog.get(&key)
    }

    /// What a choice of `option` does, if there is more to say than its
    /// name.
    pub(crate) fn about_value(&self, option: &ConfigOption, value: &str) -> Option<String> {
        let (option, value) = (in_catalog(option.name), in_catalog(value));
        let key = format!("config-about-{option}-{value}");
        // A missing key comes back as itself.
        Some(self.catalog.get(&key)).filter(|about| *about != key)
    }

    /// A value as the screen writes it.
    fn shown_value(&self, option: &ConfigOption, value: &OptionValue) -> String {
        match (value, &option.kind) {
            (OptionValue::Bool(true), _) => tr!(self.catalog, "config-value-yes"),
            (OptionValue::Bool(false), _) => tr!(self.catalog, "config-value-no"),
            (OptionValue::Int(value), OptionKind::Number { unit, .. }) => match unit {
                Unit::None => value.to_string(),
                Unit::Seconds => format!("{value} s"),
                Unit::Percent => format!("{value} %"),
            },
            (OptionValue::Int(value), _) => value.to_string(),
            // Only `language` can be nothing at all.
            (OptionValue::Str(value), _) if value.is_empty() => {
                tr!(self.catalog, "config-value-system")
            }
            (OptionValue::Str(value), _) => value.clone(),
            (OptionValue::List(values), _) if values.is_empty() => {
                tr!(self.catalog, "config-value-none")
            }
            (OptionValue::List(values), _) => values.join(", ").replace(['\n', '\r', '\t'], " "),
        }
    }

    /// Where a value that isn't the default comes from. The project's
    /// always, because yours has no effect then.
    fn origin(&self, option: &ConfigOption) -> Option<(String, bool)> {
        let line = |placed: &ae_config::Placed| placed.line.to_string();
        if let Some(placed) = &option.project {
            let text = tr!(self.catalog, "config-from-project", "line" => line(placed));
            return Some((text, true));
        }
        let placed = option.user.as_ref().filter(|_| !option.is_default())?;
        let text = tr!(self.catalog, "config-from-you", "line" => line(placed));
        Some((text, false))
    }

    /// The option the cursor is on, in the active window.
    fn option_at_cursor(&self) -> Option<usize> {
        let line = self.document().cursor_position(self.cursor()).line;
        match self.config_screen.as_ref()?.lines.get(line)? {
            ConfigLine::Option(row) => Some(row.option),
            _ => None,
        }
    }

    /// After a key: the cursor is always on an option, the next one the
    /// way it went.
    pub(super) fn settle_config_cursor(&mut self, before: usize) {
        if !self.shows_config(self.active_window) || self.cursors().is_multi() {
            return;
        }
        let Some(screen) = self.config_screen.as_ref().filter(|s| s.problem.is_none()) else {
            return;
        };
        let at = self.document().cursor_position(self.cursor());
        let is_option =
            |line: &usize| matches!(screen.lines.get(*line), Some(ConfigLine::Option(_)));
        let count = screen.lines.len();
        let after = || (at.line..count).find(is_option);
        let above = || (0..=at.line.min(count)).rev().find(is_option);
        let line = match at.line >= before {
            true => after().or_else(above),
            false => above().or_else(after),
        };
        if let Some(line) = line.filter(|line| *line != at.line) {
            let mut cursor = *self.cursor();
            self.put_on_line(self.active_buffer_index(), &mut cursor, line, at.column);
            self.document_and_cursor_mut().1.position = cursor.position;
        }
        if let Some(option) = self.option_at_cursor()
            && let Some(screen) = &mut self.config_screen
        {
            screen.selected = option;
        }
    }

    /// `Enter` on the screen: changes the option under the cursor, as its
    /// type asks. While the files have an error, goes to it.
    pub(super) fn activate_option(&mut self) {
        if let Some(problem) = self.config_problem() {
            let (file, line) = (problem.file.clone(), problem.line);
            self.go_to_config_line(&file, line);
            return;
        }
        let Some(n) = self.option_at_cursor() else {
            return;
        };
        if let Some(screen) = &mut self.config_screen {
            screen.selected = n;
        }
        let option = self.config_options[n].clone();
        if let Some(placed) = &option.project {
            let paths = self.config_paths.as_ref();
            let root = paths.and_then(|paths| paths.project_root.clone());
            if let Some(root) = root {
                let file = ae_config::project_config_path(&root);
                self.go_to_config_line(&file, Some(placed.line));
            }
            return;
        }
        if self.config_file().is_none() {
            self.say(Said::Error, tr!(self.catalog, "config-no-file"));
            return;
        }
        match (&option.kind, option.value()) {
            (OptionKind::Switch, OptionValue::Bool(value)) => {
                self.write_option(n, OptionValue::Bool(!value));
            }
            (OptionKind::Choice(choice), OptionValue::Str(value)) => {
                let values: Vec<String> = choice.values.iter().map(|v| v.to_string()).collect();
                let current = values.iter().position(|v| v == value);
                self.config_picker = Some(ConfigPicker {
                    option: n,
                    selected: current.map_or(0, |current| (current + 1) % values.len()),
                    values,
                    marked: None,
                });
            }
            (OptionKind::List, OptionValue::List(value)) => {
                let mut values = value.clone();
                for agent in self.known_agents() {
                    if !values.contains(&agent) {
                        values.push(agent);
                    }
                }
                let marked = values.iter().map(|v| value.contains(v)).collect();
                self.config_picker = Some(ConfigPicker {
                    option: n,
                    values,
                    selected: 0,
                    marked: Some(marked),
                });
            }
            (OptionKind::Number { .. }, OptionValue::Int(value)) => {
                let edit = NumberEdit {
                    option: n,
                    text: value.to_string(),
                    untouched: true,
                };
                self.edit_number(Some(edit));
            }
            // A value is always of its option's kind.
            _ => {}
        }
    }

    /// Goes to a line of one of the config files: in a window that shows
    /// it, else in the one beside the screen, else here.
    fn go_to_config_line(&mut self, file: &Path, line: Option<usize>) {
        let mut index = match self.config_buffer(file) {
            Ok(index) => index,
            Err(error) => {
                self.say(Said::Error, error);
                return;
            }
        };
        let windows = self.arrangement.window_ids();
        let beside = self.config_screen.as_ref().and_then(|s| s.file_window);
        let mut showing = windows.iter().copied();
        let showing = showing.find(|id| self.buffer_index_for(*id) == index);
        if let Some(window) = showing.or(beside.filter(|id| windows.contains(id))) {
            // The review may be there since, by a rule.
            if self.is_review_window(window) {
                let uid = self.buffers[index].uid;
                self.end_review_session();
                // Its buffer closed, so the others moved.
                index = self.buffer_index_by_uid(uid).unwrap_or(index);
            }
            self.set_window_buffer(window, index);
            self.set_active_window(window);
        } else {
            self.switch_active_window_to(index);
        }
        if let Some(line) = line {
            let (document, cursor) = self.document_and_cursor_mut();
            cursor.selection_anchor = None;
            document.goto_line(cursor, line);
        }
    }

    /// Starts or changes the number being typed, or ends with `None`.
    fn edit_number(&mut self, edit: Option<NumberEdit>) {
        let option = edit.as_ref().map(|edit| edit.option);
        if let Some(screen) = &mut self.config_screen {
            screen.edit = edit;
        }
        self.write_config_screen();
        // The cursor is in the value.
        let Some(screen) = &self.config_screen else {
            return;
        };
        let place = screen.lines.iter().enumerate().find_map(|(line, is)| {
            let ConfigLine::Option(row) = is else {
                return None;
            };
            (Some(row.option) == option).then_some((line, row.value_end))
        });
        if let Some((line, end)) = place {
            let (document, cursor) = self.document_and_cursor_mut();
            cursor.selection_anchor = None;
            cursor.position = document.line_start_offset(line) + end;
        } else {
            let index = self.active_buffer_index();
            let cursor = self.config_cursor(index, (None, 0));
            *self.document_and_cursor_mut().1 = cursor;
        }
    }

    /// While a number is typed, every key is about it.
    pub(super) fn handle_number_key(&mut self, key: KeyEvent) {
        let Some(mut edit) = self.config_screen.as_ref().and_then(|s| s.edit.clone()) else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.edit_number(None),
            KeyCode::Enter => {
                let kind = &self.config_options[edit.option].kind;
                let value = OptionValue::Int(edit.text.parse().unwrap_or(i64::MAX));
                if edit.text.is_empty() {
                    self.edit_number(None);
                } else if let Err(problem) = kind.check(&value) {
                    let mut args = problem.catalog_args();
                    let name = self.config_options[edit.option].name;
                    args.push(("key", name.into()));
                    // As typed, whatever its size.
                    args.retain(|(name, _)| *name != "value");
                    args.push(("value", edit.text.clone().into()));
                    let args = ae_translations::args_from(args);
                    let text = self.catalog.get_args(problem.catalog_key(), Some(&args));
                    self.say(Said::Error, text);
                } else {
                    self.edit_number(None);
                    self.write_option(edit.option, value);
                }
            }
            KeyCode::Backspace => {
                edit.text.pop();
                edit.untouched = false;
                self.edit_number(Some(edit));
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.type_in_number(&c.to_string());
            }
            _ => {}
        }
    }

    /// Digits typed or pasted: anything else is no part of a number.
    pub(super) fn type_in_number(&mut self, text: &str) {
        const MOST_DIGITS: usize = 9;
        let Some(mut edit) = self.config_screen.as_ref().and_then(|s| s.edit.clone()) else {
            return;
        };
        let digits: String = text.chars().filter(char::is_ascii_digit).collect();
        if digits.is_empty() {
            return;
        }
        if std::mem::take(&mut edit.untouched) {
            edit.text.clear();
        }
        edit.text.push_str(&digits);
        edit.text.truncate(MOST_DIGITS);
        self.edit_number(Some(edit));
    }

    /// While the values to choose from are open, they take every key.
    pub(super) fn handle_config_picker_key(&mut self, key: KeyEvent) {
        let direction = translate_key(key)
            .filter(|_| !key.modifiers.contains(KeyModifiers::CONTROL))
            .and_then(|key| self.modal.scroll_direction(key));
        let Some(picker) = &mut self.config_picker else {
            return;
        };
        let last = picker.values.len().saturating_sub(1);
        match (key.code, direction) {
            (_, Some(true)) => picker.selected = (picker.selected + 1).min(last),
            (_, Some(false)) => picker.selected = picker.selected.saturating_sub(1),
            (KeyCode::Esc, _) => self.config_picker = None,
            (KeyCode::Char(' '), _) => {
                let marked = picker.marked.as_mut();
                if let Some(mark) = marked.and_then(|marked| marked.get_mut(picker.selected)) {
                    *mark = !*mark;
                }
            }
            (KeyCode::Enter, _) => {
                let chosen = (picker.option, picker.value());
                self.config_picker = None;
                if let (option, Some(value)) = chosen {
                    self.write_option(option, value);
                }
            }
            _ => {}
        }
    }

    /// The agents there are to let through do not disturb: the one ae
    /// has hooks for, and any that was here.
    fn known_agents(&self) -> Vec<String> {
        let mut agents = vec![crate::hook::AGENT.to_string()];
        for agent in self.agents_seen() {
            if !agents.iter().any(|known| known == agent) {
                agents.push(agent.to_string());
            }
        }
        agents
    }

    /// What the picker is about to write, and where: `key = value →`,
    /// and `config.toml:line`.
    pub(crate) fn config_picker_writes(&self) -> Option<(String, String)> {
        let picker = self.config_picker.as_ref()?;
        let option = self.config_options.get(picker.option)?;
        let value = picker.value()?;
        let what = format!("{} = {} →", option.name, value.to_toml());
        let path = self.config_file()?;
        let open = self.buffers.iter().find(|buffer| {
            let open = buffer.document.path();
            open.is_some_and(|open| is_same_file(open, &path))
        });
        let source = open.map(|buffer| buffer.document.full_text());
        let line = set_option(&source.unwrap_or_default(), option.name, &value)?.line;
        Some((what, location(&path, Some(line))))
    }

    /// Writes `value` in your `config.toml` and saves it. The rest of the
    /// file stays as it is, and `undo` on the screen takes it back.
    fn write_option(&mut self, n: usize, value: OptionValue) {
        if *self.config_options[n].value() == value {
            return;
        }
        let Some(index) = self.config_file_to_write() else {
            return;
        };
        let name = self.config_options[n].name;
        let source = self.buffers[index].document.full_text();
        let Some(written) = set_option(&source, name, &value) else {
            // It has an error the screen hasn't seen yet.
            let _ = self.reload_config();
            return;
        };
        let at = |byte: usize| source[..byte].chars().count();
        let (from, to) = (at(written.from), at(written.to));
        let mut cursor = Cursor::at_start();
        let document = &mut self.buffers[index].document;
        let change = document.replace_region(&mut cursor, from, to, &written.text);
        self.propagate_changes(index, std::slice::from_ref(&change), None);
        let file = history_key(&self.buffers[index].document);
        self.journal_record_by(Author::User, file, "config", change);
        if !self.save_config_file(index) {
            self.step_config_edit(index, Document::undo_cursors, "undo");
            return;
        }
        let end = from + written.text.trim_end().chars().count();
        let document = &self.buffers[index].document;
        let step = Written {
            buffer: self.buffers[index].uid,
            undo_revision: document.undo_revision(),
            revision: document.revision(),
            option: n,
            line: written.line,
            when: ae_history::now_unix(),
        };
        if let Some(screen) = &mut self.config_screen {
            screen.written.push(step);
        }
        let _ = self.reload_config();
        self.show_config_place(index, end);
        let place = location(Path::new(FILE_NAME), Some(written.line));
        let text = format!("{name} = {} → {place}", value.to_toml());
        self.say(Said::Done, text);
        self.offer_undo();
    }

    /// Your `config.toml`, ready to be written over: with what is on the
    /// disk, and nothing of yours that you didn't save.
    fn config_file_to_write(&mut self) -> Option<usize> {
        let path = self.config_file()?;
        let index = match self.config_buffer(&path) {
            Ok(index) => index,
            Err(error) => {
                self.say(Said::Error, error);
                return None;
            }
        };
        let is_known = self.check_external_change_at(index).is_ok();
        let buffer = &self.buffers[index];
        if !is_known
            || buffer.hook_wait.is_some()
            || buffer.document.is_modified()
            || buffer.document.external_change_pending()
        {
            let name = buffer_name(&buffer.document, &self.catalog);
            let text = tr!(self.catalog, "config-file-has-changes", "file" => name);
            self.say(Said::Error, text);
            return None;
        }
        Some(index)
    }

    /// Saves what the screen just changed, or says why it can't.
    fn save_config_file(&mut self, index: usize) -> bool {
        let folder = self.config_paths.as_ref();
        let folder = folder.and_then(|paths| paths.user_dir.clone());
        let made = folder.map_or(Ok(()), std::fs::create_dir_all);
        let saved = made.and_then(|()| self.save_buffer(index));
        let Err(error) = saved else {
            self.flush_history();
            return true;
        };
        let error = error_text(&self.catalog, &error);
        self.say(
            Said::Error,
            tr!(self.catalog, "buffer-save-error", "error" => error),
        );
        false
    }

    /// Undoes or redoes one change of your file, as `command`.
    fn step_config_edit(
        &mut self,
        index: usize,
        step: fn(&mut Document, &mut Cursors) -> Option<Vec<TextChange>>,
        command: &str,
    ) {
        let mut cursors = Cursors::single(Cursor::at_start());
        let Some(changes) = step(&mut self.buffers[index].document, &mut cursors) else {
            return;
        };
        self.propagate_changes(index, &changes, None);
        let file = history_key(&self.buffers[index].document);
        for change in changes {
            self.journal_record_by(Author::User, file.clone(), command, change);
        }
    }

    /// `undo` on the screen: the last change it wrote, if nothing else
    /// changed the file since.
    pub(super) fn undo_option(&mut self) {
        let last = self.config_screen.as_ref();
        let last = last.and_then(|screen| screen.written.last().cloned());
        let index = last
            .as_ref()
            .and_then(|last| self.buffer_index_by_uid(last.buffer));
        let (Some(last), Some(index)) = (last, index) else {
            self.say(Said::Error, tr!(self.catalog, "buffer-undo-none"));
            return;
        };
        let Some(index) = self.config_file_to_write().filter(|file| *file == index) else {
            return;
        };
        if self.buffers[index].document.undo_revision() != last.undo_revision {
            self.say(Said::Error, tr!(self.catalog, "config-undo-file-changed"));
            return;
        }
        self.step_config_edit(index, Document::undo_cursors, "undo");
        if !self.save_config_file(index) {
            // Still to be undone, then.
            self.step_config_edit(index, Document::redo_cursors, "redo");
            return;
        }
        if let Some(screen) = &mut self.config_screen {
            screen.written.pop();
        }
        let _ = self.reload_config();
        let option = &self.config_options[last.option];
        let value = option.value().to_toml();
        let text = tr!(self.catalog, "config-undone", "name" => option.name, "value" => value);
        self.say(Said::Done, text);
    }

    /// The other windows on your file go to what the screen changed in
    /// it.
    fn show_config_place(&mut self, index: usize, end: usize) {
        let active = self.active_window;
        for (id, window) in self.windows.iter_mut() {
            if window.buffer == index && id != active {
                let mut cursor = Cursor::at_start();
                cursor.position = end;
                window.cursors.set_single(cursor);
            }
        }
    }

    /// What the screen says of the lines of the file in `window`, from 0.
    pub(crate) fn config_notes(&self, window: WindowId) -> Vec<(usize, LineNote)> {
        let Some(screen) = &self.config_screen else {
            return Vec::new();
        };
        let buffer = &self.buffers[self.buffer_index_for(window)];
        let here = (buffer.uid, buffer.document.revision());
        let written = screen.written.last();
        let written = written.filter(|w| (w.buffer, w.revision) == here);
        let written = written.map(|written| {
            let now = ae_history::now_unix();
            let text = match now.saturating_sub(written.when) {
                0..60 => tr!(self.catalog, "config-by-screen-now"),
                _ => {
                    let ago = super::authorship::ago(&self.catalog, written.when, now);
                    tr!(self.catalog, "config-by-screen", "ago" => ago)
                }
            };
            (written.line - 1, LineNote::Written(text))
        });
        let problem = screen.problem.as_ref();
        let problem = problem.filter(|problem| problem.at == Some(here));
        let problem = problem.and_then(|problem| {
            let note = LineNote::Problem(problem.message.clone());
            Some((problem.line?.saturating_sub(1), note))
        });
        written.into_iter().chain(problem).collect()
    }

    /// Whether `window` shows your `config.toml`, with the screen open.
    pub(crate) fn shows_config_file(&self, window: WindowId) -> bool {
        let file = self.config_screen.as_ref().and_then(|screen| screen.file);
        file == Some(self.buffers[self.buffer_index_for(window)].uid)
    }

    /// The project's file, to show under yours in `window`.
    pub(crate) fn project_config_under(&self, window: WindowId) -> Option<&ProjectFile> {
        let project = self.config_screen.as_ref()?.project.as_ref()?;
        self.shows_config_file(window).then_some(project)
    }

    /// The screen's buffer closed, or its last window: the window
    /// `>config` made for your file goes with it, unless you are in it or
    /// made it yours.
    pub(super) fn close_config_file_window(&mut self) {
        let screen = self.config_screen.as_mut();
        let Some(window) = screen.and_then(|screen| screen.file_window.take()) else {
            return;
        };
        let placed = self.windows.get(window).and_then(|w| w.placed.as_ref());
        let is_the_rules = placed.is_some_and(|placed| placed.how == Placement::Created);
        let is_last =
            self.arrangement.in_tree(window) && self.arrangement.tree.window_ids().len() == 1;
        if is_the_rules && !is_last && window != self.active_window {
            self.close_one_window(window);
        }
    }

    #[cfg(test)]
    pub(crate) fn config_file_window(&self) -> Option<WindowId> {
        self.config_screen.as_ref()?.file_window
    }

    #[cfg(test)]
    pub(crate) fn number_typed(&self) -> Option<String> {
        let edit = self.config_screen.as_ref()?.edit.as_ref()?;
        Some(edit.text.clone())
    }

    /// What is wrong with the screen, for the fuzzer: it always says what
    /// is in use, and that is what the files say since they were read.
    #[cfg(test)]
    pub(crate) fn config_screen_wrong(&self) -> Option<String> {
        let (Some(screen), Some(paths)) = (&self.config_screen, &self.config_paths) else {
            return None;
        };
        let Some(index) = self.config_screen_index() else {
            return Some("the screen has no buffer".to_string());
        };
        let (painter, lines) = self.config_text(screen);
        let text = self.buffers[index].document.full_text();
        if text != painter.text || lines != screen.lines {
            return Some(format!("it says {text:?} for {:?}", painter.text));
        }
        if let Some(edit) = &screen.edit {
            let kind = &self.config_options[edit.option].kind;
            let is_here = self.shows_config(self.active_window);
            if !is_here || !matches!(kind, OptionKind::Number { .. }) {
                return Some(format!("{edit:?} is typed, and here: {is_here}"));
            }
        }
        if let Some(picker) = &self.config_picker {
            let marks = picker.marked.as_ref().map_or(picker.values.len(), Vec::len);
            if picker.selected >= picker.values.len() || marks != picker.values.len() {
                return Some(format!("{picker:?}"));
            }
        }
        let is_choosing = screen.edit.is_some() || self.config_picker.is_some();
        if is_choosing && screen.problem.is_some() {
            return Some("something is chosen while the files have an error".to_string());
        }
        // Not read again yet.
        if screen.stamps != paths.stamps() {
            return None;
        }
        // An error in a window rule, the options know nothing of.
        match read_options(paths) {
            _ if screen.problem.is_some() => None,
            Some(options) if options == self.config_options => None,
            options => Some(format!("the files say {options:?}")),
        }
    }

    /// Whether any window on screen shows the config screen.
    pub(super) fn config_is_on_screen(&self) -> bool {
        let mut windows = self.arrangement.window_ids().into_iter();
        windows.any(|window| self.shows_config(window))
    }
}

/// `config.toml:6`.
fn location(file: &Path, line: Option<usize>) -> String {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    match line {
        Some(line) => format!("{name}:{line}"),
        None => name.into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use ae_history::clock::SetClock;
    use ae_keys::Layout;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;

    use super::*;

    const YOURS: &str = "\
# my ae
keyboard_layout = \"qwerty-abnt\"
line_numbers = true

# how long a notification stays
notification_seconds = 5
";

    /// An ae with config files of its own, in Portuguese as the design is.
    struct Desk {
        _dir: tempfile::TempDir,
        config: PathBuf,
        project: PathBuf,
        app: App,
        clock: SetClock,
    }

    impl Desk {
        fn new(yours: &str, project: Option<&str>) -> Desk {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let (user, project_root) = (root.join("ae"), root.join("project"));
            fs::create_dir_all(&user).unwrap();
            fs::create_dir_all(project_root.join(".ae")).unwrap();
            fs::write(user.join(FILE_NAME), yours).unwrap();
            let project_file = ae_config::project_config_path(&project_root);
            if let Some(text) = project {
                fs::write(&project_file, text).unwrap();
            }
            let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
            app.attach_catalog(ae_translations::Catalog::load("pt-BR", None).0);
            let config = ae_config::load(Some(&user), Some(&project_root), None)
                .map(|loaded| loaded.config)
                .unwrap_or_default();
            app.attach_config(config, Some(user.clone()), Some(project_root));
            Desk {
                config: user.join(FILE_NAME),
                project: project_file,
                _dir: dir,
                app,
                clock: SetClock::at(std::time::UNIX_EPOCH + Duration::from_secs(1_800_000_000)),
            }
        }

        fn open(yours: &str, project: Option<&str>) -> Desk {
            let mut desk = Desk::new(yours, project);
            desk.draw(120, 32);
            desk.app.run_command("config");
            desk
        }

        fn file(&self) -> String {
            fs::read_to_string(&self.config).unwrap()
        }

        /// Goes to an option's row.
        fn go_to(&mut self, name: &str) {
            let option = self.option(name);
            let index = self.app.config_screen_index().unwrap();
            let cursor = self.app.config_cursor(index, (Some(option), 0));
            *self.app.document_and_cursor_mut().1 = cursor;
        }

        fn option(&self, name: &str) -> usize {
            let options = &self.app.config_options;
            options
                .iter()
                .position(|option| option.name == name)
                .unwrap()
        }

        fn change(&mut self, name: &str, keys: &str) {
            self.go_to(name);
            self.app.press_keys(keys);
        }

        /// The row of an option as it is in the buffer, with where its
        /// value comes from.
        fn row(&self, name: &str) -> String {
            let option = self.option(name);
            let screen = self.app.config_screen.as_ref().unwrap();
            let index = self.app.config_screen_index().unwrap();
            let rows = screen.lines.iter().enumerate();
            let mut rows = rows.filter_map(|(line, is)| match is {
                ConfigLine::Option(row) if row.option == option => Some((line, row)),
                _ => None,
            });
            let (line, row) = rows.next().unwrap();
            let text = self.app.buffers[index].document.line(line).to_string();
            let (_, value) = text.split_once("= ").unwrap();
            let origin = row.origin.as_ref();
            let origin = origin.map_or(String::new(), |(origin, _)| format!(" {origin}"));
            format!("{}{origin}", value.trim_end())
        }

        fn draw(&mut self, width: u16, height: u16) -> ratatui::buffer::Buffer {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let app = &mut self.app;
            terminal.draw(|frame| crate::ui::draw(frame, app)).unwrap();
            terminal.backend().buffer().clone()
        }

        fn screen(&mut self, width: u16, height: u16) -> String {
            text_of(&self.draw(width, height))
        }

        fn said(&self) -> &str {
            self.app.status_message().unwrap_or_default()
        }

        fn is_on_disk_what_is_in_use(&self) {
            let loaded = ae_config::load(
                self.config.parent(),
                self.project.parent().and_then(Path::parent),
                None,
            );
            assert_eq!(&loaded.unwrap().config, self.app.config());
        }
    }

    fn text_of(buffer: &ratatui::buffer::Buffer) -> String {
        let row = |y| -> String {
            let cells = (0..buffer.area.width).map(|x| buffer[(x, y)].symbol());
            cells.collect::<String>().trim_end().to_string()
        };
        (0..buffer.area.height)
            .map(row)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn rgb((r, g, b): ae_config::fossa::Rgb) -> Color {
        Color::Rgb(r, g, b)
    }

    /// With an error the cursor may be anywhere, and stays there when only
    /// the width changes. A new error takes it to the top.
    #[test]
    fn with_an_error_the_cursor_keeps_its_line_too() {
        let mut desk = Desk::open("tab_width = 99\n", None);
        desk.draw(120, 32);
        let line = |desk: &Desk| {
            let at = desk.app.document().cursor_position(desk.app.cursor()).line;
            desk.app.document().line(at).trim_end().to_string()
        };
        assert!(line(&desk).starts_with('✗'), "{}", line(&desk));
        for down in 0..12 {
            let before = line(&desk);
            let start = before.split('=').next().unwrap().to_string();
            // Narrower, as with a page beside it, and back.
            for width in [60, 120] {
                desk.draw(width, 32);
            }
            let after = line(&desk);
            assert!(after.starts_with(&start), "{down}: {before:?}, {after:?}");
            desk.app.press_keys("k");
        }
        fs::write(&desk.config, "tab_width = 0\nwrap = 3\nspinner = 1\n").unwrap();
        desk.clock.advance(Duration::from_secs(60));
        desk.app.check_external_changes();
        desk.draw(120, 32);
        assert!(line(&desk).starts_with('✗'), "{}", line(&desk));
    }

    /// The rows are written again for another width, and a cursor stays
    /// on its option: also one that a page is over meanwhile.
    #[test]
    fn closing_a_page_over_the_screen_goes_back_to_the_same_option() {
        let mut desk = Desk::open(YOURS, None);
        desk.app.say(Said::Done, "hello");
        desk.app.run_command("split-right");
        desk.draw(400, 32);
        desk.go_to("spinner");
        let option = |app: &App| {
            let line = app.document().cursor_position(app.cursor()).line;
            app.document().line(line).trim_start().to_string()
        };
        let (window, before) = (desk.app.active_window, option(&desk.app));
        assert!(before.starts_with("spinner"), "{before}");
        let index = desk.app.config_screen_index().unwrap();
        let wide = desk.app.buffers[index].document.full_text().to_string();
        let text = desk.app.messages_text().0;
        let messages = desk.app.special_buffer(crate::app::MESSAGES, &text);
        let messages = desk.app.buffers[messages].uid;
        desk.app.open_here(messages);
        desk.draw(100, 32);
        assert_eq!(desk.app.active_window, window);
        assert!(!desk.app.shows_config(window));
        assert_ne!(desk.app.buffers[index].document.full_text(), wide);
        desk.app.close_window_by_id(window);
        assert!(desk.app.shows_config(window));
        let after = option(&desk.app);
        assert!(after.starts_with("spinner"), "{after}");
    }

    #[test]
    fn every_name_the_screen_shows_is_in_both_catalogs() {
        for language in ["en", "pt-BR"] {
            let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
            app.attach_catalog(ae_translations::Catalog::load(language, None).0);
            for option in &app.config_options {
                let label = app.option_label(option);
                assert!(!label.starts_with("config-label-"), "{language}: {label}");
                let group = group_key(option.group);
                assert_ne!(app.catalog.get(group), group);
            }
        }
    }

    #[test]
    fn it_opens_beside_your_file() {
        let mut desk = Desk::open(YOURS, None);
        assert_eq!(desk.app.active_buffer_special(), Some(CONFIG_SCREEN));
        assert_eq!(desk.app.arrangement.window_ids().len(), 2);
        insta::assert_snapshot!("config_120", desk.screen(120, 32));
        // Where the key doesn't fit, the value still does.
        insta::assert_snapshot!("config_80", desk.screen(80, 30));
        // Again, it goes to the same windows.
        desk.app.run_command("config");
        assert_eq!(desk.app.arrangement.window_ids().len(), 2);
    }

    #[test]
    fn a_screen_with_no_room_beside_it_has_no_file() {
        let mut desk = Desk::new(YOURS, None);
        desk.draw(30, 20);
        desk.app.run_command("config");
        assert_eq!(desk.app.active_buffer_special(), Some(CONFIG_SCREEN));
        assert_eq!(desk.app.arrangement.window_ids().len(), 1);
        desk.change("spinner", "RET");
        assert_eq!(desk.row("spinner"), "não seu :7");
        desk.app.run_command("close-window");
        assert_eq!(desk.app.active_buffer_special(), None);
    }

    #[test]
    fn closing_the_screen_closes_the_file_beside_it() {
        for command in ["close-window", "close-buffer"] {
            let mut desk = Desk::open(YOURS, None);
            desk.app.run_command(command);
            assert_eq!(desk.app.arrangement.window_ids().len(), 1, "{command}");
            assert_eq!(desk.app.active_buffer_special(), None, "{command}");
        }
        // One you took for something else is yours.
        let mut desk = Desk::open(YOURS, None);
        desk.app.run_command("focus-window-right");
        desk.app.start_new_text();
        desk.app.run_command("focus-window-left");
        desk.app.run_command("close-window");
        assert_eq!(desk.app.arrangement.window_ids().len(), 2);
    }

    #[test]
    fn a_boolean_toggles() {
        let mut desk = Desk::open(YOURS, None);
        desk.change("line_numbers", "RET");
        assert_eq!(desk.file(), YOURS.replace("= true", "= false"));
        assert_eq!(desk.said(), "line_numbers = false → config.toml:3");
        assert_eq!(desk.row("line_numbers"), "não seu :3");
        assert!(!desk.app.config().line_numbers);
        desk.app.press_keys("RET");
        assert_eq!(desk.file(), YOURS);
        desk.is_on_disk_what_is_in_use();
    }

    #[test]
    fn a_number_is_typed_in_its_row_within_its_range() {
        let mut desk = Desk::open(YOURS, None);
        desk.change("notification_seconds", "RET 9 9");
        assert_eq!(desk.row("notification_seconds"), "99");
        desk.app.press_keys("RET");
        let said = "notification_seconds: esperava um número entre 1 e 60, recebeu 99";
        assert_eq!(desk.said(), said);
        assert_eq!(desk.file(), YOURS);
        // Still there to be put right.
        desk.app.press_keys("DEL DEL 8");
        let at = desk.app.document().cursor_position(desk.app.cursor());
        let line = desk.app.document().line(at.line).to_string();
        assert!(line.trim_end().ends_with("= 8"), "{line:?}");
        assert_eq!(at.column, line.trim_end().chars().count());
        desk.app.press_keys("RET");
        assert_eq!(desk.file(), YOURS.replace("= 5", "= 8"));
        assert_eq!(desk.row("notification_seconds"), "8 s seu :6");
        assert_eq!(desk.app.config().notification_seconds, 8);

        desk.app.press_keys("RET 3 ESC");
        assert_eq!(desk.row("notification_seconds"), "8 s seu :6");
        assert!(!desk.app.is_typing_a_number());
        desk.app.press_keys("RET");
        desk.app.handle_paste("1x2\n".into());
        desk.app.press_keys("RET");
        assert_eq!(desk.app.config().notification_seconds, 12);
        desk.is_on_disk_what_is_in_use();
    }

    #[test]
    fn a_choice_opens_on_the_next_value() {
        let mut desk = Desk::open(YOURS, None);
        desk.change("keyboard_layout", "RET");
        insta::assert_snapshot!("config_choice", desk.screen(120, 32));
        // The file, where the value goes, isn't behind the list.
        let drawn = desk.draw(120, 32);
        let backdrop = desk.app.theme().style("ui.backdrop").fg.unwrap();
        assert_eq!(drawn[(1, 0)].fg, rgb(backdrop));
        assert_ne!(drawn[(80, 0)].fg, rgb(backdrop));
        desk.app.press_keys("RET");
        assert_eq!(desk.file(), YOURS.replace("qwerty-abnt", "qwerty"));
        assert_eq!(desk.app.config().keyboard_layout, Layout::Qwerty);
        desk.app.press_keys("RET ESC");
        assert_eq!(desk.file(), YOURS.replace("qwerty-abnt", "qwerty"));
        assert!(desk.app.config_picker.is_none());
        desk.is_on_disk_what_is_in_use();
    }

    #[test]
    fn a_list_marks_the_known_agents() {
        let yours = "notification_allow = [\n  \"biji\", # calls\n]\n";
        let mut desk = Desk::open(yours, None);
        desk.change("notification_allow", "RET");
        insta::assert_snapshot!("config_list", desk.screen(120, 32));
        desk.app.press_keys("<down> SPC RET");
        assert_eq!(
            desk.file(),
            "notification_allow = [\n  \"biji\", # calls\n  \"claude-code\",\n]\n"
        );
        assert_eq!(desk.row("notification_allow"), "biji, claude-code seu :1");
        desk.app.press_keys("RET SPC <down> SPC RET");
        assert_eq!(desk.file(), "notification_allow = [\n]\n");
        assert_eq!(desk.row("notification_allow"), "ninguém");
        desk.is_on_disk_what_is_in_use();
    }

    #[test]
    fn a_new_option_goes_with_the_others_and_choosing_the_same_writes_nothing() {
        let rule = "\n[[window_rule]]\nbuffer = \"*help*\"\nopen = \"below\"\n";
        let mut desk = Desk::open(&format!("{YOURS}{rule}"), None);
        desk.change("spinner", "RET");
        assert_eq!(desk.file(), format!("{YOURS}spinner = false\n{rule}"));
        assert_eq!(desk.said(), "spinner = false → config.toml:7");
        desk.change("tab_width", "RET 4 RET");
        assert_eq!(desk.file(), format!("{YOURS}spinner = false\n{rule}"));
    }

    #[test]
    fn with_no_file_the_first_change_makes_it() {
        let mut desk = Desk::new("", None);
        fs::remove_dir_all(desk.config.parent().unwrap()).unwrap();
        desk.app.run_command("config");
        desk.change("spinner", "RET");
        assert_eq!(desk.file(), "spinner = false\n");
    }

    #[test]
    fn with_no_configuration_there_is_nothing_to_write_to() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.attach_config(ae_config::Config::default(), None, None);
        app.run_command("config");
        assert_eq!(app.arrangement.window_ids().len(), 1);
        app.press_keys("j RET");
        let expected = app.catalog().get("config-no-file");
        assert_eq!(app.status_message(), Some(expected.as_str()));
    }

    #[test]
    fn undo_takes_back_the_screens_changes() {
        let mut desk = Desk::open(YOURS, None);
        desk.change("line_numbers", "RET");
        desk.change("notification_seconds", "RET 8 RET");
        assert!(desk.app.said().unwrap().can_undo);
        desk.app.press_keys("u");
        assert_eq!(desk.said(), "de volta a notification_seconds = 5");
        assert_eq!(desk.file(), YOURS.replace("= true", "= false"));
        assert_eq!(desk.app.config().notification_seconds, 5);
        desk.app.press_keys("u");
        assert_eq!(desk.file(), YOURS);
        desk.app.press_keys("u");
        assert_eq!(desk.said(), "Nada para desfazer.");
        assert_eq!(desk.file(), YOURS);
        desk.is_on_disk_what_is_in_use();
    }

    #[test]
    fn what_you_did_in_the_file_is_never_undone_nor_saved_from_the_screen() {
        let mut desk = Desk::open(YOURS, None);
        desk.change("line_numbers", "RET");
        desk.app.run_command("focus-window-right");
        desk.app.handle_paste("# x\n".into());
        desk.app.run_command("focus-window-left");
        let before = desk.file();
        desk.app.press_keys("u");
        assert!(desk.said().contains("tem alterações não salvas"));
        desk.change("spinner", "RET");
        assert!(desk.said().contains("tem alterações não salvas"));
        assert_eq!(desk.file(), before);
        desk.app.run_command("focus-window-right");
        desk.app.run_command("save");
        desk.app.run_command("focus-window-left");
        let saved = desk.file();
        desk.app.press_keys("u");
        let expected = "config.toml foi editado depois; desfaça por lá.";
        assert_eq!(desk.said(), expected);
        assert_eq!(desk.file(), saved);
    }

    /// Nothing can be saved in a folder that can't be written to.
    #[cfg(unix)]
    #[test]
    fn a_change_that_cant_be_saved_isnt_made() {
        use std::os::unix::fs::PermissionsExt;
        let mut desk = Desk::open(YOURS, None);
        desk.change("line_numbers", "RET");
        let saved = desk.file();
        let folder = desk.config.parent().unwrap().to_path_buf();
        let allow = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
        for (name, keys) in [("spinner", "RET"), ("line_numbers", "u")] {
            allow(0o500);
            let is_refused = fs::write(folder.join("x"), "").is_err();
            desk.change(name, keys);
            allow(0o700);
            if !is_refused {
                // Whoever runs this can write anywhere.
                return;
            }
            assert_eq!(desk.app.said().unwrap().kind, Said::Error);
            let index = desk.app.config_buffer(&desk.config).unwrap();
            assert_eq!(desk.app.buffers[index].document.full_text(), saved);
            assert_eq!(desk.file(), saved);
        }
        desk.app.press_keys("u");
        assert_eq!(desk.file(), YOURS);
    }

    #[test]
    fn a_change_shows_in_the_file_as_yours() {
        let mut desk = Desk::open(YOURS, None);
        desk.change("notification_seconds", "RET 8 RET");
        insta::assert_snapshot!("config_changed", desk.screen(120, 32));
        let drawn = desk.draw(120, 32);
        let row: Vec<_> = (70..120).map(|x| &drawn[(x, 5)]).collect();
        let bar = row.iter().find(|cell| cell.symbol() == "▌").unwrap();
        let you = desk.app.theme().style("ui.author.you").fg.unwrap();
        assert_eq!(bar.fg, rgb(you));

        desk.clock.advance(Duration::from_secs(180));
        assert!(desk.screen(140, 32).contains("pela tela · há 3 min"));
        // Edited since, the line isn't the screen's any more.
        desk.app.run_command("focus-window-right");
        desk.app.handle_paste("1".into());
        assert!(!desk.screen(120, 32).contains("pela tela"));
    }

    #[test]
    fn saving_the_file_updates_the_screen() {
        let mut desk = Desk::open(YOURS, None);
        // By hand, in the window beside it.
        desk.app.run_command("focus-window-right");
        desk.app.handle_paste("tab_width = 2\n".into());
        assert_eq!(desk.row("tab_width"), "4");
        desk.app.run_command("save");
        assert_eq!(desk.row("tab_width"), "2 seu :1");
        assert_eq!(desk.row("notification_seconds"), "5 s");
        // By anything else.
        fs::write(&desk.config, "tab_width = 12\n").unwrap();
        desk.app.check_external_changes();
        assert_eq!(desk.row("tab_width"), "12 seu :1");
        assert_eq!(desk.app.config().tab_width, 12);
        fs::write(&desk.project, "tab_width = 8\n").unwrap();
        desk.app.check_external_changes();
        assert_eq!(desk.row("tab_width"), "8 projeto :1");
        desk.is_on_disk_what_is_in_use();
    }

    #[test]
    fn the_projects_options_open_the_projects_file() {
        let project = "# this project's\ntab_width = 2\nindent_with_spaces = true\n";
        let mut desk = Desk::open(&format!("tab_width = 8\n{YOURS}"), Some(project));
        assert_eq!(desk.row("tab_width"), "2 projeto :2");
        assert_eq!(desk.row("indent_with_spaces"), "sim projeto :3");
        let screen = desk.screen(120, 32);
        assert_eq!(screen.matches("▲ o projeto vence nestas duas").count(), 1);
        insta::assert_snapshot!("config_project", screen);

        let before = desk.file();
        desk.change("indent_with_spaces", "RET");
        assert_eq!(desk.file(), before);
        assert_eq!(fs::read_to_string(&desk.project).unwrap(), project);
        let path = desk.app.document().path().unwrap().to_path_buf();
        assert!(is_same_file(&path, &desk.project));
        let at = desk.app.document().cursor_position(desk.app.cursor());
        assert_eq!((at.line, at.column), (2, 0));
    }

    #[test]
    fn a_projects_file_with_an_error_says_why_it_isnt_used() {
        let mut desk = Desk::open(YOURS, Some("tab_width = 99\n"));
        assert_eq!(desk.row("tab_width"), "4");
        let screen = desk.screen(140, 32);
        assert!(
            screen.contains("✗ config.toml:1 tab_width: esperava"),
            "{screen}"
        );
    }

    #[test]
    fn with_an_error_the_last_good_config_stays_and_nothing_is_written() {
        let mut desk = Desk::open(YOURS, None);
        let wrong = YOURS.replace("= 5", "=");
        fs::write(&desk.config, &wrong).unwrap();
        desk.app.check_external_changes();
        assert_eq!(desk.app.config().notification_seconds, 5);
        desk.app.run_command("dismiss-notifications");
        insta::assert_snapshot!("config_error", desk.screen(120, 36));

        // Dimmed values, and no row to choose.
        let drawn = desk.draw(120, 36);
        let selected = rgb(desk.app.theme().style("ui.list.selected").bg.unwrap());
        assert!(drawn.content().iter().all(|cell| cell.bg != selected));
        let row = (0..36).find(|y| drawn[(1, *y)].symbol() == "l").unwrap();
        let dim = rgb(desk.app.theme().style("ui.margin").fg.unwrap());
        assert_eq!(drawn[(1, row)].fg, dim);

        desk.app.press_keys("u");
        assert_eq!(desk.file(), wrong);
        desk.app.press_keys("j j j j j RET");
        assert_eq!(desk.file(), wrong);
        assert!(desk.app.is_config_file(desk.app.active_buffer_index()));
        assert_eq!(
            desk.app.document().cursor_position(desk.app.cursor()).line,
            5
        );

        // Put right, it goes on.
        fs::write(&desk.config, YOURS).unwrap();
        desk.app.check_external_changes();
        assert!(desk.app.config_problem().is_none());
        assert_eq!(desk.row("notification_seconds"), "5 s");
    }

    #[test]
    fn starting_with_an_error_shows_the_defaults() {
        let mut desk = Desk::open("tab_width = 99\n", None);
        assert_eq!(desk.row("tab_width"), "4");
        let problem = desk.app.config_problem().unwrap();
        assert_eq!(problem.line, Some(1));
        fs::write(&desk.config, "tab_width = 9\n").unwrap();
        desk.app.check_external_changes();
        assert_eq!(desk.row("tab_width"), "9 seu :1");
    }

    #[test]
    fn the_cursor_only_stops_on_options() {
        let mut desk = Desk::open(YOURS, None);
        let count = desk.app.config_options.len();
        for key in ["<down>", "<up>"] {
            let mut seen = vec![desk.app.option_at_cursor().unwrap()];
            for _ in 0..count + 3 {
                desk.app.press_keys(key);
                seen.push(desk.app.option_at_cursor().expect("on an option"));
            }
            seen.dedup();
            assert_eq!(seen.len(), count, "{key}");
        }
    }

    #[test]
    fn the_language_changes_at_once() {
        let mut desk = Desk::open(YOURS, None);
        desk.change("language", "RET");
        let picker = desk.app.config_picker.as_ref().unwrap();
        assert_eq!(picker.selected, 0, "nothing chosen yet");
        let english = picker.values.iter().position(|v| v == "en").unwrap();
        desk.app.press_keys(&"<down> ".repeat(english));
        desk.app.press_keys("RET");
        assert_eq!(desk.app.catalog().get("config-value-yes"), "yes");
        assert_eq!(desk.row("spinner"), "yes");
    }

    #[test]
    fn the_modeline_leaves_out_what_the_buffer_shows() {
        let shown = |buffer: &Buffer| buffer.already_shows().to_vec();
        let special = |name| Buffer::new_special(Document::empty(), name);
        use super::super::Segment;
        assert_eq!(shown(&special(super::super::REVIEW)), [Segment::ToReview]);
        assert_eq!(shown(&special(super::super::INTRO)), [Segment::ToReview]);
        assert_eq!(shown(&special(CONFIG_SCREEN)), [Segment::ConfigProblem]);
        assert_eq!(shown(&Buffer::new(Document::empty())), []);
    }
}

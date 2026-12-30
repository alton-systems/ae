//! A file in a folder that doesn't exist, as one in a worktree that was
//! removed. Opening it says so, and saving asks before the folder is
//! created: ae never creates one by itself.

use std::fs;
use std::path::{Path, PathBuf};

use ae_text::Document;
use ae_translations::tr;

use super::{App, PromptKind, Said, error_text, expand_path};

impl App {
    /// Says that the active buffer's file is in a folder that doesn't
    /// exist, if it is.
    pub fn tell_missing_folder(&mut self) {
        if let Some(folder) = missing_folder(self.document()) {
            let folder = with_tilde(&folder);
            let text = tr!(self.catalog, "buffer-folder-missing", "folder" => folder.clone());
            self.say_naming(Said::Note, text, folder);
        }
    }

    /// Asks whether to create `folder`, to save the active buffer there.
    pub(super) fn ask_to_create_folder(&mut self, folder: PathBuf) {
        self.folder_asked = Some(folder);
        self.open_prompt(PromptKind::CreateFolder);
    }

    /// The folder the question on the echo line is about.
    pub fn folder_asked(&self) -> Option<String> {
        self.folder_asked.as_deref().map(with_tilde)
    }

    /// The answer. Anything but a yes creates nothing.
    pub(super) fn answer_create_folder(&mut self, answer: &str) {
        let Some(folder) = self.folder_asked.take() else {
            return;
        };
        if !is_yes(answer) {
            let folder = with_tilde(&folder);
            let text = tr!(self.catalog, "buffer-save-folder-missing", "folder" => folder.clone());
            self.say_naming(Said::Error, text, folder);
            return;
        }
        if let Err(error) = fs::create_dir_all(&folder) {
            let error = error_text(&self.catalog, &error);
            let text = tr!(self.catalog, "buffer-save-error", "error" => error);
            self.say(Said::Error, text);
            return;
        }
        // From the start: the file may have come up meanwhile.
        self.save();
    }

    fn say_naming(&mut self, kind: Said, text: String, name: String) {
        self.say(kind, text);
        if let Some(said) = &mut self.status_message {
            said.name = Some(name);
        }
    }
}

/// The folder `document`'s file goes in, if it doesn't exist. One that
/// can't be looked at isn't known to be missing.
pub(super) fn missing_folder(document: &Document) -> Option<PathBuf> {
    let path = expand_path(document.path()?.to_str()?);
    let folder = path.parent()?;
    matches!(folder.try_exists(), Ok(false)).then(|| folder.to_path_buf())
}

/// `path` as it is shown, with `~` for your home.
fn with_tilde(path: &Path) -> String {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
    match home.and_then(|home| Some(path.strip_prefix(home).ok()?.to_path_buf())) {
        Some(rest) => Path::new("~").join(rest).display().to_string(),
        None => path.display().to_string(),
    }
}

/// Whether the answer to a `[y/N]` is a yes, in any of ae's languages.
pub(crate) fn is_yes(answer: &str) -> bool {
    let answer = answer.trim().to_lowercase();
    ["y", "yes", "s", "sim"].contains(&answer.as_str())
}

#[cfg(test)]
mod tests {
    use ae_keys::Layout;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::*;

    /// ae with `file` open, "text" typed in it.
    fn typed_in(file: &Path) -> App {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.open_file(file.to_str().unwrap());
        app.press_keys("RET t e x t M-SPC");
        app
    }

    fn save(app: &mut App) {
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
    }

    fn asks(app: &App) -> bool {
        let prompt = app.prompt.as_ref();
        prompt.is_some_and(|prompt| prompt.kind == PromptKind::CreateFolder)
    }

    #[test]
    fn opening_a_file_in_a_missing_folder_says_so_and_creates_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("gone/src");
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.open_file(folder.join("a.rs").to_str().unwrap());

        let said = format!("folder {} doesn't exist", folder.display());
        assert_eq!(app.status_message(), Some(said.as_str()));
        assert!(!dir.path().join("gone").exists());
    }

    #[test]
    fn a_new_file_in_a_folder_that_exists_says_and_asks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new.txt");
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.open_file(file.to_str().unwrap());
        assert_eq!(app.status_message(), None);

        save(&mut app);
        assert!(!asks(&app));
        assert!(file.exists());
    }

    #[test]
    fn a_file_given_on_the_command_line_says_it_too() {
        let dir = tempfile::tempdir().unwrap();
        let document = Document::open(dir.path().join("gone/a.rs")).unwrap();
        let mut app = App::with_layout(document, Layout::Qwerty);
        app.tell_missing_folder();
        assert!(app.status_message().unwrap().ends_with("doesn't exist"));
    }

    #[test]
    fn a_relative_path_is_looked_for_from_where_ae_started() {
        let document = |path| Document::open(path).unwrap();
        assert_eq!(missing_folder(&document("new-file.txt")), None);
        assert_eq!(
            missing_folder(&document("no-such-folder/a.txt")),
            Some(expand_path("no-such-folder"))
        );
        assert_eq!(missing_folder(&Document::empty()), None);
    }

    #[test]
    fn any_answer_but_yes_creates_nothing_and_keeps_the_text() {
        let dir = tempfile::tempdir().unwrap();
        for answer in ["RET", "n RET", "x RET", "ESC"] {
            let mut app = typed_in(&dir.path().join("gone/src/a.rs"));
            save(&mut app);
            assert!(asks(&app), "{answer}");
            app.press_keys(answer);

            assert!(app.prompt.is_none(), "{answer}");
            assert!(!dir.path().join("gone").exists(), "{answer}");
            assert!(app.document().is_modified(), "{answer}");
            let said = app.status_message().unwrap();
            assert!(said.starts_with("Not saved: "), "{answer}: {said}");

            save(&mut app);
            assert!(asks(&app), "{answer}: the next save asks again");
        }
    }

    #[test]
    fn a_yes_creates_the_folders_and_saves() {
        for answer in ["y RET", "Y e s RET", "s RET"] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("gone/src/a.rs");
            let mut app = typed_in(&file);
            save(&mut app);
            app.press_keys(answer);

            assert_eq!(fs::read_to_string(&file).unwrap(), "text", "{answer}");
            assert_eq!(app.status_message(), Some("Saved."), "{answer}");
            assert!(!app.document().is_modified(), "{answer}");
        }
    }

    #[test]
    fn a_folder_removed_with_the_file_open_is_asked_about_after_the_change_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("worktree");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("a.txt");
        fs::write(&file, "before ").unwrap();
        let mut app = typed_in(&file);
        fs::remove_dir_all(&folder).unwrap();

        save(&mut app);
        assert!(!asks(&app));
        assert!(app.status_message().unwrap().contains("changed on disk"));
        save(&mut app);
        assert!(asks(&app));
        assert!(!folder.exists());
        app.press_keys("y RET");
        assert_eq!(fs::read_to_string(&file).unwrap(), "textbefore ");
    }

    #[test]
    fn a_file_that_came_up_while_ae_asked_is_not_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("gone/a.txt");
        let mut app = typed_in(&file);
        save(&mut app);
        fs::create_dir(file.parent().unwrap()).unwrap();
        fs::write(&file, "someone else's").unwrap();

        app.press_keys("y RET");
        assert_eq!(fs::read_to_string(&file).unwrap(), "someone else's");
        assert!(app.status_message().unwrap().contains("changed on disk"));
    }

    #[test]
    fn a_folder_that_cannot_be_created_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = typed_in(&dir.path().join("gone/a.txt"));
        save(&mut app);
        fs::write(dir.path().join("gone"), "a file").unwrap();
        app.press_keys("y RET");
        assert!(app.status_message().unwrap().starts_with("Error saving: "));
        assert!(app.document().is_modified());
    }

    /// The start of the folder goes, not what is said about it.
    #[test]
    fn a_long_folder_leaves_room_for_what_is_said_about_it() {
        let folder = format!("/no-such-folder/{}the-end", "long/".repeat(30));
        let mut app = typed_in(&Path::new(&folder).join("a.rs"));
        let line = |app: &App, width: usize| {
            let line = crate::echo::lines(app, width).remove(0);
            assert!(line.width() <= width, "{line}");
            line.to_string()
        };
        app.tell_missing_folder();
        let said = line(&app, 50);
        assert!(said.starts_with(" folder …"), "{said}");
        assert!(said.ends_with("/the-end doesn't exist"), "{said}");

        save(&mut app);
        let asks = line(&app, 70);
        assert!(asks.starts_with(" …"), "{asks}");
        let question = "/the-end doesn't exist — create it and save? [y/N]  ";
        assert!(asks.ends_with(question), "{asks}");
        assert_eq!(app.folder_asked(), Some(folder));
    }

    #[test]
    fn your_home_is_shown_as_a_tilde() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        assert_eq!(with_tilde(&home.join("work/gone")), "~/work/gone");
        assert_eq!(with_tilde(Path::new("/srv/gone")), "/srv/gone");
    }
}

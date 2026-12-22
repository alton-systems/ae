//! A file that is edited while something reads it, for the tests of what
//! takes a checkpoint: a named pipe, whose reader waits for its writer.

use std::path::Path;

use ae_history::{Author, Journal, now_unix};

/// A tracked file under `root` that, while it is being read, is edited
/// by [`Author::Extension`] `"other"`; the read ends only once the second
/// has changed, and gives the text from before the edit. Returns its
/// key in the history.
pub fn edited_while_read(root: &Path, history_dir: &Path) -> String {
    let path = root.join("pipe.txt");
    let made = std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .expect("mkfifo");
    assert!(made.success());
    let key = path.display().to_string();
    ae_history::ensure_tracked(history_dir, &key, Some(b"text")).unwrap();

    let (history_dir, file) = (history_dir.to_path_buf(), key.clone());
    std::thread::spawn(move || {
        // Opens once there is a reader.
        let mut pipe = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        let edited = now_unix();
        let mut journal = Journal::open(&history_dir).unwrap();
        journal
            .record(edited, other(), "edit", file, 0, 0, "", "new ")
            .unwrap();
        journal.flush(edited).unwrap();
        while now_unix() <= edited {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::io::Write::write_all(&mut pipe, b"text").unwrap();
    });
    key
}

/// The one checkpoint there is doesn't have the edit, and the review
/// from it tells who made it.
pub fn assert_the_edit_has_its_author(history_dir: &Path, file: &str) {
    let checkpoints = ae_history::list_checkpoints(history_dir).unwrap();
    assert_eq!(checkpoints.len(), 1);
    let checkpoint = &checkpoints[0];
    let text = ae_history::file_text_at_checkpoint(history_dir, &checkpoint.id, file).unwrap();
    assert_eq!(text.as_deref(), Some("text"));
    let since = checkpoint.created_at;
    let authors = ae_history::attribute_hunk(history_dir, file, since, (0, 4)).unwrap();
    assert_eq!(authors, [other()]);
}

fn other() -> Author {
    Author::Extension {
        name: "other".to_string(),
    }
}

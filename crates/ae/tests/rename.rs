//! What happens to the directories and variables still named "nas"
//! (docs/decisions/0024-the-name.md), with the real binary: the moves
//! depend on the process environment and on running before the log
//! creates anything.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp directory");
        for name in ["config", "state", "project/.git"] {
            fs::create_dir_all(dir.path().join(name)).expect("create directory");
        }
        Home { dir }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.path().join(relative)
    }

    fn write(&self, relative: &str, content: &str) {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().unwrap()).expect("create directory");
        fs::write(path, content).expect("write file");
    }

    fn read(&self, relative: &str) -> String {
        fs::read_to_string(self.path(relative)).expect("read file")
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ae"));
        command
            .args(args)
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env("HOME", self.dir.path())
            .env("LANG", "en_US.UTF-8")
            // Or it would write to the settings of who runs the tests.
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("LC_ALL")
            .env_remove("LC_MESSAGES")
            .env_remove("NAS_KEYBOARD_LAYOUT")
            .env_remove("AE_KEYBOARD_LAYOUT")
            .current_dir(self.path("project"))
            .stdin(Stdio::null());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run ae")
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

#[test]
fn old_directories_are_moved_and_it_is_said_once() {
    let home = Home::new();
    home.write("config/nas/config.toml", "tab_width = 2\n");
    home.write("state/nas/history/abc/journal.jsonl", "{}\n");
    home.write("project/.nas/config.toml", "tab_width = 8\n");

    let first = home.run(&["--check-config"]);

    assert!(first.status.success(), "{}", stderr(&first));
    for old in ["config/nas", "state/nas", "project/.nas"] {
        assert!(!exists(&home.path(old)), "{old} should have moved");
    }
    assert_eq!(home.read("config/ae/config.toml"), "tab_width = 2\n");
    assert_eq!(home.read("state/ae/history/abc/journal.jsonl"), "{}\n");
    assert_eq!(home.read("project/.ae/config.toml"), "tab_width = 8\n");
    let told = stderr(&first);
    assert_eq!(told.matches("nas is now ae: moved").count(), 3, "{told}");

    assert_eq!(stderr(&home.run(&["--check-config"])), "");
}

#[test]
fn with_both_the_new_one_is_used_and_it_warns_once() {
    let home = Home::new();
    home.write("config/nas/config.toml", "tab_width = 999\n");
    home.write("config/ae/config.toml", "tab_width = 2\n");

    let first = home.run(&["--check-config"]);

    assert!(
        first.status.success(),
        "the old, invalid file must not be read: {}",
        stderr(&first)
    );
    assert!(stderr(&first).contains("the old one is untouched"));
    assert_eq!(home.read("config/nas/config.toml"), "tab_width = 999\n");
    assert_eq!(home.read("config/ae/config.toml"), "tab_width = 2\n");

    assert_eq!(stderr(&home.run(&["--check-config"])), "");
}

#[test]
fn with_nothing_old_nothing_is_said() {
    let home = Home::new();
    home.write("config/ae/config.toml", "tab_width = 2\n");

    let output = home.run(&["--check-config"]);

    assert!(output.status.success());
    assert_eq!(stderr(&output), "");
    assert!(!exists(&home.path("config/nas")));
}

/// A hook is often the first thing to run: it must move the history
/// rather than start an empty one, stay silent, and leave the notice
/// for a run that can show it.
#[test]
fn a_hook_moves_the_history_and_the_next_command_says_so() {
    let home = Home::new();
    home.write("state/nas/history/abc/journal.jsonl", "{}\n");
    home.write("project/.nas/config.toml", "tab_width = 8\n");

    let hook = home.run(&["hook", "session-start"]);

    assert!(hook.status.success());
    assert!(hook.stdout.is_empty());
    assert_eq!(stderr(&hook), "");
    assert_eq!(home.read("state/ae/history/abc/journal.jsonl"), "{}\n");
    assert!(
        exists(&home.path("project/.nas")),
        "a hook doesn't read the configuration, so it doesn't move it"
    );

    // A hook may run this one too, with nobody reading.
    let prune = home.run(&["history", "prune"]);
    assert!(prune.status.success());
    assert_eq!(stderr(&prune), "");
    assert!(exists(&home.path("project/.nas")));

    let next = stderr(&home.run(&["--check-config"]));
    assert!(next.contains("~/state/nas to ~/state/ae"), "{next}");
}

#[test]
fn the_old_variable_warns_once_and_the_new_one_never() {
    let home = Home::new();
    let with = |name: &str| {
        let output = home
            .command(&["--check-config"])
            .env(name, "qwerty-abnt")
            .output()
            .expect("run ae");
        stderr(&output)
    };

    assert_eq!(with("AE_KEYBOARD_LAYOUT"), "");
    let first = with("NAS_KEYBOARD_LAYOUT");
    assert!(
        first.contains("NAS_KEYBOARD_LAYOUT is now AE_KEYBOARD_LAYOUT"),
        "{first}"
    );
    assert_eq!(with("NAS_KEYBOARD_LAYOUT"), "");
}

/// `ae hooks status` points at the entries that still call the old
/// program, and one `ae hooks install` replaces them in all three
/// files it checks.
#[test]
fn hooks_install_replaces_the_old_name_in_every_scope() {
    let home = Home::new();
    let files = [
        "project/.claude/settings.local.json",
        "project/.claude/settings.json",
        ".claude/settings.json",
    ];
    for file in files {
        home.write(
            file,
            r#"{"hooks": {"SessionStart": [{"hooks": [
                {"type": "command", "command": "'/old/bin/nas' hook session-start"}
            ]}]}}"#,
        );
    }
    let status = || {
        let output = home.run(&["hooks", "status"]);
        String::from_utf8_lossy(&output.stdout).into_owned()
    };
    let before = status();
    assert_eq!(
        before.matches("SessionStart: outdated").count(),
        3,
        "{before}"
    );

    let install = home.run(&["hooks", "install", "--yes"]);

    assert!(install.status.success(), "{}", stderr(&install));
    for file in files {
        let text = home.read(file);
        assert!(!text.contains("/old/bin/nas"), "{file}: {text}");
        assert!(text.contains("/ae' hook session-start"), "{file}: {text}");
    }
    assert!(!status().contains("outdated"));
}

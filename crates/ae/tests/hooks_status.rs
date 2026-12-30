//! `ae hooks` with Claude Code's folder moved by `CLAUDE_CONFIG_DIR`,
//! and `ae hooks status --json` (docs/json.md), with the real binary: both are about its environment.

use std::process::{Command, Output, Stdio};

use serde_json::Value;

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp directory");
        std::fs::create_dir_all(dir.path().join("project/.git")).expect("create directory");
        Home { dir }
    }

    /// Runs `ae hooks <args>` in the project, with `config_dir`, under
    /// this home, as `CLAUDE_CONFIG_DIR`.
    fn hooks(&self, args: &str, config_dir: Option<&str>, lang: &str) -> Output {
        let home = self.dir.path();
        let mut command = Command::new(env!("CARGO_BIN_EXE_ae"));
        command
            .arg("hooks")
            .args(args.split(' '))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("HOME", home)
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("LC_ALL")
            .env_remove("LC_MESSAGES")
            .env("LANG", lang)
            .current_dir(home.join("project"))
            .stdin(Stdio::null());
        if let Some(dir) = config_dir {
            command.env("CLAUDE_CONFIG_DIR", home.join(dir));
        }
        command.output().expect("run ae")
    }

    fn has(&self, file: &str) -> bool {
        self.dir.path().join(file).exists()
    }
}

fn stdout(output: &Output) -> String {
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout.clone()).unwrap()
}

/// The state of the user's settings, as `--json` tells it.
fn user_state(json: &str) -> String {
    let status: Value = serde_json::from_str(json).expect("nothing but JSON");
    let files = status["files"].as_array().unwrap();
    let user = files.iter().find(|file| file["scope"] == "user").unwrap();
    user["state"].as_str().unwrap().to_string()
}

const EN: &str = "en_US.UTF-8";

#[test]
fn the_user_settings_are_in_claude_config_dir() {
    let home = Home::new();
    let two = Some(".claude-two");
    stdout(&home.hooks("install --user --yes", two, EN));
    assert!(home.has(".claude-two/settings.json"));
    assert!(!home.has(".claude"));

    let text = stdout(&home.hooks("status", two, EN));
    let folder = home.dir.path().join(".claude-two").display().to_string();
    let first = text.lines().next().unwrap();
    let expected = format!("Claude Code's folder: {folder} (from CLAUDE_CONFIG_DIR)");
    assert_eq!(first, expected);
    assert_eq!(text.matches("SessionStart: ").count(), 1, "{text}");

    let state = |config_dir| user_state(&stdout(&home.hooks("status --json", config_dir, EN)));
    assert_eq!(state(two), "installed");
    assert_eq!(state(None), "not-found", "that is the other folder");

    // Without the variable there is nothing to take away.
    stdout(&home.hooks("uninstall --user --yes", None, EN));
    assert_eq!(state(two), "installed");
    stdout(&home.hooks("uninstall --user --yes", two, EN));
    assert_eq!(state(two), "no-ae-hooks");
}

/// The rules every `--json` follows.
#[test]
fn json_is_alone_on_stdout_the_same_in_any_language_and_exits_the_same() {
    let home = Home::new();
    let user = home.dir.path().join(".claude/settings.json");
    std::fs::create_dir_all(user.parent().unwrap()).unwrap();
    std::fs::write(user, "{ not json").unwrap();

    let text = home.hooks("status", None, EN);
    let json = home.hooks("status --json", None, EN);
    assert_eq!(json.status.code(), text.status.code());
    let said = String::from_utf8_lossy(&text.stderr);
    assert!(said.contains("settings.json"), "{said}");
    assert!(json.stderr.is_empty(), "{json:?}");
    assert_eq!(user_state(&stdout(&json)), "invalid-json");
    let in_portuguese = home.hooks("status --json", None, "pt_BR.UTF-8");
    assert_eq!(in_portuguese.stdout, json.stdout);
}

#[test]
fn json_is_only_for_status_and_a_wrong_option_is_refused() {
    let home = Home::new();
    for args in [
        "install --json --yes",
        "uninstall --json --yes",
        "status --jsn",
    ] {
        let output = home.hooks(args, None, EN);
        assert!(!output.status.success(), "{args}");
        assert!(output.stdout.is_empty(), "{args}");
    }
    assert!(!home.has("project/.claude"));
}

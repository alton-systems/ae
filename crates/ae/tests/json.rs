//! `--json` with the real binary: what goes to stdout, to stderr and to
//! the exit code (docs/json.md, "The rules"). The shapes are compared
//! with their examples in the unit tests, and here with what ae writes on
//! a machine.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

const DOCS: &str = include_str!("../../../docs/json.md");

/// Every command with `--json`.
const COMMANDS: [&str; 4] = [
    "hooks status --json",
    "--check-config --json",
    "--permissions --json",
    "history prune-keys --json",
];

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("project/.git")).unwrap();
        fs::create_dir_all(dir.path().join("config/ae")).unwrap();
        Home { dir }
    }

    fn command(&self, args: &str, lang: &str) -> Command {
        let home = self.dir.path();
        let mut command = Command::new(env!("CARGO_BIN_EXE_ae"));
        command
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
        command
    }

    fn run(&self, args: &str) -> Output {
        self.command(args, "en_US.UTF-8").output().unwrap()
    }

    fn config(&self, text: &str) {
        fs::write(self.dir.path().join("config/ae/config.toml"), text).unwrap();
    }

    fn history_dir(&self) -> PathBuf {
        let project = ae_history::ProjectId::discover(&self.dir.path().join("project")).unwrap();
        let state = self.dir.path().join("state");
        project.ensure_history_dir(&state).unwrap()
    }
}

/// The only object in `stream`.
fn json(stream: &[u8]) -> Value {
    let value: Value = serde_json::from_slice(stream).expect("nothing but JSON");
    assert_eq!(value["schema"], 1);
    value
}

fn answer(output: &Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    json(&output.stdout)
}

/// The kind of the error, which is all there is.
fn failure(output: &Output) -> String {
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let error = &json(&output.stderr)["error"];
    assert!(!error["message"].as_str().unwrap().is_empty());
    error["kind"].as_str().unwrap().to_string()
}

/// `written` has the fields of `documented`, and no other. Null is any
/// type, and every item of a list is compared with the first documented.
fn assert_same_shape(at: &str, documented: &Value, written: &Value) {
    match (documented, written) {
        (Value::Null, _) | (_, Value::Null) => {}
        (Value::Object(documented), Value::Object(written)) => {
            let names: Vec<_> = documented.keys().collect();
            assert_eq!(names, written.keys().collect::<Vec<_>>(), "{at}");
            for (name, value) in documented {
                assert_same_shape(&format!("{at}.{name}"), value, &written[name]);
            }
        }
        (Value::Array(documented), Value::Array(written)) => {
            if let Some(documented) = documented.first() {
                for written in written {
                    assert_same_shape(&format!("{at}[]"), documented, written);
                }
            }
        }
        _ => assert_eq!(
            std::mem::discriminant(documented),
            std::mem::discriminant(written),
            "{at}"
        ),
    }
}

/// The example of `ae <args>` in docs/json.md.
fn example(args: &str) -> Value {
    let (_, section) = DOCS.split_once(&format!("\n## ae {args}\n")).unwrap();
    let (_, example) = section.split_once("```json\n").unwrap();
    serde_json::from_str(example.split("```").next().unwrap()).unwrap()
}

#[test]
fn every_command_writes_what_is_documented_and_only_that() {
    let home = Home::new();
    ae_history::ensure_tracked(&home.history_dir(), "old.rs", None).unwrap();
    for args in COMMANDS {
        let written = answer(&home.run(args));
        assert_same_shape(args, &example(args), &written);
    }
}

#[test]
fn it_is_the_same_in_any_language() {
    let home = Home::new();
    home.config("tab_width = 999\n");
    // So that no command is the first to create anything.
    home.run("--permissions");
    for args in COMMANDS {
        let english = home.run(args);
        let portuguese = home.command(args, "pt_BR.UTF-8").output().unwrap();
        assert_eq!(english.stdout, portuguese.stdout, "{args}");
        assert!(portuguese.stderr.is_empty(), "{args}: {portuguese:?}");
    }
}

#[test]
fn an_invalid_configuration_is_an_answer_with_the_code_of_the_text() {
    let home = Home::new();
    home.config("tab_width = 999\n");
    let output = home.run("--check-config --json");
    assert_eq!(
        output.status.code(),
        home.run("--check-config").status.code()
    );
    assert!(!output.status.success());
    assert!(output.stderr.is_empty(), "{output:?}");
    let checked = json(&output.stdout);
    assert_same_shape("", &example("--check-config --json"), &checked);
    assert_eq!(checked["valid"], false);
    let error = &checked["errors"][0];
    assert_eq!(error["kind"], "int-out-of-range");
    assert_eq!(error["line"], 1);
    assert_eq!(error["column"], 13);

    // A warning leaves it valid.
    home.config(
        "[[window_rule]]\nkind = \"page\"\nopen = \"below\"\n\n\
         [[window_rule]]\nbuffer = \"*help*\"\nopen = \"here\"\n",
    );
    let checked = answer(&home.run("--check-config --json"));
    assert_eq!(checked["valid"], true);
    assert_eq!(checked["warnings"][0]["kind"], "window-rule-never-matches");
}

#[test]
fn a_failure_is_json_on_stderr_and_nothing_on_stdout() {
    let home = Home::new();
    for (args, kind) in [
        ("hooks --json", "missing-subcommand"),
        ("history --json", "missing-subcommand"),
        ("hooks stats --json", "unknown-subcommand"),
        ("history stats --json", "unknown-subcommand"),
        ("hooks status --json --jsn", "unknown-option"),
        ("hooks status --jsn --json", "unknown-option"),
        ("hooks install --json --yes", "unknown-option"),
        ("history prune --json", "unknown-option"),
        ("history prune-keys --json --all", "unknown-option"),
    ] {
        assert_eq!(failure(&home.run(args)), kind, "{args}");
    }
    let policy = home.history_dir().join("permissions.toml");
    fs::write(policy, "shell = maybe\n").unwrap();
    assert_eq!(failure(&home.run("--permissions --json")), "invalid-policy");
}

#[test]
fn with_no_home_every_command_still_writes_only_json() {
    let home = Home::new();
    for (args, kind) in [
        ("hooks status --json", Some("io")),
        ("--check-config --json", None),
        ("--permissions --json", Some("project-not-identified")),
        ("history prune-keys --json", Some("io")),
    ] {
        let mut command = home.command(args, "en_US.UTF-8");
        for variable in ["HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME"] {
            command.env_remove(variable);
        }
        let output = command.output().unwrap();
        match kind {
            Some(kind) => assert_eq!(failure(&output), kind, "{args}"),
            None => assert_eq!(answer(&output)["valid"], true, "{args}"),
        }
    }
}

#[test]
fn listing_the_invalid_keys_removes_none_and_refuses_yes() {
    let home = Home::new();
    let history_dir = home.history_dir();
    for path in ["b.rs", "a.rs"] {
        ae_history::ensure_tracked(&history_dir, path, None).unwrap();
    }
    let refused = home.run("history prune-keys --json --yes");
    assert_eq!(failure(&refused), "unknown-option");
    for _ in 0..2 {
        let listed = answer(&home.run("history prune-keys --json"));
        let keys = listed["invalid_keys"].as_array().unwrap();
        let paths: Vec<_> = keys.iter().map(|key| &key["path"]).collect();
        assert_eq!(paths, ["a.rs", "b.rs"]);
        assert_eq!(keys[0]["reason"], "relative");
    }
}

/// What the rename moved is for a person: it waits for a command whose
/// output one reads.
#[test]
fn what_the_rename_moved_waits_for_the_text() {
    let home = Home::new();
    fs::create_dir_all(home.dir.path().join("state/nas/history")).unwrap();
    answer(&home.run("hooks status --json"));
    let text = home.run("hooks status");
    let said = String::from_utf8_lossy(&text.stderr);
    assert!(said.contains("nas is now ae"), "{said}");
}

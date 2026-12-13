//! CLI subcommands (`nas hooks`, `nas history`) resolve the interface
//! language the same way the TUI does (docs/decisions/0016-i18n.md
//! §3: `config.toml`'s `language` → `$LC_ALL`/`$LC_MESSAGES`/`$LANG`
//! → English) — `main::cli_catalog`. Runs the real binary, like
//! `check_config.rs`, since that's the only way to control the
//! process environment a subcommand reads from.

use std::process::Command;

#[test]
fn nas_history_prune_keys_under_pt_br_prints_portuguese() {
    let dir = tempfile::tempdir().expect("temp directory");
    let output = Command::new(env!("CARGO_BIN_EXE_nas"))
        .args(["history", "prune-keys"])
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("HOME", dir.path())
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .env("LANG", "pt_BR.UTF-8")
        .current_dir(dir.path())
        .output()
        .expect("run nas history prune-keys");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("nenhuma chave inválida"),
        "stdout should be in Portuguese: {stdout}"
    );
}

#[test]
fn nas_history_prune_keys_under_english_prints_english() {
    let dir = tempfile::tempdir().expect("temp directory");
    let output = Command::new(env!("CARGO_BIN_EXE_nas"))
        .args(["history", "prune-keys"])
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("HOME", dir.path())
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .env("LANG", "en_US.UTF-8")
        .current_dir(dir.path())
        .output()
        .expect("run nas history prune-keys");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("no invalid keys"),
        "stdout should be in English: {stdout}"
    );
}

#[test]
fn nas_hooks_status_under_pt_br_prints_portuguese_scope_labels() {
    let dir = tempfile::tempdir().expect("temp directory");
    let output = Command::new(env!("CARGO_BIN_EXE_nas"))
        .args(["hooks", "status"])
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("HOME", dir.path())
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .env("LANG", "pt_BR.UTF-8")
        .current_dir(dir.path())
        .output()
        .expect("run nas hooks status");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("pessoal") && stdout.contains("não existe"),
        "stdout should be in Portuguese: {stdout}"
    );
}

/// `config.toml`'s `language` wins over `$LANG` (docs/decisions/
/// 0016-i18n.md §3) — same precedence `cli_catalog` gives every CLI
/// subcommand, not just the TUI's own startup.
#[test]
fn nas_hooks_status_language_option_wins_over_lang_env_var() {
    let dir = tempfile::tempdir().expect("temp directory");
    let nas_dir = dir.path().join("nas");
    std::fs::create_dir_all(&nas_dir).expect("create config dir");
    std::fs::write(nas_dir.join("config.toml"), "language = \"pt-BR\"\n")
        .expect("write config.toml");

    let output = Command::new(env!("CARGO_BIN_EXE_nas"))
        .args(["hooks", "status"])
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("HOME", dir.path())
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .env("LANG", "en_US.UTF-8")
        .current_dir(dir.path())
        .output()
        .expect("run nas hooks status");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("pessoal"),
        "config.toml's language=\"pt-BR\" should win over $LANG: {stdout}"
    );
}

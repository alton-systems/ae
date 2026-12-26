//! CLI subcommands (`ae hooks`, `ae history`) resolve the interface
//! language the same way the TUI does (docs/decisions/0016-i18n.md
//! §3: `config.toml`'s `language` → `$LC_ALL`/`$LC_MESSAGES`/`$LANG`
//! → English) — `main::cli_catalog`. Runs the real binary, like
//! `check_config.rs`, since that's the only way to control the
//! process environment a subcommand reads from.

use std::process::Command;

#[test]
fn ae_history_prune_keys_under_pt_br_prints_portuguese() {
    let dir = tempfile::tempdir().expect("temp directory");
    let output = Command::new(env!("CARGO_BIN_EXE_ae"))
        .args(["history", "prune-keys"])
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("HOME", dir.path())
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .env("LANG", "pt_BR.UTF-8")
        .current_dir(dir.path())
        .output()
        .expect("run ae history prune-keys");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("nenhuma chave inválida"),
        "stdout should be in Portuguese: {stdout}"
    );
}

#[test]
fn ae_history_prune_keys_under_english_prints_english() {
    let dir = tempfile::tempdir().expect("temp directory");
    let output = Command::new(env!("CARGO_BIN_EXE_ae"))
        .args(["history", "prune-keys"])
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("HOME", dir.path())
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .env("LANG", "en_US.UTF-8")
        .current_dir(dir.path())
        .output()
        .expect("run ae history prune-keys");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("no invalid keys"),
        "stdout should be in English: {stdout}"
    );
}

#[test]
fn ae_history_prune_prunes_by_hand_and_says_what_went() {
    let dir = tempfile::tempdir().expect("temp directory");
    let project = ae_history::ProjectId::discover(dir.path()).unwrap();
    let history_dir = project.ensure_history_dir(dir.path()).unwrap();
    for ts in 0..25 {
        let you = ae_history::Author::User;
        ae_history::create_checkpoint(&history_dir, "cp", you, ts, true, &[]).unwrap();
    }
    let prune = |language: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_ae"))
            .args(["history", "prune"])
            .env("XDG_CONFIG_HOME", dir.path())
            .env("XDG_STATE_HOME", dir.path())
            .env("HOME", dir.path())
            .env_remove("LC_ALL")
            .env_remove("LC_MESSAGES")
            .env("LANG", language)
            .current_dir(dir.path())
            .output()
            .expect("run ae history prune");
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    let said = prune("en_US.UTF-8");
    assert!(said.ends_with(" freed, 5 old checkpoints gone\n"), "{said}");
    assert_eq!(
        ae_history::list_checkpoints(&history_dir).unwrap().len(),
        20
    );
    // Again right away: by hand there is no waiting for tomorrow.
    assert_eq!(prune("pt_BR.UTF-8"), "nada a podar.\n");
}

#[test]
fn ae_hooks_status_under_pt_br_prints_portuguese_scope_labels() {
    let dir = tempfile::tempdir().expect("temp directory");
    let output = Command::new(env!("CARGO_BIN_EXE_ae"))
        .args(["hooks", "status"])
        .env_remove("CLAUDE_CONFIG_DIR")
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("HOME", dir.path())
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .env("LANG", "pt_BR.UTF-8")
        .current_dir(dir.path())
        .output()
        .expect("run ae hooks status");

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
fn ae_hooks_status_language_option_wins_over_lang_env_var() {
    let dir = tempfile::tempdir().expect("temp directory");
    let ae_dir = dir.path().join("ae");
    std::fs::create_dir_all(&ae_dir).expect("create config dir");
    std::fs::write(ae_dir.join("config.toml"), "language = \"pt-BR\"\n")
        .expect("write config.toml");

    let output = Command::new(env!("CARGO_BIN_EXE_ae"))
        .args(["hooks", "status"])
        .env_remove("CLAUDE_CONFIG_DIR")
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("HOME", dir.path())
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .env("LANG", "en_US.UTF-8")
        .current_dir(dir.path())
        .output()
        .expect("run ae hooks status");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("pessoal"),
        "config.toml's language=\"pt-BR\" should win over $LANG: {stdout}"
    );
}

//! `ae --check-config` roda o binário de verdade — é o único jeito
//! de testar o código de saída do processo (ADR
//! 0007-configuracao-em-camadas.md, Parte 2: "sai com código
//! diferente de zero se houver erro"), que `main()` só produz
//! retornando de verdade do processo, não de uma função Rust comum.

use std::process::Command;

#[test]
fn sem_arquivos_sai_com_sucesso() {
    let dir = tempfile::tempdir().expect("diretório temporário");
    let output = Command::new(env!("CARGO_BIN_EXE_ae"))
        .arg("--check-config")
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("HOME", dir.path())
        .current_dir(dir.path())
        .output()
        .expect("executar ae --check-config");
    assert!(output.status.success());
}

#[test]
fn com_opcao_invalida_sai_com_erro_e_imprime_a_mensagem() {
    let dir = tempfile::tempdir().expect("diretório temporário");
    let ae_dir = dir.path().join("ae");
    std::fs::create_dir_all(&ae_dir).expect("criar pasta de configuração");
    std::fs::write(ae_dir.join("config.toml"), "tab_width = 999\n")
        .expect("escrever config.toml inválido");

    let output = Command::new(env!("CARGO_BIN_EXE_ae"))
        .arg("--check-config")
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("HOME", dir.path())
        .current_dir(dir.path())
        .output()
        .expect("executar ae --check-config");

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("tab_width"), "stderr foi: {stderr}");
}

#[test]
fn catalogo_de_interface_malformado_e_aviso_nao_erro() {
    let dir = tempfile::tempdir().expect("diretório temporário");
    let i18n_dir = dir.path().join("ae").join("i18n");
    std::fs::create_dir_all(&i18n_dir).expect("criar pasta i18n");
    std::fs::write(i18n_dir.join("en.ftl"), "not valid fluent {{{\n")
        .expect("escrever en.ftl malformado");

    let output = Command::new(env!("CARGO_BIN_EXE_ae"))
        .arg("--check-config")
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("HOME", dir.path())
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .env("LANG", "en_US.UTF-8")
        .current_dir(dir.path())
        .output()
        .expect("executar ae --check-config");

    // A configuração em si é válida; um catálogo de usuário quebrado
    // nunca é motivo pra sair com erro (docs/decisions/0016-i18n.md,
    // mesmo princípio de ADR 0007 §3).
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("en.ftl"),
        "stdout deveria avisar sobre o en.ftl malformado: {stdout}"
    );
}

/// `ae --check-config` on `config`, in English.
fn check(config: &str) -> std::process::Output {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let ae_dir = dir.path().join("ae");
    std::fs::create_dir_all(&ae_dir).expect("the configuration directory");
    std::fs::write(ae_dir.join("config.toml"), config).expect("config.toml");
    Command::new(env!("CARGO_BIN_EXE_ae"))
        .arg("--check-config")
        .env("XDG_CONFIG_HOME", dir.path())
        .env("XDG_STATE_HOME", dir.path())
        .env("HOME", dir.path())
        .env_remove("LC_ALL")
        .env_remove("LC_MESSAGES")
        .env("LANG", "en_US.UTF-8")
        .current_dir(dir.path())
        .output()
        .expect("run ae --check-config")
}

#[test]
fn window_rules_are_checked_with_file_line_and_column() {
    let bad = check(
        "tab_width = 2\n\n[[window_rule]]\nbuffer = \"*review*\"\nopen = \"rigt\"\n\n\
         [[window_rule]]\nkind = \"package\"\nopen = \"float\"\nwidth = 10\n",
    );
    assert!(!bad.status.success());
    let stderr = String::from_utf8_lossy(&bad.stderr);
    for said in [
        "config.toml:5:8: window_rule.open: unknown value rigt",
        "did you mean right?",
        "config.toml:10:9: window_rule.width: expected a number between 20 and 100, got 10",
    ] {
        assert!(stderr.contains(said), "{said}: {stderr}");
    }

    // A rule that never matches is a warning: the configuration is good.
    let shadowed = check(
        "[[window_rule]]\nkind = \"page\"\nopen = \"below\"\n\n\
         [[window_rule]]\nbuffer = \"*help*\"\nopen = \"here\"\n",
    );
    assert!(shadowed.status.success());
    let stdout = String::from_utf8_lossy(&shadowed.stdout);
    assert!(
        stdout.contains("config.toml:5:1: window_rule: this rule never matches"),
        "{stdout}"
    );
}

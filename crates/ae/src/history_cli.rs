//! `ae history prune`: prunes the history now. A session start runs it
//! too, once a day, with nobody reading what it says
//! (docs/decisions/0005-historico-com-autoria.md, amendment of
//! 2026-12-23, pruning is on).
//!
//! `ae history prune-keys`: lista (e remove, com confirmação) as
//! entradas de `originals/`/`last_saves/` cuja chave não é mais
//! válida pra este projeto (`ae_history::validate_project_key`) —
//! bug "chaves legadas". Nunca toca `journal.jsonl` nem `objects/` —
//! a história em si fica; só os dois registros que o checkpoint de
//! sessão e a revisão usam pra saber "que arquivo rastrear".
//!
//! With `--json` it only lists them (docs/json.md), and never asks or
//! removes.
//!
//! Nunca migra uma chave relativa pra canônica automaticamente, mesmo
//! que o arquivo exista de forma inequívoca sob a raiz — só lista o
//! motivo (`relativa`/`fora da raiz`) e remove, se confirmado; quem
//! decide se aquele arquivo deveria voltar a ser rastreado é quem
//! roda o comando, editando-o de novo.

use std::io::{self, IsTerminal, Write as _};
use std::path::Path;

use ae_history::InvalidKeyReason;
use ae_translations::tr;
use serde_json::{Value, json};

use crate::json_output;

pub fn run(catalog: &ae_translations::Catalog, args: Vec<String>) -> io::Result<()> {
    let in_json = json_output::asked(&args);
    let mut iter = args.into_iter();
    let subcommand = iter.next().filter(|arg| arg != "--json");
    let Some(subcommand) = subcommand else {
        if in_json {
            let usage = [
                tr!(catalog, "history-prune-usage"),
                tr!(catalog, "history-prune-keys-usage"),
            ];
            return Err(json_output::failure("missing-subcommand", usage.join("\n")));
        }
        print_usage(catalog);
        return Err(io::Error::other("subcomando ausente"));
    };

    match subcommand.as_str() {
        "prune" => prune(catalog, iter, in_json),
        "prune-keys" => prune_keys(catalog, iter, in_json),
        other => {
            let message = tr!(catalog, "history-unknown-subcommand", "name" => other.to_string());
            if in_json {
                return Err(json_output::failure("unknown-subcommand", message));
            }
            eprintln!("{message}");
            print_usage(catalog);
            Err(io::Error::other("subcomando desconhecido"))
        }
    }
}

fn print_usage(catalog: &ae_translations::Catalog) {
    eprintln!("{}", tr!(catalog, "history-prune-usage"));
    eprintln!("{}", tr!(catalog, "history-prune-keys-usage"));
}

fn prune(
    catalog: &ae_translations::Catalog,
    mut args: impl Iterator<Item = String>,
    in_json: bool,
) -> io::Result<()> {
    if let Some(option) = args.next() {
        let message = tr!(catalog, "history-prune-unknown-option", "name" => option);
        if in_json {
            return Err(json_output::failure("unknown-option", message));
        }
        eprintln!("{message}");
        print_usage(catalog);
        return Err(io::Error::other("unknown option"));
    }
    let project = ae_history::ProjectId::discover(&std::env::current_dir()?)?;
    let history_dir = project.ensure_history_dir(&ae_history::state_home()?)?;
    let said = match ae_history::prune(&history_dir)? {
        Some(report) => {
            pruned_text(catalog, &report).unwrap_or_else(|| tr!(catalog, "history-pruned-nothing"))
        }
        None => tr!(catalog, "history-prune-running"),
    };
    println!("{said}");
    Ok(())
}

/// What a pruning freed, in one line; `None` when there is nothing to
/// say.
pub(crate) fn pruned_text(
    catalog: &ae_translations::Catalog,
    report: &ae_history::PruneReport,
) -> Option<String> {
    let mut parts = Vec::new();
    if report.freed_bytes > 0 {
        let size = size_text(report.freed_bytes);
        parts.push(tr!(catalog, "history-pruned", "size" => size));
    }
    let checkpoints = report.removed_checkpoints.len();
    if checkpoints > 0 {
        parts.push(tr!(catalog, "history-pruned-checkpoints", "count" => checkpoints));
    }
    if report.still_over_limit {
        let limit = size_text(ae_history::MAX_TOTAL_SIZE_BYTES);
        parts.push(tr!(catalog, "history-still-over-limit", "limit" => limit));
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// Whole MiB, or KiB below one.
fn size_text(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * KIB;
    if bytes >= MIB {
        format!("{} MiB", (bytes + MIB / 2) / MIB)
    } else {
        format!("{} KiB", bytes.div_ceil(KIB))
    }
}

#[derive(Clone, Copy)]
enum Source {
    Originals,
    LastSaves,
}

impl Source {
    fn label(self) -> &'static str {
        match self {
            Source::Originals => "originals",
            Source::LastSaves => "last_saves",
        }
    }
}

struct InvalidEntry {
    source: Source,
    path: String,
    reason: InvalidKeyReason,
}

/// Delegates to `InvalidKeyReason`'s own `catalog_key`/`catalog_args`
/// (docs/decisions/0016-i18n.md §2), instead of matching the reason
/// here — same two catalog keys as before this delegation existed.
fn reason_label(catalog: &ae_translations::Catalog, reason: InvalidKeyReason) -> String {
    catalog.get_args(
        reason.catalog_key(),
        Some(&ae_translations::args_from(reason.catalog_args())),
    )
}

fn prune_keys(
    catalog: &ae_translations::Catalog,
    args: impl Iterator<Item = String>,
    in_json: bool,
) -> io::Result<()> {
    let mut yes = false;
    for arg in args {
        match arg.as_str() {
            "--json" => {}
            "--yes" if in_json => {
                let message = tr!(catalog, "history-prune-keys-json-only-lists");
                return Err(json_output::failure("unknown-option", message));
            }
            "--yes" => yes = true,
            other => {
                let message =
                    tr!(catalog, "history-prune-keys-unknown-option", "name" => other.to_string());
                if in_json {
                    return Err(json_output::failure("unknown-option", message));
                }
                eprintln!("{message}");
                print_usage(catalog);
                return Err(io::Error::other("opção desconhecida"));
            }
        }
    }

    let cwd = std::env::current_dir()?;
    let project = ae_history::ProjectId::discover(&cwd)?;
    let state_home = ae_history::state_home()?;
    let history_dir = project.ensure_history_dir(&state_home)?;

    if in_json {
        let invalid = find_invalid_entries(&history_dir, project.root())?;
        let listed = invalid_keys_json(project.root(), &invalid);
        print!("{}", json_output::document(listed));
        return Ok(());
    }
    prune_keys_at(catalog, &history_dir, project.root(), yes)
}

fn invalid_keys_json(root: &Path, invalid: &[InvalidEntry]) -> Value {
    let keys = invalid.iter().map(|entry| {
        json!({
            "source": entry.source.label(),
            "path": entry.path,
            "reason": match entry.reason {
                InvalidKeyReason::Relative => "relative",
                InvalidKeyReason::OutsideRoot => "outside-root",
            },
        })
    });
    json!({
        "root": root.display().to_string(),
        "invalid_keys": keys.collect::<Vec<_>>(),
    })
}

/// A lógica de verdade, sem nada de `std::env`/`ProjectId` — pra
/// poder ser testada sobre um projeto de brinquedo (tempdir), sem
/// depender do diretório de verdade de quem roda os testes.
fn prune_keys_at(
    catalog: &ae_translations::Catalog,
    history_dir: &Path,
    root: &Path,
    yes: bool,
) -> io::Result<()> {
    let invalid = find_invalid_entries(history_dir, root)?;
    if invalid.is_empty() {
        println!(
            "{}",
            tr!(catalog, "history-prune-keys-none-invalid", "root" => root.display().to_string())
        );
        return Ok(());
    }

    println!(
        "{}",
        tr!(catalog, "history-prune-keys-invalid-header", "root" => root.display().to_string())
    );
    for entry in &invalid {
        println!(
            "{}",
            tr!(
                catalog,
                "history-prune-keys-row",
                "source" => entry.source.label(),
                "path" => entry.path.clone(),
                "reason" => reason_label(catalog, entry.reason)
            )
        );
    }
    println!(
        "\n{}",
        tr!(catalog, "history-prune-keys-would-remove", "count" => invalid.len())
    );

    if !yes && !confirmed_interactively(catalog)? {
        return Err(io::Error::other("remoção cancelada"));
    }

    for entry in &invalid {
        match entry.source {
            Source::Originals => ae_history::remove_tracked(history_dir, &entry.path)?,
            Source::LastSaves => ae_history::remove_last_save(history_dir, &entry.path)?,
        }
    }
    println!(
        "{}",
        tr!(catalog, "history-prune-keys-removed", "count" => invalid.len())
    );
    Ok(())
}

/// As entradas de `originals/`/`last_saves/` cuja chave
/// `ae_history::validate_project_key` recusa — uma entrada de
/// `last_saves/` sem `path` (gravada antes deste campo existir) nunca
/// entra: não há como saber a chave dela pra validar.
fn find_invalid_entries(history_dir: &Path, root: &Path) -> io::Result<Vec<InvalidEntry>> {
    let mut out = Vec::new();
    for entry in ae_history::list_tracked(history_dir)? {
        if let Err(reason) = ae_history::validate_project_key(root, &entry.path) {
            out.push(InvalidEntry {
                source: Source::Originals,
                path: entry.path,
                reason,
            });
        }
    }
    for entry in ae_history::list_last_saves(history_dir)? {
        let Some(path) = entry.path else { continue };
        if let Err(reason) = ae_history::validate_project_key(root, &path) {
            out.push(InvalidEntry {
                source: Source::LastSaves,
                path,
                reason,
            });
        }
    }
    // The folders are read in any order.
    out.sort_by(|a, b| (a.source.label(), &a.path).cmp(&(b.source.label(), &b.path)));
    Ok(out)
}

fn confirmed_interactively(catalog: &ae_translations::Catalog) -> io::Result<bool> {
    if !io::stdin().is_terminal() {
        eprintln!("{}", tr!(catalog, "history-prune-keys-no-tty"));
        return Ok(false);
    }
    print!("{} ", tr!(catalog, "history-prune-keys-confirm-prompt"));
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let answer = answer.trim().to_lowercase();
    if answer != "s" && answer != "sim" && answer != "y" && answer != "yes" {
        println!("{}", tr!(catalog, "history-prune-keys-cancelled"));
        return Ok(false);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_catalog() -> ae_translations::Catalog {
        ae_translations::Catalog::load("en", None).0
    }

    #[test]
    fn what_a_pruning_freed_is_one_line() {
        let report = |freed_bytes, checkpoints: usize, still_over_limit| ae_history::PruneReport {
            removed_checkpoints: vec!["cp".to_string(); checkpoints],
            freed_bytes,
            still_over_limit,
            ..Default::default()
        };
        let text = |report| pruned_text(&test_catalog(), &report);
        assert_eq!(text(report(0, 0, false)), None);
        assert_eq!(
            text(report(1, 0, false)).unwrap(),
            "history pruned: 1 KiB freed"
        );
        assert_eq!(
            text(report(116_972_025, 5, false)).unwrap(),
            "history pruned: 112 MiB freed, 5 old checkpoints gone"
        );
        assert_eq!(
            text(report(2048, 1, true)).unwrap(),
            "history pruned: 2 KiB freed, 1 old checkpoint gone, still over 500 MiB: \
             only named checkpoints and those of open sessions are left"
        );
    }

    #[test]
    fn the_invalid_keys_are_as_documented() {
        let entry = |source, path: &str, reason| InvalidEntry {
            source,
            path: path.to_string(),
            reason,
        };
        let invalid = [
            entry(
                Source::LastSaves,
                "/home/you/other/notes.md",
                InvalidKeyReason::OutsideRoot,
            ),
            entry(Source::Originals, "src/main.rs", InvalidKeyReason::Relative),
        ];
        let listed = invalid_keys_json(Path::new("/home/you/project"), &invalid);
        let written = json_output::document(listed);
        json_output::tests::assert_documented("ae history prune-keys --json", &written);
    }

    #[test]
    fn find_invalid_entries_lista_relativa_e_fora_da_raiz_com_o_motivo_certo() {
        let history = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let valid = root.join("a.txt").display().to_string();

        ae_history::ensure_tracked(history.path(), &valid, Some(b"ok")).unwrap();
        ae_history::ensure_tracked(history.path(), "legado.rs", None).unwrap();
        ae_history::ensure_tracked(history.path(), "/fora/da/raiz/sample.txt", Some(b"x")).unwrap();
        ae_history::record_last_save(history.path(), &valid, b"ok", ae_history::Author::User)
            .unwrap();
        ae_history::record_last_save(history.path(), "legado.rs", b"x", ae_history::Author::User)
            .unwrap();

        let invalid = find_invalid_entries(history.path(), root).unwrap();

        assert_eq!(invalid.len(), 3, "duas em originals, uma em last_saves");
        let relativa = invalid
            .iter()
            .find(|e| e.path == "legado.rs" && matches!(e.source, Source::Originals))
            .expect("legado.rs em originals");
        assert_eq!(relativa.reason, InvalidKeyReason::Relative);
        let fora_da_raiz = invalid
            .iter()
            .find(|e| e.path == "/fora/da/raiz/sample.txt")
            .expect("fora da raiz em originals");
        assert_eq!(fora_da_raiz.reason, InvalidKeyReason::OutsideRoot);
        let last_save_relativa = invalid
            .iter()
            .find(|e| e.path == "legado.rs" && matches!(e.source, Source::LastSaves))
            .expect("legado.rs em last_saves");
        assert_eq!(last_save_relativa.reason, InvalidKeyReason::Relative);
        assert!(
            invalid.iter().all(|e| e.path != valid),
            "a chave válida não deveria aparecer: {:?}",
            invalid.iter().map(|e| &e.path).collect::<Vec<_>>()
        );
    }

    #[test]
    fn find_invalid_entries_ignora_last_save_sem_path_gravado() {
        let history = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        // Formato anterior ao campo `path` em `LastSave` — não há como
        // saber a chave, então nunca aparece (nem como inválida).
        std::fs::create_dir_all(history.path().join("last_saves")).unwrap();
        std::fs::write(
            history.path().join("last_saves").join("alguma-coisa.toml"),
            "hash = \"abc\"\n\n[author]\nkind = \"user\"\n",
        )
        .unwrap();

        let invalid = find_invalid_entries(history.path(), project.path()).unwrap();
        assert!(invalid.is_empty());
    }

    #[test]
    fn prune_keys_at_com_yes_remove_so_as_chaves_invalidas() {
        let history = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let valid = root.join("a.txt").display().to_string();

        ae_history::ensure_tracked(history.path(), &valid, Some(b"ok")).unwrap();
        ae_history::ensure_tracked(history.path(), "legado.rs", None).unwrap();

        prune_keys_at(&test_catalog(), history.path(), root, true).unwrap();

        assert!(
            ae_history::get_tracked(history.path(), &valid)
                .unwrap()
                .is_some()
        );
        assert!(
            ae_history::get_tracked(history.path(), "legado.rs")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn prune_keys_at_sem_chave_invalida_nao_e_erro_e_nao_remove_nada() {
        let history = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let valid = root.join("a.txt").display().to_string();
        ae_history::ensure_tracked(history.path(), &valid, Some(b"ok")).unwrap();

        prune_keys_at(&test_catalog(), history.path(), root, true).expect("should not fail");

        assert!(
            ae_history::get_tracked(history.path(), &valid)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn prune_keys_at_sem_yes_e_sem_tty_nao_remove_e_sai_com_erro() {
        let history = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        ae_history::ensure_tracked(history.path(), "legado.rs", None).unwrap();

        let err = prune_keys_at(&test_catalog(), history.path(), project.path(), false);

        assert!(err.is_err(), "sem TTY e sem --yes deveria recusar remover");
        assert!(
            ae_history::get_tracked(history.path(), "legado.rs")
                .unwrap()
                .is_some(),
            "nada deveria ter sido removido"
        );
    }
}

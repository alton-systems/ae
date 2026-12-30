//! Binário do ae: interface ratatui/crossterm e loop de eventos.

mod agent_terminal;
mod app;
mod ashilla_host;
mod command_effects;
mod command_line;
mod config_render;
mod config_view;
mod desktop;
mod echo;
mod file_selector;
mod history_cli;
mod hook;
mod hooks_install;
mod json_output;
#[cfg(all(test, unix))]
mod key_encoding_tests;
mod last_commit;
mod list;
mod logging;
mod margin;
mod modeline;
mod notice_view;
mod notices;
mod pace;
mod packages;
mod palette;
mod rename;
mod replace;
mod review_view;
mod sponsor;
mod start_screen;
#[cfg(all(test, unix))]
mod test_files;
mod told;
mod ui;
mod window;
mod wrap;

use std::io::{self, Write as _};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ae_history::clock;
use ae_keys::{KeySystem, KeySystemFiles, Layout, ModalState};
use ae_text::{Document, OpenError};
use ae_translations::tr;
use base64::Engine as _;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::{self, SetCursorStyle};
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange,
    Event, KeyEventKind, KeyboardEnhancementFlags,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
    supports_keyboard_enhancement,
};

use app::{App, CONFIG, SharedJournal};
use notices::Notice;

type Backend = CrosstermBackend<io::Stdout>;

/// How often the periodic checks run (a file changed on disk,
/// docs/decisions/0005 §1; the review's agent went on): "a cada poucos
/// segundos". They have a clock of their own, `pace::Checks`, and are
/// what wakes the event loop when nothing else does.
const EXTERNAL_CHANGE_CHECK_INTERVAL: Duration = Duration::from_secs(3);

/// Timeout do `poll` enquanto o seletor de arquivos está varrendo o
/// projeto (`App::file_selector_is_scanning`) — bem mais curto que
/// `EXTERNAL_CHANGE_CHECK_INTERVAL`, pra que os resultados da
/// varredura (`App::poll_file_selector`) entrem na tela aos poucos,
/// mesmo sem o usuário apertar nenhuma tecla, em vez de só aparecerem
/// de uma vez quando a próxima tecla for apertada.
const FILE_SELECTOR_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// How soon to look again while `git` still has to say what the last
/// commit has, so the margin doesn't wait for a key.
const GIT_POLL_INTERVAL: Duration = Duration::from_millis(50);

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    // `ae hook <evento>`: verificado antes de qualquer outra coisa —
    // docs/decisions/0009-integracao-por-observacao.md §5. Nunca abre
    // terminal, nunca escreve no stdout, e sempre sai com código 0
    // (ver `hook::run`) — por isso não usa o `?` normal daqui pra
    // baixo, que propagaria um erro de verdade.
    if std::env::args().nth(1).as_deref() == Some("hook") {
        return run_hook();
    }

    // `ae hooks install|uninstall|status`: grava/remove a configuração
    // de `ae hook` acima nos hooks do Claude Code, em vez de exigir
    // edição manual do JSON (docs/observacao.md). Também sai antes de
    // qualquer terminal — é um comando de linha de comando normal
    // (stdout/stderr, código de saída), não um hook.
    if std::env::args().nth(1).as_deref() == Some("hooks") {
        return run_hooks_command();
    }

    // `ae history prune`: prunes the history now.
    // `ae history prune-keys`: lista (e remove, com confirmação) uma
    // chave de histórico que não vale mais pra este projeto — bug
    // "chaves legadas". Mesmo padrão de `ae hooks`: comando de linha
    // de comando normal, sai antes de qualquer terminal.
    if std::env::args().nth(1).as_deref() == Some("history") {
        return run_history_command();
    }

    // Verificado antes de qualquer outra coisa — `--check-config`
    // nunca abre terminal nenhum (docs/decisions/0007 §3, Parte 2).
    if std::env::args().any(|arg| arg == "--check-config") {
        return match args_ask_for_json() {
            true => json_output::finish(check_config_json()),
            false => check_config(),
        };
    }

    // `--mcp` também sai antes de qualquer coisa que toque o
    // terminal: sem isso, o panic hook normal (que restaura o
    // terminal escrevendo códigos ANSI na stdout) e o próprio
    // `setup_terminal` quebrariam a regra de nunca escrever nada na
    // stdout além do protocolo MCP (ADR 0006-ia-trabalha-pelo-nas.md
    // §3, etapa 3c).
    if std::env::args().any(|arg| arg == "--mcp") {
        return run_mcp().await;
    }

    // `--permissions` também sai antes de qualquer terminal — mostra
    // (ou cria) o arquivo de política de permissões deste projeto
    // (ADR 0006-ia-trabalha-pelo-nas.md §5, etapa 3d).
    if std::env::args().any(|arg| arg == "--permissions") {
        return match args_ask_for_json() {
            true => json_output::finish(show_permissions(true)),
            false => show_permissions(false),
        };
    }

    // Criado antes de qualquer outra coisa (até do log) pra que o
    // panic hook, instalado logo abaixo, já tenha o mesmo `Arc` que
    // `app` vai usar — um pânico em qualquer ponto depois daqui força
    // o flush do journal, mesmo que o fio normal (Ctrl+q, `close-buffer`,
    // Ctrl+S) nunca seja alcançado.
    let history: SharedJournal = Arc::new(Mutex::new(None));
    install_panic_hook(history.clone());

    // `--no-config` ignora as duas camadas de propósito — a saída
    // pra quando a própria configuração deixa o ae inutilizável
    // (docs/config.md).
    let no_config = std::env::args().any(|arg| arg == "--no-config");

    // Before the log: it would create the new state directory.
    let renamed = rename::migrate(if no_config {
        rename::Scope::State
    } else {
        rename::Scope::Everything
    });
    let log_path = logging::init()?;
    tracing::info!(path = %log_path.display(), "ae iniciado");
    log_notices(&renamed);

    let project = discover_project();
    if let Some((project, state_home)) = &project {
        *history.lock().unwrap() = open_project_journal(project, state_home);
    }

    // Configuração em camadas (docs/decisions/0007): lida e validada
    // por completo antes de qualquer coisa ser aplicada (§3) — um
    // erro aqui nunca impede o ae de abrir, só mantém o padrão
    // embutido e avisa na echo area assim que a tela existir.
    let project_root = project.as_ref().map(|(p, _)| p.root().to_path_buf());
    let user_config_dir = ae_config::user_config_dir().ok();

    // `config_result` is kept around (instead of only its
    // `config`/`theme`/`keymap` straight away) so the interface
    // catalog, loaded right below from its `language` option, is
    // ready before `startup_message` is built from it — a config
    // error must show up translated here just like `ae
    // --check-config` (docs/decisions/0016-i18n.md §2), not in
    // `ConfigError`'s own English-only `Display`.
    let key_system = load_key_system();
    let mut config_result = (!no_config).then(|| {
        ae_config::load(
            user_config_dir.as_deref(),
            project_root.as_deref(),
            key_system.keymap_source(),
        )
    });
    // A warning to tell once shows the first time only
    // (`ConfigError::told_once`); `ae --check-config` still tells it.
    if let Some(Ok(loaded)) = &mut config_result {
        loaded
            .warnings
            .retain(|warning| warning.told_once().is_none_or(told::first_time));
    }

    // Interface catalog (docs/decisions/0016-i18n.md): the
    // `language` option, unless `--no-config` already dropped it
    // along with the rest of the configuration, wins; otherwise the
    // system locale; otherwise English — never fails, never keeps
    // ae from opening, same principle as `config`/`theme` below.
    let language = config_result
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .and_then(|loaded| loaded.config.language.clone());
    let (catalog, catalog_warnings) = load_catalog(
        language.as_deref(),
        if no_config {
            None
        } else {
            user_config_dir.as_deref()
        },
    );

    let mut startup = Vec::new();
    if let Some((project, _)) = &project
        && hooks_install::lacks_newer_events(&hooks_install::installed_events(project.root()))
        && told::first_time(&format!("newer-hooks-2-{}", project.hash()))
    {
        startup.push(Notice::info("hooks", tr!(catalog, "hooks-newer-events")));
    }
    startup.extend(
        rename::take_untold(renamed)
            .iter()
            .map(|told| Notice::info("rename", told.text(&catalog))),
    );
    startup.extend(
        catalog_warnings
            .iter()
            .map(|warning| Notice::info("catalog", warning.to_string())),
    );
    if let Some(result) = &config_result {
        startup.extend(config_notices(&catalog, result));
    }
    startup.extend(
        emergency_message(&catalog, &key_system).map(|message| Notice::error("keys", message)),
    );
    let (config, theme, keymap) = match config_result {
        None | Some(Err(_)) => (
            ae_config::Config::default(),
            ae_config::Theme::default(),
            None,
        ),
        Some(Ok(loaded)) => (loaded.config, loaded.theme, loaded.keymap),
    };
    let layout = keyboard_layout(config.keyboard_layout);
    let start_screen = wants_start_screen(file_argument().is_some(), &config);
    let mut app = App::new(open_document_from_args()?, layout, key_system);
    app.attach_history(history);
    app.attach_theme(theme);
    app.attach_catalog(catalog);
    if no_config {
        app.attach_config(config, None, None);
    } else {
        app.attach_config(config, user_config_dir, project_root);
    }
    if let Some(keymap) = keymap {
        app.modal.set_keymap(keymap);
    }
    app.watch_commits(margin::no_colour());
    app.terminal_has_arrows = modeline::terminal_has_arrows();
    if let Some((project, state_home)) = project {
        app.attach_project(project, state_home);
    }
    for notice in startup {
        app.notify(notice);
    }
    // After the project is attached, so the start screen's live line
    // can read the history (docs/keys.md, "Start screen").
    if start_screen {
        app.start_on_intro();
    }
    app.start_with_scratch();
    app.tell_missing_folder();

    let mut terminal = setup_terminal()?;
    let result = run(&mut terminal, &mut app).await;
    restore_terminal();

    if let Err(err) = &result {
        tracing::error!(error = %err, "ae terminou com erro");
    }
    result
}

/// `ae hook <evento>`: lê o evento (`session-start`, `pre-tool-use`,
/// `post-tool-use`) do segundo argumento e o JSON do stdin — nunca
/// abre terminal, nunca instala o panic hook que restaura o terminal
/// (mesmo motivo de `run_mcp`). Logging só em arquivo, como sempre;
/// se nem isso der (pasta sem permissão, etc.), segue sem logar —
/// "falhar aberto" vale até para o próprio log.
fn run_hook() -> io::Result<()> {
    let renamed = rename::migrate(rename::Scope::State);
    let _ = logging::init();
    log_notices(&renamed);
    rename::keep_for_later(renamed);
    let event = std::env::args().nth(2).unwrap_or_default();
    hook::run(&event)
}

/// `ae hooks <subcomando>`: ao contrário de `ae hook` (acima), fala
/// com quem está rodando o comando (stdout/stderr, pede confirmação,
/// código de saída) — não é um hook do Claude Code.
fn run_hooks_command() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(2).collect();
    if json_output::asked(&args) {
        return json_output::finish(hooks_install::run(&start_json_command(), args));
    }
    hooks_install::run(&start_command(), args)
}

fn args_ask_for_json() -> bool {
    json_output::asked(&std::env::args().collect::<Vec<_>>())
}

/// [`start_command`] for one that prints JSON. What the rename moved is
/// kept for a command that a person reads.
fn start_json_command() -> ae_translations::Catalog {
    let renamed = rename::migrate(rename::Scope::Everything);
    let _ = logging::init();
    log_notices(&renamed);
    rename::keep_for_later(renamed);
    json_output::catalog()
}

fn run_history_command() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(2).collect();
    if json_output::asked(&args) {
        return json_output::finish(history_cli::run(&start_json_command(), args));
    }
    let catalog = if args.first().is_some_and(|arg| arg == "prune") {
        // A hook may have started it, with nobody to read the notices:
        // they are kept, as in `run_hook`.
        let renamed = rename::migrate(rename::Scope::State);
        let _ = logging::init();
        log_notices(&renamed);
        rename::keep_for_later(renamed);
        cli_catalog()
    } else {
        start_command()
    };
    history_cli::run(&catalog, args)
}

/// What a command-line command does first: moves what the rename
/// left behind, opens the log, resolves the catalog, and says on
/// stderr what was moved.
fn start_command() -> ae_translations::Catalog {
    let renamed = rename::migrate(rename::Scope::Everything);
    let _ = logging::init();
    log_notices(&renamed);
    let catalog = cli_catalog();
    print_notices(&catalog, renamed);
    catalog
}

fn print_notices(catalog: &ae_translations::Catalog, renamed: Vec<rename::Notice>) {
    for notice in rename::take_untold(renamed) {
        eprintln!("{}", notice.text(catalog));
    }
}

fn log_notices(renamed: &[rename::Notice]) {
    for notice in renamed {
        tracing::info!(?notice, "renamed from nas");
    }
}

/// All that `ae --check-config` looks at.
struct Checked {
    key_system: KeySystem,
    config_result: Result<ae_config::Loaded, Vec<ae_config::ConfigError>>,
    catalog: ae_translations::Catalog,
    catalog_warnings: Vec<ae_translations::CatalogWarning>,
}

fn load_to_check() -> Checked {
    let project_root = discover_project().map(|(project, _)| project.root().to_path_buf());
    let user_config_dir = ae_config::user_config_dir().ok();
    let key_system = load_key_system();
    let config_result = ae_config::load(
        user_config_dir.as_deref(),
        project_root.as_deref(),
        key_system.keymap_source(),
    );
    let language = config_result
        .as_ref()
        .ok()
        .and_then(|loaded| loaded.config.language.as_deref());
    let (catalog, catalog_warnings) = load_catalog(language, user_config_dir.as_deref());
    Checked {
        key_system,
        config_result,
        catalog,
        catalog_warnings,
    }
}

/// `ae --check-config`: valida as duas camadas de dados
/// (docs/decisions/0007) sem abrir nenhum terminal — imprime os
/// erros (se houver) e sai com código diferente de zero. Traduzido
/// pelo próprio catálogo de interface que a abertura normal
/// carregaria (docs/decisions/0016-i18n.md §2) — nunca
/// `ConfigError`/`KeymapError`'s próprio `Display`, que só existe pra
/// log e teste.
fn check_config() -> io::Result<()> {
    let renamed = rename::migrate(rename::Scope::Everything);
    let Checked {
        key_system,
        config_result,
        catalog,
        catalog_warnings,
    } = load_to_check();
    print_notices(&catalog, renamed);
    if let Some(message) = emergency_message(&catalog, &key_system) {
        eprintln!("{message}");
    }

    match config_result {
        Ok(loaded) => {
            println!("{}", tr!(catalog, "check-config-valid"));
            // Avisos (ex.: tema usando uma cor reservada de estado —
            // docs/decisions/0010-destaque-de-sintaxe.md §4) nunca
            // tornam a configuração inválida — por isso continuam
            // separados de `Err` abaixo, e o código de saída fica 0.
            if !loaded.warnings.is_empty() {
                println!(
                    "{}",
                    config_render::render_config_errors(&catalog, &loaded.warnings)
                );
            }
            for warning in &catalog_warnings {
                println!("{warning}");
            }
            Ok(())
        }
        Err(errors) => {
            eprintln!("{}", config_render::render_config_errors(&catalog, &errors));
            for warning in &catalog_warnings {
                eprintln!("{warning}");
            }
            Err(io::Error::other("configuração inválida"))
        }
    }
}

/// `ae --check-config --json`: the same check, for a program
/// (docs/json.md). A configuration with errors is an answer, on stdout;
/// only the exit code is that of a failure, as with the text.
fn check_config_json() -> io::Result<()> {
    let catalog = start_json_command();
    // Of your own catalog, only the warnings: all here is in English.
    let checked = load_to_check();
    let answer = config_check_json(
        &catalog,
        &checked.config_result,
        &checked.catalog_warnings,
        emergency_message(&catalog, &checked.key_system),
    );
    print!("{}", json_output::document(answer));
    if checked.config_result.is_err() {
        std::process::exit(1);
    }
    Ok(())
}

fn config_check_json(
    catalog: &ae_translations::Catalog,
    result: &Result<ae_config::Loaded, Vec<ae_config::ConfigError>>,
    catalog_warnings: &[ae_translations::CatalogWarning],
    key_system_error: Option<String>,
) -> serde_json::Value {
    let (errors, warnings) = match result {
        Ok(loaded) => (&[][..], &loaded.warnings[..]),
        Err(errors) => (&errors[..], &[][..]),
    };
    let render = |error| config_render::config_error_json(catalog, error);
    let of_catalog = |warning: &ae_translations::CatalogWarning| {
        serde_json::json!({
            "file": warning.file.display().to_string(),
            "line": null,
            "column": null,
            "kind": "interface-catalog",
            "message": warning.message,
            "suggestion": null,
        })
    };
    let warnings = warnings.iter().map(render);
    serde_json::json!({
        "valid": result.is_ok(),
        "errors": errors.iter().map(render).collect::<Vec<_>>(),
        "warnings": warnings
            .chain(catalog_warnings.iter().map(of_catalog))
            .collect::<Vec<_>>(),
        "key_system_error": key_system_error,
    })
}

/// The key system ae comes with.
pub(crate) const ZIGEN: KeySystemFiles = KeySystemFiles {
    keymap: zigen::KEYMAP,
    groups: zigen::GROUPS,
    radicals: zigen::RADICALS,
    manual: zigen::SPEC,
};

/// The key system ae runs on: zigen, or the core's emergency keys if
/// zigen doesn't load.
pub(crate) fn load_key_system() -> KeySystem {
    let key_system = KeySystem::load(ZIGEN);
    if let Some(error) = key_system.error() {
        tracing::error!(%error, "the key system didn't load; using the emergency keys");
    }
    key_system
}

/// What the emergency keys are and why they are in use; `None` when
/// they aren't. The keys come first: the echo area cuts a long message.
fn emergency_message(catalog: &ae_translations::Catalog, key_system: &KeySystem) -> Option<String> {
    let error = key_system.error()?;
    let details = catalog.get_args(
        error.catalog_key(),
        Some(&ae_translations::args_from(error.catalog_args())),
    );
    Some(tr!(catalog, "key-system-emergency", "details" => details))
}

/// What to tell at startup about `config_result` (`ae_config::load`'s
/// own return type): one alarm if it was refused, since ae runs on other
/// settings than yours, or an info for each warning. Same catalog-based
/// rendering as `ae --check-config` (docs/decisions/0016-i18n.md §2),
/// not `ConfigError`'s own English-only `Display`.
fn config_notices(
    catalog: &ae_translations::Catalog,
    config_result: &Result<ae_config::Loaded, Vec<ae_config::ConfigError>>,
) -> Vec<Notice> {
    let render = |error| config_render::render_config_error(catalog, error);
    match config_result {
        Ok(loaded) => loaded
            .warnings
            .iter()
            .map(|warning| Notice::info(CONFIG, render(warning)))
            .collect(),
        Err(errors) => {
            let details: Vec<String> = errors.iter().map(render).collect();
            let message = tr!(
                catalog,
                "config-invalid-using-default",
                "details" => details.join("\n")
            );
            vec![Notice::error(CONFIG, message).about(CONFIG)]
        }
    }
}

/// Resolves and loads the interface catalog (docs/decisions/0016-
/// i18n.md): `language`, when given, wins; otherwise the POSIX
/// locale environment variables, in their standard precedence
/// (`LC_ALL`, then `LC_MESSAGES`, then `LANG`); otherwise English.
/// `override_dir` is the user's config directory
/// (`~/.config/ae/`) — `None` skips the `i18n/` override file
/// entirely, same as `--no-config` skips every other layer.
fn load_catalog(
    language: Option<&str>,
    override_dir: Option<&std::path::Path>,
) -> (
    ae_translations::Catalog,
    Vec<ae_translations::CatalogWarning>,
) {
    let lc_all = std::env::var("LC_ALL").ok();
    let lc_messages = std::env::var("LC_MESSAGES").ok();
    let lang = std::env::var("LANG").ok();
    let env_language =
        ae_translations::env_language(lc_all.as_deref(), lc_messages.as_deref(), lang.as_deref());
    let catalog_language = ae_translations::resolve_language(language, env_language);
    ae_translations::Catalog::load(catalog_language, override_dir)
}

/// `ae --mcp`: sobe o servidor MCP (`ae-mcp`) sobre stdio — nunca
/// abre terminal, nunca instala o panic hook que restaura o
/// terminal (ADR 0006-ia-trabalha-pelo-nas.md §3, etapa 3c). Logging
/// continua só em arquivo (`logging::init`, igual ao modo normal); um
/// pânico aqui só vai pro log, nunca pra stdout.
async fn run_mcp() -> io::Result<()> {
    let renamed = rename::migrate(rename::Scope::State);
    let log_path = logging::init()?;
    tracing::info!(path = %log_path.display(), "ae --mcp iniciado");
    log_notices(&renamed);
    rename::keep_for_later(renamed);

    std::panic::set_hook(Box::new(|info| {
        tracing::error!(%info, "ae --mcp entrou em pânico");
    }));

    let project = discover_project();
    let project_root = match &project {
        Some((project, _)) => project.root().to_path_buf(),
        None => std::env::current_dir()?,
    };
    let history_dir = project
        .as_ref()
        .and_then(|(project, state_home)| project.ensure_history_dir(state_home).ok());

    let options = ae_mcp::McpOptions {
        project_root,
        history_dir,
    };
    ae_mcp::run_stdio(options).await
}

/// Resolves the interface catalog for a CLI subcommand (`ae hooks`,
/// `ae history`, `ae --permissions`) — same precedence as the TUI's
/// own startup (`load_catalog`, docs/decisions/0016-i18n.md §3):
/// `config.toml`'s `language`, then the locale environment, then
/// English. Catalog/config warnings are discarded here — unlike the
/// TUI or `--check-config`, these commands have no startup message to
/// fold them into, and a broken layer still falls back silently
/// (`load_catalog`'s own tolerant rule).
fn cli_catalog() -> ae_translations::Catalog {
    let project_root = discover_project().map(|(project, _)| project.root().to_path_buf());
    let user_config_dir = ae_config::user_config_dir().ok();
    let language = ae_config::load(
        user_config_dir.as_deref(),
        project_root.as_deref(),
        load_key_system().keymap_source(),
    )
    .ok()
    .and_then(|loaded| loaded.config.language);
    load_catalog(language.as_deref(), user_config_dir.as_deref()).0
}

/// `ae --permissions`: mostra o caminho e a política atual do
/// arquivo de permissões deste projeto (ADR 0006 §5, etapa 3d) — cria
/// um modelo comentado, com tudo negado, se ainda não existir. Nunca
/// abre terminal.
fn show_permissions(in_json: bool) -> io::Result<()> {
    let catalog = match in_json {
        true => start_json_command(),
        false => start_command(),
    };
    let Some((project, state_home)) = discover_project() else {
        let message = tr!(catalog, "permissions-project-not-identified");
        if in_json {
            return Err(json_output::failure("project-not-identified", message));
        }
        eprintln!("{message}");
        return Err(io::Error::other("projeto não identificado"));
    };
    let history_dir = project.ensure_history_dir(&state_home)?;
    let already_existed = ae_history::permissions_path(&history_dir).exists();
    let path = ae_history::ensure_permissions_template(&history_dir)?;

    if in_json {
        let policy = ae_history::load_permissions(&history_dir).map_err(|err| {
            let error = err.to_string();
            let message = tr!(catalog, "permissions-file-invalid", "error" => error);
            json_output::failure("invalid-policy", message)
        })?;
        let shown = permissions_json(&path, !already_existed, &policy);
        print!("{}", json_output::document(shown));
        return Ok(());
    }

    println!(
        "{}",
        tr!(catalog, "permissions-file-path", "path" => path.display().to_string())
    );
    if !already_existed {
        println!("{}", tr!(catalog, "permissions-file-created"));
        return Ok(());
    }

    match ae_history::load_permissions(&history_dir) {
        Ok(policy) => {
            println!("write-file = {}", policy.write_file);
            println!("shell = {}", policy.shell);
            println!("network = {}", policy.network);
            Ok(())
        }
        Err(err) => {
            eprintln!(
                "{}",
                tr!(catalog, "permissions-file-invalid", "error" => err.to_string())
            );
            Err(io::Error::other("política de permissões inválida"))
        }
    }
}

fn permissions_json(
    path: &std::path::Path,
    created: bool,
    policy: &ae_history::PermissionsPolicy,
) -> serde_json::Value {
    serde_json::json!({
        "path": path.display().to_string(),
        "created": created,
        "policy": {
            "write_file": policy.write_file,
            "shell": policy.shell,
            "network": policy.network,
        },
    })
}

/// Abre o documento passado na linha de comando — o primeiro
/// argumento que não comece com `--` (pra `--check-config`/
/// `--no-config` nunca serem lidos como nome de arquivo). Um arquivo
/// que não é UTF-8 válido não é carregado: a aplicação abre com um
/// buffer vazio e uma mensagem na barra de status, para nunca
/// sobrescrever o original.
/// The file named on the command line, if any — the first argument
/// that isn't a `--flag`.
fn file_argument() -> Option<String> {
    first_file_argument(std::env::args().skip(1))
}

fn first_file_argument(mut args: impl Iterator<Item = String>) -> Option<String> {
    args.find(|arg| !arg.starts_with("--"))
}

/// Whether ae opens on the start screen (docs/keys.md, "Start
/// screen"): never when a file was given on the command line, and
/// only while the `start_screen` option is on.
fn wants_start_screen(file_given: bool, config: &ae_config::Config) -> bool {
    !file_given && config.start_screen
}

fn open_document_from_args() -> io::Result<Document> {
    let Some(path) = file_argument() else {
        return Ok(Document::empty());
    };
    match Document::open(&path) {
        Ok(document) => Ok(document),
        Err(OpenError::NotUtf8) => {
            tracing::warn!(path, "arquivo não é UTF-8 válido; recusado");
            Ok(Document::empty())
        }
        Err(err) => Err(err.into()),
    }
}

/// Identifica o projeto (raiz do Git ou diretório atual) e onde fica
/// `$XDG_STATE_HOME` — ver docs/decisions/0005-historico-com-autoria.md
/// §5/§6. `None` se não for possível (sem `HOME`, por exemplo): o ae
/// continua funcionando normalmente, só sem histórico nem checkpoints
/// — nunca um motivo para recusar abrir.
fn discover_project() -> Option<(ae_history::ProjectId, std::path::PathBuf)> {
    let cwd = std::env::current_dir().ok()?;
    let project = ae_history::ProjectId::discover(&cwd).ok()?;
    let state_home = ae_history::state_home().ok()?;
    Some((project, state_home))
}

/// Abre o journal de histórico do projeto já identificado por
/// [`discover_project`]. `None` se a pasta de histórico ou o journal
/// não puderem ser criados/abertos (sem permissão de escrita, etc.).
fn open_project_journal(
    project: &ae_history::ProjectId,
    state_home: &std::path::Path,
) -> Option<ae_history::Journal> {
    let history_dir = project.ensure_history_dir(state_home).ok()?;
    match ae_history::Journal::open(&history_dir) {
        Ok(journal) => Some(journal),
        Err(err) => {
            tracing::warn!(error = %err, "não foi possível abrir o journal de histórico");
            None
        }
    }
}

/// Layout físico de teclado: `AE_KEYBOARD_LAYOUT` ("qwerty" ou
/// "qwerty-abnt"), se definida e válida — vence por ser uma troca
/// rápida, de uma sessão só, sem precisar editar um arquivo; senão
/// `keyboard_layout` de `config.toml` (docs/decisions/0007), que já
/// chega resolvido em `config_layout`.
pub(crate) fn keyboard_layout(config_layout: Layout) -> Layout {
    let Some(name) = rename::keyboard_layout_variable() else {
        return config_layout;
    };
    Layout::from_name(&name).unwrap_or_else(|| {
        tracing::warn!(
            name,
            "AE_KEYBOARD_LAYOUT desconhecida; usando a configuração"
        );
        config_layout
    })
}

async fn run(terminal: &mut Terminal<Backend>, app: &mut App) -> io::Result<()> {
    // Uma só instância, viva pelo resto do processo: se criarmos e
    // derrubarmos um `arboard::Clipboard` a cada cópia, o X11 não tem
    // tempo de entregar o conteúdo a um clipboard manager e o arboard
    // imprime um aviso direto no stderr — o que corrompe a tela do TUI,
    // já que stderr continua ligado ao terminal.
    let mut clipboard = arboard::Clipboard::new().ok();
    let mut checks = pace::Checks::every(EXTERNAL_CHANGE_CHECK_INTERVAL, clock::now());

    loop {
        execute!(io::stdout(), cursor_style_for(app))?;
        terminal.draw(|frame| ui::draw(frame, app))?;

        // `poll` com um timeout em vez de `read` bloqueando sem fim:
        // quando ele retorna `false` (nenhum evento chegou dentro do
        // intervalo), é a vez da checagem leve de mudança externa —
        // ver `EXTERNAL_CHANGE_CHECK_INTERVAL`. Com o seletor de
        // arquivos varrendo, o timeout encurta pra
        // `FILE_SELECTOR_POLL_INTERVAL`, só pra não deixar a lista
        // dele parada na tela enquanto o usuário não aperta nada.
        // A replace preview on a large buffer waits for the keys to
        // stop (docs/decisions/0017-search-and-replace.md §9) — poll
        // at its own short interval so it shows up right after.
        let now = clock::now();
        let sooner = [
            app.replace_preview_pending()
                .then_some(replace::DEBOUNCE_DELAY),
            app.file_selector_is_scanning()
                .then_some(FILE_SELECTOR_POLL_INTERVAL),
            app.is_waiting_for_git().then_some(GIT_POLL_INTERVAL),
            app.is_going_to_agent().then_some(GIT_POLL_INTERVAL),
            app.next_notice_change(now),
            app.next_spinner_frame(now),
        ];
        if !event::poll(checks.wait(sooner.into_iter().flatten(), now))? {
            app.poll_file_selector();
            app.poll_replace_preview();
        } else {
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => app.handle_key(key),
                // Texto colado via bracketed paste nunca passa pela
                // máquina modal — sem isso, colar algo como "dd" seria
                // interpretado tecla por tecla como comandos do estado
                // Visual, em vez de simplesmente inserido como texto.
                Event::Paste(text) => app.handle_paste(text),
                Event::FocusGained => app.handle_focus_gained(),
                Event::FocusLost => app.handle_focus_lost(),
                _ => {}
            }
            app.poll_file_selector();
        }
        app.poll_going_to_agent();
        if checks.due(clock::now()) {
            periodic_checks(app, clock::now());
        }

        send_to_desktop(app);

        if let Some(text) = app.pending_clipboard_write.take() {
            write_system_clipboard(&mut clipboard, &text);
        }

        if app.pending_paste {
            // Lê a área de transferência do sistema primeiro, pra colar
            // o que foi copiado em outro programa; se não der (sem
            // display, terminal sem suporte), o que já está em
            // `app.clipboard` (o último copiar/recortar dentro do ae)
            // continua valendo.
            if let Some(text) = read_system_clipboard(&mut clipboard) {
                app.clipboard = text;
            }
            app.apply_pending_paste();
        }

        if app.should_quit {
            return Ok(());
        }
    }
}

/// What ae looks at every `EXTERNAL_CHANGE_CHECK_INTERVAL`.
fn periodic_checks(app: &mut App, now: Instant) {
    app.check_external_changes();
    app.check_commits();
    app.check_review_live_update();
    app.refresh_start_screen();
    app.check_agents(now);
}

/// Sends to the desktop what ae said out of focus. The terminal does it,
/// so nothing tells whether it worked.
fn send_to_desktop(app: &mut App) {
    let changes = app.notices.take_desktop();
    if changes.is_empty() || !desktop::is_on(app.config().desktop_notifications) {
        return;
    }
    let mut stdout = io::stdout();
    for change in &changes {
        let sequence = desktop::sequence(change, std::process::id(), desktop::is_in_tmux());
        let _ = stdout.write_all(sequence.as_bytes());
    }
    let _ = stdout.flush();
}

/// Escreve `text` na área de transferência do sistema por dois
/// caminhos independentes: OSC 52 (sequência de escape que o próprio
/// terminal intercepta — funciona no Kitty e, por passar pelo próprio
/// fluxo do terminal, também via SSH) e `arboard` (fala direto com o
/// clipboard do sistema operacional — alternativa para quando o
/// terminal não suporta OSC 52, mas não funciona via SSH sem um
/// display local). Melhor esforço: nenhuma falha aqui é fatal — o
/// registro interno (`App::clipboard`) já garante colar dentro do ae
/// mesmo se os dois falharem.
fn write_system_clipboard(clipboard: &mut Option<arboard::Clipboard>, text: &str) {
    let encoded = base64::engine::general_purpose::STANDARD.encode(text);
    let mut stdout = io::stdout();
    let _ = write!(stdout, "\x1b]52;c;{encoded}\x07");
    let _ = stdout.flush();

    if let Some(clipboard) = clipboard {
        let _ = clipboard.set_text(text);
    }
}

/// Lê a área de transferência do sistema via `arboard`. `None` se não
/// houver acesso a uma de verdade (sem display gráfico, por exemplo —
/// o caso comum numa sessão SSH) ou se estiver vazia; quem chama volta
/// pro registro interno (`App::clipboard`) nesse caso. OSC 52 não
/// participa daqui: ler a área de transferência por OSC 52 depende do
/// terminal responder à consulta, o que a maioria não faz por padrão
/// (questão de segurança) — só `arboard` é confiável pra leitura.
fn read_system_clipboard(clipboard: &mut Option<arboard::Clipboard>) -> Option<String> {
    clipboard.as_mut()?.get_text().ok()
}

/// Forma do cursor: barra em Insert (e numa linha de entrada, que
/// também é edição de texto), bloco em Visual, sublinhado em Sequential
/// — o terminal não tem um cursor "oco" como o do Emacs, sublinhado é o
/// mais distinto dos outros dois disponível.
fn cursor_style_for(app: &App) -> SetCursorStyle {
    if app.prompt.is_some() || app.palette.is_some() {
        return SetCursorStyle::SteadyBar;
    }
    match app.modal.state() {
        ModalState::Insert => SetCursorStyle::SteadyBar,
        ModalState::Visual => SetCursorStyle::SteadyBlock,
        ModalState::Sequential => SetCursorStyle::SteadyUnderScore,
        // Revisão (ADR 0008 §2/§4): buffer somente leitura, mesmo
        // bloco do Visual — não há texto sendo digitado.
        ModalState::Review => SetCursorStyle::SteadyBlock,
    }
}

fn setup_terminal() -> io::Result<Terminal<Backend>> {
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen)?;
    execute!(io::stdout(), EnableBracketedPaste)?;
    // `Event::FocusGained` é um dos quatro momentos em que o ae
    // confere mudança externa (docs/decisions/0005 §1) — sem
    // habilitar isto, o terminal nunca reporta foco.
    execute!(io::stdout(), EnableFocusChange)?;
    if supports_keyboard_enhancement().unwrap_or(false) {
        execute!(
            io::stdout(),
            // REPORT_ALTERNATE_KEYS: an Alt+Shift combo comes with
            // the layout's shifted character, so `Alt+Shift+2` reads
            // as `Alt+@` (`M-@`, the time prefix), not `Alt+2`
            // (`app::translate_key`, `key_encoding_tests`).
            event::PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
            )
        )?;
    }
    Terminal::new(CrosstermBackend::new(io::stdout()))
}

/// Restaura o terminal ao estado normal. Best-effort: nunca propaga erro,
/// porque também é chamada do panic hook, onde já estamos no meio de um
/// erro fatal e uma falha aqui não deve impedir a mensagem de pânico de
/// aparecer.
fn restore_terminal() {
    if supports_keyboard_enhancement().unwrap_or(false) {
        let _ = execute!(io::stdout(), event::PopKeyboardEnhancementFlags);
    }
    let _ = execute!(io::stdout(), cursor::Show);
    let _ = execute!(io::stdout(), SetCursorStyle::DefaultUserShape);
    let _ = execute!(io::stdout(), DisableBracketedPaste);
    let _ = execute!(io::stdout(), DisableFocusChange);
    let _ = execute!(io::stdout(), LeaveAlternateScreen);
    let _ = disable_raw_mode();
}

/// Garante que, mesmo num pânico, o terminal do usuário volte ao normal
/// antes da mensagem de erro ser impressa — sem isso, um pânico em modo
/// raw/tela alternada deixa o terminal num estado ilegível. Também
/// tenta o flush do journal de histórico (`history`, o mesmo `Arc` que
/// `app` usa), pra não perder edições feitas pouco antes do pânico.
fn install_panic_hook(history: SharedJournal) {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        try_flush_history(&history);
        default_hook(info);
    }));
}

/// Flush de melhor esforço no journal compartilhado — **nunca
/// bloqueia**. Usa `try_lock` em vez de `lock`: se o lock estiver
/// ocupado (por exemplo, o pânico aconteceu no meio de uma gravação,
/// com o lock preso no fio que entrou em pânico), desiste do flush e
/// segue adiante — um panic hook travado deixaria o terminal do
/// usuário sem ser restaurado, o que é pior que perder o flush.
fn try_flush_history(history: &SharedJournal) {
    if let Ok(mut guard) = history.try_lock()
        && let Some(journal) = guard.as_mut()
    {
        let _ = journal.flush(ae_history::now_unix());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_start_screen_shows_with_no_file_and_not_with_one() {
        let config = ae_config::Config::default();
        let args = |list: &[&str]| list.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();

        let no_file = super::first_file_argument(args(&["--no-config"]).into_iter());
        assert!(super::wants_start_screen(no_file.is_some(), &config));

        let file = super::first_file_argument(args(&["--no-config", "notes.md"]).into_iter());
        assert_eq!(file.as_deref(), Some("notes.md"));
        assert!(!super::wants_start_screen(file.is_some(), &config));

        let off = ae_config::Config {
            start_screen: false,
            ..ae_config::Config::default()
        };
        assert!(!super::wants_start_screen(false, &off));
    }

    use super::*;
    use crate::notices::Kind;

    #[test]
    fn a_configuration_with_errors_is_as_documented() {
        let error = ae_config::ConfigError::at(
            "/home/you/.config/ae/config.toml",
            3,
            1,
            ae_config::ConfigErrorKind::UnknownKey {
                key: "tabwidth".to_string(),
            },
        )
        .with_suggestion("tab_width");
        let warning = ae_translations::CatalogWarning {
            file: "/home/you/.config/ae/i18n/en.ftl".into(),
            message: "not a valid catalog".to_string(),
        };
        let catalog = json_output::catalog();
        let checked = config_check_json(&catalog, &Err(vec![error]), &[warning], None);
        let written = json_output::document(checked);
        json_output::tests::assert_documented("ae --check-config --json", &written);
    }

    #[test]
    fn the_permissions_are_as_documented() {
        let path = "/home/you/.local/state/ae/history/3f2a/permissions.toml";
        let policy = ae_history::PermissionsPolicy {
            write_file: true,
            shell: false,
            network: false,
        };
        let shown = permissions_json(std::path::Path::new(path), false, &policy);
        let written = json_output::document(shown);
        json_output::tests::assert_documented("ae --permissions --json", &written);
    }

    #[test]
    fn try_flush_history_desiste_sem_travar_se_o_lock_estiver_ocupado() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let journal = ae_history::Journal::open(dir.path()).expect("abrir journal");
        let history: SharedJournal = Arc::new(Mutex::new(Some(journal)));

        // Simula o pânico acontecendo no meio de uma gravação: o lock
        // já está preso neste mesmo fio. Se `try_flush_history` usasse
        // `lock()` em vez de `try_lock()`, esta chamada travaria pra
        // sempre (deadlock no mesmo fio) e o teste nunca terminaria.
        let _guard = history.lock().unwrap();
        try_flush_history(&history);
    }

    #[test]
    fn each_config_warning_is_an_info_and_the_errors_are_one_alarm() {
        let (catalog, _) = load_catalog(Some("en"), None);
        let renamed = |old: &str, new: &str| {
            ae_config::ConfigError::new(
                "keymap.toml",
                ae_config::ConfigErrorKind::RenamedAction {
                    old: old.to_string(),
                    new: new.to_string(),
                },
            )
        };
        let both = || vec![renamed("a", "b"), renamed("c", "d")];
        let kinds = |notices: Vec<Notice>| -> Vec<Kind> {
            assert!(notices.iter().all(|notice| notice.source == "config"));
            notices.iter().map(|notice| notice.kind).collect()
        };
        let mut loaded = ae_config::load(None, None, load_key_system().keymap_source()).unwrap();
        loaded.warnings = both();
        let warned = config_notices(&catalog, &Ok(loaded));
        assert_eq!(kinds(warned), [Kind::Info, Kind::Info]);
        assert_eq!(kinds(config_notices(&catalog, &Err(both()))), [Kind::Alarm]);
    }

    #[test]
    fn config_notices_with_a_pt_br_catalog_are_in_portuguese() {
        let (catalog, warnings) = load_catalog(Some("pt-BR"), None);
        assert!(warnings.is_empty());

        let fatal: Result<ae_config::Loaded, Vec<ae_config::ConfigError>> =
            Err(vec![ae_config::ConfigError::new(
                "config.toml",
                ae_config::ConfigErrorKind::UnknownKey {
                    key: "tabwidth".to_string(),
                },
            )]);
        let message = config_notices(&catalog, &fatal).remove(0).text;
        assert!(message.contains("Configuração inválida"), "{message:?}");
        assert!(
            message.contains("chave desconhecida: tabwidth"),
            "{message:?}"
        );

        let with_warning: Result<ae_config::Loaded, Vec<ae_config::ConfigError>> =
            Ok(ae_config::Loaded {
                config: ae_config::Config::default(),
                keymap: None,
                theme: ae_config::Theme::default(),
                warnings: vec![ae_config::ConfigError::new(
                    "theme.toml",
                    ae_config::ConfigErrorKind::ReservedColor {
                        scope: "comment".to_string(),
                        hex: "FF0000".to_string(),
                    },
                )],
                user_config_path: None,
                user_keymap_path: None,
                user_theme_path: None,
                project_config_path: None,
            });
        let message = config_notices(&catalog, &with_warning).remove(0).text;
        assert!(message.contains("cor reservada pra estado"), "{message:?}");
    }

    #[test]
    fn the_emergency_message_names_the_keys_only_when_they_are_in_use() {
        let broken = KeySystem::load(KeySystemFiles {
            keymap: "not a keymap",
            ..ZIGEN
        });
        for (language, palette) in [("en", "p palette"), ("pt-BR", "p paleta")] {
            let (catalog, _) = load_catalog(Some(language), None);
            assert_eq!(emergency_message(&catalog, &load_key_system()), None);
            let message = emergency_message(&catalog, &broken).expect("a message");
            assert!(message.contains(palette), "{message:?}");
            assert!(message.contains("ctrl+s"), "{message:?}");
        }
    }
}

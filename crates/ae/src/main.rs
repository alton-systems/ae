//! Binário do ae: interface ratatui/crossterm e loop de eventos.

mod app;
mod ashilla_host;
mod command_effects;
mod command_line;
mod config_render;
mod file_selector;
mod history_cli;
mod hook;
mod hooks_install;
#[cfg(all(test, unix))]
mod key_encoding_tests;
mod list;
mod logging;
// Each part is used from the commit that needs it.
#[allow(dead_code)]
mod notices;
mod packages;
mod palette;
mod rename;
mod replace;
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
use std::time::Duration;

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

use app::{App, SharedJournal};

type Backend = CrosstermBackend<io::Stdout>;

/// Intervalo da checagem leve de mudança externa — "a cada poucos
/// segundos", docs/decisions/0005 §1. Também é o timeout do `poll`
/// que mantém o loop de eventos vivo sem bloquear indefinidamente:
/// cada vez que `poll` retorna sem evento nenhum, já se passou esse
/// tempo desde a última volta, então é a hora certa de conferir —
/// sem precisar de um temporizador separado. Se o usuário está
/// digitando sem pausa (eventos chegando mais rápido que isto), a
/// checagem simplesmente espera a próxima pausa; os outros três
/// momentos (trocar de buffer, salvar, foco) continuam cobrindo esse
/// caso.
const EXTERNAL_CHANGE_CHECK_INTERVAL: Duration = Duration::from_secs(3);

/// Timeout do `poll` enquanto o seletor de arquivos está varrendo o
/// projeto (`App::file_selector_is_scanning`) — bem mais curto que
/// `EXTERNAL_CHANGE_CHECK_INTERVAL`, pra que os resultados da
/// varredura (`App::poll_file_selector`) entrem na tela aos poucos,
/// mesmo sem o usuário apertar nenhuma tecla, em vez de só aparecerem
/// de uma vez quando a próxima tecla for apertada.
const FILE_SELECTOR_POLL_INTERVAL: Duration = Duration::from_millis(50);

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
        return check_config();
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
        return show_permissions();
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

    let startup_message = config_result
        .as_ref()
        .and_then(|result| startup_config_message(&catalog, result));
    let (config, theme, keymap) = match config_result {
        None | Some(Err(_)) => (
            ae_config::Config::default(),
            ae_config::Theme::default(),
            None,
        ),
        Some(Ok(loaded)) => (loaded.config, loaded.theme, loaded.keymap),
    };
    let startup_message = merge_catalog_warnings(&catalog, startup_message, &catalog_warnings);
    let startup_message = match (emergency_message(&catalog, &key_system), startup_message) {
        (Some(emergency), Some(message)) => Some(format!("{emergency} · {message}")),
        (emergency, message) => emergency.or(message),
    };
    let renamed = rename::text(&catalog, &rename::take_untold(renamed));
    let startup_message = match (renamed, startup_message) {
        (Some(renamed), Some(message)) => Some(format!("{renamed} · {message}")),
        (renamed, message) => renamed.or(message),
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
    if let Some((project, state_home)) = project {
        app.attach_project(project, state_home);
    }
    if let Some(message) = startup_message {
        app.show_startup_message(message);
    }
    // After the project is attached, so the start screen's live line
    // can read the history (docs/keys.md, "Start screen").
    if start_screen {
        app.start_on_intro();
    }
    app.start_with_scratch();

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
    let catalog = start_command();
    let args: Vec<String> = std::env::args().skip(2).collect();
    hooks_install::run(&catalog, args)
}

fn run_history_command() -> io::Result<()> {
    let catalog = start_command();
    let args: Vec<String> = std::env::args().skip(2).collect();
    history_cli::run(&catalog, args)
}

/// What every command-line command does first: moves what the rename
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

/// `ae --check-config`: valida as duas camadas de dados
/// (docs/decisions/0007) sem abrir nenhum terminal — imprime os
/// erros (se houver) e sai com código diferente de zero. Traduzido
/// pelo próprio catálogo de interface que a abertura normal
/// carregaria (docs/decisions/0016-i18n.md §2) — nunca
/// `ConfigError`/`KeymapError`'s próprio `Display`, que só existe pra
/// log e teste.
fn check_config() -> io::Result<()> {
    let renamed = rename::migrate(rename::Scope::Everything);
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
        .and_then(|loaded| loaded.config.language.clone());
    let (catalog, catalog_warnings) = load_catalog(language.as_deref(), user_config_dir.as_deref());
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

/// The startup echo-area message for `config_result`
/// (`ae_config::load`'s own return type), translated through
/// `catalog` — `None` when there's nothing to say (`Ok` with no
/// warnings). Same catalog-based rendering as `ae --check-config`
/// (docs/decisions/0016-i18n.md §2), not `ConfigError`'s own
/// English-only `Display`.
fn startup_config_message(
    catalog: &ae_translations::Catalog,
    config_result: &Result<ae_config::Loaded, Vec<ae_config::ConfigError>>,
) -> Option<String> {
    match config_result {
        Ok(loaded) => (!loaded.warnings.is_empty()).then(|| {
            tr!(
                catalog,
                "config-warnings-prefix",
                "details" => on_one_line(catalog, &loaded.warnings)
            )
        }),
        Err(errors) => Some(tr!(
            catalog,
            "config-invalid-using-default",
            "details" => on_one_line(catalog, errors)
        )),
    }
}

/// The errors or warnings, for the echo area: one line, " · " between
/// them (`ae --check-config` gives one a line).
fn on_one_line(catalog: &ae_translations::Catalog, errors: &[ae_config::ConfigError]) -> String {
    errors
        .iter()
        .map(|error| config_render::render_config_error(catalog, error))
        .collect::<Vec<_>>()
        .join(" · ")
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

/// Folds `Catalog::load`'s warnings (a broken
/// `~/.config/ae/i18n/<language>.ftl`, docs/decisions/0016-i18n.md)
/// into the same startup message `config.toml`/`theme.toml`'s own
/// warnings already produce — one echo-area message, not two
/// overwriting each other (`App::show_startup_message` just
/// replaces `status_message`, it doesn't append).
fn merge_catalog_warnings(
    catalog: &ae_translations::Catalog,
    startup_message: Option<String>,
    catalog_warnings: &[ae_translations::CatalogWarning],
) -> Option<String> {
    if catalog_warnings.is_empty() {
        return startup_message;
    }
    let catalog_message = tr!(
        catalog,
        "catalog-warnings-prefix",
        "details" => catalog_warnings
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    );
    Some(match startup_message {
        Some(existing) => format!("{existing}\n{catalog_message}"),
        None => catalog_message,
    })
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
fn show_permissions() -> io::Result<()> {
    let catalog = start_command();
    let Some((project, state_home)) = discover_project() else {
        eprintln!("{}", tr!(catalog, "permissions-project-not-identified"));
        return Err(io::Error::other("projeto não identificado"));
    };
    let history_dir = project.ensure_history_dir(&state_home)?;
    let already_existed = ae_history::permissions_path(&history_dir).exists();
    let path = ae_history::ensure_permissions_template(&history_dir)?;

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
        let poll_timeout = if app.replace_preview_pending() {
            replace::DEBOUNCE_DELAY
        } else if app.file_selector_is_scanning() {
            FILE_SELECTOR_POLL_INTERVAL
        } else {
            EXTERNAL_CHANGE_CHECK_INTERVAL
        };
        if !event::poll(poll_timeout)? {
            app.poll_file_selector();
            app.check_external_changes();
            app.check_review_live_update();
            app.refresh_start_screen();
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
                _ => {}
            }
            app.poll_file_selector();
        }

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
    fn merge_catalog_warnings_appends_without_dropping_the_existing_message() {
        let (catalog, warnings) = load_catalog(Some("en"), None);
        assert!(warnings.is_empty());

        assert_eq!(merge_catalog_warnings(&catalog, None, &[]), None);

        let existing_text = "Config warning(s) — ...";
        let existing = Some(existing_text.to_string());
        assert_eq!(
            merge_catalog_warnings(&catalog, existing.clone(), &[]),
            existing,
            "no catalog warnings: the existing message passes through unchanged"
        );

        let warning = ae_translations::CatalogWarning {
            file: std::path::PathBuf::from("/home/alguem/.config/ae/i18n/en.ftl"),
            message: "expected a token".to_string(),
        };
        let merged =
            merge_catalog_warnings(&catalog, None, std::slice::from_ref(&warning)).unwrap();
        assert!(merged.contains("en.ftl"));
        assert!(merged.contains("expected a token"));

        let merged_with_existing = merge_catalog_warnings(&catalog, existing, &[warning]).unwrap();
        assert!(
            merged_with_existing.contains(existing_text),
            "the existing message must still be present, not replaced: {merged_with_existing}"
        );
        assert!(merged_with_existing.contains("en.ftl"));
    }

    /// With a pt-BR catalog, both halves of the startup message — a
    /// fatal error and a non-fatal warning — show the translated
    /// Portuguese text, not `ConfigError`'s own English-only
    /// `Display` (docs/decisions/0016-i18n.md §2).
    #[test]
    fn several_config_warnings_share_one_line() {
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
        let message = on_one_line(&catalog, &[renamed("a", "b"), renamed("c", "d")]);
        assert!(!message.contains('\n'), "{message}");
        assert_eq!(message.matches(" · ").count(), 1, "{message}");
    }

    #[test]
    fn startup_config_message_with_a_pt_br_catalog_is_in_portuguese() {
        let (catalog, warnings) = load_catalog(Some("pt-BR"), None);
        assert!(warnings.is_empty());

        let fatal: Result<ae_config::Loaded, Vec<ae_config::ConfigError>> =
            Err(vec![ae_config::ConfigError::new(
                "config.toml",
                ae_config::ConfigErrorKind::UnknownKey {
                    key: "tabwidth".to_string(),
                },
            )]);
        let message = startup_config_message(&catalog, &fatal).expect("erro deveria ter mensagem");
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
        let message =
            startup_config_message(&catalog, &with_warning).expect("aviso deveria ter mensagem");
        assert!(message.contains("Aviso(s) na configuração"), "{message:?}");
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

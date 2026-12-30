//! `ae hooks install|uninstall|status`: grava (ou remove) a
//! configuração de `ae hook` nos hooks do Claude Code, em vez de
//! exigir que alguém edite o JSON à mão —
//! docs/decisions/0009-integracao-por-observacao.md §5,
//! docs/observacao.md.
//!
//! Nunca escreve sem confirmação explícita (diff mostrado antes,
//! `[s/N]`, ou `--yes`) e nunca toca um arquivo cujo JSON existente
//! não dá pra entender — abortar sem gravar é sempre a escolha mais
//! segura aqui, porque o arquivo pode ter outros hooks e permissões
//! que não são do ae.

use std::ffi::OsString;
use std::fs;
use std::io::{self, IsTerminal, Write as _};
use std::path::{Path, PathBuf};

use ae_translations::tr;
use serde_json::{Map, Value, json};

use crate::json_output;

/// The events `docs/observacao.md` installs, always together: without
/// the pre/post pair every edit silently falls to "unknown" (ADR 0009
/// §5), and without the others nobody tells that a turn or a session
/// ended (the same ADR, amendment of 2026-12-23), or began and goes on
/// (amendment of 2026-12-25).
struct EventSpec {
    /// O nome do evento na chave de `hooks` do Claude Code.
    name: &'static str,
    /// O subcomando de `ae hook <evento>` — também é o que
    /// identifica uma entrada como sendo do ae (`is_ae_command`).
    suffix: &'static str,
    /// `None` pra um evento sem matcher (docs/observacao.md).
    matcher: Option<&'static str>,
}

const WATCHED_MATCHER: &str = "Edit|Write|MultiEdit|NotebookEdit";

/// `crate::hook::WAITING`, as a matcher.
const WAITING_MATCHER: &str =
    "permission_prompt|idle_prompt|elicitation_dialog|elicitation_url_dialog|agent_needs_input";

const EVENTS: [EventSpec; 11] = [
    EventSpec {
        name: "SessionStart",
        suffix: "session-start",
        matcher: None,
    },
    EventSpec {
        name: "UserPromptSubmit",
        suffix: "user-prompt-submit",
        matcher: None,
    },
    EventSpec {
        name: "PreToolUse",
        suffix: "pre-tool-use",
        matcher: Some(WATCHED_MATCHER),
    },
    EventSpec {
        name: "PostToolUse",
        suffix: "post-tool-use",
        // Any tool: it says that the agent went on.
        matcher: None,
    },
    EventSpec {
        name: "PostToolUseFailure",
        suffix: "post-tool-use-failure",
        matcher: None,
    },
    EventSpec {
        name: "Stop",
        suffix: "stop",
        matcher: None,
    },
    EventSpec {
        name: "StopFailure",
        suffix: "stop-failure",
        matcher: None,
    },
    EventSpec {
        name: "Interrupt",
        suffix: "interrupt",
        matcher: None,
    },
    EventSpec {
        name: "PermissionRequest",
        suffix: "permission-request",
        matcher: None,
    },
    EventSpec {
        name: "Notification",
        suffix: "notification",
        matcher: Some(WAITING_MATCHER),
    },
    EventSpec {
        name: "SessionEnd",
        suffix: "session-end",
        matcher: None,
    },
];

/// The events ae's hooks are installed for in this project, in any of
/// the files `status` reads. Never prints: ae asks while it has the
/// screen.
pub fn installed_events(project_root: &Path) -> Vec<&'static str> {
    let paths = Scope::ALL.map(|scope| scope.path(project_root));
    installed_events_in(paths.into_iter().flatten())
}

fn installed_events_in(paths: impl Iterator<Item = PathBuf>) -> Vec<&'static str> {
    let mut installed = Vec::new();
    for path in paths {
        let settings = fs::read_to_string(path).unwrap_or_default();
        let Ok(Value::Object(root)) = serde_json::from_str(&settings) else {
            continue;
        };
        for (name, command) in find_ae_commands(&root) {
            let suffix = EVENTS.iter().find(|spec| spec.name == name);
            if !suffix.is_some_and(|spec| is_outdated(&command, spec.suffix))
                && !installed.contains(&name)
            {
                installed.push(name);
            }
        }
    }
    installed
}

/// Whether some of the hooks are installed and some aren't: they were
/// installed before the others existed.
pub fn lacks_newer_events(installed: &[&str]) -> bool {
    !installed.is_empty() && installed.len() < EVENTS.len()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// `.claude/settings.local.json` — pessoal, fora do Git. Padrão.
    Personal,
    /// `.claude/settings.json` — versionado, só por escolha explícita.
    Shared,
    /// `settings.json` in [`UserFolder`] — fora do projeto.
    User,
}

impl Scope {
    const ALL: [Scope; 3] = [Scope::Personal, Scope::Shared, Scope::User];

    fn path(self, project_root: &Path) -> io::Result<PathBuf> {
        match self {
            Scope::Personal => Ok(project_root.join(".claude").join("settings.local.json")),
            Scope::Shared => Ok(project_root.join(".claude").join("settings.json")),
            Scope::User => Ok(UserFolder::current()?.path.join("settings.json")),
        }
    }

    /// Its name in `--json`, the same in every language.
    fn id(self) -> &'static str {
        match self {
            Scope::Personal => "personal",
            Scope::Shared => "shared",
            Scope::User => "user",
        }
    }

    fn label(self, catalog: &ae_translations::Catalog) -> String {
        match self {
            Scope::Personal => tr!(catalog, "hooks-scope-personal"),
            Scope::Shared => tr!(catalog, "hooks-scope-shared"),
            Scope::User => tr!(catalog, "hooks-scope-user"),
        }
    }
}

/// Where Claude Code moves its own folder to, when it is set.
const CONFIG_DIR_VARIABLE: &str = "CLAUDE_CONFIG_DIR";

/// The folder Claude Code keeps your settings in, outside any project.
#[derive(Debug, PartialEq, Eq)]
struct UserFolder {
    path: PathBuf,
    /// [`CONFIG_DIR_VARIABLE`] says so; if not, it is `~/.claude`.
    from_variable: bool,
}

impl UserFolder {
    fn current() -> io::Result<Self> {
        Self::from_variables(
            std::env::var_os(CONFIG_DIR_VARIABLE),
            std::env::var_os("HOME"),
        )
    }

    fn from_variables(config_dir: Option<OsString>, home: Option<OsString>) -> io::Result<Self> {
        if let Some(dir) = config_dir.filter(|dir| !dir.is_empty()) {
            return Ok(UserFolder {
                path: std::path::absolute(dir)?,
                from_variable: true,
            });
        }
        let home = home.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "the HOME environment variable isn't set",
            )
        })?;
        Ok(UserFolder {
            path: PathBuf::from(home).join(".claude"),
            from_variable: false,
        })
    }
}

struct Options {
    scope: Scope,
    yes: bool,
    json: bool,
}

/// `ae hooks <subcomando>` — ponto de entrada chamado por `main`.
/// `args` são os argumentos depois de `hooks` (`std::env::args().skip(2)`).
pub fn run(catalog: &ae_translations::Catalog, args: Vec<String>) -> io::Result<()> {
    let json = json_output::asked(&args);
    let mut iter = args.into_iter();
    let subcommand = iter.next().filter(|arg| arg != "--json");
    let Some(subcommand) = subcommand else {
        if json {
            let usage = tr!(catalog, "hooks-usage");
            return Err(json_output::failure("missing-subcommand", usage));
        }
        print_usage(catalog);
        return Err(io::Error::other("subcomando ausente"));
    };

    match subcommand.as_str() {
        "install" => install(catalog, &parse_writing_options(catalog, iter, json)?),
        "uninstall" => uninstall(catalog, &parse_writing_options(catalog, iter, json)?),
        "status" => {
            let options = parse_options(catalog, iter, json)?;
            status(catalog, options.json)
        }
        other => {
            let message = tr!(catalog, "hooks-unknown-subcommand", "name" => other.to_string());
            if json {
                return Err(json_output::failure("unknown-subcommand", message));
            }
            eprintln!("{message}");
            print_usage(catalog);
            Err(io::Error::other("subcomando desconhecido"))
        }
    }
}

fn print_usage(catalog: &ae_translations::Catalog) {
    eprintln!("{}", tr!(catalog, "hooks-usage"));
}

/// Those of a subcommand that writes, which has no `--json`.
fn parse_writing_options(
    catalog: &ae_translations::Catalog,
    args: impl Iterator<Item = String>,
    json: bool,
) -> io::Result<Options> {
    let options = parse_options(catalog, args, json)?;
    if options.json {
        return Err(unknown_option(catalog, "--json", json));
    }
    Ok(options)
}

/// `in_json`: some argument is `--json`, so even this is JSON.
fn unknown_option(catalog: &ae_translations::Catalog, name: &str, in_json: bool) -> io::Error {
    let message = tr!(catalog, "hooks-unknown-option", "name" => name);
    if in_json {
        return json_output::failure("unknown-option", message);
    }
    eprintln!("{message}");
    print_usage(catalog);
    io::Error::other("opção desconhecida")
}

fn parse_options(
    catalog: &ae_translations::Catalog,
    args: impl Iterator<Item = String>,
    in_json: bool,
) -> io::Result<Options> {
    let mut scope = Scope::Personal;
    let mut yes = false;
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--shared" => scope = Scope::Shared,
            "--user" => scope = Scope::User,
            "--yes" => yes = true,
            "--json" => json = true,
            other => return Err(unknown_option(catalog, other, in_json)),
        }
    }
    Ok(Options { scope, yes, json })
}

fn current_project() -> io::Result<ae_history::ProjectId> {
    let cwd = std::env::current_dir()?;
    ae_history::ProjectId::discover(&cwd)
}

/// O caminho absoluto do binário atual, canonicalizado — nunca só
/// "ae" (não dependeria do `PATH` de quem rodar o hook depois,
/// docs/observacao.md).
fn exe_path() -> io::Result<String> {
    let exe = std::env::current_exe()?.canonicalize()?;
    Ok(exe.display().to_string())
}

fn install(catalog: &ae_translations::Catalog, options: &Options) -> io::Result<()> {
    let project = current_project()?;
    let path = options.scope.path(project.root())?;
    let exe = exe_path()?;

    install_at(catalog, &path, &exe, options.yes)?;

    // Entries from before the rename call a program that is gone: they
    // are replaced wherever `status` looks, not only in the chosen file.
    for scope in Scope::ALL {
        if scope != options.scope {
            replace_outdated_at(catalog, &scope.path(project.root())?, &exe, options.yes)?;
        }
    }

    if options.scope == Scope::Personal {
        warn_if_not_gitignored(catalog, project.root());
    }
    Ok(())
}

fn uninstall(catalog: &ae_translations::Catalog, options: &Options) -> io::Result<()> {
    let project = current_project()?;
    let path = options.scope.path(project.root())?;
    uninstall_at(catalog, &path, options.yes)
}

/// What `ae hooks status` says, before it is text or JSON: both are
/// written from this, so they can't say different things.
struct Status {
    user_folder: UserFolder,
    files: Vec<(Scope, PathBuf, FileStatus)>,
    /// `PreToolUse` records whose `PostToolUse` never came.
    pending: usize,
}

#[derive(Debug, PartialEq, Eq)]
enum FileStatus {
    NotFound,
    UnexpectedStructure,
    /// Why it can't be read.
    InvalidJson(String),
    NoAeHooks,
    /// One for each of [`EVENTS`], in its order.
    Installed(Vec<(&'static str, EventStatus)>),
}

#[derive(Debug, PartialEq, Eq)]
enum EventStatus {
    Installed {
        /// It calls the binary that is running.
        path_matches: bool,
        binary_exists: bool,
    },
    /// It still calls `nas hook`.
    Outdated,
    Missing,
}

fn status(catalog: &ae_translations::Catalog, json: bool) -> io::Result<()> {
    let status = read_status()?;
    if json {
        print!("{}", json_output::document(status_json(&status)));
        return Ok(());
    }
    for (_, path, file) in &status.files {
        if let FileStatus::InvalidJson(error) = file {
            eprintln!("{}", invalid_json_text(catalog, path, error));
        }
    }
    print!("{}", status_text(catalog, &status));
    Ok(())
}

fn read_status() -> io::Result<Status> {
    let project = current_project()?;
    let exe = exe_path()?;
    let mut files = Vec::new();
    for scope in Scope::ALL {
        let path = scope.path(project.root())?;
        let status = file_status(&path, &exe);
        files.push((scope, path, status));
    }
    let history_dir = project.ensure_history_dir(&ae_history::state_home()?)?;
    Ok(Status {
        user_folder: UserFolder::current()?,
        files,
        pending: ae_history::count_pending(&history_dir)?,
    })
}

fn file_status(path: &Path, exe: &str) -> FileStatus {
    if !path.exists() {
        return FileStatus::NotFound;
    }
    let root = match load_settings(path) {
        Ok(Some(Value::Object(map))) => map,
        Ok(Some(_)) => return FileStatus::UnexpectedStructure,
        Ok(None) => return FileStatus::NotFound,
        Err(error) => return FileStatus::InvalidJson(error.to_string()),
    };
    let commands = find_ae_commands(&root);
    if commands.is_empty() {
        return FileStatus::NoAeHooks;
    }
    let event_status = |spec: &EventSpec| {
        let mut commands = commands.iter().filter(|(name, _)| *name == spec.name);
        if commands
            .clone()
            .any(|(_, command)| is_outdated(command, spec.suffix))
        {
            return EventStatus::Outdated;
        }
        let Some((_, command)) = commands.next() else {
            return EventStatus::Missing;
        };
        let binary = recorded_binary(command, spec.suffix);
        EventStatus::Installed {
            path_matches: binary.as_deref() == Some(exe),
            binary_exists: binary.is_some_and(|binary| Path::new(&binary).exists()),
        }
    };
    let events = EVENTS.iter().map(|spec| (spec.name, event_status(spec)));
    FileStatus::Installed(events.collect())
}

fn status_text(catalog: &ae_translations::Catalog, status: &Status) -> String {
    let folder = status.user_folder.path.display().to_string();
    let folder = match status.user_folder.from_variable {
        true => tr!(
            catalog,
            "hooks-status-folder-from-variable",
            "path" => folder,
            "variable" => CONFIG_DIR_VARIABLE
        ),
        false => tr!(
            catalog,
            "hooks-status-folder-default",
            "path" => folder,
            "variable" => CONFIG_DIR_VARIABLE
        ),
    };
    let mut text = format!("{folder}\n\n");
    for (scope, path, file) in &status.files {
        text += &tr!(
            catalog,
            "hooks-status-header",
            "scope" => scope.label(catalog),
            "path" => path.display().to_string()
        );
        text.push('\n');
        let lines = match file {
            FileStatus::NotFound => vec![tr!(catalog, "hooks-status-not-found")],
            FileStatus::UnexpectedStructure => {
                vec![tr!(catalog, "hooks-status-unexpected-structure")]
            }
            FileStatus::InvalidJson(_) => vec![tr!(catalog, "hooks-status-invalid-json")],
            FileStatus::NoAeHooks => vec![tr!(catalog, "hooks-status-no-ae-hooks")],
            FileStatus::Installed(events) => events
                .iter()
                .map(|(name, event)| event_line(catalog, name, event))
                .collect(),
        };
        for line in lines {
            text += &format!("  {line}\n");
        }
        text.push('\n');
    }
    text += &tr!(catalog, "hooks-status-pending", "count" => status.pending);
    text.push('\n');
    text
}

fn event_line(
    catalog: &ae_translations::Catalog,
    name: &'static str,
    event: &EventStatus,
) -> String {
    match event {
        EventStatus::Outdated => tr!(catalog, "hooks-status-event-outdated", "name" => name),
        EventStatus::Missing => tr!(catalog, "hooks-status-event-missing", "name" => name),
        EventStatus::Installed {
            path_matches,
            binary_exists,
        } => {
            let path_status = match path_matches {
                true => tr!(catalog, "hooks-status-path-matches"),
                false => tr!(catalog, "hooks-status-path-differs"),
            };
            let binary_status = match binary_exists {
                true => tr!(catalog, "hooks-status-binary-exists"),
                false => tr!(catalog, "hooks-status-binary-not-found"),
            };
            tr!(
                catalog,
                "hooks-status-event-row",
                "name" => name,
                "path_status" => path_status,
                "binary_status" => binary_status
            )
        }
    }
}

/// The same as [`status_text`], for a program. What each field is, and
/// the rules every `--json` follows: docs/json.md.
fn status_json(status: &Status) -> Value {
    let from = match status.user_folder.from_variable {
        true => CONFIG_DIR_VARIABLE,
        false => "default",
    };
    let files = status.files.iter().map(|(scope, path, file)| {
        let (state, error, events) = match file {
            FileStatus::NotFound => ("not-found", None, None),
            FileStatus::UnexpectedStructure => ("unexpected-structure", None, None),
            FileStatus::InvalidJson(error) => ("invalid-json", Some(error), None),
            FileStatus::NoAeHooks => ("no-ae-hooks", None, None),
            FileStatus::Installed(events) => ("installed", None, Some(events)),
        };
        let events = events.into_iter().flatten().map(|(name, event)| {
            let (state, path_matches, binary_exists) = match event {
                EventStatus::Installed {
                    path_matches,
                    binary_exists,
                } => ("installed", Some(*path_matches), Some(*binary_exists)),
                EventStatus::Outdated => ("outdated", None, None),
                EventStatus::Missing => ("missing", None, None),
            };
            json!({
                "name": name,
                "state": state,
                "path_matches": path_matches,
                "binary_exists": binary_exists,
            })
        });
        json!({
            "scope": scope.id(),
            "path": path.display().to_string(),
            "state": state,
            "error": error,
            "events": events.collect::<Vec<_>>(),
        })
    });
    json!({
        "user_folder": {
            "path": status.user_folder.path.display().to_string(),
            "from": from,
        },
        "files": files.collect::<Vec<_>>(),
        "pending": status.pending,
    })
}

/// O caminho do binário que foi gravado em `command` (a parte antes
/// de `" hook <suffix>"`), pra `status` conferir se ele ainda existe
/// — já sem aspas de shell, reconhecendo tanto a forma atual
/// (`'<caminho>' hook <suffix>`, aspas simples pra sobreviver a um
/// caminho com espaço) quanto a forma antiga sem aspas de
/// instalações anteriores a este ajuste.
fn recorded_binary(command: &str, suffix: &str) -> Option<String> {
    let raw = command.strip_suffix(&format!(" hook {suffix}"))?;
    Some(unquote_shell(raw))
}

/// true se `command` é uma chamada `<algum caminho> hook <suffix>`
/// (com ou sem aspas de shell ao redor do caminho) — identifica uma
/// entrada como sendo do ae pelo próprio comando gravado
/// (docs/observacao.md), não por quem a criou.
fn is_ae_command(command: &str, suffix: &str) -> bool {
    recorded_binary(command, suffix).is_some()
}

/// Whether `command` calls the editor by the name it had before the
/// rename (`nas hook ...`, docs/decisions/0024-the-name.md).
fn is_outdated(command: &str, suffix: &str) -> bool {
    recorded_binary(command, suffix)
        .is_some_and(|binary| Path::new(&binary).file_name().is_some_and(|f| f == "nas"))
}

fn hook_command(exe: &str, suffix: &str) -> String {
    format!("{} hook {suffix}", quote_shell(exe))
}

/// Escapa `path` como um argumento de shell seguro — aspas simples ao
/// redor, com um `'` interno escapado como `'\''` — pra que o comando
/// gravado funcione mesmo se o caminho do binário tiver um espaço.
fn quote_shell(path: &str) -> String {
    format!("'{}'", path.replace('\'', r"'\''"))
}

/// Desfaz `quote_shell`. Devolve `s` como está se ele não começar e
/// terminar com aspas simples — a forma antiga sem aspas, de
/// instalações anteriores a este ajuste.
fn unquote_shell(s: &str) -> String {
    match s
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
    {
        Some(inner) => inner.replace("'\\''", "'"),
        None => s.to_string(),
    }
}

fn hook_command_matches(hook: &Value, suffix: &str) -> bool {
    hook.get("command")
        .and_then(Value::as_str)
        .is_some_and(|c| is_ae_command(c, suffix))
}

fn find_ae_commands(root: &Map<String, Value>) -> Vec<(&'static str, String)> {
    let mut found = Vec::new();
    let Some(hooks_obj) = root.get("hooks").and_then(Value::as_object) else {
        return found;
    };
    for spec in &EVENTS {
        let Some(array) = hooks_obj.get(spec.name).and_then(Value::as_array) else {
            continue;
        };
        for group in array {
            let Some(hook_list) = group.get("hooks").and_then(Value::as_array) else {
                continue;
            };
            for hook in hook_list {
                if let Some(command) = hook.get("command").and_then(Value::as_str)
                    && is_ae_command(command, spec.suffix)
                {
                    found.push((spec.name, command.to_string()));
                }
            }
        }
    }
    found
}

/// Lê e valida `path` como JSON — `Ok(None)` se o arquivo não existe
/// ainda (não é erro: é o estado normal antes da primeira
/// instalação). JSON inválido imprime o motivo e devolve erro — quem
/// chama nunca toca o arquivo nesse caso.
fn read_settings(catalog: &ae_translations::Catalog, path: &Path) -> io::Result<Option<Value>> {
    load_settings(path).map_err(|error| {
        if error.kind() != io::ErrorKind::InvalidData {
            return error;
        }
        eprintln!("{}", invalid_json_text(catalog, path, &error.to_string()));
        io::Error::other("JSON inválido")
    })
}

/// [`read_settings`], saying nothing: what isn't JSON is `InvalidData`.
fn load_settings(path: &Path) -> io::Result<Option<Value>> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    serde_json::from_str(&content)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.to_string()))
}

fn invalid_json_text(catalog: &ae_translations::Catalog, path: &Path, error: &str) -> String {
    tr!(
        catalog,
        "hooks-invalid-json-untouched",
        "path" => path.display().to_string(),
        "error" => error
    )
}

pub(crate) fn pretty(value: &Value) -> String {
    let mut text = serde_json::to_string_pretty(value).unwrap_or_default();
    text.push('\n');
    text
}

/// Acrescenta (ou atualiza) os eventos de `EVENTS` em `root`, criando
/// `hooks`/`hooks.<evento>` se preciso — nunca remove nada que já
/// esteja lá. Devolve se algo mudou (pra `install_at` decidir se há
/// o que gravar) ou um erro descrevendo a parte do JSON que não tinha
/// a forma esperada (array/objeto) — sem tocar nada nesse caso.
fn apply_install(
    catalog: &ae_translations::Catalog,
    root: &mut Map<String, Value>,
    exe: &str,
) -> Result<bool, String> {
    let hooks_value = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let hooks_obj = hooks_value
        .as_object_mut()
        .ok_or_else(|| tr!(catalog, "hooks-error-hooks-not-object"))?;

    let mut changed = false;
    for spec in &EVENTS {
        let command = hook_command(exe, spec.suffix);
        let array = hooks_obj
            .entry(spec.name)
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or_else(|| tr!(catalog, "hooks-error-event-not-array", "event" => spec.name))?;

        let mut found = false;
        for group in array.iter_mut() {
            let group_obj = group.as_object_mut().ok_or_else(
                || tr!(catalog, "hooks-error-group-not-object", "event" => spec.name),
            )?;
            let group_matcher = group_obj
                .get("matcher")
                .and_then(Value::as_str)
                .map(str::to_string);
            let Some(hook_list) = group_obj.get_mut("hooks") else {
                continue;
            };
            let hook_list = hook_list.as_array_mut().ok_or_else(
                || tr!(catalog, "hooks-error-group-hooks-not-array", "event" => spec.name),
            )?;
            // The matcher is the whole group's: with another tool's hook
            // in it, ae's leaves for a group of its own instead.
            let matcher = group_matcher.as_deref();
            let is_shared = hook_list
                .iter()
                .any(|hook| !hook_command_matches(hook, spec.suffix));
            if matcher != spec.matcher && is_shared {
                let before = hook_list.len();
                hook_list.retain(|hook| !hook_command_matches(hook, spec.suffix));
                changed |= hook_list.len() != before;
                continue;
            }
            let mut found_in_group = false;
            for hook in hook_list.iter_mut() {
                if !hook_command_matches(hook, spec.suffix) {
                    continue;
                }
                found_in_group = true;
                if hook.get("command").and_then(Value::as_str) != Some(command.as_str())
                    && let Some(hook_obj) = hook.as_object_mut()
                {
                    hook_obj.insert("command".to_string(), Value::String(command.clone()));
                    changed = true;
                }
            }
            if !found_in_group {
                continue;
            }
            found = true;

            // Só corrige o `matcher` de um grupo que já tem uma
            // entrada do ae (acima) — nunca de um grupo de outra
            // ferramenta, mesmo que compartilhe o mesmo evento.
            if group_matcher.as_deref() != spec.matcher {
                match spec.matcher {
                    Some(matcher) => {
                        group_obj.insert("matcher".to_string(), Value::String(matcher.to_string()));
                    }
                    None => {
                        group_obj.remove("matcher");
                    }
                }
                changed = true;
            }
        }

        if !found {
            let mut group = Map::new();
            if let Some(matcher) = spec.matcher {
                group.insert("matcher".to_string(), Value::String(matcher.to_string()));
            }
            group.insert(
                "hooks".to_string(),
                Value::Array(vec![hook_entry(&command)]),
            );
            array.push(Value::Object(group));
            changed = true;
        }
    }
    Ok(changed)
}

fn hook_entry(command: &str) -> Value {
    let mut entry = Map::new();
    entry.insert("type".to_string(), Value::String("command".to_string()));
    entry.insert("command".to_string(), Value::String(command.to_string()));
    Value::Object(entry)
}

/// Remove só as entradas do ae de `root` — identificadas pelo mesmo
/// comando que `apply_install` grava, nunca por serem "as únicas",
/// então um `matcher` compartilhado com outra ferramenta nunca é
/// tocado. Um grupo que ficou com `hooks: []` por causa desta remoção
/// (nunca um que já estivesse vazio antes) é removido por inteiro; o
/// mesmo pra `hooks.<evento>` que ficou `[]`, e pra `hooks` que ficou
/// `{}`.
fn apply_uninstall(
    catalog: &ae_translations::Catalog,
    root: &mut Map<String, Value>,
) -> Result<bool, String> {
    let Some(hooks_value) = root.get_mut("hooks") else {
        return Ok(false);
    };
    let hooks_obj = hooks_value
        .as_object_mut()
        .ok_or_else(|| tr!(catalog, "hooks-error-hooks-not-object"))?;

    let mut changed = false;
    for spec in &EVENTS {
        let Some(entries) = hooks_obj.get_mut(spec.name) else {
            continue;
        };
        let array = entries
            .as_array_mut()
            .ok_or_else(|| tr!(catalog, "hooks-error-event-not-array", "event" => spec.name))?;

        let mut now_empty_groups = Vec::new();
        for (idx, group) in array.iter_mut().enumerate() {
            let group_obj = group.as_object_mut().ok_or_else(
                || tr!(catalog, "hooks-error-group-not-object", "event" => spec.name),
            )?;
            let Some(hook_list_value) = group_obj.get_mut("hooks") else {
                continue;
            };
            let hook_list = hook_list_value.as_array_mut().ok_or_else(
                || tr!(catalog, "hooks-error-group-hooks-not-array", "event" => spec.name),
            )?;
            let before_len = hook_list.len();
            hook_list.retain(|hook| !hook_command_matches(hook, spec.suffix));
            if hook_list.len() != before_len {
                changed = true;
                if hook_list.is_empty() {
                    now_empty_groups.push(idx);
                }
            }
        }
        for idx in now_empty_groups.into_iter().rev() {
            array.remove(idx);
        }
    }

    for spec in &EVENTS {
        if hooks_obj
            .get(spec.name)
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
        {
            hooks_obj.remove(spec.name);
        }
    }
    if hooks_obj.is_empty() {
        root.remove("hooks");
    }

    Ok(changed)
}

fn install_at(
    catalog: &ae_translations::Catalog,
    path: &Path,
    exe: &str,
    yes: bool,
) -> io::Result<()> {
    let before = read_settings(catalog, path)?;
    let before_text = before.as_ref().map(pretty).unwrap_or_default();

    let mut root = match before {
        Some(Value::Object(map)) => map,
        Some(_) => {
            eprintln!(
                "{}",
                tr!(catalog, "hooks-unexpected-top-level", "path" => path.display().to_string())
            );
            return Err(io::Error::other("estrutura inesperada"));
        }
        None => Map::new(),
    };

    let changed = apply_install(catalog, &mut root, exe).map_err(|msg| {
        eprintln!(
            "{}",
            tr!(
                catalog,
                "hooks-structural-error",
                "path" => path.display().to_string(),
                "error" => msg
            )
        );
        io::Error::other("estrutura inesperada")
    })?;

    if !changed {
        println!(
            "{}",
            tr!(catalog, "hooks-install-no-changes", "path" => path.display().to_string())
        );
        return Ok(());
    }

    confirm_and_write(catalog, path, &before_text, &Value::Object(root), yes)
}

/// Makes the outdated entries of `path` call `exe`, and changes
/// nothing else: a file without any is left alone, and so is one that
/// can't be understood — it wasn't the file asked for.
fn replace_outdated_at(
    catalog: &ae_translations::Catalog,
    path: &Path,
    exe: &str,
    yes: bool,
) -> io::Result<()> {
    let Ok(Some(mut value)) = read_settings(catalog, path) else {
        return Ok(());
    };
    let before_text = pretty(&value);
    if replace_outdated(&mut value, exe) {
        confirm_and_write(catalog, path, &before_text, &value, yes)?;
    }
    Ok(())
}

fn replace_outdated(root: &mut Value, exe: &str) -> bool {
    let mut changed = false;
    for spec in &EVENTS {
        let groups = root
            .get_mut("hooks")
            .and_then(|hooks| hooks.get_mut(spec.name))
            .and_then(Value::as_array_mut);
        let hooks = groups
            .into_iter()
            .flatten()
            .filter_map(|group| group.get_mut("hooks")?.as_array_mut())
            .flatten();
        for hook in hooks {
            if let Some(Value::String(command)) = hook.get_mut("command")
                && is_outdated(command, spec.suffix)
            {
                *command = hook_command(exe, spec.suffix);
                changed = true;
            }
        }
    }
    changed
}

fn uninstall_at(catalog: &ae_translations::Catalog, path: &Path, yes: bool) -> io::Result<()> {
    let Some(before_value) = read_settings(catalog, path)? else {
        println!(
            "{}",
            tr!(catalog, "hooks-uninstall-not-found", "path" => path.display().to_string())
        );
        return Ok(());
    };

    let mut root = match before_value {
        Value::Object(map) => map,
        _ => {
            eprintln!(
                "{}",
                tr!(catalog, "hooks-unexpected-top-level", "path" => path.display().to_string())
            );
            return Err(io::Error::other("estrutura inesperada"));
        }
    };
    let before_text = pretty(&Value::Object(root.clone()));

    let changed = apply_uninstall(catalog, &mut root).map_err(|msg| {
        eprintln!(
            "{}",
            tr!(
                catalog,
                "hooks-structural-error",
                "path" => path.display().to_string(),
                "error" => msg
            )
        );
        io::Error::other("estrutura inesperada")
    })?;

    if !changed {
        println!(
            "{}",
            tr!(catalog, "hooks-uninstall-no-ae-hooks", "path" => path.display().to_string())
        );
        return Ok(());
    }

    confirm_and_write(catalog, path, &before_text, &Value::Object(root), yes)
}

/// Mostra o diff entre `before_text` e `after`, pede confirmação (a
/// menos que `yes`), e só então grava — nunca na ordem contrária.
/// Sem terminal interativo e sem `yes`: explica e devolve erro, sem
/// gravar nada (docs/observacao.md).
fn confirm_and_write(
    catalog: &ae_translations::Catalog,
    path: &Path,
    before_text: &str,
    after: &Value,
    yes: bool,
) -> io::Result<()> {
    let after_text = pretty(after);
    print_diff(catalog, path, before_text, &after_text);

    if !yes && !confirmed_interactively(catalog, path)? {
        return Err(io::Error::other("instalação cancelada"));
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    ae_history::write_atomic(path, after_text.as_bytes())?;
    println!(
        "{}",
        tr!(catalog, "hooks-written", "path" => path.display().to_string())
    );
    Ok(())
}

fn print_diff(
    catalog: &ae_translations::Catalog,
    path: &Path,
    before_text: &str,
    after_text: &str,
) {
    let label = path.display().to_string();
    let diff = similar::TextDiff::from_lines(before_text, after_text)
        .unified_diff()
        .header(
            &tr!(catalog, "hooks-diff-current", "path" => label.clone()),
            &tr!(catalog, "hooks-diff-proposed", "path" => label),
        )
        .to_string();
    print!("{diff}");
    let _ = io::stdout().flush();
}

fn confirmed_interactively(catalog: &ae_translations::Catalog, path: &Path) -> io::Result<bool> {
    if !io::stdin().is_terminal() {
        eprintln!(
            "{}",
            tr!(catalog, "hooks-no-tty", "path" => path.display().to_string())
        );
        return Ok(false);
    }
    print!(
        "{} ",
        tr!(catalog, "hooks-confirm-write-prompt", "path" => path.display().to_string())
    );
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let answer = answer.trim().to_lowercase();
    if answer != "s" && answer != "sim" && answer != "y" && answer != "yes" {
        println!("{}", tr!(catalog, "hooks-cancelled"));
        return Ok(false);
    }
    Ok(true)
}

/// Avisa (sem editar o arquivo) se `.gitignore` não parece cobrir
/// `.claude/settings.local.json` — docs/observacao.md, passo 8. Uma
/// aproximação de `.gitignore` (prefixo de diretório e um `*` por
/// componente), suficiente pra um aviso, não um motor completo.
fn warn_if_not_gitignored(catalog: &ae_translations::Catalog, project_root: &Path) {
    const REL_PATH: &str = ".claude/settings.local.json";
    if !gitignore_covers(project_root, REL_PATH) {
        eprintln!(
            "{}",
            tr!(catalog, "hooks-gitignore-warning", "path" => REL_PATH)
        );
    }
}

fn gitignore_covers(project_root: &Path, rel_path: &str) -> bool {
    let content = match fs::read_to_string(project_root.join(".gitignore")) {
        Ok(content) => content,
        Err(_) => return false,
    };
    let components: Vec<&str> = rel_path.split('/').collect();
    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .any(|pattern| pattern_covers(pattern, &components))
}

fn pattern_covers(pattern: &str, path_components: &[&str]) -> bool {
    let dir_only = pattern.ends_with('/');
    let anchored = pattern.starts_with('/');
    let pattern = pattern.trim_start_matches('/').trim_end_matches('/');

    if pattern.contains('/') {
        let pat_components: Vec<&str> = pattern.split('/').collect();
        if pat_components.len() > path_components.len() {
            return false;
        }
        let prefix_matches = pat_components
            .iter()
            .zip(path_components)
            .all(|(p, c)| glob_component(p, c));
        if !prefix_matches {
            return false;
        }
        dir_only || pat_components.len() == path_components.len()
    } else if anchored {
        path_components
            .first()
            .is_some_and(|c| glob_component(pattern, c))
    } else {
        // Sem "/": gitignore casa o nome em qualquer nível — e, sendo
        // um diretório, cobre tudo por baixo dele (por isso qualquer
        // posição conta, não só a última).
        path_components.iter().any(|c| glob_component(pattern, c))
    }
}

fn glob_component(pattern: &str, text: &str) -> bool {
    fn matches(pattern: &[u8], text: &[u8]) -> bool {
        match pattern.first() {
            None => text.is_empty(),
            Some(b'*') => (0..=text.len()).any(|i| matches(&pattern[1..], &text[i..])),
            Some(&c) => !text.is_empty() && text[0] == c && matches(&pattern[1..], &text[1..]),
        }
    }
    matches(pattern.as_bytes(), text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    fn test_catalog() -> ae_translations::Catalog {
        ae_translations::Catalog::load("en", None).0
    }

    #[test]
    fn install_em_arquivo_inexistente_cria_os_eventos() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".claude").join("settings.local.json");

        install_at(&test_catalog(), &path, "/opt/ae/bin/ae", true).unwrap();

        let value = read_json(&path);
        let commands = find_ae_commands(value.as_object().unwrap());
        assert_eq!(commands.len(), EVENTS.len());
        assert!(
            commands.iter().any(|(name, cmd)| *name == "SessionStart"
                && cmd == "'/opt/ae/bin/ae' hook session-start")
        );
        let pre = value["hooks"]["PreToolUse"][0].as_object().unwrap();
        assert_eq!(pre["matcher"], WATCHED_MATCHER);
    }

    #[test]
    fn install_preserva_hooks_e_permissoes_de_outras_ferramentas() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            serde_json::to_string_pretty(&serde_json::json!({
                "permissions": {"allow": ["Bash(ls)"]},
                "hooks": {
                    "Stop": [
                        {"hooks": [{"type": "command", "command": "outro-programa"}]}
                    ]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        install_at(&test_catalog(), &path, "/opt/ae/bin/ae", true).unwrap();

        let value = read_json(&path);
        assert_eq!(value["permissions"]["allow"][0], "Bash(ls)");
        assert_eq!(
            value["hooks"]["Stop"][0]["hooks"][0]["command"],
            "outro-programa"
        );
        assert_eq!(
            find_ae_commands(value.as_object().unwrap()).len(),
            EVENTS.len()
        );
    }

    #[test]
    fn install_e_idempotente() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.local.json");

        install_at(&test_catalog(), &path, "/opt/ae/bin/ae", true).unwrap();
        let first = fs::read_to_string(&path).unwrap();
        install_at(&test_catalog(), &path, "/opt/ae/bin/ae", true).unwrap();
        let second = fs::read_to_string(&path).unwrap();

        assert_eq!(
            first, second,
            "rodar install duas vezes não deveria mudar nada"
        );
    }

    #[test]
    fn install_atualiza_caminho_antigo_do_binario() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.local.json");

        install_at(&test_catalog(), &path, "/caminho/velho/ae", true).unwrap();
        install_at(&test_catalog(), &path, "/caminho/novo/ae", true).unwrap();

        let value = read_json(&path);
        let commands = find_ae_commands(value.as_object().unwrap());
        assert_eq!(
            commands.len(),
            EVENTS.len(),
            "não deveria duplicar entradas"
        );
        assert!(
            commands
                .iter()
                .all(|(_, cmd)| cmd.starts_with("'/caminho/novo/ae' "))
        );
    }

    fn old_name_settings() -> Value {
        let entry = |command: &str| serde_json::json!({"type": "command", "command": command});
        serde_json::json!({
            "hooks": {
                "SessionStart": [{"hooks": [entry("'/home/a/.cargo/bin/nas' hook session-start")]}],
                "PreToolUse": [
                    {"matcher": "Bash", "hooks": [entry("linter hook pre-tool-use-ish")]},
                    {"matcher": "Edit", "hooks": [entry("nas hook pre-tool-use")]}
                ]
            }
        })
    }

    #[test]
    fn install_replaces_entries_that_call_the_old_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.local.json");
        fs::write(&path, old_name_settings().to_string()).unwrap();

        install_at(&test_catalog(), &path, "/opt/ae/bin/ae", true).unwrap();

        let value = read_json(&path);
        let commands = find_ae_commands(value.as_object().unwrap());
        assert_eq!(
            commands.len(),
            EVENTS.len(),
            "replaced, not added beside: {commands:?}"
        );
        assert!(
            commands
                .iter()
                .all(|(_, command)| command.starts_with("'/opt/ae/bin/ae' hook "))
        );
    }

    #[test]
    fn replacing_outdated_entries_changes_only_their_command() {
        let mut value = old_name_settings();

        assert!(replace_outdated(&mut value, "/opt/ae/bin/ae"));

        let hooks = &value["hooks"];
        assert_eq!(
            hooks["SessionStart"][0]["hooks"][0]["command"],
            "'/opt/ae/bin/ae' hook session-start"
        );
        assert_eq!(
            hooks["PreToolUse"][0]["hooks"][0]["command"],
            "linter hook pre-tool-use-ish"
        );
        assert_eq!(hooks["PreToolUse"][1]["matcher"], "Edit");
        assert!(hooks.get("PostToolUse").is_none(), "nothing is added");
        assert!(!replace_outdated(&mut value, "/opt/ae/bin/ae"));
    }

    #[test]
    fn only_the_old_program_name_is_outdated() {
        for (command, outdated) in [
            ("nas hook session-start", true),
            ("'/my bin/nas' hook session-start", true),
            ("'/src/nas/target/ae' hook session-start", false),
            ("'/bin/ae' hook session-start", false),
            ("nas hook other", false),
        ] {
            assert_eq!(is_outdated(command, "session-start"), outdated, "{command}");
        }
    }

    #[test]
    fn quote_e_unquote_shell_ida_e_volta() {
        let path = "/caminho com espaço/e 'aspas'/ae";
        assert_eq!(unquote_shell(&quote_shell(path)), path);
    }

    #[test]
    fn recorded_binary_reconhece_forma_com_aspas_e_sem_aspas() {
        assert_eq!(
            recorded_binary("/opt/ae/bin/ae hook session-start", "session-start"),
            Some("/opt/ae/bin/ae".to_string()),
            "forma antiga, sem aspas"
        );
        assert_eq!(
            recorded_binary(
                "'/caminho com espaço/ae' hook session-start",
                "session-start"
            ),
            Some("/caminho com espaço/ae".to_string()),
            "forma atual, com aspas"
        );
    }

    #[test]
    fn install_escapa_caminho_do_binario_com_espaco() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.local.json");
        let exe = "/caminho com espaço/ae";

        install_at(&test_catalog(), &path, exe, true).unwrap();

        let value = read_json(&path);
        let commands = find_ae_commands(value.as_object().unwrap());
        assert_eq!(commands.len(), EVENTS.len());
        let (_, command) = commands
            .iter()
            .find(|(name, _)| *name == "SessionStart")
            .unwrap();
        assert_eq!(command, "'/caminho com espaço/ae' hook session-start");
        assert_eq!(
            recorded_binary(command, "session-start"),
            Some(exe.to_string())
        );
    }

    #[test]
    fn install_atualiza_forma_antiga_sem_aspas_para_a_nova() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.local.json");
        fs::write(
            &path,
            serde_json::to_string_pretty(&serde_json::json!({
                "hooks": {
                    "SessionStart": [
                        {"hooks": [{"type": "command", "command": "/opt/ae/bin/ae hook session-start"}]}
                    ],
                    "PreToolUse": [
                        {
                            "matcher": WATCHED_MATCHER,
                            "hooks": [{"type": "command", "command": "/opt/ae/bin/ae hook pre-tool-use"}]
                        }
                    ],
                    "PostToolUse": [
                        {
                            "matcher": WATCHED_MATCHER,
                            "hooks": [{"type": "command", "command": "/opt/ae/bin/ae hook post-tool-use"}]
                        }
                    ]
                }
            }))
            .unwrap(),
        )
        .unwrap();

        install_at(&test_catalog(), &path, "/opt/ae/bin/ae", true).unwrap();

        let value = read_json(&path);
        let commands = find_ae_commands(value.as_object().unwrap());
        assert_eq!(
            commands.len(),
            EVENTS.len(),
            "não deveria duplicar entradas"
        );
        assert!(
            commands
                .iter()
                .all(|(_, cmd)| cmd.starts_with("'/opt/ae/bin/ae' hook ")),
            "forma antiga deveria ter sido atualizada pra forma com aspas"
        );
    }

    #[test]
    fn install_corrige_matcher_divergente_so_do_grupo_do_ae() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.local.json");
        let exe = "/opt/ae/bin/ae";
        install_at(&test_catalog(), &path, exe, true).unwrap();

        // Diverge o matcher do grupo do ae, e acrescenta um grupo de
        // outra ferramenta no mesmo evento com um matcher também
        // diferente do esperado — só o primeiro deve ser corrigido.
        let mut value = read_json(&path);
        value["hooks"]["PreToolUse"][0]["matcher"] = serde_json::json!("Edit");
        value["hooks"]["PreToolUse"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "matcher": "Bash",
                "hooks": [{"type": "command", "command": "meu-linter"}]
            }));
        fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

        install_at(&test_catalog(), &path, exe, true).unwrap();

        let after = read_json(&path);
        assert_eq!(after["hooks"]["PreToolUse"][0]["matcher"], WATCHED_MATCHER);
        assert_eq!(
            after["hooks"]["PreToolUse"][1]["matcher"], "Bash",
            "matcher de outra ferramenta não deveria ser tocado"
        );
    }

    #[test]
    fn install_remove_matcher_indevido_do_grupo_session_start() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.local.json");
        let exe = "/opt/ae/bin/ae";
        install_at(&test_catalog(), &path, exe, true).unwrap();

        let mut value = read_json(&path);
        value["hooks"]["SessionStart"][0]["matcher"] = serde_json::json!("algo");
        fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

        install_at(&test_catalog(), &path, exe, true).unwrap();

        let after = read_json(&path);
        assert!(
            after["hooks"]["SessionStart"][0].get("matcher").is_none(),
            "SessionStart não deveria ter matcher"
        );
    }

    #[test]
    fn uninstall_remove_so_as_entradas_do_ae() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.local.json");
        install_at(&test_catalog(), &path, "/opt/ae/bin/ae", true).unwrap();

        // Entrada de outra ferramenta no mesmo matcher que o ae usa.
        let mut value = read_json(&path);
        value["hooks"]["PreToolUse"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "matcher": "Bash",
                "hooks": [{"type": "command", "command": "meu-linter"}]
            }));
        fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

        uninstall_at(&test_catalog(), &path, true).unwrap();

        let after = read_json(&path);
        assert!(find_ae_commands(after.as_object().unwrap()).is_empty());
        assert!(
            after.get("hooks").unwrap().get("SessionStart").is_none(),
            "SessionStart só tinha o ae — devia ter sido removido por inteiro"
        );
        assert_eq!(after["hooks"]["PreToolUse"][0]["matcher"], "Bash");
        assert_eq!(
            after["hooks"]["PreToolUse"][0]["hooks"][0]["command"],
            "meu-linter"
        );
    }

    #[test]
    fn uninstall_sem_arquivo_nao_e_erro() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.local.json");
        uninstall_at(&test_catalog(), &path, true).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn json_invalido_fica_intacto() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.local.json");
        fs::write(&path, "{ isto não é json").unwrap();

        let err = install_at(&test_catalog(), &path, "/opt/ae/bin/ae", true);
        assert!(err.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "{ isto não é json");
    }

    #[test]
    fn sem_yes_e_sem_tty_nao_grava_e_sai_com_erro() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.local.json");

        let err = install_at(&test_catalog(), &path, "/opt/ae/bin/ae", false);
        assert!(err.is_err(), "sem TTY e sem --yes deveria recusar gravar");
        assert!(!path.exists());
    }

    #[test]
    fn gitignore_cobre_caminho_exato() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(".gitignore"),
            ".claude/settings.local.json\n",
        )
        .unwrap();
        assert!(gitignore_covers(dir.path(), ".claude/settings.local.json"));
    }

    #[test]
    fn gitignore_cobre_diretorio_inteiro() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".gitignore"), ".claude/\n").unwrap();
        assert!(gitignore_covers(dir.path(), ".claude/settings.local.json"));
    }

    #[test]
    fn gitignore_cobre_por_glob() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".gitignore"), "*.local.json\n").unwrap();
        assert!(gitignore_covers(dir.path(), ".claude/settings.local.json"));
    }

    #[test]
    fn gitignore_sem_cobertura() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(".gitignore"), "target/\n").unwrap();
        assert!(!gitignore_covers(dir.path(), ".claude/settings.local.json"));
    }

    #[test]
    fn gitignore_sem_arquivo_nao_cobre() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!gitignore_covers(dir.path(), ".claude/settings.local.json"));
    }

    #[test]
    fn installing_over_the_older_three_adds_the_newer_ones() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut old = Map::new();
        apply_install(&test_catalog(), &mut old, "/bin/ae").unwrap();
        let hooks = old["hooks"].as_object_mut().unwrap();
        hooks.retain(|name, _| ["SessionStart", "PreToolUse", "PostToolUse"].contains(&&**name));
        fs::write(&path, pretty(&Value::Object(old.clone()))).unwrap();
        let installed = || installed_events_in([path.clone()].into_iter());
        assert_eq!(installed().len(), 3);
        assert!(lacks_newer_events(&installed()));

        install_at(&test_catalog(), &path, "/bin/ae", true).unwrap();
        assert_eq!(installed().len(), EVENTS.len());
        assert!(!lacks_newer_events(&installed()));
        let new = fs::read_to_string(&path).unwrap();
        let new: Value = serde_json::from_str(&new).unwrap();
        for (name, before) in old["hooks"].as_object().unwrap() {
            assert_eq!(&new["hooks"][name], before, "untouched");
        }

        uninstall_at(&test_catalog(), &path, true).unwrap();
        assert!(installed().is_empty());
        assert!(!lacks_newer_events(&installed()), "never installed");
    }

    /// Before 2026-12-25 `PostToolUse` was only for the tools that edit.
    #[test]
    fn a_wider_matcher_is_never_given_to_another_tools_hook() {
        let command = |command: &str| serde_json::json!({"type": "command", "command": command});
        let ae = command("'/bin/ae' hook post-tool-use");
        let format = command("format");
        let install = |hooks: Value| {
            let group = serde_json::json!({"matcher": WATCHED_MATCHER, "hooks": hooks});
            let settings = serde_json::json!({"hooks": {"PostToolUse": [group]}});
            let Value::Object(mut root) = settings else {
                unreachable!();
            };
            assert!(apply_install(&test_catalog(), &mut root, "/bin/ae").unwrap());
            let once = root.clone();
            assert!(!apply_install(&test_catalog(), &mut root, "/bin/ae").unwrap());
            assert_eq!(root, once);
            root["hooks"]["PostToolUse"].clone()
        };
        let own = serde_json::json!({"hooks": [ae.clone()]});
        assert_eq!(
            install(serde_json::json!([ae.clone()])),
            serde_json::json!([own])
        );
        assert_eq!(
            install(serde_json::json!([format.clone(), ae])),
            serde_json::json!([{"matcher": WATCHED_MATCHER, "hooks": [format]}, own])
        );
    }

    #[test]
    fn the_waiting_matcher_is_what_the_hook_takes() {
        assert_eq!(WAITING_MATCHER, crate::hook::WAITING.join("|"));
        for spec in &EVENTS {
            let state = tempfile::tempdir().unwrap();
            let payload = r#"{"session_id":"s","cwd":"/"}"#;
            let known = crate::hook::dispatch(spec.suffix, payload, state.path());
            let unknown = known.is_err_and(|err| err.contains("desconhecido"));
            assert!(!unknown, "ae hook {}", spec.suffix);
        }
    }

    #[test]
    fn the_user_folder_is_the_one_claude_code_uses() {
        let folder = |config_dir: Option<&str>, home: Option<&str>| {
            UserFolder::from_variables(config_dir.map(Into::into), home.map(Into::into))
        };
        let default = UserFolder {
            path: "/home/you/.claude".into(),
            from_variable: false,
        };
        let moved = |path: PathBuf| UserFolder {
            path,
            from_variable: true,
        };
        let home = Some("/home/you");
        assert_eq!(folder(None, home).unwrap(), default);
        assert_eq!(folder(Some(""), home).unwrap(), default);
        for home in [home, None] {
            assert_eq!(folder(Some("/two"), home).unwrap(), moved("/two".into()));
        }
        let here = std::env::current_dir().unwrap();
        assert_eq!(folder(Some("two"), home).unwrap(), moved(here.join("two")));
        assert!(folder(None, None).is_err());
    }

    /// The text and the JSON of every state there is, side by side.
    #[test]
    fn the_status_as_text_and_as_json() {
        let events = vec![
            (
                "SessionStart",
                EventStatus::Installed {
                    path_matches: true,
                    binary_exists: true,
                },
            ),
            (
                "PreToolUse",
                EventStatus::Installed {
                    path_matches: false,
                    binary_exists: false,
                },
            ),
            ("PostToolUse", EventStatus::Outdated),
            ("Stop", EventStatus::Missing),
        ];
        let file = |name: &str| PathBuf::from("/p/.claude").join(name);
        let mut status = Status {
            user_folder: UserFolder {
                path: "/home/you/.claude-two".into(),
                from_variable: true,
            },
            files: vec![
                (
                    Scope::Personal,
                    file("settings.local.json"),
                    FileStatus::Installed(events),
                ),
                (Scope::Shared, file("settings.json"), FileStatus::NoAeHooks),
                (
                    Scope::User,
                    "/home/you/.claude-two/settings.json".into(),
                    FileStatus::NotFound,
                ),
            ],
            pending: 1,
        };
        let both = |status: &Status| {
            let text = status_text(&test_catalog(), status);
            format!("{text}\n{}", json_output::document(status_json(status)))
        };
        insta::assert_snapshot!("hooks_status", both(&status));

        status.user_folder = UserFolder {
            path: "/home/you/.claude".into(),
            from_variable: false,
        };
        status.files[0].2 = FileStatus::InvalidJson("expected `,` at line 3 column 5".into());
        status.files[1].2 = FileStatus::UnexpectedStructure;
        status.files.pop();
        insta::assert_snapshot!("hooks_status_unreadable", both(&status));
    }

    #[test]
    fn the_status_is_as_documented() {
        let folder = PathBuf::from("/home/you/project/.claude");
        let events = vec![
            (
                "SessionStart",
                EventStatus::Installed {
                    path_matches: true,
                    binary_exists: true,
                },
            ),
            ("Interrupt", EventStatus::Missing),
        ];
        let status = Status {
            user_folder: UserFolder {
                path: "/home/you/.claude".into(),
                from_variable: false,
            },
            files: vec![
                (
                    Scope::Personal,
                    folder.join("settings.local.json"),
                    FileStatus::Installed(events),
                ),
                (
                    Scope::Shared,
                    folder.join("settings.json"),
                    FileStatus::InvalidJson("expected `,` or `}` at line 4 column 3".into()),
                ),
                (
                    Scope::User,
                    "/home/you/.claude/settings.json".into(),
                    FileStatus::NotFound,
                ),
            ],
            pending: 0,
        };
        let written = json_output::document(status_json(&status));
        json_output::tests::assert_documented("ae hooks status --json", &written);
    }
}

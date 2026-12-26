//! `ae hook`: observação de agentes via os hooks do Claude Code —
//! docs/decisions/0009-integracao-por-observacao.md §5. Lê o JSON de
//! um evento do stdin e grava no histórico do projeto (autoria,
//! checkpoint de sessão) — nunca abre terminal, nunca escreve no
//! arquivo do projeto, e **sempre termina com código 0**: o ae nunca
//! pode ser o motivo de o agente não conseguir editar um arquivo
//! (ADR 0009 §5, "falhar aberto e rápido").

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use ae_history::clock;
use ae_history::{
    AgentEvent, AgentEventKind, AgentTerminal, Author, GroupedChange, ProjectId, Prompt, ToolUse,
};
use serde::Deserialize;

/// O nome do agente que os três subcomandos gravam como `Author::Ai`
/// — só o Claude Code tem adaptador nesta etapa (ADR 0009 §5, "Outros
/// agentes" fica para outra investigação).
pub(crate) const AGENT: &str = "claude-code";

/// As quatro ferramentas de arquivo que o par pre/post-tool-use
/// observa — as mesmas da ADR 0009 §5; qualquer outra `tool_name`
/// (mesmo que o `matcher` configurado esteja mais largo que o
/// recomendado) é ignorada.
const WATCHED_TOOLS: [&str; 4] = ["Edit", "Write", "MultiEdit", "NotebookEdit"];

/// Quanto esperar a trava do histórico antes de desistir — "curto"
/// (ADR 0009 §5): bem menor que o tempo que o Claude Code dá a um
/// hook antes de desistir dele (tipicamente a casa dos segundos), mas
/// generoso o bastante pra tolerar uma contenção normal entre dois
/// processos do ae (`ae`, `ae --mcp`, ou outra chamada de
/// `ae hook`) no mesmo projeto.
const LOCK_BUDGET: Duration = Duration::from_millis(500);

/// How long finding what changed outside may take of that: past the
/// budget, the agent's own edit would go unrecorded.
const DIFF_LIMIT: Duration = Duration::from_millis(100);

/// Quanto tempo um registro em `hook_pending/` pode ficar sem o
/// `PostToolUse` correspondente antes de ser considerado órfão e
/// apagado em `SessionStart` (revisão do PR "observacao 1") — uma
/// edição recusada ou negada pelo usuário no Claude Code nunca dispara
/// `PostToolUse`, então nada além do próximo `SessionStart` limparia
/// `hook_pending/` sem isto. Generoso o bastante pra nunca apagar um
/// par em voo de verdade (a casa dos segundos, não dias).
const STALE_PENDING_AFTER_SECS: u64 = 24 * 60 * 60;

/// `ae hook <evento>`: ponto de entrada chamado por `main`. Lê o
/// stdin, despacha pro subcomando certo dentro do orçamento de tempo
/// acima e **nunca devolve erro** — qualquer falha (JSON inválido,
/// projeto não identificado, trava ocupada, E/S) só vai pro log de
/// arquivo; nada no stdout, código de saída sempre 0.
pub fn run(event: &str) -> io::Result<()> {
    let start = clock::now();
    let input = match read_stdin() {
        Ok(input) => input,
        Err(err) => {
            tracing::warn!(error = %err, event, "ae hook: falha lendo stdin");
            return Ok(());
        }
    };

    let event_owned = event.to_string();
    // Claude Code gives its hooks the environment it was started with.
    let terminal = AgentTerminal::from_variables(|name| std::env::var(name).ok());
    let outcome = with_time_budget(LOCK_BUDGET, move || {
        let state_home = ae_history::state_home().map_err(|e| e.to_string())?;
        let config_dir = ae_config::user_config_dir().ok();
        let config_dir = config_dir.as_deref();
        dispatch_with(&event_owned, &input, &state_home, config_dir, terminal)?;
        if event_owned == "session-start" {
            prune_if_due(&input, &state_home)?;
        }
        Ok::<(), String>(())
    });

    match outcome {
        Some(Ok(())) => {}
        Some(Err(err)) => tracing::warn!(error = %err, event, "ae hook: não concluído"),
        None => tracing::warn!(
            event,
            budget_ms = LOCK_BUDGET.as_millis(),
            "ae hook: estourou o orçamento de tempo (trava ocupada?) — mudança cai pra desconhecida"
        ),
    }
    tracing::debug!(
        event,
        elapsed_ms = clock::now().duration_since(start).as_millis(),
        "ae hook: concluído"
    );
    Ok(())
}

/// Starts `ae history prune` on the session's project, if the day's
/// pruning is due, and doesn't wait for it
/// (docs/decisions/0005-historico-com-autoria.md, amendment of
/// 2026-12-23, pruning is on).
fn prune_if_due(input: &str, state_home: &Path) -> Result<(), String> {
    let payload: SessionStartPayload = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let project = ProjectId::discover(Path::new(&payload.cwd)).map_err(|e| e.to_string())?;
    let history_dir = project
        .ensure_history_dir(state_home)
        .map_err(|e| e.to_string())?;
    let is_due = ae_history::claim_daily_prune(&history_dir, ae_history::now_unix())
        .map_err(|e| e.to_string())?;
    if is_due {
        spawn_prune(project.root()).map_err(|e| format!("the history wasn't pruned: {e}"))?;
    }
    Ok(())
}

/// On its own: none of the hook's pipes, which Claude Code reads until
/// they close, and out of its process group, so that what stops the hook
/// or the agent doesn't stop it.
fn spawn_prune(root: &Path) -> io::Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(["history", "prune"])
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command.spawn().map(drop)
}

fn read_stdin() -> io::Result<String> {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input)?;
    Ok(input)
}

/// Roda `work` numa thread separada, com um limite de tempo total.
/// Nenhuma trava do histórico (`ae_history`, por dentro de
/// `Journal::flush`/`create_checkpoint`/`record_last_save`/
/// `record_pending`/`take_pending`) tem uma variante com timeout —
/// a forma mais simples de limitar o tempo total de uma chamada que
/// pode usar várias delas em sequência é isolar a chamada inteira
/// numa thread e **desistir de esperar por ela** (não de cancelá-la)
/// depois do orçamento. Isto é seguro mesmo que `work` já tenha feito
/// parte das suas escritas antes do orçamento estourar (`dispatch`
/// chama várias operações de histórico em sequência, cada uma com sua
/// própria trava) — não há nada "atômico" sendo protegido aqui, só um
/// limite de tempo total: se `ae hook` termina com a thread ainda no
/// meio da sequência, o sistema operacional a encerra junto, deixando
/// o par pre/post-tool-use incompleto; a mudança cai pra desconhecida
/// na próxima chamada, o mesmo desfecho de qualquer par incompleto
/// (ADR 0009 §5) — aceitável, mas não é "nenhuma escrita aconteceu".
fn with_time_budget<T: Send + 'static>(
    budget: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx.recv_timeout(budget).ok()
}

/// [`dispatch_with`], with no configuration, from a terminal that says
/// nothing.
#[cfg(test)]
pub(crate) fn dispatch(event: &str, input: &str, state_home: &Path) -> Result<(), String> {
    dispatch_with(event, input, state_home, None, None)
}

/// `config_dir` is where your `config.toml` is, and `terminal` where the
/// agent runs.
pub(crate) fn dispatch_with(
    event: &str,
    input: &str,
    state_home: &Path,
    config_dir: Option<&Path>,
    terminal: Option<AgentTerminal>,
) -> Result<(), String> {
    let record_event = |kind, input: &str, state_home: &Path| {
        record_event(kind, input, state_home, terminal.clone())
    };
    let kind = match event {
        "session-start" => AgentEventKind::SessionStart,
        "session-end" => AgentEventKind::SessionEnd,
        "pre-tool-use" => AgentEventKind::PreToolUse,
        "post-tool-use" => AgentEventKind::PostToolUse,
        "post-tool-use-failure" => AgentEventKind::PostToolUseFailure,
        "user-prompt-submit" => AgentEventKind::UserPromptSubmit,
        "stop" => AgentEventKind::Stop,
        "stop-failure" => AgentEventKind::StopFailure,
        "interrupt" => AgentEventKind::Interrupt,
        "permission-request" => AgentEventKind::PermissionRequest,
        "notification" => AgentEventKind::Notification,
        other => return Err(format!("evento desconhecido: {other}")),
    };
    match kind {
        // Told first: the checkpoint may take all the time there is.
        AgentEventKind::SessionStart => {
            let told = record_event(kind, input, state_home);
            session_start(input, state_home).and(told)
        }
        AgentEventKind::PreToolUse => {
            let told = record_event(kind, input, state_home);
            pre_tool_use(input, state_home).and(told)
        }
        // Told last: who hears of the edit finds it in the journal.
        AgentEventKind::PostToolUse => {
            let recorded = post_tool_use(input, state_home);
            record_event(kind, input, state_home)?;
            recorded
        }
        AgentEventKind::UserPromptSubmit => {
            let told = record_event(kind, input, state_home);
            keep_prompt(input, state_home, config_dir).and(told)
        }
        _ => record_event(kind, input, state_home),
    }
}

#[derive(Deserialize)]
struct PromptPayload {
    session_id: String,
    cwd: String,
    prompt: String,
    prompt_id: Option<String>,
    transcript_path: Option<String>,
}

/// How Claude Code's own prompts start: it sends itself one when
/// something it left running ends, through the same hook as yours and
/// with nothing else to tell them apart.
const NOT_FROM_YOU: &str = "<task-notification>";

/// Keeps what you asked, for the edits of the turn to say it
/// (`ae_history::requests_behind`). Without the text if `record_prompts`
/// is off.
fn keep_prompt(input: &str, state_home: &Path, config_dir: Option<&Path>) -> Result<(), String> {
    let payload: PromptPayload = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let project = ProjectId::discover(Path::new(&payload.cwd)).map_err(|e| e.to_string())?;
    let history_dir = project
        .ensure_history_dir(state_home)
        .map_err(|e| e.to_string())?;
    let by_itself = payload.prompt.trim_start().starts_with(NOT_FROM_YOU);
    let is_kept = !by_itself && ae_config::records_prompts(config_dir);
    let prompt = Prompt {
        ts: ae_history::now_unix(),
        agent: AGENT.to_string(),
        session: payload.session_id,
        turn: payload.prompt_id,
        text: is_kept.then_some(payload.prompt),
        by_itself,
        transcript: payload.transcript_path,
    };
    ae_history::append_prompt(&history_dir, &prompt).map_err(|e| e.to_string())
}

/// The notifications of the agent's that mean it waits for you; the
/// others (a login that worked) don't. Also the hook's matcher
/// (`hooks_install::EVENTS`).
pub(crate) const WAITING: [&str; 5] = [
    "permission_prompt",
    "idle_prompt",
    "elicitation_dialog",
    "elicitation_url_dialog",
    "agent_needs_input",
];

/// Of [`WAITING`], the one that only says the turn is over and nobody
/// answered since: nothing holds the agent.
pub(crate) const FINISHED_AND_IDLE: &str = "idle_prompt";

/// Of [`WAITING`], the one that asks to run a tool.
pub(crate) const PERMISSION: &str = "permission_prompt";

/// The part of an event ae keeps in `agent_events.jsonl`. The rest of it
/// (`message`, `error_details`, `last_assistant_message`) isn't even
/// read; `prompt` goes to a file of its own ([`keep_prompt`]).
#[derive(Deserialize)]
struct EventPayload {
    session_id: String,
    cwd: String,
    /// `StopFailure`: the kind of error.
    error: Option<String>,
    /// `Interrupt`: who made it. (`SessionStart` has a `source` too,
    /// about something else.)
    source: Option<String>,
    notification_type: Option<String>,
    /// `PermissionRequest`, and `Notification` if it says: the tool a
    /// permission is asked for.
    tool_name: Option<String>,
}

/// Appends the event to `agent_events.jsonl`, for ae to notify (ADR
/// 0009, amendment of 2026-12-23).
fn record_event(
    kind: AgentEventKind,
    input: &str,
    state_home: &Path,
    terminal: Option<AgentTerminal>,
) -> Result<(), String> {
    let payload: EventPayload = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let is_waiting = |kind: &String| WAITING.contains(&kind.as_str());
    if kind == AgentEventKind::Notification
        && !payload.notification_type.as_ref().is_some_and(is_waiting)
    {
        return Ok(());
    }
    let project = ProjectId::discover(Path::new(&payload.cwd)).map_err(|e| e.to_string())?;
    let history_dir = project
        .ensure_history_dir(state_home)
        .map_err(|e| e.to_string())?;
    let now = ae_history::now_unix();
    if kind == AgentEventKind::SessionStart {
        let _ = ae_history::drop_old_agent_events(&history_dir, now);
    }
    let asks_permission = kind == AgentEventKind::PermissionRequest
        || kind == AgentEventKind::Notification
            && payload.notification_type.as_deref() == Some(PERMISSION);
    let is_a_tools = matches!(
        kind,
        AgentEventKind::PreToolUse
            | AgentEventKind::PostToolUse
            | AgentEventKind::PostToolUseFailure
    );
    let event = AgentEvent {
        ts: now,
        agent: AGENT.to_string(),
        session: payload.session_id,
        event: kind,
        error: payload
            .error
            .filter(|_| kind == AgentEventKind::StopFailure)
            .map(only_a_name),
        by: payload
            .source
            .filter(|_| kind == AgentEventKind::Interrupt)
            .map(only_a_name),
        waits_for: payload
            .notification_type
            .filter(|_| kind == AgentEventKind::Notification)
            .map(only_a_name),
        tool: payload
            .tool_name
            .filter(|name| asks_permission && is_a_name(name)),
        terminal: terminal.filter(|_| !is_a_tools),
    };
    ae_history::append_agent_event(&history_dir, &event).map_err(|e| e.to_string())
}

/// `name` if it is a word like `rate_limit`. Anything longer would be
/// text, which is never kept.
fn only_a_name(name: String) -> String {
    if name.len() <= 40 && is_a_name(&name) {
        name
    } else {
        "unknown".to_string()
    }
}

/// A single word. An MCP tool's has its server's in it, and is long.
fn is_a_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[derive(Deserialize)]
struct SessionStartPayload {
    session_id: String,
    cwd: String,
}

#[derive(Deserialize)]
struct ToolUsePayload {
    session_id: String,
    cwd: String,
    tool_name: String,
    tool_use_id: String,
    /// The turn. Not in every version of Claude Code.
    prompt_id: Option<String>,
    #[serde(default)]
    tool_input: ToolInput,
}

#[derive(Deserialize, Default)]
struct ToolInput {
    /// O Claude Code manda `notebook_path`, não `file_path`, no
    /// `tool_input` de `NotebookEdit` — o mesmo campo lógico (o
    /// arquivo que a ferramenta toca), só com outro nome (revisão do
    /// PR "observacao 1"). Sem o alias, todo par pre/post-tool-use de
    /// `NotebookEdit` cai silenciosamente fora (nenhum dos dois ramos
    /// de `pre_tool_use`/`post_tool_use` encontra `file_path`).
    #[serde(alias = "notebook_path")]
    file_path: Option<String>,
}

/// `SessionStart`: cria o checkpoint "antes da sessão de claude-code"
/// na hora (não há um "primeiro comando" pra interceptar, diferente
/// do `ae-mcp` — ADR 0009 §5). One per session, and none when nothing
/// changed since the last session's: `ae_history::create_session_start`,
/// the rule `ae-commands` follows too (ADR 0006 §6).
fn session_start(input: &str, state_home: &Path) -> Result<(), String> {
    let payload: SessionStartPayload = serde_json::from_str(input).map_err(|e| e.to_string())?;
    let project = ProjectId::discover(Path::new(&payload.cwd)).map_err(|e| e.to_string())?;
    let history_dir = project
        .ensure_history_dir(state_home)
        .map_err(|e| e.to_string())?;

    // Pendentes órfãos (revisão do PR "observacao 1"): uma edição
    // recusada ou negada nunca dispara `PostToolUse`, então só aqui —
    // no próximo começo de sessão — alguém chega a apagá-los.
    // Melhor esforço: nunca impede o checkpoint de sessão abaixo.
    let _ = ae_history::purge_stale_pending(
        &history_dir,
        ae_history::now_unix(),
        STALE_PENDING_AFTER_SECS,
    );

    let author = Author::Ai {
        agent: AGENT.to_string(),
        session: payload.session_id,
    };

    // Checked again, under the lock, by `create_session_start`: this
    // only spares a resumed session from reading every tracked file.
    if ae_history::session_start_exists(&history_dir, &author).map_err(|e| e.to_string())? {
        return Ok(());
    }

    create_session_checkpoint(&history_dir, project.root(), author)
}

/// The checkpoint "before the session", with the tracked files as they
/// are on disk. Its time is taken before they are read: a change made
/// while they are is then never older than a checkpoint that doesn't
/// have it, and the review finds its author.
pub(crate) fn create_session_checkpoint(
    history_dir: &Path,
    project_root: &Path,
    author: Author,
) -> Result<(), String> {
    let now = ae_history::now_unix();
    let files = tracked_files_from_disk(history_dir, project_root);
    ae_history::create_session_start(history_dir, author, now, &files)
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// O conteúdo atual (em disco) de todo arquivo já rastreado — o lado
/// "antes" do checkpoint de sessão (ADR 0006 §6). `ae hook` é um
/// processo de vida curta sem buffers abertos pra consultar primeiro
/// (diferente de `ae-commands::registry::prepare_session_checkpoint`),
/// então lê sempre do disco. Um arquivo que não dá pra ler (apagado,
/// sem permissão, caminho que não existe mais) simplesmente não
/// entra — `create_checkpoint` já tolera uma lista menor que todo
/// arquivo rastreado. Uma chave que não é mais válida pra este
/// projeto (`ae_history::is_valid_project_key` — relativa, de antes
/// da chave canônica, ou de um arquivo fora da raiz) também não
/// entra: bug "chaves legadas" — sem isto, ela apareceria em todo
/// checkpoint de sessão (e, por consequência, em toda revisão) deste
/// projeto pra sempre.
fn tracked_files_from_disk(history_dir: &Path, project_root: &Path) -> Vec<(String, Vec<u8>)> {
    ae_history::list_tracked(history_dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| {
            let valid = ae_history::is_valid_project_key(project_root, &entry.path);
            if !valid {
                tracing::debug!(
                    key = %entry.path,
                    root = %project_root.display(),
                    "ae hook: chave de histórico inválida pra este projeto, ignorada no checkpoint de sessão"
                );
            }
            valid
        })
        .filter_map(|entry| {
            let content = read_tracked_content(project_root, &entry.path)?;
            Some((entry.path, content))
        })
        .collect()
}

/// Lê `path` como guardado em `originals`/`journal` — pode ser
/// absoluto (convenção do `ae --mcp`, que sempre canonicaliza) ou
/// relativo à raiz do projeto (convenção do `ae`, que ecoa o
/// argumento de linha de comando) — tenta os dois, nessa ordem.
fn read_tracked_content(project_root: &Path, path: &str) -> Option<Vec<u8>> {
    let direct = Path::new(path);
    if let Ok(content) = std::fs::read(direct) {
        return Some(content);
    }
    if direct.is_absolute() {
        return None;
    }
    std::fs::read(project_root.join(direct)).ok()
}

/// `PreToolUse`, em `Edit|Write|MultiEdit|NotebookEdit`: guarda o
/// conteúdo atual do arquivo, ligado ao `tool_use_id` desta chamada —
/// a chave de casamento com o `post-tool-use` correspondente (ADR
/// 0009 §5). Antes disso, se o conteúdo atual já divergir do último
/// estado que o ae conhecia daquele arquivo, registra essa
/// diferença como `Author::External` — nunca atribuída ao agente,
/// por definição: é o que já estava lá antes dele agir.
fn pre_tool_use(input: &str, state_home: &Path) -> Result<(), String> {
    let payload: ToolUsePayload = serde_json::from_str(input).map_err(|e| e.to_string())?;
    if !WATCHED_TOOLS.contains(&payload.tool_name.as_str()) {
        return Ok(());
    }
    let Some(file_path) = &payload.tool_input.file_path else {
        return Ok(());
    };

    let project = ProjectId::discover(Path::new(&payload.cwd)).map_err(|e| e.to_string())?;
    let history_dir = project
        .ensure_history_dir(state_home)
        .map_err(|e| e.to_string())?;

    let Some(canonical) = resolve_in_project(project.root(), Path::new(&payload.cwd), file_path)
    else {
        return Ok(()); // fora da raiz do projeto, ou caminho inválido — ignorado.
    };
    let file = canonical.display().to_string();

    let (current, existed) = match std::fs::read(&canonical) {
        Ok(bytes) => (bytes, true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => (Vec::new(), false),
        Err(err) => return Err(err.to_string()),
    };
    let Ok(current_text) = std::str::from_utf8(&current) else {
        return Ok(()); // binário — fora do que o journal (baseado em String) representa.
    };

    record_external_drift(&history_dir, &file, current_text)?;

    // Marca `file` como rastreado, com o conteúdo de antes desta
    // chamada (`None` se ainda não existia) — mesma regra que
    // `ae-commands::context::Workspace::record_change` já segue (ADR
    // 0005 §4): sem isto, um arquivo tocado só pelo hook nunca entra
    // em `originals::list`, e um checkpoint de sessão criado antes
    // dele existir não saberia desfazê-lo (jogar na lixeira) ao
    // restaurar.
    let disk_content_for_tracking: Option<&[u8]> = existed.then_some(current.as_slice());
    ae_history::ensure_tracked(&history_dir, &file, disk_content_for_tracking)
        .map_err(|e| e.to_string())?;

    ae_history::record_pending(&history_dir, &payload.tool_use_id, &file, &current)
        .map_err(|e| e.to_string())
}

/// Se `current_text` já difere do último estado conhecido de `file`
/// (o checkpoint de sessão, na primeira vez; o `post-tool-use`
/// anterior, depois), registra essa diferença no journal, antes de
/// qualquer coisa — como `Author::External`, desconhecida (ADR 0009
/// §5, caso geral). See [`record_external_change`].
fn record_external_drift(history_dir: &Path, file: &str, current_text: &str) -> Result<(), String> {
    let Some(last) = ae_history::get_last_save(history_dir, file).map_err(|e| e.to_string())?
    else {
        return Ok(()); // nunca conhecido — nada a comparar.
    };
    if last.hash == ae_history::hash_content(current_text.as_bytes()) {
        return Ok(()); // sem divergência — é o que já se esperava.
    }

    record_external_change(history_dir, file, Some(&last), current_text)?;
    // From here on, a save of yours that the hook after finds came after.
    ae_history::record_last_save(history_dir, file, current_text.as_bytes(), Author::External)
        .map_err(|e| e.to_string())
}

/// Whether what is on disk is your own save, over the agent's edit: the
/// hook before left the last save as the file was then.
fn you_saved_over(history_dir: &Path, file: &str, current: &[u8]) -> bool {
    let last = ae_history::get_last_save(history_dir, file).ok().flatten();
    last.is_some_and(|last| {
        last.author == Author::User && last.hash == ae_history::hash_content(current)
    })
}

/// `PostToolUse`, mesmo matcher: procura o registro pendente do
/// `pre-tool-use` com o mesmo `tool_use_id`. **Par encontrado**: a
/// diferença entre o conteúdo de antes (do `pre`) e o de agora é do
/// agente — grava `Author::Ai`, confirmada (bracketada por conteúdo,
/// ADR 0009 §4/§5). **Sem par**: não há "antes" com prova — cai pra
/// `Author::External`, desconhecida. Nos dois casos, chama
/// `record_last_save` com o autor de fato gravado (issue #28, pro
/// `ae` não duplicar esta mudança como `External` de novo).
fn post_tool_use(input: &str, state_home: &Path) -> Result<(), String> {
    let payload: ToolUsePayload = serde_json::from_str(input).map_err(|e| e.to_string())?;
    if !WATCHED_TOOLS.contains(&payload.tool_name.as_str()) {
        return Ok(());
    }
    let Some(file_path) = &payload.tool_input.file_path else {
        return Ok(());
    };

    let project = ProjectId::discover(Path::new(&payload.cwd)).map_err(|e| e.to_string())?;
    let history_dir = project
        .ensure_history_dir(state_home)
        .map_err(|e| e.to_string())?;

    let Some(canonical) = resolve_in_project(project.root(), Path::new(&payload.cwd), file_path)
    else {
        return Ok(());
    };
    let file = canonical.display().to_string();

    let current = match std::fs::read(&canonical) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return Err(err.to_string()),
    };
    let Ok(current_text) = std::str::from_utf8(&current) else {
        return Ok(());
    };

    // Só conta como par se o `tool_use_id` **e** o arquivo baterem —
    // defensivo contra um `tool_use_id` reaproveitado por engano pra
    // outro arquivo (não deveria acontecer, ADR 0009 §5).
    let pending =
        ae_history::read_pending(&history_dir, &payload.tool_use_id).map_err(|e| e.to_string())?;
    let recorded = record_edit(
        &history_dir,
        &file,
        &current,
        current_text,
        pending,
        &payload,
    );
    // Last, whatever happened: until then ae waits for whose the edit is.
    ae_history::take_pending(&history_dir, &payload.tool_use_id).map_err(|e| e.to_string())?;
    recorded
}

/// Journals the edit that left `current` in `file`, and whose it is.
fn record_edit(
    history_dir: &Path,
    file: &str,
    current: &[u8],
    current_text: &str,
    pending: Option<ae_history::PendingEdit>,
    payload: &ToolUsePayload,
) -> Result<(), String> {
    let author = match pending.filter(|pending| pending.file == file) {
        // Nothing changed: the last save is still whose it was.
        Some(pending) if pending.content_hash == ae_history::hash_content(current) => {
            return Ok(());
        }
        Some(_) if you_saved_over(history_dir, file, current) => return Ok(()),
        Some(pending) => {
            record_confirmed_edit(history_dir, file, &pending, current_text, payload)?;
            Author::Ai {
                agent: AGENT.to_string(),
                session: payload.session_id.clone(),
            }
        }
        None => {
            record_unpaired_edit(history_dir, file, current_text)?;
            Author::External
        }
    };

    ae_history::record_last_save(history_dir, file, current, author).map_err(|e| e.to_string())
}

fn record_confirmed_edit(
    history_dir: &Path,
    file: &str,
    pending: &ae_history::PendingEdit,
    current_text: &str,
    payload: &ToolUsePayload,
) -> Result<(), String> {
    let before =
        ae_history::read_object(history_dir, &pending.content_hash).map_err(|e| e.to_string())?;
    let before_text = String::from_utf8_lossy(&before).into_owned();
    if before_text == current_text {
        return Ok(()); // nada mudou de fato — sem entrada a gravar.
    }

    let author = Author::Ai {
        agent: AGENT.to_string(),
        session: payload.session_id.clone(),
    };
    let tool_use = ToolUse {
        id: payload.tool_use_id.clone(),
        turn: payload.prompt_id.clone(),
    };
    record_diff(
        history_dir,
        author,
        tool_use,
        file,
        &before_text,
        current_text,
    )
}

fn record_unpaired_edit(history_dir: &Path, file: &str, current_text: &str) -> Result<(), String> {
    // Sem par, não há conteúdo de antes conhecido (ADR 0009 §5) — se
    // `file` nunca foi rastreado por nenhuma chamada anterior,
    // rastreia agora com o que há: o conteúdo **depois** da edição
    // (o único que se tem), em vez de deixar o arquivo pra sempre de
    // fora de `originals::list` (o que o tornaria irrecuperável por
    // qualquer checkpoint futuro). Sem efeito se já estava rastreado.
    ae_history::ensure_tracked(history_dir, file, Some(current_text.as_bytes()))
        .map_err(|e| e.to_string())?;

    let last = ae_history::get_last_save(history_dir, file).map_err(|e| e.to_string())?;
    let already_known = last
        .as_ref()
        .map(|l| l.hash == ae_history::hash_content(current_text.as_bytes()))
        .unwrap_or(false);
    if already_known {
        return Ok(());
    }

    record_external_change(history_dir, file, last.as_ref(), current_text)
}

/// Journals what changed in `file` since its last save as external: each
/// place that changed on its own, so that what the agent edits between
/// two of them stays its own. Without the text of that save (none known,
/// or one that is only a hash), the whole file, as if it were new.
fn record_external_change(
    history_dir: &Path,
    file: &str,
    last: Option<&ae_history::LastSave>,
    current_text: &str,
) -> Result<(), String> {
    let before = last
        .and_then(|last| ae_history::read_object(history_dir, &last.hash).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_default();

    let mut journal = ae_history::Journal::open(history_dir).map_err(|e| e.to_string())?;
    let now = ae_history::now_unix();
    let mut lines = current_text.split_inclusive('\n');
    let (mut line, mut start) = (1, 0);
    for hunk in ae_history::text_hunks_within(&before, current_text, DIFF_LIMIT) {
        // Where the hunk starts, with the ones before it already applied.
        let skipped = lines.by_ref().take(hunk.new_start_line - line);
        start += skipped.map(|line| line.chars().count()).sum::<usize>();
        line = hunk.new_start_line;

        let (from, to, removed, inserted) = trim_common_range(&hunk.old_text, &hunk.new_text);
        journal
            .record(
                now,
                Author::External,
                "external-change",
                file,
                start + from,
                start + to,
                removed,
                inserted,
            )
            .map_err(|e| e.to_string())?;
    }
    journal.flush(now).map_err(|e| e.to_string())
}

/// Grava uma entrada de journal pra `file` com só o trecho que de fato
/// mudou entre `before_text` e `after_text` — journal enxuto (revisão
/// do PR "observacao 1"): sem isto, toda edição confirmada do hook
/// gravava o arquivo inteiro duas vezes (antes e depois), mesmo quando
/// só uma palavra mudou. `trim_common_range` faz o corte; usado tanto
/// aqui quanto em [`record_external_change`].
fn record_diff(
    history_dir: &Path,
    author: Author,
    tool_use: ToolUse,
    file: &str,
    before_text: &str,
    after_text: &str,
) -> Result<(), String> {
    let (from, to, removed, inserted) = trim_common_range(before_text, after_text);
    let mut journal = ae_history::Journal::open(history_dir).map_err(|e| e.to_string())?;
    let change = GroupedChange {
        from,
        to,
        removed,
        inserted,
    };
    journal
        .record_tool_use(ae_history::now_unix(), author, file, change, tool_use)
        .map_err(|e| e.to_string())
}

/// A faixa mínima que mudou entre `before` e `after`, cortando só em
/// limites de linha — revisão do PR "revisao-dogfood": cortar por
/// **caractere** (a versão anterior desta função) é enganoso quando
/// duas linhas diferentes começam com o mesmo texto. Exemplo real
/// (observado no PR #44): duas linhas são removidas por inteiro, e a
/// linha seguinte (que fica) começa com a mesma indentação + `let `
/// que a primeira linha removida. Comparando `before`/`after` char a
/// char desde o início, o prefixo comum "engana" e avança até o meio
/// da primeira linha removida (onde o texto das duas linhas
/// finalmente diverge), em vez de parar no início dela — o `from`
/// gravado cai dentro da linha, não na borda real da remoção. Um
/// trecho da revisão que é "só remoção" vira um ponto bem no início
/// da linha removida (`ae_history::review::ranges_intersect`); como
/// esse ponto fica **antes** do `from` inflado, `attribute_hunk` não
/// encontra nenhuma entrada do journal cobrindo-o, e o trecho aparece
/// como "autoria desconhecida" mesmo com a edição confirmada do
/// agente.
///
/// A correção: o prefixo/sufixo comum só pode crescer em **linhas
/// inteiras** iguais (comparando `before_lines[i]` com
/// `after_lines[i]`, do início e do fim) — nunca parar no meio de uma
/// linha por coincidência de texto com outra linha. Dentro do miolo
/// que sobra, se der pra identificar sem ambiguidade uma única linha
/// que mudou dos dois lados (`before`/`after` têm exatamente uma
/// linha no meio cada), ainda vale refinar por caractere dentro
/// *dela* — é o caso comum de uma edição pontual numa única linha
/// (ex.: `"v1"` -> `"v1-ai"`), onde não há outra linha pra confundir o
/// corte. `from`/`to` continuam contando posições de caractere em
/// `before`, a mesma convenção de `ae_text::TextChange`/
/// `Journal::record` pra toda edição do usuário (ADR 0005 §1).
/// Reconstruir `after` a partir disto é sempre:
/// `before[..from] + inserido + before[to..]`.
fn trim_common_range(before: &str, after: &str) -> (usize, usize, String, String) {
    let before_chars: Vec<char> = before.chars().collect();
    let after_chars: Vec<char> = after.chars().collect();

    let before_lines = line_ranges(&before_chars);
    let after_lines = line_ranges(&after_chars);

    let max_common_lines = before_lines.len().min(after_lines.len());
    let mut prefix_lines = 0;
    while prefix_lines < max_common_lines
        && before_chars[before_lines[prefix_lines].0..before_lines[prefix_lines].1]
            == after_chars[after_lines[prefix_lines].0..after_lines[prefix_lines].1]
    {
        prefix_lines += 1;
    }

    let max_suffix_lines = max_common_lines - prefix_lines;
    let mut suffix_lines = 0;
    while suffix_lines < max_suffix_lines {
        let b = before_lines[before_lines.len() - 1 - suffix_lines];
        let a = after_lines[after_lines.len() - 1 - suffix_lines];
        if before_chars[b.0..b.1] == after_chars[a.0..a.1] {
            suffix_lines += 1;
        } else {
            break;
        }
    }

    let from = if prefix_lines < before_lines.len() {
        before_lines[prefix_lines].0
    } else {
        before_chars.len()
    };
    let to = if suffix_lines > 0 {
        before_lines[before_lines.len() - suffix_lines].0
    } else {
        before_chars.len()
    };
    let after_from = if prefix_lines < after_lines.len() {
        after_lines[prefix_lines].0
    } else {
        after_chars.len()
    };
    let after_to = if suffix_lines > 0 {
        after_lines[after_lines.len() - suffix_lines].0
    } else {
        after_chars.len()
    };

    let removed: String = before_chars[from..to].iter().collect();
    let inserted: String = after_chars[after_from..after_to].iter().collect();

    let before_mid_lines = before_lines.len() - prefix_lines - suffix_lines;
    let after_mid_lines = after_lines.len() - prefix_lines - suffix_lines;
    if before_mid_lines == 1 && after_mid_lines == 1 {
        // Exatamente uma linha muda dos dois lados — sem ambiguidade
        // de outra linha por perto, então refinar por caractere
        // dentro dela só aumenta a precisão (nunca reintroduz o bug).
        let (rel_from, rel_to, refined_removed, refined_inserted) =
            trim_common_range_within_line(&removed, &inserted);
        return (
            from + rel_from,
            from + rel_to,
            refined_removed,
            refined_inserted,
        );
    }

    (from, to, removed, inserted)
}

/// Os limites `(start, end)` de cada linha de `chars`, em posições de
/// caractere — `end` inclui o `\n` final da linha, exceto na última
/// linha se o texto não terminar com um (igual a `str::split_inclusive`,
/// mas em índices de caractere já contados, não em sub-slices). Texto
/// vazio devolve nenhuma linha.
fn line_ranges(chars: &[char]) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for (i, &c) in chars.iter().enumerate() {
        if c == '\n' {
            ranges.push((start, i + 1));
            start = i + 1;
        }
    }
    if start < chars.len() {
        ranges.push((start, chars.len()));
    }
    ranges
}

/// O corte por caractere original — usado só dentro do miolo de uma
/// única linha (ver [`trim_common_range`]), onde não há outra linha
/// por perto que possa coincidir no prefixo/sufixo por acidente.
fn trim_common_range_within_line(before: &str, after: &str) -> (usize, usize, String, String) {
    let before: Vec<char> = before.chars().collect();
    let after: Vec<char> = after.chars().collect();

    let max_common = before.len().min(after.len());
    let mut prefix = 0;
    while prefix < max_common && before[prefix] == after[prefix] {
        prefix += 1;
    }

    let max_suffix = max_common - prefix;
    let mut suffix = 0;
    while suffix < max_suffix
        && before[before.len() - 1 - suffix] == after[after.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let from = prefix;
    let to = before.len() - suffix;
    let removed: String = before[from..to].iter().collect();
    let inserted: String = after[prefix..after.len() - suffix].iter().collect();
    (from, to, removed, inserted)
}

/// Resolve `file_path` (absoluto, ou relativo a `cwd`) pro caminho
/// canônico, e confere que o resultado continua dentro da raiz do
/// projeto — "caminhos fora da raiz do projeto são ignorados" (ADR
/// 0009 §5). `None` nesse caso, ou se o caminho não puder ser
/// resolvido (nenhum ancestral existente). `ae_history::canonicalize_lenient`
/// (tolerante a um caminho que ainda não existe — o `Write` de um
/// arquivo novo) é a mesma usada pelo `ae` pra chave de
/// histórico de um buffer (`app::history_key`, revisão do PR
/// "observacao 1") — as duas precisam concordar, senão uma edição do
/// hook e uma mudança externa detectada pelo `ae` pro mesmo
/// arquivo acabam em journals com chaves diferentes.
fn resolve_in_project(project_root: &Path, cwd: &Path, file_path: &str) -> Option<PathBuf> {
    let candidate = Path::new(file_path);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        cwd.join(candidate)
    };
    let canonical_root = project_root.canonicalize().ok()?;
    let canonical = ae_history::canonicalize_lenient(&joined).ok()?;
    canonical.starts_with(&canonical_root).then_some(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn an_edit_made_while_the_session_checkpoint_reads_keeps_its_author() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let history_dir = root.join(".history");
        std::fs::create_dir_all(&history_dir).unwrap();
        let file = crate::test_files::edited_while_read(&root, &history_dir);

        let session = Author::Ai {
            agent: AGENT.to_string(),
            session: "s1".to_string(),
        };
        create_session_checkpoint(&history_dir, &root, session).unwrap();
        crate::test_files::assert_the_edit_has_its_author(&history_dir, &file);
    }

    /// `before[..from] + inserido + before[to..]` deve sempre
    /// reconstruir `after` de volta — a propriedade que o journal
    /// enxuto depende de preservar.
    fn assert_reconstructs(before: &str, after: &str) {
        let (from, to, removed, inserted) = trim_common_range(before, after);
        let before_chars: Vec<char> = before.chars().collect();
        assert_eq!(
            before_chars[from..to].iter().collect::<String>(),
            removed,
            "removed deveria bater com before[from..to]"
        );
        let mut reconstructed: String = before_chars[..from].iter().collect();
        reconstructed.push_str(&inserted);
        reconstructed.push_str(&before_chars[to..].iter().collect::<String>());
        assert_eq!(
            reconstructed, after,
            "before[..from] + inserido + before[to..] != after"
        );
    }

    #[test]
    fn corta_prefixo_e_sufixo_comuns() {
        let (from, to, removed, inserted) = trim_common_range("v1", "v1-ai");
        assert_eq!((from, to), (2, 2));
        assert_eq!(removed, "");
        assert_eq!(inserted, "-ai");
        assert_reconstructs("v1", "v1-ai");
    }

    #[test]
    fn sem_nada_em_comum_grava_tudo() {
        let (from, to, removed, inserted) = trim_common_range("v1-usuario", "v2-ai");
        assert_eq!((from, to), (1, 10));
        assert_eq!(removed, "1-usuario");
        assert_eq!(inserted, "2-ai");
        assert_reconstructs("v1-usuario", "v2-ai");
    }

    #[test]
    fn antes_vazio_insere_tudo_sem_cortar_nada() {
        let (from, to, removed, inserted) = trim_common_range("", "conteudo novo");
        assert_eq!((from, to), (0, 0));
        assert_eq!(removed, "");
        assert_eq!(inserted, "conteudo novo");
        assert_reconstructs("", "conteudo novo");
    }

    #[test]
    fn textos_iguais_nao_sobra_nada() {
        let (from, to, removed, inserted) = trim_common_range("igual", "igual");
        assert_eq!((from, to), (5, 5));
        assert_eq!(removed, "");
        assert_eq!(inserted, "");
        assert_reconstructs("igual", "igual");
    }

    #[test]
    fn multibyte_conta_em_caracteres_nao_em_bytes() {
        // "café 🦀 " é o prefixo comum; o "o" final de "velho"/"novo"
        // é sufixo comum — só "velh"/"nov" sobra no meio.
        let (from, to, removed, inserted) = trim_common_range("café 🦀 velho", "café 🦀 novo");
        assert_eq!(removed, "velh");
        assert_eq!(inserted, "nov");
        assert_eq!(from, to - removed.chars().count());
        assert_reconstructs("café 🦀 velho", "café 🦀 novo");
    }

    /// Teste de regressão do bug "autoria desconhecida em trecho só
    /// de remoção" (dogfood da revisão, PR #44): duas linhas
    /// removidas, seguidas (depois de uma linha que não muda, só pra
    /// separar os dois trechos da revisão) de uma linha alterada que
    /// começa com o mesmo texto ("    let ") de uma das linhas
    /// removidas. O corte por caractere antigo avançava o prefixo
    /// comum até o meio da primeira linha removida; `from` precisa
    /// cair exatamente no início dela — a borda real da remoção, não
    /// um ponto arbitrário no meio do texto.
    #[test]
    fn remocao_de_linhas_nao_corta_no_meio_por_coincidencia_de_prefixo() {
        let before = "contexto\n\
                       \x20\x20\x20\x20let expected_value = compute();\n\
                       \x20\x20\x20\x20let outro = outro_valor();\n\
                       \x20\x20\x20\x20let meio_sem_mudanca = 1;\n\
                       \x20\x20\x20\x20let path_confere = check_path();\n\
                       fim\n";
        let after = "contexto\n\
                      \x20\x20\x20\x20let meio_sem_mudanca = 1;\n\
                      \x20\x20\x20\x20let path_valido = check_path_novo();\n\
                      fim\n";
        let (from, to, removed, inserted) = trim_common_range(before, after);

        let start_of_removed_line = before.find("    let expected_value").unwrap();
        assert_eq!(
            from, start_of_removed_line,
            "from deveria cair no início da primeira linha removida, não no meio dela"
        );
        assert!(
            removed.starts_with("    let expected_value"),
            "removed deveria começar na linha inteira, não no meio: {removed:?}"
        );
        assert_eq!(to, before.len() - "fim\n".len());
        assert_eq!(
            inserted,
            "    let meio_sem_mudanca = 1;\n    let path_valido = check_path_novo();\n"
        );
        assert_reconstructs(before, after);
    }
}

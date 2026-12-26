//! `ae hook <evento>` roda o binário de verdade sobre stdio — ADR
//! 0009-integracao-por-observacao.md §4/§5. Cobre o desenho ponta a
//! ponta: autoria confirmada via o par pre/post-tool-use, o
//! checkpoint de sessão, e "falhar aberto e rápido" (JSON inválido,
//! projeto não identificável, trava ocupada — sempre código 0, nada
//! atribuído ao agente).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use ae_history::clock;
use ae_history::{Author, Evidence};
use serde_json::{Value, json};

/// Already pruned today: a session start leaves no process running after
/// the test.
fn history_dir_for(project_dir: &Path, state_home: &Path) -> PathBuf {
    let history_dir = unpruned_history_dir_for(project_dir, state_home);
    assert!(ae_history::claim_daily_prune(&history_dir, ae_history::now_unix()).unwrap());
    history_dir
}

fn unpruned_history_dir_for(project_dir: &Path, state_home: &Path) -> PathBuf {
    let canonical = project_dir.canonicalize().expect("canonicalizar projeto");
    let project = ae_history::ProjectId::discover(&canonical).expect("descobrir projeto");
    project
        .ensure_history_dir(state_home)
        .expect("pasta de histórico")
}

/// A string de arquivo como `ae hook` grava no journal — caminho
/// canônico absoluto, mesma convenção de `ae-commands::context::Workspace::resolve`
/// (ADR 0009, revisão do PR). `name` não precisa existir ainda no
/// disco; só a pasta do projeto precisa.
fn canonical_file(project_dir: &Path, name: &str) -> String {
    project_dir
        .canonicalize()
        .expect("canonicalizar projeto")
        .join(name)
        .display()
        .to_string()
}

struct HookRun {
    status: std::process::ExitStatus,
    stdout: String,
    stderr: String,
}

fn run_hook_raw(event: &str, project_dir: &Path, state_home: &Path, body: &str) -> HookRun {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ae"))
        .arg("hook")
        .arg(event)
        .current_dir(project_dir)
        .env("XDG_STATE_HOME", state_home)
        .env("XDG_CONFIG_HOME", state_home.join("config"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("iniciar ae hook");
    child
        .stdin
        .take()
        .expect("stdin do processo")
        .write_all(body.as_bytes())
        .expect("escrever payload");
    let output = child.wait_with_output().expect("esperar ae hook");
    HookRun {
        status: output.status,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn run_hook(event: &str, project_dir: &Path, state_home: &Path, payload: &Value) -> HookRun {
    run_hook_raw(event, project_dir, state_home, &payload.to_string())
}

fn ai(session: &str) -> Author {
    Author::Ai {
        agent: "claude-code".to_string(),
        session: session.to_string(),
    }
}

fn tool_use_payload(project_dir: &Path, tool_name: &str, tool_use_id: &str, file: &str) -> Value {
    json!({
        "session_id": "s1",
        "cwd": project_dir.display().to_string(),
        "tool_name": tool_name,
        "tool_use_id": tool_use_id,
        "tool_input": { "file_path": file },
    })
}

#[test]
fn sessao_completa_gera_autoria_confirmada_e_um_checkpoint_de_sessao() {
    let project_dir = tempfile::tempdir().expect("diretório temporário");
    let state_home = tempfile::tempdir().expect("diretório temporário");
    let history_dir = history_dir_for(project_dir.path(), state_home.path());
    let file = canonical_file(project_dir.path(), "a.txt");

    let start_payload = json!({
        "session_id": "s1",
        "cwd": project_dir.path().display().to_string(),
    });
    let r = run_hook(
        "session-start",
        project_dir.path(),
        state_home.path(),
        &start_payload,
    );
    assert!(r.status.success());
    assert!(r.stdout.is_empty(), "nada deveria ir pro stdout");

    let checkpoints = ae_history::list_checkpoints(&history_dir).unwrap();
    assert_eq!(checkpoints.len(), 1);
    assert!(checkpoints[0].automatic);
    assert_eq!(checkpoints[0].author, ai("s1"));

    let payload = tool_use_payload(project_dir.path(), "Write", "t1", "a.txt");
    let r = run_hook(
        "pre-tool-use",
        project_dir.path(),
        state_home.path(),
        &payload,
    );
    assert!(r.status.success());

    std::fs::write(project_dir.path().join("a.txt"), "ola mundo").unwrap();

    let r = run_hook(
        "post-tool-use",
        project_dir.path(),
        state_home.path(),
        &payload,
    );
    assert!(r.status.success());
    assert!(r.stdout.is_empty());

    let entries = ae_history::file_history(&history_dir, &file).unwrap();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].author, ai("s1"));
    assert_eq!(entries[0].evidence, Evidence::Confirmed);
    assert_eq!(entries[0].inserted, "ola mundo");

    // idempotente: uma segunda SessionStart da mesma sessão não cria
    // outro checkpoint (ADR 0009 §5).
    let r = run_hook(
        "session-start",
        project_dir.path(),
        state_home.path(),
        &start_payload,
    );
    assert!(r.status.success());
    assert_eq!(ae_history::list_checkpoints(&history_dir).unwrap().len(), 1);
}

/// Checkpoints 101 to 100 + `count`, automatic.
fn automatic_checkpoints(history_dir: &Path, count: u64) {
    for ts in 101..=100 + count {
        ae_history::create_checkpoint(history_dir, "cp", Author::User, ts, true, &[]).unwrap();
    }
}

/// Tries `done` until it gives something, for 10 seconds.
fn wait_for<T>(what: &str, done: impl Fn() -> Option<T>) -> T {
    let start = clock::now();
    loop {
        if let Some(value) = done() {
            return value;
        }
        assert!(
            clock::now().duration_since(start) < Duration::from_secs(10),
            "no {what}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn start_session(project_dir: &Path, state_home: &Path, session: &str) {
    let payload = json!({ "session_id": session, "cwd": project_dir });
    let run = run_hook("session-start", project_dir, state_home, &payload);
    assert!(run.status.success());
    assert_eq!(run.stdout, "");
}

#[test]
fn a_session_start_has_the_history_pruned_once_a_day() {
    let project_dir = tempfile::tempdir().expect("temp directory");
    let state_home = tempfile::tempdir().expect("temp directory");
    let history_dir = unpruned_history_dir_for(project_dir.path(), state_home.path());
    let start = |session| start_session(project_dir.path(), state_home.path(), session);
    let count = || ae_history::list_checkpoints(&history_dir).unwrap().len();
    let most = ae_history::MAX_AUTOMATIC_CHECKPOINTS;

    automatic_checkpoints(&history_dir, 30);
    start("s1");
    let report = wait_for("pruning", || ae_history::last_prune(&history_dir)?.report);
    assert_eq!(report.removed_checkpoints.len(), 11);
    assert_eq!(count(), most);
    let kept = ae_history::list_checkpoints(&history_dir).unwrap();
    assert_eq!(kept.last().unwrap().author, ai("s1"), "the session's own");

    let first = ae_history::last_prune(&history_dir);
    automatic_checkpoints(&history_dir, 5);
    start("s2");
    assert_eq!(ae_history::last_prune(&history_dir), first, "none started");
    assert_eq!(count(), most + 5);
}

/// The pruning is held at the journal, a pipe nobody writes to: the hook
/// is done, its pipes closed, while it still runs.
#[cfg(unix)]
#[test]
fn a_session_start_returns_without_waiting_for_the_pruning() {
    use std::os::unix::fs::OpenOptionsExt as _;

    let project_dir = tempfile::tempdir().expect("temp directory");
    let state_home = tempfile::tempdir().expect("temp directory");
    let history_dir = unpruned_history_dir_for(project_dir.path(), state_home.path());
    let journal = ae_history::journal_path(&history_dir);
    let made = Command::new("mkfifo").arg(&journal).status().unwrap();
    assert!(made.success());

    // Reads the hook's stdout and stderr to the end, as Claude Code does.
    start_session(project_dir.path(), state_home.path(), "s1");
    let is_done = || ae_history::last_prune(&history_dir).unwrap().report;
    assert_eq!(is_done(), None, "claimed, and not done");
    // Had it waited, it would have run out of its 500 ms, and say so.
    let log = std::fs::read_to_string(state_home.path().join("ae/ae.log")).unwrap();
    assert!(!log.contains("budget_ms"), "{log}");

    // Opens only once the pruning is there, reading.
    let writer = wait_for("pruning at the journal", || {
        std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&journal)
            .ok()
    });
    assert_eq!(is_done(), None, "still running");
    std::fs::remove_file(&journal).unwrap();
    std::fs::write(&journal, "").unwrap();
    drop(writer);
    wait_for("end of the pruning", is_done);
}

/// The agent opened twice in a row with nothing changed in between (two
/// accounts sharing the project's hooks): two sessions, one checkpoint.
/// The second session then edits and is compacted, which fires
/// `SessionStart` again with its id: still no checkpoint mid-session.
#[test]
fn a_second_session_with_nothing_changed_shares_the_checkpoint() {
    let project_dir = tempfile::tempdir().expect("temporary directory");
    let state_home = tempfile::tempdir().expect("temporary directory");
    let history_dir = history_dir_for(project_dir.path(), state_home.path());
    let file = canonical_file(project_dir.path(), "a.txt");
    std::fs::write(project_dir.path().join("a.txt"), "before").unwrap();
    ae_history::ensure_tracked(&history_dir, &file, Some(b"before")).expect("track");

    let start = |session: &str| {
        let payload = json!({
            "session_id": session,
            "cwd": project_dir.path().display().to_string(),
        });
        let run = run_hook(
            "session-start",
            project_dir.path(),
            state_home.path(),
            &payload,
        );
        assert!(run.status.success());
        ae_history::list_checkpoints(&history_dir).unwrap()
    };
    assert_eq!(start("account-1").len(), 1);
    let shared = start("account-2");
    assert_eq!(shared.len(), 1, "{shared:?}");
    assert_eq!(shared[0].also_before, [ai("account-2")]);

    std::fs::write(project_dir.path().join("a.txt"), "after").unwrap();
    assert_eq!(start("account-2").len(), 1);
    assert_eq!(start("account-3").len(), 2, "something changed");
}

/// Bug "chaves legadas": uma chave relativa (de antes da chave
/// canônica) e uma absoluta de outro projeto, já em `originals/`
/// antes desta sessão existir, não deveriam entrar no checkpoint de
/// sessão que `session-start` cria — ele copia todo
/// `originals::list`; sem o filtro (`ae_history::is_valid_project_key`),
/// as duas apareceriam nesse checkpoint (e em toda revisão) pra
/// sempre, mesmo não tendo nada a ver com este projeto.
#[test]
fn session_start_ignora_chaves_legadas_invalidas_no_checkpoint() {
    let project_dir = tempfile::tempdir().expect("diretório temporário");
    let state_home = tempfile::tempdir().expect("diretório temporário");
    let history_dir = history_dir_for(project_dir.path(), state_home.path());

    ae_history::ensure_tracked(&history_dir, "legado.rs", None).expect("rastrear legado");
    ae_history::ensure_tracked(
        &history_dir,
        "/tmp/outro-projeto/sample.txt",
        Some(b"outro"),
    )
    .expect("rastrear fora da raiz");

    let start_payload = json!({
        "session_id": "s1",
        "cwd": project_dir.path().display().to_string(),
    });
    let r = run_hook(
        "session-start",
        project_dir.path(),
        state_home.path(),
        &start_payload,
    );
    assert!(r.status.success());

    let checkpoints = ae_history::list_checkpoints(&history_dir).unwrap();
    assert_eq!(checkpoints.len(), 1);
    let paths: Vec<&str> = checkpoints[0]
        .files
        .iter()
        .map(|f| f.path.as_str())
        .collect();
    assert!(
        !paths.contains(&"legado.rs") && !paths.contains(&"/tmp/outro-projeto/sample.txt"),
        "chaves inválidas não deveriam entrar no checkpoint de sessão: {paths:?}"
    );
}

#[test]
fn edicao_do_usuario_entre_duas_edicoes_do_agente_fica_com_o_usuario_ou_desconhecida() {
    let project_dir = tempfile::tempdir().expect("diretório temporário");
    let state_home = tempfile::tempdir().expect("diretório temporário");
    let history_dir = history_dir_for(project_dir.path(), state_home.path());
    let file_name = "a.txt";
    let file = canonical_file(project_dir.path(), file_name);

    std::fs::write(project_dir.path().join(file_name), "v1").unwrap();
    let t1 = tool_use_payload(project_dir.path(), "Edit", "t1", file_name);
    assert!(
        run_hook("pre-tool-use", project_dir.path(), state_home.path(), &t1)
            .status
            .success()
    );
    std::fs::write(project_dir.path().join(file_name), "v1-ai").unwrap();
    assert!(
        run_hook("post-tool-use", project_dir.path(), state_home.path(), &t1)
            .status
            .success()
    );

    // O usuário edita por fora — direto no disco, sem passar por
    // nenhum hook (o mesmo que `sed`/um editor externo fariam).
    std::fs::write(project_dir.path().join(file_name), "v1-usuario").unwrap();

    let t2 = tool_use_payload(project_dir.path(), "Edit", "t2", file_name);
    assert!(
        run_hook("pre-tool-use", project_dir.path(), state_home.path(), &t2)
            .status
            .success()
    );
    std::fs::write(project_dir.path().join(file_name), "v2-ai").unwrap();
    assert!(
        run_hook("post-tool-use", project_dir.path(), state_home.path(), &t2)
            .status
            .success()
    );

    let entries = ae_history::file_history(&history_dir, &file).unwrap();
    assert_eq!(entries.len(), 3, "{entries:?}");

    assert_eq!(entries[0].author, ai("s1"));
    assert_eq!(entries[0].evidence, Evidence::Confirmed);
    // Journal enxuto (revisão do PR "observacao 1"): "v1" -> "v1-ai"
    // só acrescenta "-ai" no fim — nada removido, nada do prefixo
    // comum repetido.
    assert_eq!(entries[0].removed, "");
    assert_eq!(entries[0].inserted, "-ai");

    assert!(
        !matches!(entries[1].author, Author::Ai { .. }),
        "a edição do usuário nunca deveria cair pro agente: {:?}",
        entries[1]
    );
    assert_eq!(
        entries[1].author,
        Author::External,
        "implementação atual: cai pro caso geral (desconhecida), não pro caso \
         específico de autoria de usuário (ADR 0009 §5) — a ADR permite os dois"
    );
    assert_eq!(entries[1].evidence, Evidence::Unknown);

    assert_eq!(entries[2].author, ai("s1"));
    assert_eq!(entries[2].evidence, Evidence::Confirmed);
    // "v1-usuario" -> "v2-ai": só o "v" do começo é comum, nada no fim.
    assert_eq!(entries[2].removed, "1-usuario");
    assert_eq!(entries[2].inserted, "2-ai");
}

/// Teste de regressão do dogfood da revisão (achado 1, visto no PR
/// #44): o agente remove duas linhas e altera uma terceira que
/// começa com o mesmo texto de uma das removidas — um caso real de
/// `hooks_install.rs:217`, reduzido. Antes da correção de
/// `trim_common_range` (cortar só em limites de linha), a entrada do
/// journal gravava um `from` no meio da primeira linha removida; os
/// dois trechos que a revisão mostraria pra esta edição (a remoção
/// pura das duas linhas, e a linha alterada) caíam fora da entrada e
/// apareciam como "autoria desconhecida". Monta os mesmos dois
/// trechos que `App::gather_review_hunks` montaria
/// (`ae_history::text_hunks` + `ae_history::attribute_hunk`) e
/// confere que os dois saem atribuídos ao agente, confirmados.
#[test]
fn remocao_de_linhas_e_alteracao_com_mesmo_prefixo_saem_como_ia_confirmada_na_revisao() {
    let project_dir = tempfile::tempdir().expect("diretório temporário");
    let state_home = tempfile::tempdir().expect("diretório temporário");
    let history_dir = history_dir_for(project_dir.path(), state_home.path());
    let file_name = "hooks_install.rs";
    let file = canonical_file(project_dir.path(), file_name);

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

    std::fs::write(project_dir.path().join(file_name), before).unwrap();
    let payload = tool_use_payload(project_dir.path(), "Edit", "t1", file_name);
    assert!(
        run_hook(
            "pre-tool-use",
            project_dir.path(),
            state_home.path(),
            &payload
        )
        .status
        .success()
    );
    std::fs::write(project_dir.path().join(file_name), after).unwrap();
    assert!(
        run_hook(
            "post-tool-use",
            project_dir.path(),
            state_home.path(),
            &payload
        )
        .status
        .success()
    );

    let entries = ae_history::file_history(&history_dir, &file).unwrap();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].author, ai("s1"));
    assert_eq!(entries[0].evidence, Evidence::Confirmed);

    // Os mesmos dois trechos que `App::gather_review_hunks` montaria
    // pra esta edição: um de remoção pura (as duas primeiras linhas),
    // outro de uma linha alterada (separados pela linha sem mudança,
    // que não aparece num trecho).
    let hunks = ae_history::text_hunks(before, after);
    assert_eq!(hunks.len(), 2, "{hunks:?}");
    assert!(
        hunks[0].new_text.is_empty(),
        "primeiro trecho deveria ser a remoção pura das duas linhas: {hunks:?}"
    );
    assert!(
        !hunks[1].old_text.is_empty() && !hunks[1].new_text.is_empty(),
        "segundo trecho deveria ser a linha alterada, não removida nem inserida: {hunks:?}"
    );

    for hunk in &hunks {
        let range_start = char_offset_of_line(after, hunk.new_start_line);
        let range_end = range_start + hunk.new_text.chars().count();
        let authors =
            ae_history::attribute_hunk(&history_dir, &file, 0, (range_start, range_end)).unwrap();
        assert_eq!(
            authors,
            vec![ai("s1")],
            "trecho {hunk:?} deveria sair como IA confirmada, não desconhecida/mista"
        );
    }
}

/// O deslocamento (em caracteres) do início da linha `line`
/// (1-indexada) dentro de `text` — mesmo cálculo de
/// `app::char_offset_of_line`, usado pra montar os trechos da
/// revisão.
fn char_offset_of_line(text: &str, line: usize) -> usize {
    text.split_inclusive('\n')
        .take(line.saturating_sub(1))
        .map(|l| l.chars().count())
        .sum()
}

#[test]
fn post_sem_pre_gera_desconhecida() {
    let project_dir = tempfile::tempdir().expect("diretório temporário");
    let state_home = tempfile::tempdir().expect("diretório temporário");
    let history_dir = history_dir_for(project_dir.path(), state_home.path());
    let file_name = "orfao.txt";
    let file = canonical_file(project_dir.path(), file_name);

    std::fs::write(project_dir.path().join(file_name), "sem pre").unwrap();
    let payload = tool_use_payload(project_dir.path(), "Write", "orfao", file_name);
    let r = run_hook(
        "post-tool-use",
        project_dir.path(),
        state_home.path(),
        &payload,
    );
    assert!(r.status.success());
    assert!(r.stdout.is_empty());

    let entries = ae_history::file_history(&history_dir, &file).unwrap();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].author, Author::External);
    assert_eq!(entries[0].evidence, Evidence::Unknown);

    // issue #28, mesmo sem confirmação: o ae não deveria
    // duplicar esta mudança como `External` de novo — ver o teste
    // `o_ae_nao_duplicaria_uma_edicao_ja_registrada_pelo_hook`.
    let last = ae_history::get_last_save(&history_dir, &file)
        .unwrap()
        .unwrap();
    assert_eq!(last.author, Author::External);
    assert_eq!(last.hash, ae_history::hash_content(b"sem pre"));
}

#[test]
fn notebook_edit_usa_notebook_path_em_vez_de_file_path() {
    let project_dir = tempfile::tempdir().expect("diretório temporário");
    let state_home = tempfile::tempdir().expect("diretório temporário");
    let history_dir = history_dir_for(project_dir.path(), state_home.path());
    let file_name = "caderno.ipynb";
    let file = canonical_file(project_dir.path(), file_name);

    std::fs::write(project_dir.path().join(file_name), "{}").unwrap();

    // O Claude Code manda `notebook_path`, não `file_path`, no
    // `tool_input` de `NotebookEdit` (revisão do PR "observacao 1").
    let payload = json!({
        "session_id": "s1",
        "cwd": project_dir.path().display().to_string(),
        "tool_name": "NotebookEdit",
        "tool_use_id": "t1",
        "tool_input": { "notebook_path": file_name },
    });
    assert!(
        run_hook(
            "pre-tool-use",
            project_dir.path(),
            state_home.path(),
            &payload
        )
        .status
        .success()
    );
    std::fs::write(project_dir.path().join(file_name), "{\"cells\": []}").unwrap();
    assert!(
        run_hook(
            "post-tool-use",
            project_dir.path(),
            state_home.path(),
            &payload
        )
        .status
        .success()
    );

    let entries = ae_history::file_history(&history_dir, &file).unwrap();
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0].author, ai("s1"));
    assert_eq!(entries[0].evidence, Evidence::Confirmed);
}

#[test]
fn tool_use_ids_diferentes_no_mesmo_arquivo_nao_se_misturam() {
    let project_dir = tempfile::tempdir().expect("diretório temporário");
    let state_home = tempfile::tempdir().expect("diretório temporário");
    let history_dir = history_dir_for(project_dir.path(), state_home.path());
    let file_name = "a.txt";
    let file = canonical_file(project_dir.path(), file_name);

    // Duas chamadas de ferramenta "em voo" ao mesmo tempo, no mesmo
    // arquivo — cada `pre-tool-use` captura o conteúdo que via no seu
    // próprio instante, antes de qualquer `post-tool-use` resolver.
    std::fs::write(project_dir.path().join(file_name), "A").unwrap();
    let t1 = tool_use_payload(project_dir.path(), "Edit", "t1", file_name);
    assert!(
        run_hook("pre-tool-use", project_dir.path(), state_home.path(), &t1)
            .status
            .success()
    );
    std::fs::write(project_dir.path().join(file_name), "B").unwrap();
    let t2 = tool_use_payload(project_dir.path(), "Edit", "t2", file_name);
    assert!(
        run_hook("pre-tool-use", project_dir.path(), state_home.path(), &t2)
            .status
            .success()
    );
    std::fs::write(project_dir.path().join(file_name), "C").unwrap();

    assert!(
        run_hook("post-tool-use", project_dir.path(), state_home.path(), &t1)
            .status
            .success()
    );
    assert!(
        run_hook("post-tool-use", project_dir.path(), state_home.path(), &t2)
            .status
            .success()
    );

    let entries = ae_history::file_history(&history_dir, &file).unwrap();
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert!(
        entries
            .iter()
            .all(|e| matches!(e.author, Author::Ai { .. }))
    );
    assert_eq!(
        entries[0].removed, "A",
        "t1 deveria ter guardado o seu próprio \"antes\""
    );
    assert_eq!(entries[0].inserted, "C");
    assert_eq!(
        entries[1].removed, "B",
        "t2 deveria ter guardado o seu próprio \"antes\", sem o t1 sobrescrever"
    );
    assert_eq!(entries[1].inserted, "C");
}

#[test]
fn arquivo_inexistente_sai_com_codigo_0_sem_atribuir_nada() {
    let project_dir = tempfile::tempdir().expect("diretório temporário");
    let state_home = tempfile::tempdir().expect("diretório temporário");
    let history_dir = history_dir_for(project_dir.path(), state_home.path());
    let file_name = "nunca-existiu.txt";
    let file = canonical_file(project_dir.path(), file_name);

    // A ferramenta nunca chega a criar o arquivo (ex.: um `Edit`
    // apontado pra um caminho errado) — antes e depois ficam vazios.
    let payload = tool_use_payload(project_dir.path(), "Edit", "t1", file_name);
    let r = run_hook(
        "pre-tool-use",
        project_dir.path(),
        state_home.path(),
        &payload,
    );
    assert!(r.status.success());
    assert!(r.stdout.is_empty());

    let r = run_hook(
        "post-tool-use",
        project_dir.path(),
        state_home.path(),
        &payload,
    );
    assert!(r.status.success());
    assert!(r.stdout.is_empty());

    assert!(
        ae_history::file_history(&history_dir, &file)
            .unwrap()
            .is_empty(),
        "nada mudou de fato — não deveria ter gravado nenhuma entrada"
    );
}

#[test]
fn json_invalido_sai_com_codigo_0_sem_atribuir_nada() {
    let project_dir = tempfile::tempdir().expect("diretório temporário");
    let state_home = tempfile::tempdir().expect("diretório temporário");

    let r = run_hook_raw(
        "pre-tool-use",
        project_dir.path(),
        state_home.path(),
        "isto não é json {{{",
    );
    assert!(r.status.success());
    assert!(r.stdout.is_empty());
}

#[test]
fn projeto_nao_identificavel_sai_com_codigo_0_sem_atribuir_nada() {
    let spawn_dir = tempfile::tempdir().expect("diretório temporário");
    let state_home = tempfile::tempdir().expect("diretório temporário");

    // `cwd`, dentro do JSON — não o diretório onde o processo foi
    // iniciado — é o que `ae hook` usa pra identificar o projeto
    // (ADR 0009 §5); um valor que não existe de verdade não deveria
    // travar nada, só desistir silenciosamente.
    let payload = json!({
        "session_id": "s1",
        "cwd": "/este/caminho/nao/deveria/existir/em/lugar/nenhum",
    });
    let r = run_hook(
        "session-start",
        spawn_dir.path(),
        state_home.path(),
        &payload,
    );
    assert!(r.status.success());
    assert!(r.stdout.is_empty());
}

/// Um `RestoreTarget` (`ae_history::restore`) que lê e escreve
/// direto no disco, sem buffers abertos — equivalente ao que
/// `ae` faria pra um arquivo sem buffer, só que sem precisar de
/// um `App` (inacessível de um teste de integração: `ae` só
/// tem um alvo `[[bin]]`, sem `[lib]`).
struct DiskTarget;

impl ae_history::RestoreTarget for DiskTarget {
    fn current_content(&self, path: &str) -> Option<Vec<u8>> {
        std::fs::read(path).ok()
    }

    fn write(&mut self, path: &str, content: &str) -> std::io::Result<()> {
        std::fs::write(path, content)
    }

    fn trash(&self, path: &str) -> std::io::Result<()> {
        ae_history::move_to_trash(Path::new(path))
    }
}

#[test]
fn restaurar_o_checkpoint_de_sessao_desfaz_o_que_o_agente_fez() {
    let project_dir = tempfile::tempdir().expect("diretório temporário");
    let state_home = tempfile::tempdir().expect("diretório temporário");
    let trash_home = tempfile::tempdir().expect("diretório temporário");
    // Isola a lixeira de verdade do usuário rodando o teste — mesmo
    // padrão de `app.rs::sessao_de_ia_convive_com_usuario_...`.
    unsafe {
        std::env::set_var("XDG_DATA_HOME", trash_home.path());
    }
    let history_dir = history_dir_for(project_dir.path(), state_home.path());
    let file_name = "criado-pela-ia.txt";
    let file = canonical_file(project_dir.path(), file_name);

    let start_payload = json!({
        "session_id": "s1",
        "cwd": project_dir.path().display().to_string(),
    });
    assert!(
        run_hook(
            "session-start",
            project_dir.path(),
            state_home.path(),
            &start_payload
        )
        .status
        .success()
    );
    let session_checkpoint = ae_history::list_checkpoints(&history_dir)
        .unwrap()
        .into_iter()
        .find(|c| c.automatic && c.author == ai("s1"))
        .expect("checkpoint de sessão");
    assert!(
        session_checkpoint.files.is_empty(),
        "o arquivo ainda não existia no início da sessão"
    );

    // O agente cria e edita um arquivo novo, do início ao fim da
    // sessão (depois do checkpoint acima).
    let t1 = tool_use_payload(project_dir.path(), "Write", "t1", file_name);
    assert!(
        run_hook("pre-tool-use", project_dir.path(), state_home.path(), &t1)
            .status
            .success()
    );
    std::fs::write(project_dir.path().join(file_name), "criado pelo agente").unwrap();
    assert!(
        run_hook("post-tool-use", project_dir.path(), state_home.path(), &t1)
            .status
            .success()
    );
    assert!(project_dir.path().join(file_name).exists());
    assert_eq!(
        ae_history::file_history(&history_dir, &file).unwrap()[0].author,
        ai("s1")
    );

    // Restaura o checkpoint "antes da sessão" — desfaz o que o
    // agente fez: o arquivo criado por ele volta a não existir.
    let mut target = DiskTarget;
    let project_root = project_dir
        .path()
        .canonicalize()
        .expect("canonicalizar raiz");
    let report = ae_history::restore(
        &history_dir,
        &project_root,
        &session_checkpoint,
        Author::User,
        ae_history::now_unix(),
        "before restoring",
        &mut target,
    )
    .expect("restaurar");
    assert!(report.failed.is_empty(), "{:?}", report.failed);
    assert!(
        report.trashed.contains(&file),
        "o arquivo criado pelo agente deveria ter ido pra lixeira: {report:?}"
    );
    assert!(
        !project_dir.path().join(file_name).exists(),
        "o arquivo criado pelo agente deveria ter sido desfeito"
    );
}

#[cfg(unix)]
#[test]
fn trava_ocupada_sai_com_codigo_0_rapido_e_sem_escrever_nada() {
    use std::os::fd::AsRawFd;

    let project_dir = tempfile::tempdir().expect("diretório temporário");
    let state_home = tempfile::tempdir().expect("diretório temporário");
    let history_dir = history_dir_for(project_dir.path(), state_home.path());
    let file_name = "a.txt";
    let file = canonical_file(project_dir.path(), file_name);
    std::fs::write(project_dir.path().join(file_name), "conteudo").unwrap();

    // Mantém a trava do histórico presa durante a chamada inteira —
    // como outro processo do ae (`ae`, `ae --mcp`, outra
    // chamada de `ae hook`) escrevendo ao mesmo tempo.
    //
    // Checked by what happened, not by the clock: the lock is held
    // until the hook has returned, so a hook that ran at all gave up
    // without it, and its log says it ran out of its time budget. A
    // hook that waited for the lock would get it only when the holder
    // stops waiting for the hook, after a minute: then it writes, and
    // the checks below fail instead of the suite hanging.
    let lock_path = history_dir.join(".lock");
    let (hook_done, holder_wait) = std::sync::mpsc::channel::<()>();
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let lock_file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .expect("abrir .lock");
        let locked = unsafe { libc::flock(lock_file.as_raw_fd(), libc::LOCK_EX) };
        locked_tx.send(locked).unwrap();
        let _ = holder_wait.recv_timeout(Duration::from_secs(60));
        drop(lock_file); // libera a trava.
    });
    let locked = locked_rx.recv().unwrap();
    assert_eq!(locked, 0, "não conseguiu travar pra simular a contenção");

    let payload = tool_use_payload(project_dir.path(), "Write", "t1", file_name);
    let r = run_hook(
        "pre-tool-use",
        project_dir.path(),
        state_home.path(),
        &payload,
    );
    let _ = hook_done.send(());
    holder.join().unwrap();

    assert!(r.status.success());
    assert!(r.stdout.is_empty());
    let log = std::fs::read_to_string(state_home.path().join("ae").join("ae.log"))
        .expect("the hook's log");
    assert!(
        log.contains("budget_ms="),
        "the hook gave up when its time budget ran out: {log}"
    );
    assert!(
        ae_history::file_history(&history_dir, &file)
            .unwrap()
            .is_empty(),
        "nada deveria ter sido escrito com a trava presa"
    );
}

/// An edit that leaves the file as it was isn't a save by the agent: the
/// text goes on being whoever's it was.
#[test]
fn an_edit_that_changes_nothing_leaves_the_last_save_to_its_author() {
    let project = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join("a.txt"), "yours\n").unwrap();
    let file = canonical_file(project.path(), "a.txt");
    let history_dir = history_dir_for(project.path(), state.path());
    ae_history::record_last_save(&history_dir, &file, b"yours\n", Author::User).unwrap();

    let payload = tool_use_payload(project.path(), "Write", "t1", "a.txt");
    for event in ["pre-tool-use", "post-tool-use"] {
        run_hook(event, project.path(), state.path(), &payload);
    }
    let last = ae_history::get_last_save(&history_dir, &file).unwrap();
    assert_eq!(last.unwrap().author, Author::User);
}

/// What Claude Code 2.1.358 sends with a prompt and with an edit.
struct Turn<'a> {
    project: &'a Path,
    state: &'a Path,
    id: &'a str,
}

impl Turn<'_> {
    fn hook(&self, event: &str, more: Value) {
        let mut payload = json!({
            "session_id": "s1",
            "transcript_path": "/home/you/.claude/projects/p/s1.jsonl",
            "cwd": self.project,
            "prompt_id": self.id,
            "permission_mode": "default",
        });
        let more = more.as_object().unwrap().clone();
        payload.as_object_mut().unwrap().extend(more);
        let ran = run_hook(event, self.project, self.state, &payload);
        assert!(ran.status.success());
        // Claude Code would add it to the prompt.
        assert_eq!(ran.stdout, "");
    }

    fn asks(&self, prompt: &str) {
        self.hook("user-prompt-submit", json!({ "prompt": prompt }));
    }

    fn writes(&self, tool_use_id: &str, text: &str) {
        let tool = json!({
            "tool_name": "Write",
            "tool_use_id": tool_use_id,
            "tool_input": { "file_path": "a.txt" },
        });
        self.hook("pre-tool-use", tool.clone());
        std::fs::write(self.project.join("a.txt"), text).unwrap();
        self.hook("post-tool-use", tool);
    }
}

#[test]
fn every_hunk_says_which_request_made_it() {
    let project = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let history_dir = history_dir_for(project.path(), state.path());
    let turn = |id| Turn {
        project: project.path(),
        state: state.path(),
        id,
    };
    turn("t1").asks("write one\nand no more");
    turn("t1").writes("toolu_1", "one\n");
    turn("t2").asks("now three");
    turn("t2").writes("toolu_2", "one\ntwo\nthree\n");
    turn("t3").asks("<task-notification>\n<task-id>x</task-id>\nSECRET output");
    turn("t3").writes("toolu_3", "ONE\ntwo\nthree\n");

    let prompts = ae_history::read_prompts(&history_dir).unwrap();
    let kept = std::fs::read_to_string(ae_history::prompts_path(&history_dir)).unwrap();
    assert!(!kept.contains("SECRET"), "not what you asked: {kept}");
    let transcripts = prompts.iter().map(|prompt| prompt.transcript.as_deref());
    assert!(transcripts.eq([Some("/home/you/.claude/projects/p/s1.jsonl"); 3]));

    let file = canonical_file(project.path(), "a.txt");
    let entries = ae_history::file_history(&history_dir, &file).unwrap();
    let calls: Vec<_> = entries
        .iter()
        .map(|e| e.tool_use.clone().unwrap())
        .collect();
    let of = |id: &str, turn: &str| ae_history::ToolUse {
        id: id.into(),
        turn: Some(turn.into()),
    };
    assert_eq!(
        calls,
        [
            of("toolu_1", "t1"),
            of("toolu_2", "t2"),
            of("toolu_3", "t3")
        ]
    );
    let origins = ae_history::Origins::after(&entries);
    let asked = |range| -> Vec<&str> {
        let entries = origins.entries_in(range);
        entries
            .flat_map(|entry| ae_history::requests_behind(&prompts, entry))
            .filter_map(|prompt| prompt.text.as_deref())
            .collect()
    };
    assert_eq!(asked((4, 14)), ["now three"]);
    // By the turn it started itself, which goes on with your last request.
    assert_eq!(asked((0, 3)), ["now three"]);
}

#[test]
fn with_record_prompts_off_only_the_text_isnt_kept() {
    for (config, kept) in [
        ("", true),
        ("record_prompts = true\n", true),
        ("record_prompts = false\n", false),
        // It may say no: nothing is kept until it can be read.
        ("record_prompts = fals\n", false),
    ] {
        let project = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let history_dir = history_dir_for(project.path(), state.path());
        let config_dir = state.path().join("config/ae");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(config_dir.join("config.toml"), config).unwrap();
        // A project has no say.
        std::fs::create_dir(project.path().join(".ae")).unwrap();
        let of_project = project.path().join(".ae/config.toml");
        std::fs::write(of_project, "record_prompts = true\n").unwrap();

        let turn = Turn {
            project: project.path(),
            state: state.path(),
            id: "t1",
        };
        turn.asks("write one");
        let prompts = ae_history::read_prompts(&history_dir).unwrap();
        assert_eq!(prompts.len(), 1, "{config:?}");
        assert_eq!(prompts[0].text.is_some(), kept, "{config:?}");
        assert_eq!(prompts[0].turn.as_deref(), Some("t1"));
        let events = ae_history::read_agent_events(&history_dir).unwrap();
        assert_eq!(
            events[0].event,
            ae_history::AgentEventKind::UserPromptSubmit
        );
    }
}

/// Claude Code takes what this hook prints, or an exit code of 2, for
/// your answer.
#[test]
fn a_permission_request_is_never_answered_by_ae() {
    let project = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let history_dir = history_dir_for(project.path(), state.path());
    let payload = json!({
        "session_id": "s1",
        "cwd": project.path(),
        "hook_event_name": "PermissionRequest",
        "tool_name": "Bash",
        "tool_input": { "command": "SECRET" },
    });
    let ran = run_hook("permission-request", project.path(), state.path(), &payload);
    assert_eq!(ran.status.code(), Some(0));
    assert_eq!((ran.stdout.as_str(), ran.stderr.as_str()), ("", ""));
    let events = ae_history::read_agent_events(&history_dir).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].tool.as_deref(), Some("Bash"));
    let kept = std::fs::read_to_string(ae_history::agent_events_path(&history_dir)).unwrap();
    assert!(!kept.contains("SECRET"), "{kept}");

    // Nor when it can't be read.
    let ran = run_hook(
        "permission-request",
        project.path(),
        state.path(),
        &json!({}),
    );
    assert_eq!(ran.status.code(), Some(0));
    assert_eq!((ran.stdout.as_str(), ran.stderr.as_str()), ("", ""));
}

/// Whatever else is in the environment, and whatever the event.
#[test]
fn the_hook_keeps_where_the_agent_runs_and_nothing_else_of_its_environment() {
    let project = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let history_dir = history_dir_for(project.path(), state.path());
    let hook = |event: &str, variables: &[(&str, &str)]| {
        let payload = json!({
            "session_id": "s1",
            "cwd": project.path(),
            "notification_type": "permission_prompt",
            "tool_name": "Bash",
            "tool_use_id": "t1",
        });
        let mut command = Command::new(env!("CARGO_BIN_EXE_ae"));
        command
            .args(["hook", event])
            .env_clear()
            .env("HOME", state.path())
            .env("XDG_STATE_HOME", state.path())
            .env("API_KEY", "SECRET")
            .envs(variables.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(payload.to_string().as_bytes()).unwrap();
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{event}");
        assert!(output.stdout.is_empty(), "{event}");
        let events = ae_history::read_agent_events(&history_dir).unwrap();
        events.last().unwrap().terminal.clone()
    };
    let everywhere = [
        ("TMUX", "/tmp/tmux-1000/default,42,0"),
        ("TMUX_PANE", "%3"),
        ("KITTY_LISTEN_ON", "unix:/tmp/kitty-1"),
        ("KITTY_WINDOW_ID", "7"),
        ("WINDOWID", "41943054"),
    ];
    let expected = ae_history::AgentTerminal {
        tmux: Some("/tmp/tmux-1000/default,42,0".into()),
        tmux_pane: Some("%3".into()),
        kitty_listen_on: Some("unix:/tmp/kitty-1".into()),
        kitty_window_id: Some(7),
        window_id: Some(41943054),
    };
    for event in [
        "session-start",
        "permission-request",
        "notification",
        "stop",
    ] {
        assert_eq!(hook(event, &everywhere), Some(expected.clone()), "{event}");
        assert_eq!(hook(event, &[]), None, "{event}");
    }
    assert_eq!(hook("post-tool-use", &everywhere), None);
    assert_eq!(hook("stop", &[("WINDOWID", "SECRET")]), None);
    let kept = std::fs::read_to_string(ae_history::agent_events_path(&history_dir)).unwrap();
    assert!(
        !kept.contains("SECRET") && !kept.contains("API_KEY"),
        "{kept}"
    );
}

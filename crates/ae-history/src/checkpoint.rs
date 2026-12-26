//! Checkpoints nomeados do projeto: um snapshot, num só momento, do
//! conteúdo de **todo arquivo rastreado** (ver `crate::originals`) —
//! não só os que mudaram desde o checkpoint anterior, pra que
//! restaurar um checkpoint antigo saiba o estado de qualquer arquivo,
//! mesmo um tocado por primeira vez depois dele —
//! docs/decisions/0005-historico-com-autoria.md §4 e §5.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::agent_events::AgentEventKind;
use crate::atomic::rewrite_log;
use crate::author::Author;
use crate::journal::{JournalEntry, journal_path, parse_lines, read_entries};
use crate::lock::HistoryLock;
use crate::review::surely_saved;

/// Arquivos maiores que isto não entram em `objects/` — mesmo
/// critério de tamanho que `Document::open` usa, só que aqui é sobre
/// não guardar binários grandes, não sobre recusar abrir.
pub const MAX_FILE_SIZE: usize = 2 * 1024 * 1024;

/// Quantos checkpoints automáticos reter, por padrão, antes de podar
/// os mais antigos — nomeados nunca entram nessa conta.
pub const MAX_AUTOMATIC_CHECKPOINTS: usize = 20;

/// Limite de tamanho total em disco (journal excluído, só
/// `objects/` + `checkpoints/`) por projeto, antes de podar
/// automáticos por tamanho.
pub const MAX_TOTAL_SIZE_BYTES: u64 = 500 * 1024 * 1024;

/// How long a text nothing references stays in `objects/` after it was
/// last stored, like `git gc`'s prune expiry: whoever stored it may be
/// about to reference it.
const UNUSED_OBJECT_GRACE: Duration = Duration::from_secs(60 * 60);

/// Por que um arquivo não entrou em `objects/` — pra avisar o usuário
/// quais ficaram de fora (docs/decisions/0005 §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExcludedReason {
    TooLarge,
    NotUtf8,
}

/// English-only, for `tracing` logs and test assertions — never shown
/// to a user directly (docs/decisions/0016-i18n.md §2). A human-
/// facing render goes through [`ExcludedReason::catalog_key`] instead.
impl fmt::Display for ExcludedReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExcludedReason::TooLarge => write!(f, "too large"),
            ExcludedReason::NotUtf8 => write!(f, "not UTF-8"),
        }
    }
}

impl ExcludedReason {
    /// The interface catalog key for this reason
    /// (docs/decisions/0016-i18n.md §2) — paired with
    /// [`ExcludedReason::catalog_args`] by whichever call site renders
    /// this to a human (`app.rs`'s `checkpoint_created_message`),
    /// instead of [`ExcludedReason`]'s own English-only `Display`.
    pub fn catalog_key(&self) -> &'static str {
        match self {
            ExcludedReason::TooLarge => "checkpoint-excluded-too-large",
            ExcludedReason::NotUtf8 => "checkpoint-excluded-not-utf8",
        }
    }

    /// The Fluent placeables [`ExcludedReason::catalog_key`]'s
    /// message needs — none, for either variant.
    pub fn catalog_args(&self) -> Vec<(&'static str, ae_translations::FluentValue<'static>)> {
        match self {
            ExcludedReason::TooLarge | ExcludedReason::NotUtf8 => vec![],
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExcludedFile {
    pub path: String,
    pub reason: ExcludedReason,
}

/// Um arquivo dentro de um checkpoint. `content_hash` é `None` quando
/// o arquivo ficou de fora de `objects/` (grande demais ou não-UTF8)
/// — o caminho e o tamanho continuam registrados mesmo assim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointFile {
    pub path: String,
    pub size: usize,
    pub content_hash: Option<String>,
}

/// `checkpoints/<id>/manifest.toml` — docs/decisions/0005 §5. `id` é
/// `<timestamp>-<nome-normalizado>`, ordenável só listando o
/// diretório.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointManifest {
    pub id: String,
    pub name: String,
    pub created_at: u64,
    pub author: Author,
    pub automatic: bool,
    /// On the automatic checkpoint a restore makes first: the id of the
    /// checkpoint being restored. `None` on every other checkpoint, and
    /// on the ones made before this field existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_restoring: Option<String>,
    /// Later sessions of the same agent that started with nothing
    /// changed since this session checkpoint: it is theirs too, instead
    /// of an identical second one ([`create_session_start`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_before: Vec<Author>,
    pub files: Vec<CheckpointFile>,
}

impl CheckpointManifest {
    /// The automatic "before the session" checkpoint of an AI session
    /// (docs/decisions/0006 §6, 0009 §5), as opposed to the automatic
    /// one a restore makes first.
    pub fn is_session_start(&self) -> bool {
        self.automatic
            && matches!(self.author, Author::Ai { .. })
            && self.before_restoring.is_none()
    }

    /// Whether this is the "before the session" checkpoint of `author`,
    /// its own or a shared one.
    fn is_session_start_of(&self, author: &Author) -> bool {
        self.is_session_start() && (&self.author == author || self.also_before.contains(author))
    }
}

pub struct CreatedCheckpoint {
    pub manifest: CheckpointManifest,
    pub excluded: Vec<ExcludedFile>,
}

/// O que uma poda removeu.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PruneReport {
    pub removed_checkpoints: Vec<String>,
    pub removed_objects: usize,
    /// Checkpoints, objects, and lines of the journal, of the permission
    /// log and of the prompts.
    pub freed_bytes: u64,
    /// The total size is still over the limit with every checkpoint
    /// that may go gone: only named ones and the current session's are
    /// left (docs/decisions/0005 §5).
    pub still_over_limit: bool,
}

pub(crate) fn objects_dir(history_dir: &Path) -> PathBuf {
    history_dir.join("objects")
}

/// Grava `content` em `objects/`, endereçado pelo hash do próprio
/// conteúdo — se o objeto já existir (mesmo conteúdo de outro
/// arquivo, ou deste mesmo arquivo num momento anterior), não
/// regrava, only makes it count as stored now. Devolve o hash. Compartilhado entre [`create`] e
/// `crate::originals::ensure_tracked`, que também precisa guardar
/// conteúdo endereçado por hash.
pub(crate) fn store_object(history_dir: &Path, content: &[u8]) -> io::Result<String> {
    let objects = objects_dir(history_dir);
    fs::create_dir_all(&objects)?;
    let hash = hash_bytes(content);
    let object_path = objects.join(&hash);
    if !freshen_object(history_dir, &hash)? {
        // `write_atomic`, não `fs::write`: dois processos podem gravar
        // o mesmo objeto ao mesmo tempo (ADR 0006, revisão da etapa
        // 3c) — mesmo conteúdo (o hash garante isso), mas sem o
        // tmpfile+rename um leitor concorrente poderia ver o arquivo
        // pela metade enquanto o outro ainda escreve.
        crate::atomic::write_atomic(&object_path, content)?;
    }
    Ok(hash)
}

/// Starts the grace period of the object `hash` again
/// ([`UNUSED_OBJECT_GRACE`]). `false` if there is no such object.
pub(crate) fn freshen_object(history_dir: &Path, hash: &str) -> io::Result<bool> {
    let path = objects_dir(history_dir).join(hash);
    match fs::OpenOptions::new().write(true).open(path) {
        Ok(object) => object
            .set_modified(crate::clock::system_now())
            .map(|()| true),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

pub fn checkpoints_dir(history_dir: &Path) -> PathBuf {
    history_dir.join("checkpoints")
}

fn normalize_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

fn hash_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// O mesmo hash de conteúdo usado em `objects/` — exposto pra quem
/// precisa comparar conteúdo sem duplicar o algoritmo nem depender de
/// `store_object` (que também grava o objeto, o que `crate::last_save`
/// não quer: só compara, nunca guarda o conteúdo de novo).
pub fn hash_content(bytes: &[u8]) -> String {
    hash_bytes(bytes)
}

/// Cria um checkpoint com o conteúdo atual de `files` (caminho,
/// bytes) — desde a correção do restaurar parcial, isto é sempre
/// **todo arquivo rastreado** do projeto (ver `crate::originals`),
/// não só os que mudaram desde o checkpoint anterior: só assim
/// restaurar um checkpoint antigo sabe o estado de um arquivo que foi
/// tocado por primeira vez *depois* dele. Este módulo só guarda o que
/// recebe; reunir "todo arquivo rastreado, com o conteúdo atual" é
/// responsabilidade de quem chama (`ae`). Arquivos grandes
/// demais ou não-UTF8 ainda entram no manifesto (nome e tamanho), só
/// não em `objects/` — devolvidos em `excluded`.
pub fn create(
    history_dir: &Path,
    name: &str,
    author: Author,
    now: u64,
    automatic: bool,
    files: &[(String, Vec<u8>)],
) -> io::Result<CreatedCheckpoint> {
    // Travada do início ao fim: dois processos criando um checkpoint
    // ao mesmo tempo (ADR 0006, revisão da etapa 3c) nunca intercalam
    // a escrita dos objetos com a do manifesto um do outro.
    let _lock = HistoryLock::acquire(history_dir)?;
    create_locked(history_dir, name, author, now, automatic, None, files)
}

/// [`create`] for the automatic checkpoint a restore makes first,
/// recording which checkpoint (`restored_id`) is being restored.
pub(crate) fn create_before_restoring(
    history_dir: &Path,
    name: &str,
    author: Author,
    now: u64,
    restored_id: &str,
    files: &[(String, Vec<u8>)],
) -> io::Result<CreatedCheckpoint> {
    let _lock = HistoryLock::acquire(history_dir)?;
    let restored_id = Some(restored_id.to_string());
    create_locked(history_dir, name, author, now, true, restored_id, files)
}

/// Whether the AI session `author` already has its "before the session"
/// checkpoint.
pub fn session_start_exists(history_dir: &Path, author: &Author) -> io::Result<bool> {
    Ok(list(history_dir)?
        .iter()
        .any(|c| c.is_session_start_of(author)))
}

/// Creates the automatic "before the session" checkpoint of the AI
/// session `author`, unless it would say nothing new:
///
/// - the session already has one (resumed, compacted, or its hook
///   configured twice);
/// - the latest session checkpoint is the same agent's and nothing
///   changed since: that one becomes this session's too. Opening the
///   agent, closing it and opening it again — with another account, say —
///   gives two sessions and one checkpoint.
///
/// `None` when nothing was created. The check and the write share one
/// lock, so two hooks running at once can't both create.
pub fn create_session_start(
    history_dir: &Path,
    author: Author,
    now: u64,
    files: &[(String, Vec<u8>)],
) -> io::Result<Option<CreatedCheckpoint>> {
    let Author::Ai { agent, .. } = &author else {
        return Ok(None);
    };
    let _lock = HistoryLock::acquire(history_dir)?;

    let manifests = list(history_dir)?;
    if manifests.iter().any(|c| c.is_session_start_of(&author)) {
        return Ok(None);
    }
    let latest = manifests.into_iter().rev().find(|c| c.is_session_start());
    if let Some(mut latest) = latest
        && matches!(&latest.author, Author::Ai { agent: other, .. } if other == agent)
        && nothing_changed_since(history_dir, &latest, files)?
    {
        latest.also_before.push(author);
        write_manifest(history_dir, &latest)?;
        return Ok(None);
    }

    let name = format!("before the {agent} session");
    create_locked(history_dir, &name, author, now, true, None, files).map(Some)
}

/// Whether `files` is exactly what `checkpoint` holds and nothing was
/// recorded in between. The same content isn't enough: after a change
/// that was undone, the review would still see the journal entries and
/// the accept/reject marks made since `checkpoint`, and count them
/// against the new session.
fn nothing_changed_since(
    history_dir: &Path,
    checkpoint: &CheckpointManifest,
    files: &[(String, Vec<u8>)],
) -> io::Result<bool> {
    let mut before: Vec<&CheckpointFile> = checkpoint.files.iter().collect();
    before.sort_by(|a, b| a.path.cmp(&b.path));
    let mut now: Vec<&(String, Vec<u8>)> = files.iter().collect();
    now.sort_by(|a, b| a.0.cmp(&b.0));
    let same_files = before.len() == now.len()
        && before.iter().zip(&now).all(|(before, (path, content))| {
            &before.path == path
                && before.size == content.len()
                && before.content_hash
                    == excluded_reason(content)
                        .is_none()
                        .then(|| hash_bytes(content))
        });
    Ok(same_files
        && crate::review::marks_for_checkpoint(history_dir, &checkpoint.id)?.is_empty()
        && !read_entries(&journal_path(history_dir))?
            .iter()
            .any(|entry| entry.ts_end >= checkpoint.created_at))
}

/// Why `content` stays out of `objects/`, if it does.
pub(crate) fn excluded_reason(content: &[u8]) -> Option<ExcludedReason> {
    if content.len() > MAX_FILE_SIZE {
        Some(ExcludedReason::TooLarge)
    } else if std::str::from_utf8(content).is_err() {
        Some(ExcludedReason::NotUtf8)
    } else {
        None
    }
}

/// The work of [`create`]; the caller holds the history lock.
fn create_locked(
    history_dir: &Path,
    name: &str,
    author: Author,
    now: u64,
    automatic: bool,
    before_restoring: Option<String>,
    files: &[(String, Vec<u8>)],
) -> io::Result<CreatedCheckpoint> {
    fs::create_dir_all(objects_dir(history_dir))?;

    let mut checkpoint_files = Vec::with_capacity(files.len());
    let mut excluded = Vec::new();

    for (path, content) in files {
        let size = content.len();
        if let Some(reason) = excluded_reason(content) {
            excluded.push(ExcludedFile {
                path: path.clone(),
                reason,
            });
            checkpoint_files.push(CheckpointFile {
                path: path.clone(),
                size,
                content_hash: None,
            });
            continue;
        }

        let hash = store_object(history_dir, content)?;
        checkpoint_files.push(CheckpointFile {
            path: path.clone(),
            size,
            content_hash: Some(hash),
        });
    }

    // Two checkpoints with one name in the same second: the second one
    // must not overwrite the first.
    let base = format!("{now}-{}", normalize_name(name));
    let mut id = base.clone();
    let mut copy = 2;
    while checkpoints_dir(history_dir).join(&id).exists() {
        id = format!("{base}-{copy}");
        copy += 1;
    }
    let manifest = CheckpointManifest {
        id: id.clone(),
        name: name.to_string(),
        created_at: now,
        author,
        automatic,
        before_restoring,
        also_before: Vec::new(),
        files: checkpoint_files,
    };
    write_manifest(history_dir, &manifest)?;

    Ok(CreatedCheckpoint { manifest, excluded })
}

fn write_manifest(history_dir: &Path, manifest: &CheckpointManifest) -> io::Result<()> {
    let dir = checkpoints_dir(history_dir).join(&manifest.id);
    fs::create_dir_all(&dir)?;
    let toml = toml::to_string_pretty(manifest)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    crate::atomic::write_atomic(&dir.join("manifest.toml"), toml.as_bytes())
}

/// Lê todos os manifestos em `checkpoints/`, em ordem cronológica
/// (`id` começa pelo timestamp) — uma pasta inexistente (nenhum
/// checkpoint ainda) devolve uma lista vazia.
pub fn list(history_dir: &Path) -> io::Result<Vec<CheckpointManifest>> {
    let dir = checkpoints_dir(history_dir);
    let mut manifests = Vec::new();
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    for entry in entries {
        let manifest_path = entry?.path().join("manifest.toml");
        let content = match fs::read_to_string(&manifest_path) {
            Ok(content) => content,
            // Half removed by pruning, or not written yet.
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        let manifest: CheckpointManifest = toml::from_str(&content)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        manifests.push(manifest);
    }
    manifests.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(manifests)
}

/// Lê o conteúdo de um objeto pelo hash — o mesmo conteúdo gravado
/// por [`create`], endereçado em `objects/<hash>`.
pub fn read_object(history_dir: &Path, hash: &str) -> io::Result<Vec<u8>> {
    fs::read(objects_dir(history_dir).join(hash))
}

/// Como um arquivo mudou entre dois checkpoints — docs/decisions/0005
/// §7.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileChange {
    Added,
    Removed,
    Modified,
    Unchanged,
}

/// O diff de um arquivo entre dois checkpoints. `unified` é o diff de
/// linhas no formato unificado comum (via a crate `similar`); vazio
/// quando `change` é `Unchanged`, ou quando o conteúdo de um dos lados
/// não está disponível (arquivo excluído de `objects/` por ser grande
/// demais ou não-UTF8 — docs/decisions/0005 §5).
#[derive(Debug, Clone)]
pub struct FileDiff {
    pub path: String,
    pub change: FileChange,
    pub unified: String,
}

/// Diff entre dois checkpoints (`from_id`, `to_id`, como em
/// [`CheckpointManifest::id`]): para cada caminho presente em
/// qualquer um dos dois, compara o conteúdo guardado em `objects/` —
/// ou a ausência, se o arquivo só existe num dos dois. Erro se
/// `from_id` ou `to_id` não existir entre os checkpoints do projeto.
pub fn diff(history_dir: &Path, from_id: &str, to_id: &str) -> io::Result<Vec<FileDiff>> {
    let manifests = list(history_dir)?;
    let find = |id: &str| -> io::Result<CheckpointManifest> {
        manifests
            .iter()
            .find(|m| m.id == id)
            .cloned()
            .ok_or_else(|| crate::HistoryError::CheckpointNotFound(id.to_string()).into_io())
    };
    let from = find(from_id)?;
    let to = find(to_id)?;

    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for f in from.files.iter().chain(to.files.iter()) {
        if seen.insert(f.path.clone()) {
            paths.push(f.path.clone());
        }
    }
    paths.sort();

    paths
        .into_iter()
        .map(|path| {
            let from_file = from.files.iter().find(|f| f.path == path);
            let to_file = to.files.iter().find(|f| f.path == path);
            diff_file(history_dir, &path, from_file, to_file)
        })
        .collect()
}

fn diff_file(
    history_dir: &Path,
    path: &str,
    from: Option<&CheckpointFile>,
    to: Option<&CheckpointFile>,
) -> io::Result<FileDiff> {
    match (from, to) {
        (None, Some(t)) => {
            let content = read_file_text(history_dir, t)?;
            Ok(diff_texts(path, None, Some(&content)))
        }
        (Some(f), None) => {
            let content = read_file_text(history_dir, f)?;
            Ok(diff_texts(path, Some(&content), None))
        }
        (Some(f), Some(t)) => {
            if f.content_hash == t.content_hash {
                return Ok(unchanged(path));
            }
            let old = read_file_text(history_dir, f)?;
            let new = read_file_text(history_dir, t)?;
            Ok(diff_texts(path, Some(&old), Some(&new)))
        }
        (None, None) => unreachable!("todo caminho vem de um dos dois manifestos"),
    }
}

/// Diff entre um checkpoint já gravado e conteúdo **atual**, ainda
/// não registrado em nenhum checkpoint — docs/decisions/0008-modo-de-revisao.md
/// §2. `current` é `(caminho, conteúdo)` de todo arquivo rastreado,
/// vindo do buffer aberto (se houver) ou do disco — quem chama monta
/// essa lista (mesma regra que `prepare_session_checkpoint`, em
/// `ae-commands`, já usa pro lado "antes"). Reaproveita o mesmo
/// cálculo de [`diff`] (via [`diff_texts`]); só o lado "to" vem de
/// memória em vez de um segundo manifesto.
pub fn diff_against_current(
    history_dir: &Path,
    checkpoint_id: &str,
    current: &[(String, String)],
) -> io::Result<Vec<FileDiff>> {
    let manifests = list(history_dir)?;
    let from = manifests
        .iter()
        .find(|m| m.id == checkpoint_id)
        .cloned()
        .ok_or_else(|| {
            crate::HistoryError::CheckpointNotFound(checkpoint_id.to_string()).into_io()
        })?;

    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for path in from
        .files
        .iter()
        .map(|f| f.path.clone())
        .chain(current.iter().map(|(path, _)| path.clone()))
    {
        if seen.insert(path.clone()) {
            paths.push(path);
        }
    }
    paths.sort();

    paths
        .into_iter()
        .map(|path| {
            let from_file = from.files.iter().find(|f| f.path == path);
            let now_text = current
                .iter()
                .find(|(p, _)| p == &path)
                .map(|(_, content)| content.as_str());
            match (from_file, now_text) {
                (None, Some(new)) => Ok(diff_texts(&path, None, Some(new))),
                (Some(f), None) => {
                    let old = read_file_text(history_dir, f)?;
                    Ok(diff_texts(&path, Some(&old), None))
                }
                (Some(f), Some(new)) => {
                    let old = read_file_text(history_dir, f)?;
                    if old == new {
                        Ok(unchanged(&path))
                    } else {
                        Ok(diff_texts(&path, Some(&old), Some(new)))
                    }
                }
                (None, None) => unreachable!("todo caminho vem de um dos dois lados"),
            }
        })
        .collect()
}

fn unchanged(path: &str) -> FileDiff {
    FileDiff {
        path: path.to_string(),
        change: FileChange::Unchanged,
        unified: String::new(),
    }
}

/// O `FileDiff` entre dois lados de texto, já sabendo que não são
/// iguais (quem chama decidiu isso — via hash ou comparação direta,
/// o que for mais barato no caso dele) — compartilhado entre [`diff`]
/// (lê os dois lados de `objects/`) e [`diff_against_current`] (um
/// lado vem de memória).
fn diff_texts(path: &str, old: Option<&str>, new: Option<&str>) -> FileDiff {
    match (old, new) {
        (None, Some(new)) => FileDiff {
            path: path.to_string(),
            change: FileChange::Added,
            unified: unified_text(path, "", new),
        },
        (Some(old), None) => FileDiff {
            path: path.to_string(),
            change: FileChange::Removed,
            unified: unified_text(path, old, ""),
        },
        (Some(old), Some(new)) => FileDiff {
            path: path.to_string(),
            change: FileChange::Modified,
            unified: unified_text(path, old, new),
        },
        (None, None) => unreachable!("todo caminho vem de pelo menos um lado"),
    }
}

/// O conteúdo de um `CheckpointFile` como texto — vazio se ele não
/// tem `content_hash` (excluído de `objects/`, grande demais ou
/// não-UTF8): não há o que comparar nesse caso, então o diff mostra o
/// arquivo como tendo mudado, sem linhas de conteúdo.
fn read_file_text(history_dir: &Path, file: &CheckpointFile) -> io::Result<String> {
    match &file.content_hash {
        Some(hash) => {
            let bytes = read_object(history_dir, hash)?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        }
        None => Ok(String::new()),
    }
}

fn unified_text(path: &str, old: &str, new: &str) -> String {
    similar::TextDiff::from_lines(old, new)
        .unified_diff()
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string()
}

/// O texto de `path` dentro do checkpoint `checkpoint_id` —
/// `Ok(None)` se o checkpoint existe mas não rastreava `path` (o
/// arquivo é novo desde então); erro se o checkpoint não existir.
/// Usado pela tela de revisão (docs/decisions/0008-modo-de-revisao.md
/// §2) pra montar o lado "antes" de cada trecho, sem reimplementar a
/// leitura de `objects/` que `diff`/`diff_against_current` já fazem.
pub fn file_text_at_checkpoint(
    history_dir: &Path,
    checkpoint_id: &str,
    path: &str,
) -> io::Result<Option<String>> {
    let manifests = list(history_dir)?;
    let manifest = manifests
        .iter()
        .find(|m| m.id == checkpoint_id)
        .ok_or_else(|| {
            crate::HistoryError::CheckpointNotFound(checkpoint_id.to_string()).into_io()
        })?;
    text_in_checkpoint(history_dir, manifest, path)
}

/// [`file_text_at_checkpoint`] of a manifest already read.
pub fn text_in_checkpoint(
    history_dir: &Path,
    manifest: &CheckpointManifest,
    path: &str,
) -> io::Result<Option<String>> {
    match manifest.files.iter().find(|f| f.path == path) {
        Some(file) => Ok(Some(read_file_text(history_dir, file)?)),
        None => Ok(None),
    }
}

/// Um trecho alterado entre dois textos, com o conteúdo exato (não
/// reformatado em `-`/`+`) e a linha de início em cada lado —
/// docs/decisions/0008-modo-de-revisao.md §2/§5 (o cabeçalho de cada
/// trecho mostra a linha; `hunk_hash`, de `crate::review`, precisa da
/// linha de início no "antes" e dos dois textos exatos).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextHunk {
    /// 1-indexada, como `Document::goto_line` já usa.
    pub old_start_line: usize,
    pub old_text: String,
    /// 1-indexada.
    pub new_start_line: usize,
    pub new_text: String,
}

/// Os trechos alterados entre `old` e `new`, cada um com o texto
/// exato dos dois lados — ao contrário de [`diff`]/[`diff_against_current`],
/// que devolvem o diff já formatado em `-`/`+` (bom pra mostrar, ruim
/// pra reconstruir o texto de um trecho sozinho). Reaproveita o mesmo
/// `similar::TextDiff` (`grouped_ops(0)`: só os grupos de operações
/// que mudaram, sem linhas de contexto — a revisão desenha seu próprio
/// cabeçalho, não precisa do contexto que um diff unificado de
/// terminal usaria).
pub fn text_hunks(old: &str, new: &str) -> Vec<TextHunk> {
    let (old, new) = (lines_with_endings(old), lines_with_endings(new));
    hunks_of(&old, &new, &similar::TextDiff::from_slices(&old, &new))
}

/// [`text_hunks`] for who can't wait: once `limit` has passed, what is
/// left to compare comes as bigger hunks. They still turn `old` into
/// `new`. A long file with every line changed takes over a minute
/// otherwise.
pub fn text_hunks_within(old: &str, new: &str, limit: Duration) -> Vec<TextHunk> {
    let (old, new) = (lines_with_endings(old), lines_with_endings(new));
    let diff = similar::TextDiff::configure()
        .timeout(limit)
        .diff_slices(&old, &new);
    hunks_of(&old, &new, &diff)
}

/// Each run of changes in `diff`. Only the lengths in its operations are
/// used: after `similar` joins neighbouring ones, where they say a side
/// they don't touch is can be wrong.
fn hunks_of(
    old: &[&str],
    new: &[&str],
    diff: &similar::TextDiff<'_, '_, '_, str>,
) -> Vec<TextHunk> {
    let mut hunks = Vec::new();
    let (mut old_at, mut new_at) = (0, 0);
    for run in diff.ops().chunk_by(|a, b| is_change(a) == is_change(b)) {
        let old_end = old_at + run.iter().map(|op| op.old_range().len()).sum::<usize>();
        let new_end = new_at + run.iter().map(|op| op.new_range().len()).sum::<usize>();
        if is_change(&run[0]) {
            hunks.push(TextHunk {
                old_start_line: old_at + 1,
                old_text: old[old_at..old_end].concat(),
                new_start_line: new_at + 1,
                new_text: new[new_at..new_end].concat(),
            });
        }
        (old_at, new_at) = (old_end, new_end);
    }
    hunks
}

/// Where a hunk is in the new text, in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HunkPlace {
    pub from: usize,
    pub to: usize,
    /// How far back, and how far forward, the same text could have been
    /// added or taken out with the same result.
    pub back: usize,
    pub forward: usize,
}

impl HunkPlace {
    /// Everywhere the hunk may have been made.
    pub fn reach(&self) -> (usize, usize) {
        (self.from - self.back, self.to + self.forward)
    }
}

/// Where each of `hunks`, all those from `old` to `new`, is.
///
/// A diff of lines says which line is new, and the edit may have been
/// made elsewhere: a line opened below "a" is a line break after the "a",
/// before the one that was there, and the diff has it after that one. The
/// journal has the edit's own place, so who looks for it has to look
/// everywhere it may be. Only what was just added, or just taken out, has
/// more than one place, and never past the hunks around it.
pub fn hunk_places(old: &str, new: &str, hunks: &[TextHunk]) -> Vec<HunkPlace> {
    if hunks.is_empty() {
        return Vec::new();
    }
    let (old, new): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let len = |text: &str| text.chars().count();
    // Between two hunks both texts have the same lines.
    let mut places: Vec<(usize, usize, usize, usize)> = Vec::with_capacity(hunks.len());
    let (mut old_at, mut new_at, mut line) = (0, 0, 1);
    for hunk in hunks {
        while line < hunk.new_start_line {
            let end = new[new_at..].iter().position(|&c| c == '\n');
            let long = end.map_or(new.len() - new_at, |end| end + 1);
            old_at += long;
            new_at += long;
            line += 1;
        }
        let (old_end, new_end) = (old_at + len(&hunk.old_text), new_at + len(&hunk.new_text));
        places.push((old_at, old_end, new_at, new_end));
        (old_at, new_at) = (old_end, new_end);
        line += hunk.new_text.split_inclusive('\n').count();
    }
    let place = |index: usize| {
        let (old_from, old_to, from, to) = places[index];
        let (text, start, end) = match (old_from == old_to, from == to) {
            (true, false) => (&new, from, to),
            (false, true) => (&old, old_from, old_to),
            _ => (&new, from, from),
        };
        let before = index.checked_sub(1).map_or(0, |before| places[before].3);
        let after = places.get(index + 1).map_or(new.len(), |after| after.2);
        let (mut back, mut forward) = (0, 0);
        if start < end {
            while back < from - before && text[start - back - 1] == text[end - back - 1] {
                back += 1;
            }
            while forward < after - to && text[start + forward] == text[end + forward] {
                forward += 1;
            }
        }
        HunkPlace {
            from,
            to,
            back,
            forward,
        }
    };
    (0..places.len()).map(place).collect()
}

fn is_change(op: &similar::DiffOp) -> bool {
    op.tag() != similar::DiffTag::Equal
}

/// Como `str::lines`, mas preservando a quebra de linha em cada item
/// (equivalente a `splitlines(keepends=True)` do Python) — pra que
/// juntar um intervalo de "linhas" de volta (`concat`) reproduza o
/// texto original byte a byte, sem perder nem duplicar `\n`.
fn lines_with_endings(text: &str) -> Vec<&str> {
    let mut result = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        match rest.find('\n') {
            Some(pos) => {
                result.push(&rest[..=pos]);
                rest = &rest[pos + 1..];
            }
            None => {
                result.push(rest);
                rest = "";
            }
        }
    }
    result
}

/// Poda por dois limites, nunca removendo um checkpoint nomeado —
/// docs/decisions/0005 §5. Limites explícitos (em vez de usar sempre
/// as constantes) pra ficar testável sem precisar de 500 MiB de
/// verdade em disco.
///
/// The caller sees that only one runs at a time (`crate::pruning`).
/// Everyone who writes to the history waits for its lock, the editor
/// too, so each step takes it only for what can't be split, and looks
/// again at what may have changed in between. Stopping at any point
/// leaves a history that works, and the next pruning goes on.
pub(crate) fn prune_with_limits(
    history_dir: &Path,
    max_automatic: usize,
    max_total_bytes: u64,
    now: u64,
) -> io::Result<PruneReport> {
    let mut report = PruneReport::default();
    let edits = last_edits_of_sessions(history_dir)?;

    // 1. Retenção por quantidade: os automáticos mais antigos, além
    //    dos `max_automatic` mais recentes, são os primeiros candidatos.
    remove_oldest_automatic(history_dir, &edits, now, &mut report, |automatic| {
        automatic.saturating_sub(max_automatic)
    })?;

    // 2. Limite de tamanho total: enquanto exceder, remove o
    //    automático mais antigo restante; para e avisa se não sobrar
    //    nenhum que possa sair. The objects nothing references go
    //    before each measure: a checkpoint's own size is almost all in
    //    them, so without that removing one seems to free nothing.
    //    The ones kept only by the grace period don't count: they are
    //    not what any checkpoint holds, and will go on their own.
    loop {
        let in_use = {
            let _lock = HistoryLock::acquire(history_dir)?;
            objects_in_use(history_dir, &list(history_dir)?)?
        };
        let collected = remove_unused_objects(history_dir, &in_use)?;
        report.removed_objects += collected.removed;
        report.freed_bytes += collected.removed_bytes;
        let size = dir_size(history_dir)?.saturating_sub(collected.unused_bytes_kept);
        if size <= max_total_bytes {
            break;
        }
        if remove_oldest_automatic(history_dir, &edits, now, &mut report, |_| 1)? == 0 {
            report.still_over_limit = true;
            break;
        }
    }

    // 3. Journal e journal de permissões: só entradas mais novas que
    //    o checkpoint mais antigo ainda vivo (nomeado ou automático),
    //    and in the journal what a review from it needs.
    let checkpoints = {
        let _lock = HistoryLock::acquire(history_dir)?;
        list(history_dir)?
    };
    if let Some(oldest) = checkpoints.iter().min_by_key(|m| m.created_at) {
        report.freed_bytes += prune_journal(history_dir, oldest)?;
        report.freed_bytes += prune_permissions_log(history_dir, oldest.created_at)?;
        let left = read_entries(&journal_path(history_dir))?;
        report.freed_bytes += crate::prompts::prune_prompts(history_dir, &left, oldest.created_at)?;
    }
    Ok(report)
}

/// Removes the oldest automatic checkpoints that may go, as many as
/// `how_many` says of the automatic ones there are; returns how many
/// went. Listed and removed with one lock: a session that starts now may
/// make the last one's checkpoint its own.
fn remove_oldest_automatic(
    history_dir: &Path,
    edits: &HashMap<Author, u64>,
    now: u64,
    report: &mut PruneReport,
    how_many: impl FnOnce(usize) -> usize,
) -> io::Result<usize> {
    let _lock = HistoryLock::acquire(history_dir)?;
    let manifests = list(history_dir)?;
    let current = open_session_checkpoints(history_dir, &manifests, edits, now)?;
    let automatic = manifests.iter().filter(|m| m.automatic);
    let how_many = how_many(automatic.clone().count());
    let mut removed = 0;
    for manifest in automatic
        .filter(|m| !current.contains(&m.id))
        .take(how_many)
    {
        let dir = checkpoints_dir(history_dir).join(&manifest.id);
        report.freed_bytes += size_of(&dir)?;
        fs::remove_dir_all(&dir)?;
        report.removed_checkpoints.push(manifest.id.clone());
        removed += 1;
    }
    Ok(removed)
}

/// How long a session that never said it ended counts as going on after
/// the last sign of it: it crashed, was killed, or its agent doesn't
/// tell.
const SESSION_LIMIT: u64 = crate::agent_events::KEPT_FOR;

/// The checkpoints of the agent sessions still going on, which pruning
/// never removes: a review of the session starts from there. A session
/// ends when it says so (`SessionEnd`), and again if it was resumed in
/// between; without that, [`SESSION_LIMIT`] after it last started,
/// edited or did anything its hooks tell.
fn open_session_checkpoints(
    history_dir: &Path,
    manifests: &[CheckpointManifest],
    edits: &HashMap<Author, u64>,
    now: u64,
) -> io::Result<HashSet<String>> {
    let mut last_sign = edits.clone();
    let mut sign = |session: Author, ts: u64| {
        let last = last_sign.entry(session).or_default();
        *last = ts.max(*last);
    };
    for manifest in manifests.iter().filter(|m| m.is_session_start()) {
        sign(manifest.author.clone(), manifest.created_at);
    }
    let mut ended: HashSet<Author> = HashSet::new();
    for event in crate::agent_events::read_agent_events(history_dir)? {
        let session = Author::Ai {
            agent: event.agent,
            session: event.session,
        };
        if event.event == AgentEventKind::SessionEnd {
            ended.insert(session.clone());
        } else {
            ended.remove(&session);
        }
        sign(session, event.ts);
    }
    let open: Vec<Author> = last_sign
        .into_iter()
        .filter(|(session, ts)| !ended.contains(session) && now.saturating_sub(*ts) < SESSION_LIMIT)
        .map(|(session, _)| session)
        .collect();
    Ok(manifests
        .iter()
        .filter(|m| open.iter().any(|session| m.is_session_start_of(session)))
        .map(|m| m.id.clone())
        .collect())
}

/// When each agent session last edited, for [`open_session_checkpoints`]:
/// apart because reading the whole journal takes too long for a lock.
fn last_edits_of_sessions(history_dir: &Path) -> io::Result<HashMap<Author, u64>> {
    let mut last = HashMap::new();
    for entry in read_entries(&journal_path(history_dir))? {
        if matches!(entry.author, Author::Ai { .. }) {
            let ts = last.entry(entry.author).or_default();
            *ts = entry.ts_end.max(*ts);
        }
    }
    Ok(last)
}

#[derive(Debug, Default)]
struct Collected {
    removed: usize,
    removed_bytes: u64,
    /// The size of the unused objects still in their grace period.
    unused_bytes_kept: u64,
}

/// The hash of every object something in the history points to.
fn objects_in_use(
    history_dir: &Path,
    surviving: &[CheckpointManifest],
) -> io::Result<HashSet<String>> {
    let checkpoints = surviving
        .iter()
        .flat_map(|m| m.files.iter().filter_map(|f| f.content_hash.clone()));
    // One record per file, so only its latest save.
    let last_saves = crate::last_save::list(history_dir)?;
    // What a file goes back to when restoring a checkpoint from before
    // ae first saw it.
    let originals = crate::originals::list(history_dir)?;
    // The "before" of an agent's edit still going on.
    let pending = crate::hook_pending::list(history_dir)?;
    Ok(checkpoints
        .chain(last_saves.into_iter().map(|save| save.hash))
        .chain(originals.into_iter().filter_map(|o| o.content_hash))
        .chain(pending.into_iter().map(|edit| edit.content_hash))
        .collect())
}

/// How many objects are deleted with one lock.
const REMOVED_AT_ONCE: usize = 64;

/// Deletes the objects not `in_use`, except the ones stored less than
/// [`UNUSED_OBJECT_GRACE`] ago: `in_use` may be from before they were.
fn remove_unused_objects(history_dir: &Path, in_use: &HashSet<String>) -> io::Result<Collected> {
    let entries = match fs::read_dir(objects_dir(history_dir)) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Collected::default()),
        Err(err) => return Err(err),
    };

    let mut collected = Collected::default();
    let mut expired = Vec::new();
    for entry in entries {
        let entry = entry?;
        if in_use.contains(entry.file_name().to_string_lossy().as_ref()) {
            continue;
        }
        match expired_size(&entry.path())? {
            Ok(_) => expired.push(entry.path()),
            Err(kept) => collected.unused_bytes_kept += kept,
        }
    }
    for paths in expired.chunks(REMOVED_AT_ONCE) {
        let _lock = HistoryLock::acquire(history_dir)?;
        for path in paths {
            // Again: it may have been stored since, and be in use.
            match expired_size(path)? {
                Ok(size) => {
                    fs::remove_file(path)?;
                    collected.removed += 1;
                    collected.removed_bytes += size;
                }
                Err(kept) => collected.unused_bytes_kept += kept,
            }
        }
    }
    Ok(collected)
}

/// The size of an unused object: `Ok` if its grace period is over, `Err`
/// if it stays.
fn expired_size(object: &Path) -> io::Result<Result<u64, u64>> {
    let metadata = match fs::metadata(object) {
        Ok(metadata) => metadata,
        // A temporary file that got its name.
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Err(0)),
        Err(err) => return Err(err),
    };
    // An error is a time in the future: a clock that went back.
    let expired = crate::clock::system_now()
        .duration_since(metadata.modified()?)
        .is_ok_and(|age| age >= UNUSED_OBJECT_GRACE);
    let size = metadata.len();
    Ok(if expired { Ok(size) } else { Err(size) })
}

/// Keeps the entries since `oldest`, and each file's from its last save
/// before it on: text typed by then and not saved is a change in a
/// review from that checkpoint, and these say who typed it
/// (docs/decisions/0008-modo-de-revisao.md, text not saved yet).
fn prune_journal(history_dir: &Path, oldest: &CheckpointManifest) -> io::Result<u64> {
    let originals = crate::originals::list(history_dir)?;
    rewrite_log(history_dir, &journal_path(history_dir), |text| {
        let (lines, entries): (Vec<&str>, Vec<JournalEntry>) =
            parse_lines(text)?.into_iter().unzip();
        let mut files: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, entry) in entries.iter().enumerate() {
            files.entry(&entry.file).or_default().push(index);
        }
        let mut kept = vec![true; lines.len()];
        for (file, mut indexes) in files {
            // The order and the cut of `crate::review`'s own search.
            indexes.sort_by_key(|&index| entries[index].ts_start);
            let before = indexes
                .iter()
                .position(|&index| entries[index].ts_end >= oldest.created_at)
                .unwrap_or(indexes.len());
            // Without the text there is no telling: all of them stay.
            let Some(saved) = text_reviewed_from(history_dir, oldest, &originals, file) else {
                continue;
            };
            let earlier: Vec<JournalEntry> = indexes[..before]
                .iter()
                .map(|&index| entries[index].clone())
                .collect();
            for &index in &indexes[..surely_saved(&earlier, &saved)] {
                kept[index] = false;
            }
        }
        let kept = lines.iter().zip(kept).filter(|(_, kept)| *kept);
        Ok(kept.flat_map(|(line, _)| [line, "\n"]).collect())
    })
}

/// The "before" of `file` in a review from `checkpoint`: what the
/// checkpoint has, or the original of a file it doesn't have. `None` if
/// that text can't be read.
fn text_reviewed_from(
    history_dir: &Path,
    checkpoint: &CheckpointManifest,
    originals: &[crate::OriginalEntry],
    file: &str,
) -> Option<String> {
    if let Some(file) = checkpoint.files.iter().find(|f| f.path == file) {
        return read_file_text(history_dir, file).ok();
    }
    let original = originals.iter().find(|o| o.path == file && o.existed);
    match original.and_then(|o| o.content_hash.as_deref()) {
        Some(hash) => {
            let bytes = read_object(history_dir, hash).ok()?;
            Some(String::from_utf8_lossy(&bytes).into_owned())
        }
        None => Some(String::new()),
    }
}

/// Como [`prune_journal`], pra `permissions_log.jsonl` (ADR 0006 §5,
/// etapa 3d) — só entradas mais novas que o checkpoint sobrevivente
/// mais antigo.
fn prune_permissions_log(history_dir: &Path, cutoff: u64) -> io::Result<u64> {
    let path = crate::permissions::permission_log_path(history_dir);
    rewrite_log(history_dir, &path, |text| {
        let mut kept = String::new();
        for line in text.split_inclusive('\n').filter(|line| *line != "\n") {
            let entry: crate::PermissionDecisionEntry = serde_json::from_str(line)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
            if entry.ts >= cutoff {
                kept.push_str(line);
            }
        }
        Ok(kept)
    })
}

fn dir_size(history_dir: &Path) -> io::Result<u64> {
    Ok(size_of(&objects_dir(history_dir))? + size_of(&checkpoints_dir(history_dir))?)
}

/// The size of a directory and all that is in it. What goes away while
/// it is measured counts as nothing.
fn size_of(dir: &Path) -> io::Result<u64> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };
    let mut total = 0u64;
    for entry in entries {
        let entry = entry?;
        total += match entry.metadata() {
            Ok(metadata) if metadata.is_dir() => size_of(&entry.path())?,
            Ok(metadata) => metadata.len(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => 0,
            Err(err) => return Err(err),
        };
    }
    Ok(total)
}

/// Makes every object look stored two hours ago, past the grace
/// period of the unused ones.
#[cfg(test)]
pub(crate) fn age_objects(dir: &Path) {
    let two_hours_ago = crate::clock::system_now() - 2 * UNUSED_OBJECT_GRACE;
    for object in fs::read_dir(objects_dir(dir)).unwrap() {
        let object = fs::OpenOptions::new()
            .write(true)
            .open(object.unwrap().path());
        object.unwrap().set_modified(two_hours_ago).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Long after everything the tests do.
    const NOW: u64 = 1_000_000_000;
    use crate::journal::Journal;

    fn file(path: &str, content: &str) -> (String, Vec<u8>) {
        (path.to_string(), content.as_bytes().to_vec())
    }

    fn english_catalog() -> ae_translations::Catalog {
        ae_translations::Catalog::load("en", None).0
    }

    /// Exhaustive error coverage (docs/decisions/0016-i18n.md §5):
    /// one sample per `ExcludedReason` variant, each resolving to a
    /// real English catalog entry. The `match` with no `_` arm is the
    /// actual check — it fails to compile the day a new variant is
    /// added here without a sample.
    #[test]
    fn every_excluded_reason_variant_resolves_to_a_key_in_english() {
        let samples = [ExcludedReason::TooLarge, ExcludedReason::NotUtf8];
        fn exhaustive(reason: &ExcludedReason) {
            match reason {
                ExcludedReason::TooLarge | ExcludedReason::NotUtf8 => {}
            }
        }

        let catalog = english_catalog();
        for reason in &samples {
            exhaustive(reason);
            let key = reason.catalog_key();
            assert_ne!(
                catalog.get(key),
                key,
                "missing english catalog entry for {key:?}"
            );
        }
    }

    #[test]
    fn cria_checkpoint_e_grava_o_conteudo_em_objects() {
        let dir = tempfile::tempdir().unwrap();
        let files = [file("a.txt", "conteudo a"), file("b.txt", "conteudo b")];

        let created = create(dir.path(), "primeiro", Author::User, 100, false, &files).unwrap();

        assert_eq!(created.manifest.files.len(), 2);
        assert!(created.excluded.is_empty());
        for f in &created.manifest.files {
            let hash = f.content_hash.as_ref().expect("deveria ter hash");
            assert!(dir.path().join("objects").join(hash).exists());
        }
        assert_eq!(created.manifest.id, "100-primeiro");
        assert!(!created.manifest.automatic);
    }

    #[test]
    fn conteudo_identico_entre_checkpoints_nao_duplica_objeto() {
        let dir = tempfile::tempdir().unwrap();
        let files = [file("a.txt", "mesmo conteudo")];

        create(dir.path(), "um", Author::User, 100, false, &files).unwrap();
        create(dir.path(), "dois", Author::User, 200, false, &files).unwrap();

        let objects: Vec<_> = fs::read_dir(dir.path().join("objects")).unwrap().collect();
        assert_eq!(
            objects.len(),
            1,
            "o mesmo conteúdo não deveria duplicar o objeto"
        );
    }

    #[test]
    fn arquivo_grande_demais_fica_de_fora_mas_registrado() {
        let dir = tempfile::tempdir().unwrap();
        let grande = "x".repeat(MAX_FILE_SIZE + 1);
        let files = [file("grande.txt", &grande)];

        let created = create(dir.path(), "cp", Author::User, 100, false, &files).unwrap();

        assert_eq!(created.excluded.len(), 1);
        assert_eq!(created.excluded[0].path, "grande.txt");
        assert_eq!(created.excluded[0].reason, ExcludedReason::TooLarge);
        assert_eq!(created.manifest.files[0].size, grande.len());
        assert!(created.manifest.files[0].content_hash.is_none());
        assert!(
            fs::read_dir(dir.path().join("objects"))
                .unwrap()
                .next()
                .is_none(),
            "não deveria ter gravado nada em objects/"
        );
    }

    #[test]
    fn arquivo_nao_utf8_fica_de_fora_mas_registrado() {
        let dir = tempfile::tempdir().unwrap();
        let files = [("binario.bin".to_string(), vec![0xFF, 0xFE, 0x00])];

        let created = create(dir.path(), "cp", Author::User, 100, false, &files).unwrap();

        assert_eq!(created.excluded.len(), 1);
        assert_eq!(created.excluded[0].reason, ExcludedReason::NotUtf8);
        assert!(created.manifest.files[0].content_hash.is_none());
    }

    #[test]
    fn list_devolve_em_ordem_cronologica() {
        let dir = tempfile::tempdir().unwrap();
        create(dir.path(), "terceiro", Author::User, 300, false, &[]).unwrap();
        create(dir.path(), "primeiro", Author::User, 100, false, &[]).unwrap();
        create(dir.path(), "segundo", Author::User, 200, false, &[]).unwrap();

        let names: Vec<String> = list(dir.path())
            .unwrap()
            .into_iter()
            .map(|m| m.name)
            .collect();
        assert_eq!(names, vec!["primeiro", "segundo", "terceiro"]);
    }

    #[test]
    fn list_sem_nenhum_checkpoint_e_vazia() {
        let dir = tempfile::tempdir().unwrap();
        assert!(list(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn diff_detecta_adicionado_removido_modificado_e_inalterado() {
        let dir = tempfile::tempdir().unwrap();
        let before = [
            file("modificado.txt", "linha um\nlinha dois\n"),
            file("removido.txt", "vai sair\n"),
            file("igual.txt", "nunca muda\n"),
        ];
        let after = [
            file("modificado.txt", "linha um\nlinha dois mudou\n"),
            file("adicionado.txt", "chegou agora\n"),
            file("igual.txt", "nunca muda\n"),
        ];
        let from = create(dir.path(), "antes", Author::User, 100, false, &before).unwrap();
        let to = create(dir.path(), "depois", Author::User, 200, false, &after).unwrap();

        let diffs = diff(dir.path(), &from.manifest.id, &to.manifest.id).unwrap();
        let find = |path: &str| diffs.iter().find(|d| d.path == path).unwrap();

        assert_eq!(find("adicionado.txt").change, FileChange::Added);
        assert!(find("adicionado.txt").unified.contains("chegou agora"));

        assert_eq!(find("removido.txt").change, FileChange::Removed);
        assert!(find("removido.txt").unified.contains("vai sair"));

        assert_eq!(find("modificado.txt").change, FileChange::Modified);
        assert!(find("modificado.txt").unified.contains("linha dois mudou"));

        assert_eq!(find("igual.txt").change, FileChange::Unchanged);
        assert!(find("igual.txt").unified.is_empty());
    }

    #[test]
    fn diff_com_checkpoint_inexistente_e_erro() {
        let dir = tempfile::tempdir().unwrap();
        let cp = create(dir.path(), "cp", Author::User, 100, false, &[]).unwrap();

        let err = diff(dir.path(), &cp.manifest.id, "999-fantasma").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn diff_against_current_compara_checkpoint_contra_memoria() {
        // docs/decisions/0008-modo-de-revisao.md §2: o "depois" é o
        // estado vivo (buffer/disco), nunca um segundo checkpoint.
        let dir = tempfile::tempdir().unwrap();
        let before = [
            file("modificado.txt", "linha um\nlinha dois\n"),
            file("removido.txt", "vai sair\n"),
            file("igual.txt", "nunca muda\n"),
        ];
        let from = create(dir.path(), "antes", Author::User, 100, false, &before).unwrap();

        let current = vec![
            (
                "modificado.txt".to_string(),
                "linha um\nlinha dois mudou\n".to_string(),
            ),
            ("igual.txt".to_string(), "nunca muda\n".to_string()),
            ("adicionado.txt".to_string(), "chegou agora\n".to_string()),
        ];

        let diffs = diff_against_current(dir.path(), &from.manifest.id, &current).unwrap();
        let find = |path: &str| diffs.iter().find(|d| d.path == path).unwrap();

        assert_eq!(find("adicionado.txt").change, FileChange::Added);
        assert_eq!(find("removido.txt").change, FileChange::Removed);
        assert_eq!(find("modificado.txt").change, FileChange::Modified);
        assert!(find("modificado.txt").unified.contains("linha dois mudou"));
        assert_eq!(find("igual.txt").change, FileChange::Unchanged);
        assert!(find("igual.txt").unified.is_empty());
    }

    #[test]
    fn diff_against_current_com_checkpoint_inexistente_e_erro() {
        let dir = tempfile::tempdir().unwrap();
        let err = diff_against_current(dir.path(), "999-fantasma", &[]).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn file_text_at_checkpoint_le_o_conteudo_rastreado() {
        let dir = tempfile::tempdir().unwrap();
        let cp = create(
            dir.path(),
            "cp",
            Author::User,
            100,
            false,
            &[file("a.txt", "conteudo")],
        )
        .unwrap();

        assert_eq!(
            file_text_at_checkpoint(dir.path(), &cp.manifest.id, "a.txt").unwrap(),
            Some("conteudo".to_string())
        );
        assert_eq!(
            file_text_at_checkpoint(dir.path(), &cp.manifest.id, "nunca-rastreado.txt").unwrap(),
            None
        );
    }

    #[test]
    fn text_hunks_devolve_o_texto_exato_de_cada_trecho_com_linha_de_inicio() {
        let old = "um\ndois\ntres\nquatro\ncinco\n";
        let new = "um\nDOIS\ntres\nquatro\nCINCO\n";
        let hunks = text_hunks(old, new);
        assert_eq!(
            hunks.len(),
            2,
            "duas regiões mudaram, separadas por contexto"
        );

        assert_eq!(hunks[0].old_start_line, 2);
        assert_eq!(hunks[0].old_text, "dois\n");
        assert_eq!(hunks[0].new_start_line, 2);
        assert_eq!(hunks[0].new_text, "DOIS\n");

        assert_eq!(hunks[1].old_start_line, 5);
        assert_eq!(hunks[1].old_text, "cinco\n");
        assert_eq!(hunks[1].new_start_line, 5);
        assert_eq!(hunks[1].new_text, "CINCO\n");
    }

    #[test]
    fn text_hunks_insercao_pura_tem_lado_antigo_vazio() {
        let old = "a\nb\n";
        let new = "a\nnovo\nb\n";
        let hunks = text_hunks(old, new);
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].old_text, "");
        assert_eq!(hunks[0].new_text, "novo\n");
    }

    #[test]
    fn a_hunk_says_everywhere_it_may_have_been_made() {
        let reach = |old: &str, new: &str| -> Vec<(usize, usize)> {
            let places = hunk_places(old, new, &text_hunks(old, new));
            places.iter().map(HunkPlace::reach).collect()
        };
        // A blank line, added and taken out: beside the "a" or after.
        assert_eq!(reach("a\nb\n", "a\n\nb\n"), [(1, 3)]);
        assert_eq!(reach("a\n\nb\n", "a\nb\n"), [(1, 2)]);
        assert_eq!(reach("a\r\nb", "a\r\n\r\nb"), [(1, 5)]);
        // Another among blank lines: any of them.
        assert_eq!(reach("a\n\n\nb\n", "a\n\n\n\nb\n"), [(1, 5)]);
        // Text that is like nothing around it has one place, and so has
        // text that was changed.
        assert_eq!(reach("a\nb\n", "a\nnew\nb\n"), [(1, 6)]);
        assert_eq!(reach("a\nb\nc\n", "a\nX\nc\n"), [(2, 4)]);
        // Never into the hunk beside it.
        assert_eq!(reach("a\nb\n", "A\nb\n\n"), [(0, 2), (3, 5)]);
        // At the ends of the text, and with characters of many bytes.
        assert_eq!(reach("", "\n"), [(0, 1)]);
        assert_eq!(reach("\n\n", ""), [(0, 0)]);
        assert_eq!(reach("\u{6f22}\nb", "\u{6f22}\n\nb"), [(1, 3)]);
    }

    #[test]
    fn text_hunks_sem_diferenca_e_vazio() {
        assert!(text_hunks("igual\n", "igual\n").is_empty());
    }

    #[test]
    fn read_object_le_o_conteudo_gravado_por_create() {
        let dir = tempfile::tempdir().unwrap();
        let created = create(
            dir.path(),
            "cp",
            Author::User,
            100,
            false,
            &[file("a.txt", "conteudo")],
        )
        .unwrap();
        let hash = created.manifest.files[0].content_hash.as_ref().unwrap();

        let bytes = read_object(dir.path(), hash).unwrap();
        assert_eq!(bytes, b"conteudo");
    }

    fn automatic_checkpoint(dir: &Path, name: &str, now: u64) {
        create(dir, name, Author::User, now, true, &[]).unwrap();
    }

    fn named_checkpoint(dir: &Path, name: &str, now: u64) {
        create(dir, name, Author::User, now, false, &[]).unwrap();
    }

    #[test]
    fn poda_mantem_so_os_automaticos_mais_recentes() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..25 {
            automatic_checkpoint(dir.path(), &format!("auto-{i}"), 1000 + i);
        }

        let report = prune_with_limits(dir.path(), 20, MAX_TOTAL_SIZE_BYTES, NOW).unwrap();

        assert_eq!(report.removed_checkpoints.len(), 5);
        let remaining = list(dir.path()).unwrap();
        assert_eq!(remaining.len(), 20);
        assert_eq!(
            remaining[0].name, "auto-5",
            "deveria ter removido os 5 mais antigos"
        );
    }

    #[test]
    fn poda_nunca_remove_um_checkpoint_nomeado_por_quantidade() {
        let dir = tempfile::tempdir().unwrap();
        named_checkpoint(dir.path(), "importante", 500);
        for i in 0..25 {
            automatic_checkpoint(dir.path(), &format!("auto-{i}"), 1000 + i);
        }

        prune_with_limits(dir.path(), 20, MAX_TOTAL_SIZE_BYTES, NOW).unwrap();

        let remaining = list(dir.path()).unwrap();
        assert!(remaining.iter().any(|m| m.name == "importante"));
        assert_eq!(remaining.iter().filter(|m| m.automatic).count(), 20);
    }

    #[test]
    fn poda_por_tamanho_remove_automaticos_mais_antigos_primeiro() {
        let dir = tempfile::tempdir().unwrap();
        let conteudo = [file("a.txt", &"x".repeat(100))];
        automatic_checkpoint_com_conteudo(dir.path(), "velho", 100, &conteudo);
        automatic_checkpoint_com_conteudo(dir.path(), "novo", 200, &conteudo);

        // cada checkpoint tem ~100 bytes de conteúdo (deduplicado, então só
        // 1 objeto de ~100 bytes no total) mais o manifesto; um limite de
        // 1 byte força a poda por tamanho a agir.
        let report = prune_with_limits(dir.path(), MAX_AUTOMATIC_CHECKPOINTS, 1, NOW).unwrap();

        let remaining = list(dir.path()).unwrap();
        assert!(
            remaining.len() < 2,
            "deveria ter removido pelo menos um checkpoint por tamanho"
        );
        if !remaining.is_empty() {
            assert_eq!(
                remaining[0].name, "novo",
                "o mais antigo deveria ter sido removido primeiro"
            );
        }
        assert!(!report.removed_checkpoints.is_empty());
    }

    fn automatic_checkpoint_com_conteudo(
        dir: &Path,
        name: &str,
        now: u64,
        files: &[(String, Vec<u8>)],
    ) {
        create(dir, name, Author::User, now, true, files).unwrap();
    }

    #[test]
    fn poda_para_e_avisa_se_so_restarem_nomeados_e_ainda_exceder() {
        let dir = tempfile::tempdir().unwrap();
        let conteudo = [file("a.txt", &"x".repeat(100))];
        named_checkpoint_com_conteudo(dir.path(), "nomeado", 100, &conteudo);

        let report = prune_with_limits(dir.path(), MAX_AUTOMATIC_CHECKPOINTS, 1, NOW).unwrap();

        assert!(report.still_over_limit);
        assert_eq!(
            list(dir.path()).unwrap().len(),
            1,
            "o nomeado não deveria ser removido"
        );
    }

    fn named_checkpoint_com_conteudo(
        dir: &Path,
        name: &str,
        now: u64,
        files: &[(String, Vec<u8>)],
    ) {
        create(dir, name, Author::User, now, false, files).unwrap();
    }

    #[test]
    fn poda_coleta_objetos_orfaos_mas_preserva_os_referenciados() {
        let dir = tempfile::tempdir().unwrap();
        let unico = [file("so-no-velho.txt", "conteudo unico")];
        let compartilhado = [file("compartilhado.txt", "conteudo compartilhado")];

        automatic_checkpoint_com_conteudo(dir.path(), "velho", 100, &unico);
        let mut ambos = compartilhado.to_vec();
        ambos.extend(unico.iter().cloned());
        // o "novo" também referencia "compartilhado.txt" — deve sobreviver.
        automatic_checkpoint_com_conteudo(
            dir.path(),
            "novo",
            100 + MAX_AUTOMATIC_CHECKPOINTS as u64 + 1,
            &compartilhado,
        );

        age_objects(dir.path());
        prune_with_limits(dir.path(), 1, MAX_TOTAL_SIZE_BYTES, NOW).unwrap();

        let objects: Vec<String> = fs::read_dir(dir.path().join("objects"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(
            objects.len(),
            1,
            "só o objeto do checkpoint sobrevivente deveria restar"
        );
    }

    /// Every pair of texts of up to four lines, of three different ones:
    /// one of them is "a\r", which is not the end of a line here.
    #[test]
    fn hunks_always_turn_the_old_text_into_the_new() {
        let mut texts = vec![String::new()];
        for _ in 0..4 {
            let longer = texts
                .iter()
                .flat_map(|text| ["\n", "a\rb\n", "c\n"].map(|line| format!("{text}{line}")));
            let longer: Vec<_> = longer.chain(texts.clone()).collect();
            texts = longer;
            texts.sort();
            texts.dedup();
        }
        assert_eq!(texts.len(), 1 + 3 + 9 + 27 + 81);
        for old in &texts {
            for new in &texts {
                let mut lines = lines_with_endings(old);
                let hunks = text_hunks(old, new);
                for hunk in hunks.iter().rev() {
                    let from = hunk.old_start_line - 1;
                    let removed = lines_with_endings(&hunk.old_text);
                    assert_eq!(lines[from..from + removed.len()], removed);
                    lines.splice(from..from + removed.len(), [hunk.new_text.as_str()]);
                    let before = &lines_with_endings(new)[..hunk.new_start_line - 1];
                    assert_eq!(before.len() + 1, hunk.new_start_line);
                }
                assert_eq!(lines.concat(), *new, "from {old:?}");
            }
        }
    }

    #[test]
    fn hunks_cut_short_by_the_limit_still_make_the_new_text() {
        let numbers = |step: usize| (0..500).map(move |i| i * step % 501);
        let text = |step| numbers(step).map(|n| format!("{n}\n")).collect::<String>();
        let (old, new) = (text(7), text(11));
        let hunks = text_hunks_within(&old, &new, Duration::ZERO);
        assert!(hunks.len() < text_hunks(&old, &new).len());

        let mut lines = lines_with_endings(&old);
        for hunk in hunks.iter().rev() {
            let start = hunk.old_start_line - 1;
            let end = start + lines_with_endings(&hunk.old_text).len();
            assert_eq!(lines[start..end].concat(), hunk.old_text);
            lines.splice(start..end, [hunk.new_text.as_str()]);
        }
        assert_eq!(lines.concat(), new);
    }

    #[test]
    fn pruning_keeps_the_text_of_each_files_latest_save_only() {
        let dir = tempfile::tempdir().unwrap();
        for (file, text) in [("a.txt", "a1"), ("b.txt", "b1"), ("a.txt", "a2")] {
            crate::last_save::record_last_save(dir.path(), file, text.as_bytes(), Author::User)
                .unwrap();
        }
        age_objects(dir.path());
        crate::prune(dir.path()).unwrap();

        let kept = |text: &str| read_object(dir.path(), &hash_bytes(text.as_bytes())).is_ok();
        assert_eq!([kept("a1"), kept("a2"), kept("b1")], [false, true, true]);
    }

    #[test]
    fn pruning_by_size_removes_only_as_many_checkpoints_as_it_takes() {
        let dir = tempfile::tempdir().unwrap();
        for (i, letter) in ["a", "b", "c", "d", "e"].into_iter().enumerate() {
            let files = [file("a.txt", &letter.repeat(100_000))];
            automatic_checkpoint_com_conteudo(dir.path(), letter, 100 + i as u64, &files);
        }

        age_objects(dir.path());
        // Unused but recent: stays, and costs no checkpoint its place.
        store_object(dir.path(), &[b'z'; 100_000]).unwrap();

        let report = prune_with_limits(dir.path(), 20, 350_000, NOW).unwrap();

        assert_eq!(report.removed_checkpoints, ["100-a", "101-b"]);
        assert_eq!(report.removed_objects, 2);
        assert!(!report.still_over_limit);
    }

    #[test]
    fn pruning_keeps_the_text_of_an_edit_going_on() {
        let dir = tempfile::tempdir().unwrap();
        crate::record_pending(dir.path(), "tool-1", "/p/a.txt", b"before").unwrap();
        age_objects(dir.path());

        crate::prune(dir.path()).unwrap();

        let pending = crate::take_pending(dir.path(), "tool-1").unwrap().unwrap();
        // Taken, nothing points to the text any more, and the hook has
        // yet to read it.
        crate::prune(dir.path()).unwrap();
        assert_eq!(
            read_object(dir.path(), &pending.content_hash).unwrap(),
            b"before"
        );
    }

    /// The hook stores its text between the two halves of a prune: a
    /// new one, and one that was already there, old and unused.
    #[test]
    fn a_text_stored_after_prune_saw_what_is_in_use_survives_it() {
        let dir = tempfile::tempdir().unwrap();
        for text in ["seen before", "unused"] {
            store_object(dir.path(), text.as_bytes()).unwrap();
        }
        age_objects(dir.path());

        let in_use = objects_in_use(dir.path(), &[]).unwrap();
        for text in ["new", "seen before"] {
            crate::record_pending(dir.path(), text, "/p/a.txt", text.as_bytes()).unwrap();
        }
        let collected = remove_unused_objects(dir.path(), &in_use).unwrap();

        let kept = |text: &str| read_object(dir.path(), &hash_bytes(text.as_bytes())).is_ok();
        assert_eq!(
            [kept("new"), kept("seen before"), kept("unused")],
            [true, true, false]
        );
        assert_eq!(collected.removed, 1);
    }

    #[test]
    fn a_checkpoint_removed_halfway_doesnt_hide_the_others() {
        let dir = tempfile::tempdir().unwrap();
        automatic_checkpoint(dir.path(), "whole", 200);
        fs::create_dir_all(checkpoints_dir(dir.path()).join("100-half")).unwrap();
        assert_eq!(list(dir.path()).unwrap().len(), 1);
        assert_eq!(left_after_pruning(dir.path(), NOW), [0; 0]);
    }

    #[test]
    fn pruning_tells_how_much_it_freed() {
        let dir = tempfile::tempdir().unwrap();
        let files = [file("a", &"x".repeat(1000))];
        automatic_checkpoint_com_conteudo(dir.path(), "old", 100, &files);
        automatic_checkpoint(dir.path(), "new", 200);
        age_objects(dir.path());
        let before = dir_size(dir.path()).unwrap();
        let report = prune_with_limits(dir.path(), 1, MAX_TOTAL_SIZE_BYTES, NOW).unwrap();
        assert!(report.freed_bytes > 1000);
        assert_eq!(report.freed_bytes, before - dir_size(dir.path()).unwrap());
    }

    /// What is left after pruning all that can go, by its time.
    fn left_after_pruning(history_dir: &Path, now: u64) -> Vec<u64> {
        let report = prune_with_limits(history_dir, 0, 1, now).unwrap();
        let left = list(history_dir).unwrap();
        assert_eq!(report.still_over_limit, !left.is_empty());
        left.iter().map(|m| m.created_at).collect()
    }

    fn tell(history_dir: &Path, ts: u64, name: &str, event: AgentEventKind) {
        let event = crate::AgentEvent {
            ts,
            agent: "claude-code".to_string(),
            session: name.to_string(),
            event,
            error: None,
            by: None,
            waits_for: None,
            tool: None,
            terminal: None,
        };
        crate::append_agent_event(history_dir, &event).unwrap();
    }

    fn started(history_dir: &Path, name: &str, now: u64) {
        let files = one_file(&format!("text at {now}"));
        create_session_start(history_dir, session("claude-code", name), now, &files).unwrap();
        tell(history_dir, now, name, AgentEventKind::SessionStart);
    }

    #[test]
    fn pruning_keeps_the_checkpoint_of_every_session_still_going_on() {
        let dir = tempfile::tempdir().unwrap();
        for (name, now) in [("one", 100), ("over", 200), ("two", 300), ("back", 400)] {
            started(dir.path(), name, now);
        }
        automatic_checkpoint(dir.path(), "newer", 500);
        tell(dir.path(), 600, "over", AgentEventKind::SessionEnd);
        tell(dir.path(), 610, "back", AgentEventKind::SessionEnd);
        tell(dir.path(), 620, "back", AgentEventKind::SessionStart);
        // Nothing tells a turn ended from a session ended but its name.
        tell(dir.path(), 630, "two", AgentEventKind::Stop);

        assert_eq!(left_after_pruning(dir.path(), 700), [100, 300, 400]);
        tell(dir.path(), 710, "two", AgentEventKind::SessionEnd);
        assert_eq!(left_after_pruning(dir.path(), 720), [100, 400]);
    }

    #[test]
    fn a_session_that_never_ended_counts_for_a_day_after_its_last_sign() {
        let dir = tempfile::tempdir().unwrap();
        started(dir.path(), "died", 100);
        started(dir.path(), "edits", 200);
        started(dir.path(), "asks", 300);
        // An agent without the hooks: only its checkpoint and its edits.
        let files = one_file("another text");
        let quiet = session("another", "a");
        create_session_start(dir.path(), quiet, 400, &files).unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        let edits = session("claude-code", "edits");
        journal
            .record(1_000, edits, "edit", "/p/a.txt", 0, 0, "", "x")
            .unwrap();
        journal.flush(1_000).unwrap();
        tell(dir.path(), 2_000, "asks", AgentEventKind::Notification);

        let after = |ts| SESSION_LIMIT + ts;
        assert_eq!(
            left_after_pruning(dir.path(), after(99)),
            [100, 200, 300, 400]
        );
        assert_eq!(left_after_pruning(dir.path(), after(100)), [200, 300, 400]);
        assert_eq!(left_after_pruning(dir.path(), after(999)), [200, 300]);
        assert_eq!(left_after_pruning(dir.path(), after(1_000)), [300]);
        assert_eq!(left_after_pruning(dir.path(), after(2_000)), [0; 0]);
    }

    #[test]
    fn a_shared_checkpoint_stays_while_any_of_its_sessions_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        for (name, now) in [("first", 100), ("second", 200)] {
            let author = session("claude-code", name);
            create_session_start(dir.path(), author, now, &one_file("same")).unwrap();
            tell(dir.path(), now, name, AgentEventKind::SessionStart);
        }
        tell(dir.path(), 300, "first", AgentEventKind::SessionEnd);
        assert_eq!(left_after_pruning(dir.path(), 400), [100]);
        tell(dir.path(), 500, "second", AgentEventKind::SessionEnd);
        assert_eq!(left_after_pruning(dir.path(), 600), [0; 0]);
    }

    /// Every entry left after a pruning, by what it inserted.
    fn journal_after_pruning(dir: &Path) -> Vec<String> {
        prune_with_limits(dir, MAX_AUTOMATIC_CHECKPOINTS, MAX_TOTAL_SIZE_BYTES, NOW).unwrap();
        let entries = read_entries(&journal_path(dir)).unwrap();
        entries.into_iter().map(|e| e.inserted).collect()
    }

    #[test]
    fn pruning_the_journal_keeps_each_files_entries_since_its_last_save() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        for (now, file, removed, inserted) in [
            (10, "saved", "one", "two"),
            (20, "unsaved", "one", "two"),
            (30, "unsaved", "two", "three"),
            (40, "saved", "two", "three"),
            (50, "new", "", "never on the disk"),
            (500, "saved", "three", "four"),
        ] {
            let to = removed.len();
            journal
                .record(now, Author::User, "edit", file, 0, to, removed, inserted)
                .unwrap();
            journal.flush(now).unwrap();
        }
        let files = [file("saved", "three"), file("unsaved", "two")];
        automatic_checkpoint_com_conteudo(dir.path(), "cp", 100, &files);
        automatic_checkpoint_com_conteudo(dir.path(), "newer", 600, &files);

        let left = ["three", "never on the disk", "four"];
        assert_eq!(journal_after_pruning(dir.path()), left);
        assert_eq!(journal_after_pruning(dir.path()), left, "and again");
    }

    #[test]
    fn a_file_whose_saved_text_cant_be_read_keeps_all_its_entries() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        journal
            .record(10, Author::User, "edit", "a", 0, 1, "x", "y")
            .unwrap();
        journal.flush(10).unwrap();
        automatic_checkpoint_com_conteudo(dir.path(), "cp", 100, &[file("a", "y")]);
        fs::remove_file(objects_dir(dir.path()).join(hash_bytes(b"y"))).unwrap();
        assert_eq!(journal_after_pruning(dir.path()), ["y"]);
    }

    #[test]
    fn poda_do_journal_de_permissoes_remove_entradas_mais_antigas_que_o_checkpoint_sobrevivente() {
        use crate::permissions::{PermissionDecision, PermissionDecisionEntry, record_decision};

        let dir = tempfile::tempdir().unwrap();
        let antiga = PermissionDecisionEntry {
            ts: 50,
            agent: "a".to_string(),
            session: "s".to_string(),
            command: "save_file".to_string(),
            effect: "write-file".to_string(),
            decision: PermissionDecision::Denied,
        };
        let nova = PermissionDecisionEntry {
            ts: 500,
            ..antiga.clone()
        };
        record_decision(dir.path(), &antiga).unwrap();
        record_decision(dir.path(), &nova).unwrap();

        automatic_checkpoint(dir.path(), "cp", 100);

        prune_with_limits(
            dir.path(),
            MAX_AUTOMATIC_CHECKPOINTS,
            MAX_TOTAL_SIZE_BYTES,
            NOW,
        )
        .unwrap();

        let entries = crate::permissions::read_decisions(dir.path()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].ts, 500);
    }

    #[test]
    fn poda_sem_nenhuma_decisao_de_permissao_registrada_nao_e_erro() {
        let dir = tempfile::tempdir().unwrap();
        automatic_checkpoint(dir.path(), "cp", 100);

        prune_with_limits(
            dir.path(),
            MAX_AUTOMATIC_CHECKPOINTS,
            MAX_TOTAL_SIZE_BYTES,
            NOW,
        )
        .expect("podar sem permissions_log.jsonl nenhum não deveria falhar");
    }

    #[test]
    fn dois_processos_criando_checkpoints_ao_mesmo_tempo_nao_corrompem_nenhum() {
        // Dois escritores (`ae`, `ae --mcp`) criando
        // checkpoints nomeados diferentes ao mesmo tempo, no mesmo
        // histórico (ADR 0006, revisão da etapa 3c) — cada um
        // continua lendo de volta por inteiro, nunca pela metade.
        let dir = tempfile::tempdir().unwrap();
        let history_dir = dir.path().to_path_buf();
        const CHECKPOINTS_PER_WRITER: usize = 20;

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let run = |tag: &'static str, barrier: std::sync::Arc<std::sync::Barrier>| {
            let history_dir = history_dir.clone();
            std::thread::spawn(move || {
                barrier.wait();
                for i in 0..CHECKPOINTS_PER_WRITER {
                    let files = [file(&format!("{tag}.txt"), &format!("conteudo-{tag}-{i}"))];
                    create(
                        &history_dir,
                        &format!("{tag}-{i}"),
                        Author::User,
                        (i + 1) as u64,
                        false,
                        &files,
                    )
                    .unwrap_or_else(|err| panic!("criar checkpoint {tag}-{i}: {err}"));
                }
            })
        };

        let a = run("a", barrier.clone());
        let b = run("b", barrier);
        a.join().unwrap();
        b.join().unwrap();

        let manifests = list(&history_dir).expect("listar checkpoints");
        assert_eq!(
            manifests.len(),
            CHECKPOINTS_PER_WRITER * 2,
            "nenhum checkpoint deveria ter sido perdido ou sobrescrito"
        );

        // Todo manifesto lido de volta é íntegro, e o objeto que ele
        // referencia existe e tem o conteúdo certo — nenhum
        // incompleto, nenhum pela metade.
        for manifest in &manifests {
            assert_eq!(manifest.files.len(), 1);
            let file = &manifest.files[0];
            let hash = file.content_hash.as_ref().expect("deveria ter hash");
            let content = String::from_utf8(read_object(&history_dir, hash).unwrap()).unwrap();
            // `manifest.name` é "{tag}-{i}" — o conteúdo esperado
            // vem do próprio nome, nunca hardcoded.
            let (tag, i) = manifest.name.split_once('-').expect("nome tag-i");
            assert_eq!(content, format!("conteudo-{tag}-{i}"));
        }
    }

    fn session(agent: &str, id: &str) -> Author {
        Author::Ai {
            agent: agent.to_string(),
            session: id.to_string(),
        }
    }

    fn one_file(content: &str) -> Vec<(String, Vec<u8>)> {
        vec![file("/p/a.txt", content)]
    }

    /// Gabriel's case: the agent opened with one account, closed, and
    /// opened with another 4 seconds later — two sessions, the same 85
    /// files, two identical checkpoints in the list.
    #[test]
    fn a_session_starting_with_nothing_changed_shares_the_last_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let (s1, s2) = (session("claude-code", "s1"), session("claude-code", "s2"));
        let start = |author: &Author, now, content: &str| {
            create_session_start(dir.path(), author.clone(), now, &one_file(content)).unwrap()
        };

        assert!(start(&s1, 100, "v1").is_some());
        assert!(start(&s2, 104, "v1").is_none());
        assert_eq!(list(dir.path()).unwrap().len(), 1);
        assert!(session_start_exists(dir.path(), &s2).unwrap());

        // Both sessions have theirs: resuming or compacting either one
        // mid-work, with the files already changed, creates nothing.
        assert!(start(&s2, 200, "v2").is_none());
        assert!(start(&s1, 201, "v2").is_none());
        assert_eq!(list(dir.path()).unwrap().len(), 1);
    }

    #[test]
    fn a_session_starting_after_a_change_gets_its_own_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let start = |author: Author, now, content: &str| {
            create_session_start(dir.path(), author, now, &one_file(content))
                .unwrap()
                .is_some()
        };
        assert!(start(session("claude-code", "s1"), 100, "v1"));
        assert!(start(session("claude-code", "s2"), 200, "v2"));
        // Another agent never shares: the label names the agent.
        assert!(start(session("other", "s3"), 300, "v2"));
        // A checkpoint of the user's in between isn't a session's.
        create(
            dir.path(),
            "mine",
            Author::User,
            350,
            false,
            &one_file("v2"),
        )
        .unwrap();
        assert!(start(session("claude-code", "s4"), 400, "v2"));
        assert_eq!(list(dir.path()).unwrap().len(), 5);
    }

    /// A change made and undone leaves the same content, but also
    /// journal entries and review marks the new session must not inherit.
    #[test]
    fn a_change_made_and_undone_still_counts_as_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let start = |id: &str, now| {
            create_session_start(dir.path(), session("claude-code", id), now, &one_file("v1"))
                .unwrap()
        };
        let first = start("s1", 100).expect("first session").manifest;

        let mut journal = crate::Journal::open(dir.path()).unwrap();
        journal
            .record(150, Author::User, "insert-char", "/p/a.txt", 0, 0, "", "x")
            .unwrap();
        journal.flush(150).unwrap();
        let second = start("s2", 200).expect("the journal moved on").manifest;
        assert_ne!(first.id, second.id);

        crate::review::record_mark(
            dir.path(),
            &crate::ReviewMark {
                ts: 250,
                reviewer: Author::User,
                from_checkpoint: second.id,
                file: "/p/a.txt".to_string(),
                hunk_hash: "h".to_string(),
                decision: crate::ReviewDecision::Accepted,
            },
        )
        .unwrap();
        assert!(start("s3", 300).is_some(), "a hunk was reviewed");
    }

    #[test]
    fn two_checkpoints_with_one_name_in_the_same_second_are_both_kept() {
        let dir = tempfile::tempdir().unwrap();
        for content in ["v1", "v2"] {
            create(
                dir.path(),
                "same",
                Author::User,
                100,
                false,
                &one_file(content),
            )
            .unwrap();
        }
        let all = list(dir.path()).unwrap();
        let ids: Vec<&str> = all.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["100-same", "100-same-2"]);
    }

    /// The same session's hook configured in two settings files: Claude
    /// Code runs both at once.
    #[test]
    fn two_hooks_of_one_session_at_once_create_one_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    create_session_start(
                        dir.path(),
                        session("claude-code", "s1"),
                        crate::now_unix(),
                        &one_file("v1"),
                    )
                    .unwrap()
                });
            }
        });
        assert_eq!(list(dir.path()).unwrap().len(), 1);
    }
}

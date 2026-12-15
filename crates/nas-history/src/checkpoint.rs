//! Checkpoints nomeados do projeto: um snapshot, num só momento, do
//! conteúdo de **todo arquivo rastreado** (ver `crate::originals`) —
//! não só os que mudaram desde o checkpoint anterior, pra que
//! restaurar um checkpoint antigo saiba o estado de qualquer arquivo,
//! mesmo um tocado por primeira vez depois dele —
//! docs/decisions/0005-historico-com-autoria.md §4 e §5.

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::author::Author;
use crate::journal::{journal_path, read_entries};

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
    pub fn catalog_args(&self) -> Vec<(&'static str, nas_i18n::FluentValue<'static>)> {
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
}

pub struct CreatedCheckpoint {
    pub manifest: CheckpointManifest,
    pub excluded: Vec<ExcludedFile>,
}

/// O que uma poda removeu — pra uma futura mensagem de status.
#[derive(Debug, Clone, Default)]
pub struct PruneReport {
    pub removed_checkpoints: Vec<String>,
    pub removed_objects: usize,
    /// `true` se o limite de tamanho total ainda estava excedido
    /// depois de remover todos os automáticos — nenhum nomeado é
    /// removido só por pressão de espaço (docs/decisions/0005 §5).
    pub stopped_due_to_named_only: bool,
}

pub(crate) fn objects_dir(history_dir: &Path) -> PathBuf {
    history_dir.join("objects")
}

/// Grava `content` em `objects/`, endereçado pelo hash do próprio
/// conteúdo — se o objeto já existir (mesmo conteúdo de outro
/// arquivo, ou deste mesmo arquivo num momento anterior), não
/// regrava. Devolve o hash. Compartilhado entre [`create`] e
/// `crate::originals::ensure_tracked`, que também precisa guardar
/// conteúdo endereçado por hash.
pub(crate) fn store_object(history_dir: &Path, content: &[u8]) -> io::Result<String> {
    let objects = objects_dir(history_dir);
    fs::create_dir_all(&objects)?;
    let hash = hash_bytes(content);
    let object_path = objects.join(&hash);
    if !object_path.exists() {
        // `write_atomic`, não `fs::write`: dois processos podem gravar
        // o mesmo objeto ao mesmo tempo (ADR 0006, revisão da etapa
        // 3c) — mesmo conteúdo (o hash garante isso), mas sem o
        // tmpfile+rename um leitor concorrente poderia ver o arquivo
        // pela metade enquanto o outro ainda escreve.
        crate::atomic::write_atomic(&object_path, content)?;
    }
    Ok(hash)
}

fn checkpoints_dir(history_dir: &Path) -> PathBuf {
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
/// responsabilidade de quem chama (`nas-term`). Arquivos grandes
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
    let _lock = crate::lock::HistoryLock::acquire(history_dir)?;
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
    let _lock = crate::lock::HistoryLock::acquire(history_dir)?;
    let restored_id = Some(restored_id.to_string());
    create_locked(history_dir, name, author, now, true, restored_id, files)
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
        if size > MAX_FILE_SIZE {
            excluded.push(ExcludedFile {
                path: path.clone(),
                reason: ExcludedReason::TooLarge,
            });
            checkpoint_files.push(CheckpointFile {
                path: path.clone(),
                size,
                content_hash: None,
            });
            continue;
        }
        if std::str::from_utf8(content).is_err() {
            excluded.push(ExcludedFile {
                path: path.clone(),
                reason: ExcludedReason::NotUtf8,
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

    let id = format!("{now}-{}", normalize_name(name));
    let dir = checkpoints_dir(history_dir).join(&id);
    fs::create_dir_all(&dir)?;

    let manifest = CheckpointManifest {
        id: id.clone(),
        name: name.to_string(),
        created_at: now,
        author,
        automatic,
        before_restoring,
        files: checkpoint_files,
    };
    let toml = toml::to_string_pretty(&manifest)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    crate::atomic::write_atomic(&dir.join("manifest.toml"), toml.as_bytes())?;

    Ok(CreatedCheckpoint { manifest, excluded })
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
        let content = fs::read_to_string(&manifest_path)?;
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
/// `nas-commands`, já usa pro lado "antes"). Reaproveita o mesmo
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
    let old_lines = lines_with_endings(old);
    let new_lines = lines_with_endings(new);
    similar::TextDiff::from_lines(old, new)
        .grouped_ops(0)
        .into_iter()
        .filter(|group| !group.is_empty())
        .map(|group| {
            let old_range = group[0].old_range().start..group[group.len() - 1].old_range().end;
            let new_range = group[0].new_range().start..group[group.len() - 1].new_range().end;
            TextHunk {
                old_start_line: old_range.start + 1,
                old_text: old_lines[old_range].concat(),
                new_start_line: new_range.start + 1,
                new_text: new_lines[new_range].concat(),
            }
        })
        .collect()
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

/// Poda com os limites padrão (`MAX_AUTOMATIC_CHECKPOINTS`,
/// `MAX_TOTAL_SIZE_BYTES`) — ver [`prune_with_limits`].
pub fn prune(history_dir: &Path) -> io::Result<PruneReport> {
    prune_with_limits(history_dir, MAX_AUTOMATIC_CHECKPOINTS, MAX_TOTAL_SIZE_BYTES)
}

/// Poda por dois limites, nunca removendo um checkpoint nomeado —
/// docs/decisions/0005 §5. Limites explícitos (em vez de usar sempre
/// as constantes) pra ficar testável sem precisar de 500 MiB de
/// verdade em disco.
pub fn prune_with_limits(
    history_dir: &Path,
    max_automatic: usize,
    max_total_bytes: u64,
) -> io::Result<PruneReport> {
    // Mesma trava de `create` — podar enquanto outro processo cria
    // um checkpoint poderia remover objetos que o outro acabou de
    // referenciar (ADR 0006, revisão da etapa 3c).
    let _lock = crate::lock::HistoryLock::acquire(history_dir)?;

    let mut manifests = list(history_dir)?;
    let mut removed_checkpoints = Vec::new();

    // 1. Retenção por quantidade: os automáticos mais antigos, além
    //    dos `max_automatic` mais recentes, são os primeiros candidatos.
    let automatic_indices: Vec<usize> = manifests
        .iter()
        .enumerate()
        .filter(|(_, m)| m.automatic)
        .map(|(i, _)| i)
        .collect();
    if automatic_indices.len() > max_automatic {
        let excess = automatic_indices.len() - max_automatic;
        for &idx in &automatic_indices[..excess] {
            removed_checkpoints.push(manifests[idx].id.clone());
        }
    }
    remove_checkpoints(history_dir, &mut manifests, &removed_checkpoints)?;

    // 2. Limite de tamanho total: enquanto exceder, remove o
    //    automático mais antigo restante; para e avisa se só
    //    restarem nomeados.
    let mut stopped_due_to_named_only = false;
    loop {
        if dir_size(history_dir)? <= max_total_bytes {
            break;
        }
        let Some(idx) = manifests.iter().position(|m| m.automatic) else {
            stopped_due_to_named_only = true;
            break;
        };
        let id = manifests[idx].id.clone();
        remove_checkpoints(history_dir, &mut manifests, std::slice::from_ref(&id))?;
        removed_checkpoints.push(id);
    }

    // 3. Objetos órfãos: nada referenciado por nenhum manifesto
    //    sobrevivente.
    let removed_objects = garbage_collect_objects(history_dir, &manifests)?;

    // 4. Journal e journal de permissões: só entradas mais novas que
    //    o checkpoint mais antigo ainda vivo (nomeado ou automático) —
    //    mesma regra de corte pros dois.
    if let Some(oldest) = manifests.iter().map(|m| m.created_at).min() {
        prune_journal(history_dir, oldest)?;
        prune_permissions_log(history_dir, oldest)?;
    }

    Ok(PruneReport {
        removed_checkpoints,
        removed_objects,
        stopped_due_to_named_only,
    })
}

fn remove_checkpoints(
    history_dir: &Path,
    manifests: &mut Vec<CheckpointManifest>,
    ids: &[String],
) -> io::Result<()> {
    let to_remove: HashSet<&String> = ids.iter().collect();
    manifests.retain(|m| !to_remove.contains(&m.id));
    for id in ids {
        let dir = checkpoints_dir(history_dir).join(id);
        match fs::remove_dir_all(&dir) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn garbage_collect_objects(
    history_dir: &Path,
    surviving: &[CheckpointManifest],
) -> io::Result<usize> {
    let referenced: HashSet<&str> = surviving
        .iter()
        .flat_map(|m| m.files.iter().filter_map(|f| f.content_hash.as_deref()))
        .collect();

    let objects = objects_dir(history_dir);
    let entries = match fs::read_dir(&objects) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };

    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if !referenced.contains(name.to_string_lossy().as_ref()) {
            fs::remove_file(entry.path())?;
            removed += 1;
        }
    }
    Ok(removed)
}

fn prune_journal(history_dir: &Path, cutoff: u64) -> io::Result<()> {
    let path = journal_path(history_dir);
    let entries = read_entries(&path)?;
    let mut content = String::new();
    for entry in entries.iter().filter(|e| e.ts_end >= cutoff) {
        let line = serde_json::to_string(entry)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        content.push_str(&line);
        content.push('\n');
    }
    fs::write(&path, content)
}

/// Como [`prune_journal`], pra `permissions_log.jsonl` (ADR 0006 §5,
/// etapa 3d) — mesma regra de corte (só entradas mais novas que o
/// checkpoint sobrevivente mais antigo), só que sobre `ts` em vez de
/// `ts_end` (uma decisão de permissão é um instante só, não um
/// intervalo).
fn prune_permissions_log(history_dir: &Path, cutoff: u64) -> io::Result<()> {
    let path = crate::permissions::permission_log_path(history_dir);
    let entries = crate::permissions::read_decisions(history_dir)?;
    let mut content = String::new();
    for entry in entries.iter().filter(|e| e.ts >= cutoff) {
        let line = serde_json::to_string(entry)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        content.push_str(&line);
        content.push('\n');
    }
    fs::write(&path, content)
}

fn dir_size(history_dir: &Path) -> io::Result<u64> {
    fn walk(dir: &Path) -> io::Result<u64> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(err) => return Err(err),
        };
        let mut total = 0u64;
        for entry in entries {
            let entry = entry?;
            let metadata = entry.metadata()?;
            total += if metadata.is_dir() {
                walk(&entry.path())?
            } else {
                metadata.len()
            };
        }
        Ok(total)
    }
    Ok(walk(&objects_dir(history_dir))? + walk(&checkpoints_dir(history_dir))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::Journal;

    fn file(path: &str, content: &str) -> (String, Vec<u8>) {
        (path.to_string(), content.as_bytes().to_vec())
    }

    fn english_catalog() -> nas_i18n::Catalog {
        nas_i18n::Catalog::load("en", None).0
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

    fn record(journal: &mut Journal, now: u64, file: &str, pos: usize) {
        journal
            .record(now, Author::User, "insert", file, pos, pos, "", "x")
            .unwrap();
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

        let report = prune_with_limits(dir.path(), 20, MAX_TOTAL_SIZE_BYTES).unwrap();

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

        prune_with_limits(dir.path(), 20, MAX_TOTAL_SIZE_BYTES).unwrap();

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
        let report = prune_with_limits(dir.path(), MAX_AUTOMATIC_CHECKPOINTS, 1).unwrap();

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

        let report = prune_with_limits(dir.path(), MAX_AUTOMATIC_CHECKPOINTS, 1).unwrap();

        assert!(report.stopped_due_to_named_only);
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

        prune_with_limits(dir.path(), 1, MAX_TOTAL_SIZE_BYTES).unwrap();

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

    #[test]
    fn poda_do_journal_remove_entradas_mais_antigas_que_o_checkpoint_sobrevivente() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        record(&mut journal, 50, "a.txt", 0);
        record(&mut journal, 500, "b.txt", 0);
        journal.flush(500).unwrap();
        drop(journal);

        automatic_checkpoint(dir.path(), "cp", 100);

        prune_with_limits(dir.path(), MAX_AUTOMATIC_CHECKPOINTS, MAX_TOTAL_SIZE_BYTES).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].file, "b.txt");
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

        prune_with_limits(dir.path(), MAX_AUTOMATIC_CHECKPOINTS, MAX_TOTAL_SIZE_BYTES).unwrap();

        let entries = crate::permissions::read_decisions(dir.path()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].ts, 500);
    }

    #[test]
    fn poda_sem_nenhuma_decisao_de_permissao_registrada_nao_e_erro() {
        let dir = tempfile::tempdir().unwrap();
        automatic_checkpoint(dir.path(), "cp", 100);

        prune_with_limits(dir.path(), MAX_AUTOMATIC_CHECKPOINTS, MAX_TOTAL_SIZE_BYTES)
            .expect("podar sem permissions_log.jsonl nenhum não deveria falhar");
    }

    #[test]
    fn dois_processos_criando_checkpoints_ao_mesmo_tempo_nao_corrompem_nenhum() {
        // Dois escritores (`nas-term`, `nas --mcp`) criando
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
}

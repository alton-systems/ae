//! Registro pendente de "antes" de uma edição, pra casar
//! `pre-tool-use` com o `post-tool-use` correspondente pelo
//! `tool_use_id` — docs/decisions/0009-integracao-por-observacao.md
//! §5. Guarda o conteúdo em `objects/` (dedup automático, mesmo
//! armazenamento que os checkpoints já usam) e um pequeno registro em
//! `hook_pending/<hash-do-tool_use_id>.toml` apontando pro hash.
//!
//! `take_pending` consome o registro (lê e apaga): um `tool_use_id`
//! nunca casa duas vezes, e um `post-tool-use` que chega sem o `pre`
//! correspondente (ou depois de outro `post` já ter consumido o
//! mesmo id) encontra `None` — cai pra "desconhecida", o caminho
//! já descrito pela ADR pra qualquer par incompleto.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::checkpoint::{freshen_object, store_object};

/// O que foi capturado no `pre-tool-use`: qual arquivo, e o hash do
/// conteúdo (em `objects/`) de antes da ferramenta rodar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingEdit {
    pub file: String,
    pub content_hash: String,
}

fn pending_dir(history_dir: &Path) -> PathBuf {
    history_dir.join("hook_pending")
}

/// Mesmo esquema de `crate::originals::entry_path`/`crate::last_save::entry_path`:
/// o nome do registro é um hash do `tool_use_id`, não o id em si.
fn entry_path(history_dir: &Path, tool_use_id: &str) -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(tool_use_id.as_bytes());
    let key: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    pending_dir(history_dir).join(format!("{key}.toml"))
}

/// Grava o conteúdo de antes e associa a este `tool_use_id` —
/// sobrescreve um pendente anterior do mesmo id, se houver (não
/// deveria acontecer em uso normal, mas sobrescrever é mais seguro
/// que acumular um registro órfão).
pub fn record_pending(
    history_dir: &Path,
    tool_use_id: &str,
    file: &str,
    content: &[u8],
) -> io::Result<()> {
    let _lock = crate::lock::HistoryLock::acquire(history_dir)?;
    fs::create_dir_all(pending_dir(history_dir))?;
    let content_hash = store_object(history_dir, content)?;
    let entry = PendingEdit {
        file: file.to_string(),
        content_hash,
    };
    let toml = toml::to_string_pretty(&entry)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    crate::atomic::write_atomic(&entry_path(history_dir, tool_use_id), toml.as_bytes())
}

/// The record of `tool_use_id`, left where it is: the hook after the edit
/// takes it only once the history knows whose the edit is
/// ([`is_pending`]).
pub fn read_pending(history_dir: &Path, tool_use_id: &str) -> io::Result<Option<PendingEdit>> {
    match fs::read_to_string(entry_path(history_dir, tool_use_id)) {
        Ok(content) => toml::from_str(&content)
            .map(Some)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// Whether `content`, now in `file`, may be an agent's edit whose hook
/// after hasn't run: one is pending there, from another content. The same
/// content was there before that edit, so it isn't its.
pub fn is_pending(history_dir: &Path, file: &str, content: &[u8]) -> io::Result<bool> {
    let hash = crate::checkpoint::hash_content(content);
    let pending = list(history_dir)?;
    Ok(pending
        .iter()
        .any(|edit| edit.file == file && edit.content_hash != hash))
}

/// Lê e remove (consome) o registro pendente de `tool_use_id`, se
/// existir. Its text stays readable for a while with nothing pointing to
/// it any more: pruning spares an object just freshened.
pub fn take_pending(history_dir: &Path, tool_use_id: &str) -> io::Result<Option<PendingEdit>> {
    let _lock = crate::lock::HistoryLock::acquire(history_dir)?;
    let path = entry_path(history_dir, tool_use_id);
    match fs::read_to_string(&path) {
        Ok(content) => {
            let entry: PendingEdit = toml::from_str(&content)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
            freshen_object(history_dir, &entry.content_hash)?;
            fs::remove_file(&path)?;
            Ok(Some(entry))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// Apaga todo registro pendente mais antigo que `max_age_secs` (pela
/// `mtime` do arquivo) — um pendente órfão: uma edição que o
/// `PreToolUse` capturou mas cujo `PostToolUse` nunca chegou a rodar
/// (recusada ou negada pelo usuário, no Claude Code), já que só o
/// `PostToolUse` consome (`take_pending`) o registro. Sem isto,
/// `hook_pending/` acumula pra sempre. Chamado em `SessionStart`, onde
/// alguns milissegundos extras não importam; melhor esforço — um
/// registro que falha ao ler ou remover só fica pra próxima chamada,
/// nunca propaga erro (mesma filosofia de "falhar aberto" do resto do
/// hook).
pub fn purge_stale_pending(history_dir: &Path, now: u64, max_age_secs: u64) -> io::Result<usize> {
    let _lock = crate::lock::HistoryLock::acquire(history_dir)?;
    let dir = pending_dir(history_dir);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err),
    };

    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        let age_secs = modified
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since_epoch| now.saturating_sub(since_epoch.as_secs()))
            .unwrap_or(0);
        if age_secs > max_age_secs && fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Every edit still pending. Pruning keeps their texts, so a record it
/// can't read is an error, not a text nobody needs; one taken meanwhile
/// is only not pending any more.
pub(crate) fn list(history_dir: &Path) -> io::Result<Vec<PendingEdit>> {
    let entries = match fs::read_dir(pending_dir(history_dir)) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let mut out = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("toml") {
            continue;
        }
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => return Err(err),
        };
        let parsed =
            toml::from_str(&text).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        out.push(parsed);
    }
    Ok(out)
}

/// Quantos registros pendentes existem agora em `hook_pending/` —
/// usado por `ae hooks status` (docs/decisions/0009 §5) pra mostrar
/// se há algum par `pre-tool-use`/`post-tool-use` em aberto (uma
/// edição ainda em voo, ou um pendente órfão que o próximo
/// `SessionStart` ainda não limpou). Sem a pasta ainda criada (nenhum
/// `pre-tool-use` rodou nunca pra este projeto): `0`, não é erro.
pub fn count_pending(history_dir: &Path) -> io::Result<usize> {
    let dir = pending_dir(history_dir);
    match fs::read_dir(&dir) {
        Ok(entries) => Ok(entries
            .flatten()
            .filter(|entry| entry.path().extension().and_then(|ext| ext.to_str()) == Some("toml"))
            .count()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_content_is_pending_until_its_edit_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let pending =
            |file: &str, content: &str| is_pending(dir.path(), file, content.as_bytes()).unwrap();
        assert!(!pending("a.txt", "new"), "nothing recorded yet");

        record_pending(dir.path(), "tool-1", "a.txt", b"old").unwrap();
        assert!(pending("a.txt", "new"));
        assert!(!pending("a.txt", "old"), "there before the edit");
        assert!(!pending("b.txt", "new"));

        read_pending(dir.path(), "tool-1")
            .unwrap()
            .expect("a record");
        assert!(pending("a.txt", "new"), "reading takes nothing");
        take_pending(dir.path(), "tool-1").unwrap();
        assert!(!pending("a.txt", "new"));
    }

    #[test]
    fn grava_e_consome_uma_vez_so() {
        let dir = tempfile::tempdir().unwrap();
        record_pending(dir.path(), "tool-1", "a.txt", b"conteudo antigo").unwrap();

        let pending = take_pending(dir.path(), "tool-1")
            .unwrap()
            .expect("pendente");
        assert_eq!(pending.file, "a.txt");
        assert_eq!(
            crate::checkpoint::read_object(dir.path(), &pending.content_hash).unwrap(),
            b"conteudo antigo"
        );

        assert!(
            take_pending(dir.path(), "tool-1").unwrap().is_none(),
            "a segunda chamada não deveria encontrar nada — já foi consumido"
        );
    }

    #[test]
    fn tool_use_ids_diferentes_nao_se_misturam() {
        let dir = tempfile::tempdir().unwrap();
        record_pending(dir.path(), "tool-1", "a.txt", b"v1").unwrap();
        record_pending(dir.path(), "tool-2", "a.txt", b"v2").unwrap();

        let p1 = take_pending(dir.path(), "tool-1").unwrap().unwrap();
        let p2 = take_pending(dir.path(), "tool-2").unwrap().unwrap();
        assert_eq!(
            crate::checkpoint::read_object(dir.path(), &p1.content_hash).unwrap(),
            b"v1"
        );
        assert_eq!(
            crate::checkpoint::read_object(dir.path(), &p2.content_hash).unwrap(),
            b"v2"
        );
    }

    #[test]
    fn sem_nenhum_pendente_e_none() {
        let dir = tempfile::tempdir().unwrap();
        assert!(take_pending(dir.path(), "nunca-existiu").unwrap().is_none());
    }

    #[test]
    fn purge_stale_pending_apaga_so_os_mais_velhos_que_o_limite() {
        let dir = tempfile::tempdir().unwrap();
        record_pending(dir.path(), "velho", "a.txt", b"v").unwrap();
        record_pending(dir.path(), "novo", "b.txt", b"n").unwrap();

        // Volta a mtime do registro "velho" pra mais de 24h atrás —
        // um pendente órfão de uma edição recusada há muito tempo.
        let old_path = entry_path(dir.path(), "velho");
        let old_mtime = crate::clock::system_now() - std::time::Duration::from_secs(25 * 60 * 60);
        std::fs::File::open(&old_path)
            .unwrap()
            .set_modified(old_mtime)
            .unwrap();

        let removed = purge_stale_pending(dir.path(), crate::now_unix(), 24 * 60 * 60).unwrap();
        assert_eq!(removed, 1);

        assert!(
            take_pending(dir.path(), "velho").unwrap().is_none(),
            "o pendente velho deveria ter sido apagado"
        );
        assert!(
            take_pending(dir.path(), "novo").unwrap().is_some(),
            "o pendente novo não deveria ter sido tocado"
        );
    }

    #[test]
    fn purge_stale_pending_sem_pasta_nao_falha() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            purge_stale_pending(dir.path(), crate::now_unix(), 86400).unwrap(),
            0
        );
    }

    #[test]
    fn count_pending_sem_pasta_e_zero() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(count_pending(dir.path()).unwrap(), 0);
    }

    #[test]
    fn count_pending_conta_so_os_que_ainda_nao_foram_consumidos() {
        let dir = tempfile::tempdir().unwrap();
        record_pending(dir.path(), "tool-1", "a.txt", b"v1").unwrap();
        record_pending(dir.path(), "tool-2", "b.txt", b"v2").unwrap();
        assert_eq!(count_pending(dir.path()).unwrap(), 2);

        take_pending(dir.path(), "tool-1").unwrap();
        assert_eq!(count_pending(dir.path()).unwrap(), 1);
    }
}

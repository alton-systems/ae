//! O hash do conteúdo da última vez que alguém salvou um arquivo no
//! disco — issue #28. Sem isto, uma escrita do `ae --mcp`
//! (`save_file`/`create_file`/restaurar um checkpoint) aparece de
//! novo no journal como `Author::External` quando um `ae`
//! aberto no mesmo arquivo a detecta (docs/decisions/0005 §1),
//! duplicando a autoria de uma única edição. `ae` consulta
//! [`get_last_save`] antes de journalar como `External`: bate o
//! hash? então já é uma mudança conhecida, de outro autor — não é
//! "externa" de verdade.
//!
//! Ao contrário de `originals` (que só captura na primeira vez),
//! este registro é **sobrescrito a cada gravação** — é sempre "a
//! última", nunca "a primeira".

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::author::Author;
use crate::checkpoint::{excluded_reason, hash_content, store_object};

/// O que se sabia sobre a última gravação de um arquivo — o hash do
/// conteúdo gravado e quem gravou.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastSave {
    /// The content itself is in `objects/` under this hash
    /// ([`crate::read_object`]), except when a checkpoint would leave it
    /// out too (too large, not UTF-8) and in records from before it was
    /// kept.
    pub hash: String,
    pub author: Author,
    /// A chave (`file`) que esta gravação registrou — `None` num
    /// registro gravado antes deste campo existir: o nome do arquivo
    /// em `last_saves/` já era (e continua sendo) um hash do próprio
    /// caminho, não o caminho em si, então não há como recuperá-lo de
    /// um registro antigo. Só usado por [`list`] (`ae history
    /// prune-keys`, bug "chaves legadas") — nunca por
    /// [`get_last_save`], que já sabe o caminho de quem pergunta.
    #[serde(default)]
    pub path: Option<String>,
}

fn last_saves_dir(history_dir: &Path) -> PathBuf {
    history_dir.join("last_saves")
}

/// Mesmo esquema de `crate::originals::entry_path`: o nome do
/// registro é um hash do caminho, não o caminho em si.
fn entry_path(history_dir: &Path, file: &str) -> PathBuf {
    let mut hasher = Sha256::new();
    hasher.update(file.as_bytes());
    let key: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    last_saves_dir(history_dir).join(format!("{key}.toml"))
}

/// Registra o hash de `content` como a última gravação conhecida de
/// `file`, por `author` — sobrescreve o que já houvesse. Travado como
/// todo escritor do histórico (ADR 0006, revisão da etapa 3c).
pub fn record_last_save(
    history_dir: &Path,
    file: &str,
    content: &[u8],
    author: Author,
) -> io::Result<()> {
    let _lock = crate::lock::HistoryLock::acquire(history_dir)?;
    fs::create_dir_all(last_saves_dir(history_dir))?;
    let hash = if excluded_reason(content).is_none() {
        store_object(history_dir, content)?
    } else {
        hash_content(content)
    };
    let entry = LastSave {
        hash,
        author,
        path: Some(file.to_string()),
    };
    let toml = toml::to_string_pretty(&entry)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    crate::atomic::write_atomic(&entry_path(history_dir, file), toml.as_bytes())
}

/// Toda gravação registrada — como `crate::originals::list`, só que
/// pra `last_saves/`; usado só por `ae history prune-keys` (bug
/// "chaves legadas"). Um registro sem `path` (gravado antes deste
/// campo existir) sempre tem `path: None` — não há como validar (nem
/// listar) uma chave que não se conhece.
pub fn list(history_dir: &Path) -> io::Result<Vec<LastSave>> {
    let dir = last_saves_dir(history_dir);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let mut out = Vec::new();
    for entry in entries {
        let content = fs::read_to_string(entry?.path())?;
        let parsed: LastSave = toml::from_str(&content)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        out.push(parsed);
    }
    Ok(out)
}

/// Remove o registro de última gravação de `file` — mesma convenção
/// de `crate::originals::remove` (usado só por `ae history
/// prune-keys`, sobre uma chave já confirmada inválida). Não é erro
/// se não houver registro nenhum pra `file`.
pub fn remove(history_dir: &Path, file: &str) -> io::Result<()> {
    let _lock = crate::lock::HistoryLock::acquire(history_dir)?;
    match fs::remove_file(entry_path(history_dir, file)) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// A última gravação conhecida de `file` — `None` se nunca foi
/// gravado por aqui (ADR 0006 §6/§5: `edit` sozinho, sem
/// `save_file`, nunca grava disco, então nunca passa por aqui).
pub fn get_last_save(history_dir: &Path, file: &str) -> io::Result<Option<LastSave>> {
    match fs::read_to_string(entry_path(history_dir, file)) {
        Ok(content) => {
            let entry = toml::from_str(&content)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
            Ok(Some(entry))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sem_nenhuma_gravacao_e_none() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            get_last_save(dir.path(), "nunca-salvo.txt")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn grava_e_le_de_volta() {
        let dir = tempfile::tempdir().unwrap();
        let author = Author::Ai {
            agent: "claude-code".to_string(),
            session: "s1".to_string(),
        };
        record_last_save(dir.path(), "a.txt", b"conteudo", author.clone()).unwrap();

        let last = get_last_save(dir.path(), "a.txt").unwrap().unwrap();
        assert_eq!(last.hash, hash_content(b"conteudo"));
        assert_eq!(last.author, author);
    }

    #[test]
    fn the_text_is_kept_unless_a_checkpoint_would_leave_it_out() {
        let dir = tempfile::tempdir().unwrap();
        let kept = |content: &[u8]| {
            record_last_save(dir.path(), "a.txt", content, Author::User).unwrap();
            let last = get_last_save(dir.path(), "a.txt").unwrap().unwrap();
            assert_eq!(last.hash, hash_content(content));
            crate::read_object(dir.path(), &last.hash).ok()
        };
        assert_eq!(kept(b"text").as_deref(), Some(b"text".as_slice()));
        assert_eq!(kept(&[0xff, 0xfe]), None);
        assert_eq!(
            kept(&vec![b'a'; crate::checkpoint::MAX_FILE_SIZE + 1]),
            None
        );
    }

    #[test]
    fn segunda_gravacao_sobrescreve_a_primeira() {
        let dir = tempfile::tempdir().unwrap();
        record_last_save(dir.path(), "a.txt", b"v1", Author::User).unwrap();
        record_last_save(
            dir.path(),
            "a.txt",
            b"v2",
            Author::Ai {
                agent: "claude-code".to_string(),
                session: "s1".to_string(),
            },
        )
        .unwrap();

        let last = get_last_save(dir.path(), "a.txt").unwrap().unwrap();
        assert_eq!(last.hash, hash_content(b"v2"));
        assert_eq!(
            last.author,
            Author::Ai {
                agent: "claude-code".to_string(),
                session: "s1".to_string()
            }
        );
    }

    #[test]
    fn grava_e_lista_de_volta_com_o_caminho() {
        let dir = tempfile::tempdir().unwrap();
        record_last_save(dir.path(), "a.txt", b"conteudo", Author::User).unwrap();

        let all = list(dir.path()).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].path.as_deref(), Some("a.txt"));
    }

    #[test]
    fn list_sem_nenhuma_gravacao_e_vazia() {
        let dir = tempfile::tempdir().unwrap();
        assert!(list(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn registro_antigo_sem_campo_path_ainda_le_com_path_none() {
        // Formato anterior a este campo — só `hash`/`author`, sem
        // `path` (bug "chaves legadas"): precisa continuar legível,
        // só sem como ser listado por caminho.
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(last_saves_dir(dir.path())).unwrap();
        let old_toml = format!(
            "hash = \"{}\"\n\n[author]\nkind = \"user\"\n",
            hash_content(b"conteudo")
        );
        std::fs::write(entry_path(dir.path(), "a.txt"), old_toml).unwrap();

        let entry = get_last_save(dir.path(), "a.txt").unwrap().unwrap();
        assert_eq!(entry.hash, hash_content(b"conteudo"));
        assert_eq!(entry.path, None);
    }

    #[test]
    fn remove_apaga_so_o_registro_pedido() {
        let dir = tempfile::tempdir().unwrap();
        record_last_save(dir.path(), "a.txt", b"a", Author::User).unwrap();
        record_last_save(dir.path(), "b.txt", b"b", Author::User).unwrap();

        remove(dir.path(), "a.txt").unwrap();

        assert!(get_last_save(dir.path(), "a.txt").unwrap().is_none());
        assert!(get_last_save(dir.path(), "b.txt").unwrap().is_some());
    }

    #[test]
    fn remove_sem_registro_nenhum_nao_e_erro() {
        let dir = tempfile::tempdir().unwrap();
        remove(dir.path(), "nunca-salvo.txt").expect("não deveria falhar");
    }
}

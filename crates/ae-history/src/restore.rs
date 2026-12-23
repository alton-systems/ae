//! Restaurar o projeto inteiro pro estado de um checkpoint —
//! docs/decisions/0005-historico-com-autoria.md §4/§7. Uma função
//! só, compartilhada por `ae` (`@ r`) e `ae-commands`
//! (`checkpoint_restore`, docs/decisions/0006 §1) — antes, cada um
//! tinha sua própria cópia do mesmo algoritmo.
//!
//! Esta crate não depende de `ae-text` (ADR 0005 §9): quem
//! escreve de verdade — num buffer aberto, ou direto no disco — é
//! responsabilidade de quem chama, através de [`RestoreTarget`].

use std::collections::HashSet;
use std::io;
use std::path::Path;

use serde::Serialize;

use crate::author::Author;
use crate::checkpoint::{self, CheckpointManifest};
use crate::originals;
use crate::path::is_valid_project_key;

/// O que [`restore`] precisa de quem chama: como ler o conteúdo atual
/// de um caminho (pra montar o checkpoint automático "antes de
/// restaurar") e como escrever um conteúdo novo nele — incluindo
/// journalar a mudança, já que cada chamador sabe como fazer isso
/// (um buffer aberto ou não, `ae` ou `ae-commands`).
pub trait RestoreTarget {
    /// O conteúdo atual de `path` — de um buffer aberto, se houver
    /// um; senão, do próprio arquivo em disco. `None` se não houver
    /// buffer e o arquivo não existir (ou não puder ser lido).
    fn current_content(&self, path: &str) -> Option<Vec<u8>>;

    /// Escreve `content` em `path` — atualiza um buffer aberto (e
    /// salva) se houver um, senão escreve direto no arquivo; journala
    /// a mudança como `"restore-checkpoint"`. Erros de E/S nunca são
    /// ignorados — quem chama [`restore`] vê cada falha em
    /// `RestoreReport::failed`.
    fn write(&mut self, path: &str, content: &str) -> io::Result<()>;

    /// Move `path` pra lixeira do sistema (nunca apaga de vez) —
    /// usado quando `path` foi rastreado só depois do checkpoint
    /// sendo restaurado e não existia antes dele. Implementação
    /// padrão: [`crate::move_to_trash`].
    fn trash(&self, path: &str) -> io::Result<()> {
        crate::trash::move_to_trash(Path::new(path))
    }
}

/// O resultado de uma restauração — cada caminho rastreado cai em
/// exatamente um destes baldes.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RestoreReport {
    pub restored: Vec<String>,
    pub trashed: Vec<String>,
    pub skipped: Vec<String>,
    pub failed: Vec<(String, RestoreFailure)>,
}

/// Why one file of a restore failed. Serializes as its English
/// message alone (what the AI tools' JSON always carried); a caller
/// showing it to a person renders `error` through the catalog when
/// it's one of the history's own ([`crate::HistoryError`]), and the
/// OS's message otherwise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreFailure {
    pub message: String,
    pub error: Option<crate::HistoryError>,
}

impl From<io::Error> for RestoreFailure {
    fn from(err: io::Error) -> Self {
        RestoreFailure {
            message: err.to_string(),
            error: crate::HistoryError::of(&err).cloned(),
        }
    }
}

impl Serialize for RestoreFailure {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.message)
    }
}

/// Restaura o **projeto inteiro** pro estado de `checkpoint`, não só
/// os arquivos que ele lista (docs/decisions/0005 §4, correção):
///
/// 1. Cria primeiro um checkpoint automático, named `pre_restore_name`
///    by the caller (the editor shows its own label instead), com
///    o conteúdo atual de **todo** arquivo rastreado — o que torna a
///    própria restauração desfazível por completo (restaurar esse
///    automático desfaz tudo, inclusive os arquivos revertidos ou
///    jogados na lixeira abaixo), sem nenhum código separado.
/// 2. Arquivos rastreados que `checkpoint` não lista (tocados pela
///    primeira vez depois dele): revertidos ao original, se existiam;
///    jogados na lixeira, se não existiam ainda.
/// 3. Os arquivos que `checkpoint` lista: escritos com o conteúdo
///    guardado nele.
///
/// Nenhum erro de gravação é ignorado — cada arquivo que falhar
/// aparece em `RestoreReport::failed`, com o motivo.
///
/// `project_root` (já canônica — `ProjectId::root`) filtra toda chave
/// envolvida (de `originals` e do próprio manifesto) por
/// `crate::path::is_valid_project_key` antes de tocar nela — uma
/// chave inválida (relativa, de antes da chave canônica, ou de um
/// arquivo fora da raiz) é só ignorada (nunca escrita, nunca jogada
/// na lixeira), nem aparece em `RestoreReport`; o bug "chaves
/// legadas" é exatamente isto: sem o filtro, restaurar recriaria um
/// arquivo no lugar errado a partir de uma chave que nunca deveria
/// ter sido rastreada pra este projeto.
pub fn restore(
    history_dir: &Path,
    project_root: &Path,
    checkpoint: &CheckpointManifest,
    author: Author,
    now: u64,
    pre_restore_name: &str,
    target: &mut impl RestoreTarget,
) -> io::Result<RestoreReport> {
    let tracked: Vec<_> = originals::list(history_dir)?
        .into_iter()
        .filter(|entry| valid_or_log(project_root, &entry.path))
        .collect();

    let pre_restore_files: Vec<(String, Vec<u8>)> = tracked
        .iter()
        .filter_map(|entry| {
            let content = target.current_content(&entry.path)?;
            Some((entry.path.clone(), content))
        })
        .collect();
    if !pre_restore_files.is_empty() {
        checkpoint::create_before_restoring(
            history_dir,
            pre_restore_name,
            author,
            now,
            &checkpoint.id,
            &pre_restore_files,
        )?;
    }

    let mut report = RestoreReport::default();
    let in_checkpoint: HashSet<&str> = checkpoint.files.iter().map(|f| f.path.as_str()).collect();

    for entry in tracked
        .iter()
        .filter(|entry| !in_checkpoint.contains(entry.path.as_str()))
    {
        if !entry.existed {
            match target.trash(&entry.path) {
                Ok(()) => report.trashed.push(entry.path.clone()),
                Err(err) => report.failed.push((entry.path.clone(), err.into())),
            }
            continue;
        }
        let Some(hash) = &entry.content_hash else {
            report.skipped.push(entry.path.clone());
            continue;
        };
        match read_object_as_text(history_dir, hash) {
            Some(content) => match target.write(&entry.path, &content) {
                Ok(()) => report.restored.push(entry.path.clone()),
                Err(err) => report.failed.push((entry.path.clone(), err.into())),
            },
            None => report.skipped.push(entry.path.clone()),
        }
    }

    for file in checkpoint
        .files
        .iter()
        .filter(|file| valid_or_log(project_root, &file.path))
    {
        let Some(hash) = &file.content_hash else {
            report.skipped.push(file.path.clone());
            continue;
        };
        match read_object_as_text(history_dir, hash) {
            Some(content) => match target.write(&file.path, &content) {
                Ok(()) => report.restored.push(file.path.clone()),
                Err(err) => report.failed.push((file.path.clone(), err.into())),
            },
            None => report.skipped.push(file.path.clone()),
        }
    }

    Ok(report)
}

/// `is_valid_project_key`, com um `tracing::debug!` no caminho de
/// rejeição — pra toda chave ignorada por [`restore`] deixar rastro
/// no log de arquivo (nunca na tela), em vez de desaparecer em
/// silêncio.
fn valid_or_log(project_root: &Path, key: &str) -> bool {
    let valid = is_valid_project_key(project_root, key);
    if !valid {
        tracing::debug!(
            key,
            root = %project_root.display(),
            "restaurar checkpoint: chave de histórico inválida pra este projeto, ignorada"
        );
    }
    valid
}

/// O conteúdo de um objeto do histórico como texto — `None` se não
/// puder ser lido ou não for UTF-8 válido (não deveria acontecer:
/// objetos só guardam conteúdo que já passou por esse mesmo crivo ao
/// serem criados, mas um erro de E/S na leitura ainda é possível).
fn read_object_as_text(history_dir: &Path, hash: &str) -> Option<String> {
    checkpoint::read_object(history_dir, hash)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::checkpoint;
    use crate::originals;

    /// Um `RestoreTarget` de brinquedo — um mapa em memória em vez de
    /// buffers ou arquivos de verdade; `trash` não toca o disco
    /// (os caminhos de teste não existem de verdade).
    struct FakeTarget(HashMap<String, String>);

    impl RestoreTarget for FakeTarget {
        fn current_content(&self, path: &str) -> Option<Vec<u8>> {
            self.0.get(path).map(|s| s.as_bytes().to_vec())
        }

        fn write(&mut self, path: &str, content: &str) -> io::Result<()> {
            self.0.insert(path.to_string(), content.to_string());
            Ok(())
        }

        fn trash(&self, _path: &str) -> io::Result<()> {
            Ok(())
        }
    }

    /// Uma chave absoluta dentro de uma raiz de projeto de teste —
    /// `restore` (revisão do bug "chaves legadas") só considera uma
    /// chave assim válida; os testes deste módulo não usam mais
    /// `"a.txt"` cru como chave, pra continuar exercitando o filtro
    /// de verdade (não só confiar que ele deixa passar qualquer
    /// coisa).
    fn key(root: &Path, name: &str) -> String {
        root.join(name).display().to_string()
    }

    #[test]
    fn restaura_arquivos_do_checkpoint_e_joga_na_lixeira_o_que_nao_existia_antes() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let dir = tempfile::tempdir().unwrap();
        let a = key(root, "a.txt");
        let b = key(root, "b.txt");

        originals::ensure_tracked(dir.path(), &a, Some(b"original")).unwrap();
        let checkpoint = checkpoint::create(
            dir.path(),
            "cp1",
            Author::User,
            100,
            false,
            &[(a.clone(), b"v1".to_vec())],
        )
        .unwrap()
        .manifest;
        // "b.txt" só passa a ser rastreado *depois* de cp1 — não
        // aparece no manifesto dele.
        originals::ensure_tracked(dir.path(), &b, None).unwrap();

        let mut target = FakeTarget(HashMap::from([
            (a.clone(), "v1 mudado".to_string()),
            (b.clone(), "arquivo novo".to_string()),
        ]));

        let report = restore(
            dir.path(),
            root,
            &checkpoint,
            Author::User,
            200,
            "before restoring cp1",
            &mut target,
        )
        .unwrap();

        assert_eq!(report.restored, vec![a.clone()]);
        assert_eq!(report.trashed, vec![b.clone()]);
        assert!(report.failed.is_empty());
        assert_eq!(target.0.get(&a).unwrap(), "v1");
    }

    #[test]
    fn cria_checkpoint_automatico_antes_de_restaurar_com_o_estado_atual() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let dir = tempfile::tempdir().unwrap();
        let a = key(root, "a.txt");

        originals::ensure_tracked(dir.path(), &a, Some(b"original")).unwrap();
        let checkpoint = checkpoint::create(
            dir.path(),
            "cp1",
            Author::User,
            100,
            false,
            &[(a.clone(), b"v1".to_vec())],
        )
        .unwrap()
        .manifest;

        let mut target = FakeTarget(HashMap::from([(a, "v1 mudado".to_string())]));
        restore(
            dir.path(),
            root,
            &checkpoint,
            Author::User,
            200,
            "before restoring cp1",
            &mut target,
        )
        .unwrap();

        let manifests = checkpoint::list(dir.path()).unwrap();
        let automatic = manifests
            .iter()
            .find(|m| m.automatic && m.name == "before restoring cp1")
            .expect("deveria ter criado o checkpoint automático");
        assert_eq!(
            automatic.before_restoring.as_deref(),
            Some(checkpoint.id.as_str())
        );
        let hash = automatic.files[0].content_hash.as_ref().unwrap();
        assert_eq!(
            checkpoint::read_object(dir.path(), hash).unwrap(),
            b"v1 mudado"
        );
    }

    #[test]
    fn arquivo_sem_conteudo_atual_nao_entra_no_automatico_mas_restaura_normalmente() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let dir = tempfile::tempdir().unwrap();
        let a = key(root, "a.txt");

        originals::ensure_tracked(dir.path(), &a, Some(b"original")).unwrap();
        let checkpoint = checkpoint::create(
            dir.path(),
            "cp1",
            Author::User,
            100,
            false,
            &[(a.clone(), b"v1".to_vec())],
        )
        .unwrap()
        .manifest;

        // `FakeTarget` vazio: nenhum conteúdo atual pra "a.txt" — sem
        // checkpoint automático nenhum (nada pra capturar), mas o
        // próprio arquivo ainda é restaurado.
        let mut target = FakeTarget(HashMap::new());
        let report = restore(
            dir.path(),
            root,
            &checkpoint,
            Author::User,
            200,
            "before restoring cp1",
            &mut target,
        )
        .unwrap();

        assert_eq!(report.restored, vec![a]);
        assert!(
            checkpoint::list(dir.path())
                .unwrap()
                .iter()
                .all(|m| !m.automatic)
        );
    }

    #[test]
    fn chave_legada_invalida_e_ignorada_nunca_restaurada_ou_jogada_na_lixeira() {
        // Bug "chaves legadas": uma chave relativa (de antes da chave
        // canônica) e uma absoluta fora da raiz do projeto não devem
        // ser tocadas por `restore` — nem escritas, nem jogadas na
        // lixeira, nem aparecer no relatório.
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let dir = tempfile::tempdir().unwrap();
        let valid = key(root, "a.txt");
        let relative = "legado.rs".to_string();
        let outside = "/fora/da/raiz/sample.txt".to_string();

        originals::ensure_tracked(dir.path(), &valid, Some(b"original")).unwrap();
        originals::ensure_tracked(dir.path(), &relative, None).unwrap();
        originals::ensure_tracked(dir.path(), &outside, Some(b"de outro projeto")).unwrap();
        let checkpoint = checkpoint::create(
            dir.path(),
            "cp1",
            Author::User,
            100,
            false,
            &[(valid.clone(), b"v1".to_vec())],
        )
        .unwrap()
        .manifest;

        let mut target = FakeTarget(HashMap::from([
            (valid.clone(), "v1 mudado".to_string()),
            (relative.clone(), "não deveria ser tocado".to_string()),
            (outside.clone(), "não deveria ser tocado".to_string()),
        ]));

        let report = restore(
            dir.path(),
            root,
            &checkpoint,
            Author::User,
            200,
            "before restoring cp1",
            &mut target,
        )
        .unwrap();

        assert_eq!(report.restored, vec![valid.clone()]);
        assert!(report.trashed.is_empty());
        assert!(report.skipped.is_empty());
        assert!(report.failed.is_empty());
        assert_eq!(target.0.get(&valid).unwrap(), "v1");
        assert_eq!(
            target.0.get(&relative).unwrap(),
            "não deveria ser tocado",
            "chave relativa: nunca tocada, nem jogada na lixeira"
        );
        assert_eq!(
            target.0.get(&outside).unwrap(),
            "não deveria ser tocado",
            "chave fora da raiz: nunca tocada, nem jogada na lixeira"
        );
    }

    #[test]
    fn after_pruning_a_file_first_touched_later_still_goes_back_to_its_original() {
        let dir = tempfile::tempdir().unwrap();
        let root = Path::new("/p");
        let before = checkpoint::create(dir.path(), "before", Author::User, 100, false, &[])
            .unwrap()
            .manifest;
        originals::ensure_tracked(dir.path(), "/p/a.txt", Some(b"original")).unwrap();
        checkpoint::age_objects(dir.path());
        checkpoint::prune(dir.path()).unwrap();

        let changed = HashMap::from([("/p/a.txt".to_string(), "changed".to_string())]);
        let mut target = FakeTarget(changed);
        let report = restore(
            dir.path(),
            root,
            &before,
            Author::User,
            200,
            "pre",
            &mut target,
        )
        .unwrap();

        assert_eq!(report.restored, ["/p/a.txt"]);
        assert_eq!(target.0["/p/a.txt"], "original");
    }
}

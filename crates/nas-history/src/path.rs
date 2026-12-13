//! Canonicalização tolerante a um caminho que ainda não existe —
//! `Path::canonicalize` normal (segue `..` e links simbólicos), mas
//! sem falhar quando o próprio caminho (ou um sufixo dele) não existe
//! ainda no disco: resolve a partir do primeiro ancestral existente e
//! junta o resto por cima. Usada por toda chave de histórico que
//! precisa bater entre processos diferentes — `nas hook` e `nas-term`
//! (docs/decisions/0009-integracao-por-observacao.md §5) — mesmo que
//! um deles tenha aberto o arquivo por um caminho relativo ou por um
//! link simbólico.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// Por que uma chave de histórico (journal, `originals`,
/// `last_saves`, ou um arquivo dentro de um manifesto de checkpoint)
/// não vale mais pra este projeto — ver [`validate_project_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidKeyReason {
    /// Não é um caminho absoluto — a convenção anterior à chave
    /// canônica (docs/observacao.md, "Chave de histórico: caminho
    /// canônico"; bug "chaves legadas").
    Relative,
    /// É absoluto, mas fora da raiz canônica deste projeto — um
    /// arquivo aberto (e editado) de outro projeto na mesma sessão.
    OutsideRoot,
}

/// English-only, for `tracing` logs and test assertions — never shown
/// to a user directly (docs/decisions/0016-i18n.md §2). A human-
/// facing render goes through [`InvalidKeyReason::catalog_key`]
/// instead.
impl fmt::Display for InvalidKeyReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InvalidKeyReason::Relative => write!(f, "relative"),
            InvalidKeyReason::OutsideRoot => write!(f, "outside the root"),
        }
    }
}

impl InvalidKeyReason {
    /// The interface catalog key for this reason
    /// (docs/decisions/0016-i18n.md §2) — paired with
    /// [`InvalidKeyReason::catalog_args`] by whichever call site
    /// renders this to a human (`nas history prune-keys`'s
    /// `reason_label`), instead of [`InvalidKeyReason`]'s own
    /// English-only `Display`.
    pub fn catalog_key(&self) -> &'static str {
        match self {
            InvalidKeyReason::Relative => "history-prune-reason-relative",
            InvalidKeyReason::OutsideRoot => "history-prune-reason-outside-root",
        }
    }

    /// The Fluent placeables [`InvalidKeyReason::catalog_key`]'s
    /// message needs — none, for either variant.
    pub fn catalog_args(&self) -> Vec<(&'static str, nas_i18n::FluentValue<'static>)> {
        match self {
            InvalidKeyReason::Relative | InvalidKeyReason::OutsideRoot => vec![],
        }
    }
}

/// Uma chave de histórico é válida pra este projeto se, e só se, for
/// um caminho absoluto dentro da raiz canônica do projeto (`root`,
/// já canônica — `ProjectId::root`) — a mesma convenção que toda
/// escrita nova já segue (`history_key` em `nas-term`,
/// `resolve_in_project` em `nas hook`, `Workspace::resolve` em
/// `nas-commands`). Checkpoint de sessão, revisão e restaurar
/// checkpoint usam esta regra pra ignorar (nunca apagar) uma chave
/// legada — relativa (de antes da chave canônica) ou de um arquivo
/// fora da raiz, que nunca deveria entrar no checkpoint/revisão deste
/// projeto (bug "chaves legadas"). Comparado por prefixo de
/// componentes (`Path::starts_with`), nunca canonicalizando `key` de
/// novo — ele pode apontar pra um arquivo que não existe mais, e
/// `canonicalize_lenient` não teria como confirmar nada contra o
/// disco nesse caso.
pub fn validate_project_key(root: &Path, key: &str) -> Result<(), InvalidKeyReason> {
    let path = Path::new(key);
    if !path.is_absolute() {
        return Err(InvalidKeyReason::Relative);
    }
    if !path.starts_with(root) {
        return Err(InvalidKeyReason::OutsideRoot);
    }
    Ok(())
}

/// Atalho de [`validate_project_key`] pra quem só precisa do
/// booleano (filtrar uma lista), não do motivo.
pub fn is_valid_project_key(root: &Path, key: &str) -> bool {
    validate_project_key(root, key).is_ok()
}

pub fn canonicalize_lenient(path: &Path) -> io::Result<PathBuf> {
    if let Ok(canonical) = path.canonicalize() {
        return Ok(canonical);
    }
    let mut remainder = Vec::new();
    let mut ancestor = path.to_path_buf();
    loop {
        let file_name = ancestor
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "caminho inválido"))?
            .to_owned();
        remainder.push(file_name);
        let Some(parent) = ancestor.parent().map(Path::to_path_buf) else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "nenhum ancestral existente",
            ));
        };
        if let Ok(canonical_parent) = parent.canonicalize() {
            let mut result = canonical_parent;
            for part in remainder.into_iter().rev() {
                result.push(part);
            }
            return Ok(result);
        }
        ancestor = parent;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caminho_existente_resolve_links_simbolicos() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("a.txt"), "x").unwrap();
        let link = dir.path().join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();

        #[cfg(unix)]
        assert_eq!(
            canonicalize_lenient(&link.join("a.txt")).unwrap(),
            real.canonicalize().unwrap().join("a.txt")
        );
    }

    #[test]
    fn caminho_inexistente_resolve_a_partir_do_ancestral_que_existe() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("sub").join("novo.txt");
        // "sub" ainda não existe — só `dir` existe de verdade.
        let resolved = canonicalize_lenient(&target).unwrap();
        assert_eq!(
            resolved,
            dir.path().canonicalize().unwrap().join("sub/novo.txt")
        );
    }

    #[test]
    fn chave_absoluta_dentro_da_raiz_e_valida() {
        let root = Path::new("/projeto");
        assert_eq!(validate_project_key(root, "/projeto/src/a.rs"), Ok(()));
    }

    #[test]
    fn chave_relativa_e_invalida() {
        let root = Path::new("/projeto");
        assert_eq!(
            validate_project_key(root, "a.rs"),
            Err(InvalidKeyReason::Relative)
        );
    }

    #[test]
    fn chave_absoluta_fora_da_raiz_e_invalida() {
        let root = Path::new("/projeto");
        assert_eq!(
            validate_project_key(root, "/tmp/outro/a.rs"),
            Err(InvalidKeyReason::OutsideRoot)
        );
    }

    #[test]
    fn is_valid_project_key_e_so_o_booleano() {
        let root = Path::new("/projeto");
        assert!(is_valid_project_key(root, "/projeto/a.rs"));
        assert!(!is_valid_project_key(root, "a.rs"));
        assert!(!is_valid_project_key(root, "/fora/a.rs"));
    }

    fn english_catalog() -> nas_i18n::Catalog {
        nas_i18n::Catalog::load("en", None).0
    }

    /// Exhaustive error coverage (docs/decisions/0016-i18n.md §5):
    /// one sample per `InvalidKeyReason` variant, each resolving to a
    /// real English catalog entry. The `match` with no `_` arm is the
    /// actual check — it fails to compile the day a new variant is
    /// added here without a sample.
    #[test]
    fn every_invalid_key_reason_variant_resolves_to_a_key_in_english() {
        let samples = [InvalidKeyReason::Relative, InvalidKeyReason::OutsideRoot];
        fn exhaustive(reason: &InvalidKeyReason) {
            match reason {
                InvalidKeyReason::Relative | InvalidKeyReason::OutsideRoot => {}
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
}

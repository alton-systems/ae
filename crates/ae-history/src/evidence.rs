//! Nível de certeza da evidência de autoria — uma dimensão ortogonal
//! ao `Author` em toda entrada do journal, docs/decisions/0009-integracao-por-observacao.md
//! §4.
//!
//! Nesta etapa só existem `Confirmed` e `Unknown` — `Inferida` (um
//! indício sem prova, mostrado como suposição ao lado de
//! `Author::External`, nunca promovido a `Author::Ai`) fica para uma
//! etapa futura, por isso não há variante aqui ainda.

use serde::{Deserialize, Serialize};

use crate::author::Author;

/// O nível de certeza por trás de um autor — ver o módulo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    /// O nas tem prova direta: é o próprio nas quem aplica a
    /// transação (`User`, `Extension`), ou um hook com `session_id`
    /// correlacionado por conteúdo a um par pre/post-tool-use (`Ai`,
    /// ADR 0009 §5).
    Confirmed,
    /// Sem evidência nenhuma — o `Author::External` liso de hoje.
    Unknown,
}

impl Evidence {
    /// O nível que um autor implica, nesta etapa: `User`, `Ai` e
    /// `Extension` são sempre confirmados (ADR 0009 §4 — `Ai` só é
    /// gravado no journal quando já há prova; sem ela, o autor
    /// registrado é `External`, nunca `Ai` sem confirmação); `External`
    /// é sempre desconhecida aqui (a etapa de inferida, que anotaria
    /// uma suspeita ao lado de `External` sem mudar o autor, ainda não
    /// existe). Usado tanto para computar a evidência de uma entrada
    /// nova quanto para ler uma entrada antiga do journal, gravada
    /// antes deste campo existir — compatibilidade que esta mesma regra
    /// cobre nos dois casos, sem precisar de um caminho separado.
    pub fn for_author(author: &Author) -> Self {
        match author {
            Author::User | Author::Ai { .. } | Author::Extension { .. } => Evidence::Confirmed,
            Author::External => Evidence::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_ai_e_extension_sao_confirmados() {
        assert_eq!(Evidence::for_author(&Author::User), Evidence::Confirmed);
        assert_eq!(
            Evidence::for_author(&Author::Ai {
                agent: "claude-code".to_string(),
                session: "s1".to_string()
            }),
            Evidence::Confirmed
        );
        assert_eq!(
            Evidence::for_author(&Author::Extension {
                name: "rustfmt".to_string()
            }),
            Evidence::Confirmed
        );
    }

    #[test]
    fn external_e_desconhecida() {
        assert_eq!(Evidence::for_author(&Author::External), Evidence::Unknown);
    }

    #[test]
    fn serializa_em_snake_case() {
        assert_eq!(
            serde_json::to_string(&Evidence::Confirmed).unwrap(),
            r#""confirmed""#
        );
        assert_eq!(
            serde_json::to_string(&Evidence::Unknown).unwrap(),
            r#""unknown""#
        );
    }
}

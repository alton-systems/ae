//! O vocabulário de tipo de argumento (docs/decisions/0013-linha-de-
//! comando.md) — separado do `args_schema` (JSON Schema via
//! `schemars`, em `registry.rs`), que já serve o MCP: aqui o que
//! importa é a UI de quem digita (completar com Tab, validar antes
//! de executar), não o formato que um agente de IA manda. Só dados,
//! sem teclas nem UI — igual ao resto do crate.
//!
//! Nenhum `CommandSpec` usa isto ainda (etapa 3a só tem o
//! `args_schema`); é a `ae::palette` (linha de comando) quem
//! declara, hoje, a assinatura dos únicos comandos que pedem
//! argumento por teclado (`goto-line`, `checkpoint-new`,
//! `checkpoint-restore`, `search`) — ver issue #52 pra quando os dois
//! catálogos (`ae-keys`/`ae-commands`) se unificarem de verdade.

/// O tipo de um argumento, pro bastante que uma UI de linha de
/// comando precisa saber pra completar (`Tab`) e validar antes de
/// executar — não o esquema JSON inteiro. `Path`/`Enum` ainda não têm
/// nenhum comando usando-os (nenhum completa por `Path`/`Enum` nesta
/// etapa); ficam declarados porque são parte do vocabulário pedido,
/// pra quando um comando precisar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgKind {
    /// Um caminho de arquivo do projeto.
    Path,
    /// O nome (ou trecho do nome/id) de um checkpoint existente.
    Checkpoint,
    /// Um número inteiro não negativo (ex.: uma linha).
    Number,
    /// Texto livre, sem validação nem completar.
    FreeText,
    /// Um valor entre um conjunto fixo.
    Enum(&'static [&'static str]),
}

/// Um argumento de uma assinatura — nome (pra mostrar na echo area),
/// tipo, e se pode ficar de fora.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArgSpec {
    pub name: &'static str,
    pub kind: ArgKind,
    pub optional: bool,
}

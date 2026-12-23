//! Registro de comandos tipados — nome, argumentos, descrição e
//! efeito (pilar 1 do README), de onde sai, automaticamente, tanto a
//! validação quanto o esquema JSON que um agente de IA recebe como
//! ferramenta — docs/decisions/0006-ia-trabalha-pelo-nas.md §1.
//!
//! Não depende de `ae-keys` nem sabe de teclas — só dos tipos de
//! domínio (`ae-text::Document`, `ae-history`), do mesmo jeito
//! que `ae-history` não depende de `ae-text` nem de `ae-keys`
//! (ADR 0005 §9). Esta é a etapa 3a: os comandos chamam `Document`/
//! `ae-history` direto, em processo — sem núcleo em segundo plano
//! nem servidor MCP ainda (3b/3c).

mod commands;
mod context;
mod effect;
mod error;
mod permission;
mod registry;
mod signature;

pub use commands::register_all;
pub use context::{CommandContext, Workspace};
pub use effect::Effect;
pub use error::CommandError;
pub use permission::allowed_by_policy;
pub use registry::{CommandSpec, Registry, typed_command};
pub use signature::{ArgKind, ArgSpec, parse_duration};

//! Estado do editor: documentos, cursores e transações.
//!
//! Construído sobre `helix-core` (rope, transações, histórico), isolado
//! dentro dos módulos `document` e `replace` (docs/decisions/0017-search-and-replace.md)
//! — ver docs/decisions/0001-helix-como-biblioteca.md.
//! O resto do ae só deve ver os tipos reexportados aqui, nunca
//! `helix_core` diretamente.

mod cursors;
mod document;
mod replace;
mod selection_commands;

pub use cursors::Cursors;
pub use document::{
    Cursor, Document, OpenError, PermissionsNotKept, Position, RegionObject, TextChange,
};
pub use replace::{CaseMode, CompiledQuery, ReplaceError, ReplaceQuery, Replacement, Replacements};
pub use selection_commands::{MAX_SELECTIONS, SelectionRefusal};

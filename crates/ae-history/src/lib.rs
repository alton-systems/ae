//! Histórico com autoria: quem mudou o quê, quando, e por qual
//! comando — docs/decisions/0005-historico-com-autoria.md.
//!
//! Não depende de `ae-text` nem de `ae-keys` — só de tipos
//! simples (`String`, `PathBuf`, timestamps, intervalos de
//! caracteres). `ae` é quem chama esta crate, do mesmo jeito
//! que já chama as outras duas (ADR 0005 §9).
//!
//! ## Escopo desta etapa (2c)
//!
//! Autoria, journal (2a) e checkpoints com poda (2b) já existem.
//! Esta etapa acrescenta diff entre checkpoints (via a crate
//! `similar`) e uma listagem de autoria por arquivo
//! (`file_history`) — ligados ao `ae` pelas teclas `@`
//! (prefixo "time") e pela restauração de um checkpoint, via
//! `ae_text::Document::replace_all`. Detecção de mudança externa
//! (`Author::External`) fica pra etapa 2d.
//!
//! **Correção** (restaurar precisa voltar o projeto inteiro, não só
//! os arquivos de um checkpoint): `originals` guarda o conteúdo
//! original de cada arquivo rastreado, capturado na primeira edição
//! — por isso `checkpoint::create` passou a registrar todo arquivo
//! rastreado, nunca só os que mudaram desde o checkpoint anterior.
//! `trash` move pra `~/.local/share/Trash` (nunca apaga de vez) um
//! arquivo que um checkpoint sendo restaurado não conhece.

mod agent_events;
mod atomic;
mod author;
mod authorship;
mod checkpoint;
pub mod clock;
mod disk_changes;
mod error;
mod evidence;
mod hook_pending;
mod journal;
mod last_save;
mod lock;
mod originals;
mod path;
mod permissions;
mod project;
mod prompts;
mod pruning;
mod restore;
mod review;
mod time;
mod trash;

pub use agent_events::{
    AgentEvent, AgentEventKind, AgentTerminal, KEPT_FOR, agent_events_path, append_agent_event,
    drop_old_agent_events, first_new_agent_event, read_agent_events,
};
pub use atomic::write_atomic;
pub use author::Author;
pub use authorship::{JournalReader, WroteAt, who_changed};
pub use checkpoint::{
    CheckpointFile, CheckpointManifest, CreatedCheckpoint, ExcludedFile, ExcludedReason,
    FileChange, FileDiff, HunkPlace, MAX_AUTOMATIC_CHECKPOINTS, MAX_FILE_SIZE,
    MAX_TOTAL_SIZE_BYTES, PruneReport, TextHunk, checkpoints_dir, create as create_checkpoint,
    create_session_start, diff, diff_against_current, file_text_at_checkpoint, hash_content,
    hunk_places, list as list_checkpoints, read_object, session_start_exists, text_hunks,
    text_hunks_within, text_in_checkpoint,
};
pub use clock::now_unix;
pub use disk_changes::{DiskChange, DiskStep, JournalMark, split_disk_change};
pub use error::HistoryError;
pub use evidence::Evidence;
pub use hook_pending::{
    PendingEdit, count_pending, is_pending, purge_stale_pending, read_pending, record_pending,
    take_pending,
};
pub use journal::{
    GroupedChange, HOOK_EDIT, Journal, JournalEntry, file_history, journal_path, new_group_id,
    read_entries,
};
pub use last_save::{
    LastSave, get_last_save, list as list_last_saves, record_last_save, remove as remove_last_save,
};
pub use originals::{
    OriginalEntry, ensure_tracked, get as get_tracked, list as list_tracked, originals_dir,
    remove as remove_tracked,
};
pub use path::{
    InvalidKeyReason, canonicalize_lenient, is_valid_project_key, validate_project_key,
};
pub use permissions::{
    PermissionDecision, PermissionDecisionEntry, PermissionSource, PermissionsError,
    PermissionsPolicy, ensure_template as ensure_permissions_template, load as load_permissions,
    permission_log_path, permissions_path, read_decisions as read_permission_decisions,
    record_decision as record_permission_decision,
};
pub use project::{ProjectId, delete_project_history, state_home};
pub use prompts::{Prompt, ToolUse, append_prompt, prompts_path, read_prompts, requests_behind};
pub use pruning::{LastPrune, claim_daily_prune, last_prune, prune};
pub use restore::{RestoreFailure, RestoreReport, RestoreTarget, restore};
pub use review::{
    HunkOrigin, JournalGroupSummary, Origins, ReviewDecision, ReviewLogEntry, ReviewMark,
    attribute_hunk, entries_since_last_save, hunk_hash, hunk_origin, journal_group_summary,
    marks_for_checkpoint, origin_in, read_log_entries, read_marks, record_log_entry, record_mark,
    review_marks_path, reviews_log_path, since_last_save,
};
pub use time::{format_clock, format_short_timestamp, format_timestamp};
pub use trash::move_to_trash;

//! O journal: uma entrada por transação (depois de agrupar digitação
//! contínua), gravada em lotes — docs/decisions/0005-historico-com-autoria.md
//! §2 e §3.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use serde::{Deserialize, Deserializer, Serialize};

use crate::author::Author;
use crate::evidence::Evidence;
use crate::prompts::ToolUse;

/// Duas transações consecutivas do mesmo autor/comando/arquivo se
/// juntam numa entrada só se a diferença entre o fim de uma e o
/// início da outra for menor que isto — docs/decisions/0005 §2.
const GROUPING_WINDOW_SECONDS: u64 = 2;

/// A fila de entradas fechadas é escrita no disco quando atinge este
/// tamanho, ou quando `BATCH_INTERVAL_SECONDS` se passam desde o
/// último flush — o que vier primeiro.
const BATCH_SIZE: usize = 50;
const BATCH_INTERVAL_SECONDS: u64 = 1;

/// Uma entrada do journal: o suficiente pra reconstruir o texto, não
/// só metadados — docs/decisions/0005 §3. `removed` é o texto que
/// estava em `[from, to)` antes; `inserted` é o texto novo. `evidence`
/// é o nível de certeza da autoria — docs/decisions/0009 §4.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JournalEntry {
    pub ts_start: u64,
    pub ts_end: u64,
    pub author: Author,
    pub command: String,
    pub file: String,
    pub from: usize,
    pub to: usize,
    pub removed: String,
    pub inserted: String,
    pub evidence: Evidence,
    /// Entries that came from one edit with several separate regions —
    /// a replace-all, or its undo — share a group id, so the history and
    /// the review can treat them as one change
    /// (docs/decisions/0017-search-and-replace.md §6). `None` for every
    /// ordinary single-region entry, and for every entry written before
    /// this field existed. Within a group, entries are in document order
    /// and in sequential coordinates (each one's offsets assume the
    /// earlier ones in the group were already applied), so replaying the
    /// journal entry by entry stays correct without knowing about groups.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The call of the agent's tool that made it, of an edit its hooks
    /// told ([`HOOK_EDIT`]) since ae keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_use: Option<ToolUse>,
}

/// The command of the edits an agent's hooks tell of.
pub const HOOK_EDIT: &str = "hook-edit";

impl JournalEntry {
    /// Whether this was found on the disk, not made in a buffer.
    pub(crate) fn was_read_from_disk(&self) -> bool {
        self.author == Author::External || self.command == HOOK_EDIT
    }
}

impl JournalEntry {
    /// Whether this changed the file itself. Not what is done in a buffer,
    /// which reaches the disk only with a save: yours, an extension's, and
    /// a redo, which has the author of the edit it brings back.
    pub(crate) fn changed_the_disk(&self) -> bool {
        matches!(self.author, Author::External | Author::Ai { .. }) && self.command != "redo"
    }
}

/// One region of a grouped edit, for [`Journal::record_group`] — the
/// same four fields a [`JournalEntry`] keeps about the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupedChange {
    pub from: usize,
    pub to: usize,
    pub removed: String,
    pub inserted: String,
}

/// Desserialização manual (em vez de `#[derive(Deserialize)]`): uma
/// entrada gravada antes de `evidence` existir não tem esse campo no
/// JSON — lida como o nível que o próprio autor já implica
/// (`Evidence::for_author`, ADR 0009 §4), em vez de exigir a migração
/// de journals antigos.
impl<'de> Deserialize<'de> for JournalEntry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Raw {
            ts_start: u64,
            ts_end: u64,
            author: Author,
            command: String,
            file: String,
            from: usize,
            to: usize,
            removed: String,
            inserted: String,
            #[serde(default)]
            evidence: Option<Evidence>,
            #[serde(default)]
            group: Option<String>,
            #[serde(default)]
            tool_use: Option<ToolUse>,
        }

        let raw = Raw::deserialize(deserializer)?;
        let evidence = raw
            .evidence
            .unwrap_or_else(|| Evidence::for_author(&raw.author));
        Ok(JournalEntry {
            ts_start: raw.ts_start,
            ts_end: raw.ts_end,
            author: raw.author,
            command: raw.command,
            file: raw.file,
            from: raw.from,
            to: raw.to,
            removed: raw.removed,
            inserted: raw.inserted,
            evidence,
            group: raw.group,
            tool_use: raw.tool_use,
        })
    }
}

/// A group id unique across processes writing the same journal
/// (`ae` and `ae --mcp` both can): wall-clock nanoseconds, the
/// process id, and a per-process counter for two groups in the same
/// nanosecond. Public so a caller can name a group before recording
/// into it — a multi-cursor session (`Journal::record_in_group`).
pub fn new_group_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = crate::clock::since_epoch().as_nanos();
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{nanos:x}-{:x}-{seq:x}", std::process::id())
}

fn checkpoints_changed(history_dir: &Path) -> Option<SystemTime> {
    let dir = crate::checkpoint::checkpoints_dir(history_dir);
    std::fs::metadata(dir).and_then(|m| m.modified()).ok()
}

fn open_to_append(history_dir: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(journal_path(history_dir))
}

/// O journal de um projeto: uma entrada "em aberto" (esperando se
/// uma próxima transação é contígua a ela) e uma fila de entradas já
/// fechadas, esperando ser escritas em lote. Não guarda nenhum
/// relógio interno — todo método que precisa saber "agora" recebe
/// isso explicitamente, o que torna o agrupamento e os lotes
/// determinísticos de testar, sem precisar esperar de verdade.
pub struct Journal {
    history_dir: PathBuf,
    open: Option<JournalEntry>,
    /// The entries of a group still being extended, one per region —
    /// a multi-cursor session's typing (`Journal::record_in_group`).
    /// Empty when there is none. Closed (moved to `queue`, all of them
    /// at once) together with `open`.
    open_group: Vec<JournalEntry>,
    queue: Vec<JournalEntry>,
    last_flush_at: u64,
    /// When the project last gained (or lost) a checkpoint, as far as
    /// this journal knows: `checkpoints/`'s modification time.
    checkpoints_changed: Option<SystemTime>,
}

impl Journal {
    /// Abre (criando se preciso) `<history_dir>/journal.jsonl` pra
    /// acrescentar — nunca sobrescreve o que já existe.
    pub fn open(history_dir: &Path) -> io::Result<Self> {
        open_to_append(history_dir)?;
        Ok(Self {
            history_dir: history_dir.to_path_buf(),
            open: None,
            open_group: Vec::new(),
            queue: Vec::new(),
            last_flush_at: 0,
            checkpoints_changed: checkpoints_changed(history_dir),
        })
    }

    /// Registra uma transação em `now`. Se for contígua com a
    /// entrada aberta (mesmo autor/comando/arquivo, dentro da janela
    /// de tempo, e o intervalo encosta no da entrada aberta — pra
    /// frente ou pra trás), estende a entrada aberta em vez de criar
    /// uma nova. Senão, fecha a aberta (pra fila) e abre esta como a
    /// nova aberta. Pode disparar um flush em lote, se os limites
    /// (§2) forem atingidos.
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        now: u64,
        author: Author,
        command: impl Into<String>,
        file: impl Into<String>,
        from: usize,
        to: usize,
        removed: impl Into<String>,
        inserted: impl Into<String>,
    ) -> io::Result<()> {
        let command = command.into();
        let file = file.into();
        let removed = removed.into();
        let inserted = inserted.into();

        self.close_at_new_checkpoint();
        if let Some(open) = &mut self.open {
            let same_origin = open.author == author && open.command == command && open.file == file;
            let within_window = now.saturating_sub(open.ts_end) < GROUPING_WINDOW_SECONDS;
            if same_origin && within_window {
                let open_end = open.from + open.inserted.chars().count();
                if from == open_end {
                    // contígua pra frente: estende ao final.
                    open.to += to - from;
                    open.removed.push_str(&removed);
                    open.inserted.push_str(&inserted);
                    open.ts_end = now;
                    return self.maybe_flush(now);
                }
                if to == open.from {
                    // contígua pra trás (ex.: apagar com Backspace repetido).
                    open.from = from;
                    open.removed = format!("{removed}{}", open.removed);
                    open.inserted = format!("{inserted}{}", open.inserted);
                    open.ts_end = now;
                    return self.maybe_flush(now);
                }
            }
        }

        self.close_open();
        let evidence = Evidence::for_author(&author);
        self.open = Some(JournalEntry {
            ts_start: now,
            ts_end: now,
            author,
            command,
            file,
            from,
            to,
            removed,
            inserted,
            evidence,
            group: None,
            tool_use: None,
        });
        self.maybe_flush(now)
    }

    /// Records an edit an agent's hooks told of, with the call of the
    /// tool that made it. Never merged with another entry, and written
    /// right away.
    pub fn record_tool_use(
        &mut self,
        now: u64,
        author: Author,
        file: impl Into<String>,
        change: GroupedChange,
        tool_use: ToolUse,
    ) -> io::Result<()> {
        self.close_open();
        self.queue.push(JournalEntry {
            ts_start: now,
            ts_end: now,
            evidence: Evidence::for_author(&author),
            author,
            command: HOOK_EDIT.to_string(),
            file: file.into(),
            from: change.from,
            to: change.to,
            removed: change.removed,
            inserted: change.inserted,
            group: None,
            tool_use: Some(tool_use),
        });
        self.flush_queue(now)
    }

    /// Records one edit made of several separate regions — a
    /// replace-all, or the undo of one — as entries sharing a fresh
    /// group id (docs/decisions/0017-search-and-replace.md §6).
    /// `changes` are in document order and sequential coordinates, as
    /// `ae_text::Document::apply_replacements`/`undo` return them;
    /// no-op changes are dropped.
    ///
    /// A group is never merged with the open entry or with anything
    /// recorded later (it skips the open slot entirely), and it is
    /// written to disk right away, in one locked write — so an abrupt
    /// exit can never leave half a group in the journal. Returns the
    /// group id, or `None` when there was nothing to record.
    pub fn record_group(
        &mut self,
        now: u64,
        author: Author,
        command: impl Into<String>,
        file: impl Into<String>,
        changes: &[GroupedChange],
    ) -> io::Result<Option<String>> {
        let changes: Vec<&GroupedChange> = changes
            .iter()
            .filter(|c| !(c.from == c.to && c.removed.is_empty() && c.inserted.is_empty()))
            .collect();
        if changes.is_empty() {
            return Ok(None);
        }
        let command = command.into();
        let file = file.into();
        let group = new_group_id();
        let evidence = Evidence::for_author(&author);

        self.close_open();
        for change in changes {
            self.queue.push(JournalEntry {
                ts_start: now,
                ts_end: now,
                author: author.clone(),
                command: command.clone(),
                file: file.clone(),
                from: change.from,
                to: change.to,
                removed: change.removed.clone(),
                inserted: change.inserted.clone(),
                evidence,
                group: Some(group.clone()),
                tool_use: None,
            });
        }
        self.flush_queue(now)?;
        Ok(Some(group))
    }

    /// Records one edit of a multi-cursor session into group `group`,
    /// an id from [`new_group_id`] that the caller keeps for the whole
    /// session (docs/decisions/0018-multiple-selections.md §4).
    /// `changes` are in document order and sequential coordinates;
    /// no-op changes are dropped.
    ///
    /// When the edit continues the open group region by region — same
    /// group, author, command and file, within the grouping window, as
    /// many regions, and each region continuing where its entry ended
    /// (forward, like typing, or backward, like `Backspace`) once the
    /// regions before it are accounted for — every entry is extended
    /// in place, the rule of [`Journal::record`] applied per region.
    /// Otherwise the open group is closed and this edit opens a new
    /// one, under the same id. Like the open entry, the open group is
    /// written when something closes it — a flush, or any other
    /// record — and always whole.
    #[allow(clippy::too_many_arguments)]
    pub fn record_in_group(
        &mut self,
        now: u64,
        author: Author,
        command: impl Into<String>,
        file: impl Into<String>,
        group: &str,
        changes: &[GroupedChange],
    ) -> io::Result<()> {
        let changes: Vec<&GroupedChange> = changes
            .iter()
            .filter(|c| !(c.from == c.to && c.removed.is_empty() && c.inserted.is_empty()))
            .collect();
        if changes.is_empty() {
            return Ok(());
        }
        let command = command.into();
        let file = file.into();

        self.close_at_new_checkpoint();
        if self.extend_open_group(now, &author, &command, &file, group, &changes) {
            return self.maybe_flush(now);
        }

        self.close_open();
        let evidence = Evidence::for_author(&author);
        self.open_group = changes
            .into_iter()
            .map(|change| JournalEntry {
                ts_start: now,
                ts_end: now,
                author: author.clone(),
                command: command.clone(),
                file: file.clone(),
                from: change.from,
                to: change.to,
                removed: change.removed.clone(),
                inserted: change.inserted.clone(),
                evidence,
                group: Some(group.to_string()),
                tool_use: None,
            })
            .collect();
        self.maybe_flush(now)
    }

    /// The merge step of [`Journal::record_in_group`]: extends every
    /// open group entry with its region and returns `true`, or changes
    /// nothing and returns `false` if any region doesn't continue its
    /// entry.
    fn extend_open_group(
        &mut self,
        now: u64,
        author: &Author,
        command: &str,
        file: &str,
        group: &str,
        changes: &[&GroupedChange],
    ) -> bool {
        let Some(first) = self.open_group.first() else {
            return false;
        };
        let same_origin = first.group.as_deref() == Some(group)
            && &first.author == author
            && first.command == command
            && first.file == file
            && now.saturating_sub(first.ts_end) < GROUPING_WINDOW_SECONDS
            && self.open_group.len() == changes.len();
        if !same_origin {
            return false;
        }

        let mut merged = Vec::with_capacity(changes.len());
        // How much the regions before the current one grew in this edit
        // — what moves an entry's start into this edit's coordinates.
        let mut delta = 0isize;
        for (entry, change) in self.open_group.iter().zip(changes) {
            let Some(start) = entry.from.checked_add_signed(delta) else {
                return false;
            };
            let (from, removed, inserted) = if change.from == start + entry.inserted.chars().count()
            {
                (
                    start,
                    format!("{}{}", entry.removed, change.removed),
                    format!("{}{}", entry.inserted, change.inserted),
                )
            } else if change.to == start {
                (
                    change.from,
                    format!("{}{}", change.removed, entry.removed),
                    format!("{}{}", change.inserted, entry.inserted),
                )
            } else {
                return false;
            };
            merged.push((from, removed, inserted));
            delta +=
                change.inserted.chars().count() as isize - change.removed.chars().count() as isize;
        }
        for (entry, (from, removed, inserted)) in self.open_group.iter_mut().zip(merged) {
            entry.to = from + removed.chars().count();
            entry.from = from;
            entry.removed = removed;
            entry.inserted = inserted;
            entry.ts_end = now;
        }
        true
    }

    /// Closes the open entries if there is a new checkpoint, by this
    /// process or another (an agent's hook): an entry that spans one is
    /// partly older than it, and the review tells by an entry's time
    /// which side it is on. Looked at on every edit, not on the event
    /// loop's idle tick: that one comes after a longer pause than
    /// `GROUPING_WINDOW_SECONDS`, when nothing is left to split. It
    /// costs one `stat`.
    fn close_at_new_checkpoint(&mut self) {
        let changed = checkpoints_changed(&self.history_dir);
        if changed != self.checkpoints_changed {
            self.checkpoints_changed = changed;
            self.close_open();
        }
    }

    fn close_open(&mut self) {
        if let Some(entry) = self.open.take() {
            self.queue.push(entry);
        }
        self.queue.append(&mut self.open_group);
    }

    fn maybe_flush(&mut self, now: u64) -> io::Result<()> {
        if self.queue.len() >= BATCH_SIZE
            || now.saturating_sub(self.last_flush_at) >= BATCH_INTERVAL_SECONDS
        {
            self.flush_queue(now)?;
        }
        Ok(())
    }

    fn flush_queue(&mut self, now: u64) -> io::Result<()> {
        if !self.queue.is_empty() {
            // Travada: dois processos (`ae`, `ae --mcp`) podem
            // acrescentar ao mesmo `journal.jsonl` ao mesmo tempo (ADR
            // 0006, revisão da etapa 3c) — sem a trava, a gravação em
            // lote (várias linhas por `write`) de um poderia intercalar
            // com a do outro no meio de uma linha.
            let _lock = crate::lock::HistoryLock::acquire(&self.history_dir)?;
            // Opened again each time, with the lock: pruning puts
            // another file in its place, and what is written to the old
            // one is lost.
            let mut writer = BufWriter::new(open_to_append(&self.history_dir)?);
            for entry in self.queue.drain(..) {
                let line = serde_json::to_string(&entry)
                    .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
                writeln!(writer, "{line}")?;
            }
            writer.flush()?;
        }
        self.last_flush_at = now;
        Ok(())
    }

    /// How many entries, of any file, are still in memory.
    pub fn unwritten_count(&self) -> usize {
        self.queue.len() + self.open_group.len() + usize::from(self.open.is_some())
    }

    /// `file`'s entries still in memory, in order: after everything of
    /// it on the disk.
    pub fn unwritten(&self, file: &str) -> Vec<JournalEntry> {
        self.queue
            .iter()
            .chain(&self.open_group)
            .chain(&self.open)
            .filter(|entry| entry.file == file)
            .cloned()
            .collect()
    }

    /// Força o flush imediato: fecha a entrada aberta (se houver) e
    /// escreve toda a fila no disco. Fechar o ae, fechar um buffer
    /// ou criar um checkpoint precisam disto — docs/decisions/0005 §2.
    pub fn flush(&mut self, now: u64) -> io::Result<()> {
        self.close_open();
        self.flush_queue(now)
    }
}

impl Drop for Journal {
    /// Flush de melhor esforço: se o processo terminar (ou o journal
    /// for descartado) sem que ninguém tenha chamado [`Journal::flush`]
    /// explicitamente, a entrada aberta e a fila ainda não escritas não
    /// se perdem. Melhor esforço porque `Drop` não tem como propagar um
    /// `io::Result` — um erro aqui (disco cheio, etc.) é descartado em
    /// silêncio, não há mais ninguém a quem reportar.
    fn drop(&mut self) {
        let _ = self.flush(crate::now_unix());
    }
}

/// Lê todas as entradas de um `journal.jsonl`. Tolerante a uma última
/// linha truncada (um encerramento abrupto no meio de um append): se
/// só a última linha falhar ao interpretar, ela é ignorada, como se
/// nunca tivesse sido escrita — docs/decisions/0005 §5. Uma falha em
/// qualquer linha anterior é um erro de verdade (não devia acontecer:
/// todo append anterior já tinha sido concluído por inteiro). Um
/// journal inexistente (projeto nunca teve uma transação) devolve uma
/// lista vazia, não um erro.
pub fn read_entries(path: &Path) -> io::Result<Vec<JournalEntry>> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };

    let lines = parse_lines(&content)?;
    Ok(lines.into_iter().map(|(_, entry)| entry).collect())
}

/// [`read_entries`], each entry with the line it came from.
pub(crate) fn parse_lines(content: &str) -> io::Result<Vec<(&str, JournalEntry)>> {
    let lines: Vec<&str> = content.lines().filter(|line| !line.is_empty()).collect();
    let mut entries = Vec::with_capacity(lines.len());
    let last_index = lines.len().saturating_sub(1);

    for (index, line) in lines.into_iter().enumerate() {
        match serde_json::from_str::<JournalEntry>(line) {
            Ok(entry) => entries.push((line, entry)),
            Err(_) if index == last_index => break,
            Err(err) => return Err(io::Error::new(io::ErrorKind::InvalidData, err)),
        }
    }

    Ok(entries)
}

/// O caminho do `journal.jsonl` dentro da pasta de histórico de um
/// projeto — conveniência pra quem só tem o `history_dir` e precisa
/// chamar [`read_entries`] sem ter um [`Journal`] aberto.
pub fn journal_path(history_dir: &Path) -> PathBuf {
    history_dir.join("journal.jsonl")
}

/// As entradas do journal de `file`, em ordem cronológica (a mais
/// antiga primeiro) — a "autoria" de `@ -`
/// (docs/decisions/0005 §8): quem tocou aquele arquivo, quando e por
/// qual comando. Uma listagem cronológica, não uma reconstrução de
/// autoria por linha — como o journal guarda posições em caracteres
/// (não linhas) num dado momento, dizer com certeza "quem é o autor
/// da linha N de hoje" exigiria reconstruir o texto inteiro replicando
/// toda edição desde o início; a listagem já responde à pergunta que
/// importa ("quem editou isto, e quando") sem esse custo.
pub fn file_history(history_dir: &Path, file: &str) -> io::Result<Vec<JournalEntry>> {
    let entries = read_entries(&journal_path(history_dir))?;
    Ok(entries.into_iter().filter(|e| e.file == file).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user_entry(
        journal: &mut Journal,
        now: u64,
        command: &str,
        from: usize,
        to: usize,
        removed: &str,
        inserted: &str,
    ) {
        journal
            .record(
                now,
                Author::User,
                command,
                "arquivo.txt",
                from,
                to,
                removed,
                inserted,
            )
            .expect("record não deveria falhar");
    }

    #[test]
    fn digitacao_continua_agrupa_numa_entrada_so() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();

        // digita "ab" caractere a caractere, em posições contíguas.
        user_entry(&mut journal, 100, "insert", 10, 10, "", "a");
        user_entry(&mut journal, 100, "insert", 11, 11, "", "b");
        journal.flush(100).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].from, 10);
        assert_eq!(entries[0].inserted, "ab");
    }

    #[test]
    fn apagar_para_tras_agrupa_na_ordem_certa() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();

        // cursor em 10; backspace apaga [9,10)="x", depois [8,9)="y".
        user_entry(&mut journal, 100, "delete", 9, 10, "x", "");
        user_entry(&mut journal, 100, "delete", 8, 9, "y", "");
        journal.flush(100).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].from, 8);
        assert_eq!(entries[0].to, 10);
        assert_eq!(entries[0].removed, "yx");
    }

    #[test]
    fn salto_de_posicao_nao_agrupa() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();

        user_entry(&mut journal, 100, "insert", 10, 10, "", "a");
        user_entry(&mut journal, 100, "insert", 50, 50, "", "b"); // não é contígua
        journal.flush(100).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn comando_diferente_nao_agrupa() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();

        user_entry(&mut journal, 100, "insert", 10, 10, "", "a");
        user_entry(&mut journal, 100, "delete", 11, 12, "x", ""); // comando diferente
        journal.flush(100).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn autor_diferente_nao_agrupa() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();

        user_entry(&mut journal, 100, "insert", 10, 10, "", "a");
        journal
            .record(
                100,
                Author::Ai {
                    agent: "teste".to_string(),
                    session: "s1".to_string(),
                },
                "insert",
                "arquivo.txt",
                11,
                11,
                "",
                "b",
            )
            .unwrap();
        journal.flush(100).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn arquivo_diferente_nao_agrupa() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();

        user_entry(&mut journal, 100, "insert", 10, 10, "", "a");
        journal
            .record(100, Author::User, "insert", "outro.txt", 11, 11, "", "b")
            .unwrap();
        journal.flush(100).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn pausa_longa_nao_agrupa() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();

        user_entry(&mut journal, 100, "insert", 10, 10, "", "a");
        user_entry(&mut journal, 103, "insert", 11, 11, "", "b"); // 3s depois, >= janela de 2s
        journal.flush(103).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn pausa_curta_ainda_agrupa() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();

        user_entry(&mut journal, 100, "insert", 10, 10, "", "a");
        user_entry(&mut journal, 101, "insert", 11, 11, "", "b"); // 1s depois, < janela de 2s
        journal.flush(101).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].inserted, "ab");
    }

    #[test]
    fn undo_e_journalado_como_qualquer_outro_comando() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();

        user_entry(&mut journal, 100, "insert", 10, 10, "", "a");
        user_entry(&mut journal, 100, "undo", 10, 11, "a", ""); // desfaz a inserção
        journal.flush(100).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].command, "undo");
        assert_eq!(entries[1].author, Author::User);
    }

    #[test]
    fn flush_por_tamanho_nao_espera_o_tempo() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();

        // BATCH_SIZE + 1 transações sem contiguidade (posições bem
        // separadas, cada uma seu próprio comando), todas no mesmo
        // "now" (sem o flush por tempo ter nenhuma chance de
        // disparar). Cada chamada fecha a anterior na fila antes de
        // abrir a nova — a fila só chega a BATCH_SIZE depois da
        // (BATCH_SIZE + 1)-ésima chamada, e é nesse momento, dentro
        // do próprio record(), que o flush por tamanho dispara.
        for i in 0..=BATCH_SIZE {
            journal
                .record(
                    100,
                    Author::User,
                    format!("cmd-{i}"),
                    "arquivo.txt",
                    i * 1000,
                    i * 1000,
                    "",
                    "x",
                )
                .unwrap();
        }

        // o flush por tamanho já deveria ter escrito BATCH_SIZE
        // entradas, antes de qualquer flush explícito — a última
        // (BATCH_SIZE + 1) continua só "aberta", ainda não escrita.
        let entries_before_final_flush = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(
            entries_before_final_flush.len(),
            BATCH_SIZE,
            "o flush por tamanho deveria ter disparado sozinho, sem esperar o flush final"
        );

        journal.flush(100).unwrap();
        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), BATCH_SIZE + 1);
    }

    #[test]
    fn flush_por_tempo_dispara_mesmo_com_fila_pequena() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();

        user_entry(&mut journal, 100, "insert", 10, 10, "", "a");
        user_entry(&mut journal, 200, "insert", 500, 500, "", "b"); // não contígua, >1s depois

        // a primeira entrada (fechada ao abrir a segunda) deveria já
        // ter sido escrita, porque passou muito mais que 1 segundo.
        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].inserted, "a");
    }

    #[test]
    fn drop_grava_de_melhor_esforco_o_que_ainda_nao_foi_escrito() {
        // Edições feitas menos de 1s antes de descartar o journal (sem
        // chamar flush() explicitamente) ainda precisam chegar ao
        // disco — nem o tamanho (1 entrada, bem abaixo de BATCH_SIZE)
        // nem o tempo disparariam o flush automático sozinhos aqui.
        let dir = tempfile::tempdir().unwrap();
        {
            let mut journal = Journal::open(dir.path()).unwrap();
            let now = crate::now_unix();
            journal
                .record(now, Author::User, "insert", "arquivo.txt", 0, 0, "", "a")
                .unwrap();
        }

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(
            entries.len(),
            1,
            "o Drop deveria ter feito flush de melhor esforço"
        );
        assert_eq!(entries[0].inserted, "a");
    }

    #[test]
    fn record_preenche_evidence_a_partir_do_autor() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        user_entry(&mut journal, 100, "insert", 0, 0, "", "a");
        journal
            .record(
                100,
                Author::External,
                "external-change",
                "outro.txt",
                0,
                0,
                "",
                "x",
            )
            .unwrap();
        journal.flush(100).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries[0].author, Author::User);
        assert_eq!(entries[0].evidence, Evidence::Confirmed);
        assert_eq!(entries[1].author, Author::External);
        assert_eq!(entries[1].evidence, Evidence::Unknown);
    }

    #[test]
    fn entrada_antiga_sem_o_campo_evidence_e_lida_pelo_autor() {
        let dir = tempfile::tempdir().unwrap();
        let path = journal_path(dir.path());
        fs::create_dir_all(dir.path()).unwrap();
        // Duas linhas no formato de antes de `evidence` existir — uma
        // de `User`, outra de `External` — pra conferir a
        // compatibilidade dos dois casos descritos na ADR 0009 §4.
        let raw = concat!(
            r#"{"ts_start":1,"ts_end":1,"author":{"kind":"user"},"command":"insert","file":"a.txt","from":0,"to":0,"removed":"","inserted":"a"}"#,
            "\n",
            r#"{"ts_start":2,"ts_end":2,"author":{"kind":"external"},"command":"external-change","file":"b.txt","from":0,"to":0,"removed":"","inserted":"b"}"#,
            "\n",
        );
        fs::write(&path, raw).unwrap();

        let entries = read_entries(&path).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].author, Author::User);
        assert_eq!(entries[0].evidence, Evidence::Confirmed);
        assert_eq!(entries[1].author, Author::External);
        assert_eq!(entries[1].evidence, Evidence::Unknown);
    }

    #[test]
    fn entrada_antiga_de_ai_sem_o_campo_evidence_e_lida_como_confirmada() {
        // Entradas de `Ai` gravadas antes desta ADR (hoje só em teste,
        // já que a IA de verdade só chega com os hooks) eram tão
        // "conhecidas" quanto `User` — nunca houve uma noção de
        // incerteza antes. Compatibilidade: confirmada, não
        // desconhecida.
        let dir = tempfile::tempdir().unwrap();
        let path = journal_path(dir.path());
        let raw = concat!(
            r#"{"ts_start":1,"ts_end":1,"author":{"kind":"ai","agent":"claude-code","session":"s1"},"#,
            r#""command":"edit","file":"a.txt","from":0,"to":0,"removed":"","inserted":"a"}"#,
            "\n",
        );
        fs::write(&path, raw).unwrap();

        let entries = read_entries(&path).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].evidence, Evidence::Confirmed);
    }

    #[test]
    fn journal_inexistente_le_como_lista_vazia() {
        let dir = tempfile::tempdir().unwrap();
        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert!(entries.is_empty());
    }

    /// The editor stays open while an agent's session starts and prunes:
    /// what you type after that must reach the new file.
    #[test]
    fn an_open_journal_goes_on_in_the_file_pruning_put_in_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        let mut typed = |now, file, text| {
            journal
                .record(now, Author::User, "insert", file, 0, 0, "", text)
                .unwrap();
            journal.flush(now).unwrap();
        };
        typed(10, "a", "dropped");
        typed(20, "a", "kept");
        crate::atomic::rewrite_log(dir.path(), &journal_path(dir.path()), |text| {
            let lines = text.split_inclusive('\n');
            Ok(lines.filter(|line| !line.contains("dropped")).collect())
        })
        .unwrap();
        typed(30, "a", "after");

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        let texts: Vec<_> = entries.iter().map(|e| e.inserted.as_str()).collect();
        assert_eq!(texts, ["kept", "after"]);
    }

    #[test]
    fn file_history_so_traz_entradas_do_arquivo_pedido_em_ordem_cronologica() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        user_entry(&mut journal, 100, "insert", 0, 0, "", "a");
        journal
            .record(200, Author::User, "insert", "outro.txt", 0, 0, "", "x")
            .unwrap();
        user_entry(&mut journal, 300, "insert", 1, 1, "", "b");
        journal.flush(300).unwrap();

        let entries = file_history(dir.path(), "arquivo.txt").unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].ts_start, 100);
        assert_eq!(entries[1].ts_start, 300);
        assert!(entries.iter().all(|e| e.file == "arquivo.txt"));
    }

    #[test]
    fn file_history_sem_nenhuma_entrada_e_vazia() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        user_entry(&mut journal, 100, "insert", 0, 0, "", "a");
        journal.flush(100).unwrap();

        assert!(
            file_history(dir.path(), "nunca-tocado.txt")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn ultima_linha_truncada_e_ignorada_sem_invalidar_o_resto() {
        let dir = tempfile::tempdir().unwrap();
        let path = journal_path(dir.path());

        let mut journal = Journal::open(dir.path()).unwrap();
        user_entry(&mut journal, 100, "insert", 10, 10, "", "a");
        user_entry(&mut journal, 200, "insert", 500, 500, "", "b");
        journal.flush(200).unwrap();
        drop(journal);

        // simula um encerramento abrupto: acrescenta uma linha JSON
        // incompleta, como se o processo tivesse caído no meio do
        // append.
        let mut raw = fs::read_to_string(&path).unwrap();
        raw.push_str(r#"{"ts_start":300,"ts_end":300,"author":{"kind":"use"#);
        fs::write(&path, raw).unwrap();

        let entries = read_entries(&path).unwrap();
        assert_eq!(
            entries.len(),
            2,
            "as duas entradas completas devem continuar lendo certo"
        );
    }

    #[test]
    fn linha_corrompida_no_meio_e_erro_de_verdade() {
        let dir = tempfile::tempdir().unwrap();
        let path = journal_path(dir.path());

        let mut journal = Journal::open(dir.path()).unwrap();
        user_entry(&mut journal, 100, "insert", 10, 10, "", "a");
        user_entry(&mut journal, 200, "insert", 500, 500, "", "b");
        user_entry(&mut journal, 300, "insert", 900, 900, "", "c");
        journal.flush(300).unwrap();
        drop(journal);

        let content = fs::read_to_string(&path).unwrap();
        let mut lines: Vec<&str> = content.lines().collect();
        lines[1] = "isto não é json válido"; // corrompe a linha do meio
        fs::write(&path, lines.join("\n") + "\n").unwrap();

        let result = read_entries(&path);
        assert!(
            result.is_err(),
            "uma linha corrompida que não é a última deveria ser um erro"
        );
    }

    #[test]
    fn dois_processos_escrevendo_ao_mesmo_tempo_nao_perdem_nem_misturam_linhas() {
        // Dois `Journal` independentes (cada um com seu próprio
        // arquivo aberto — exatamente como dois processos de verdade
        // teriam, cada um com seu próprio descritor) escrevendo no
        // mesmo `journal.jsonl` ao mesmo tempo (ADR 0006, revisão da
        // etapa 3c). Sem a trava em `flush_queue`, a gravação em lote
        // de um poderia intercalar com a do outro no meio de uma
        // linha — o que `read_entries` detectaria como JSON inválido.
        let dir = tempfile::tempdir().unwrap();
        let history_dir = dir.path().to_path_buf();
        const ENTRIES_PER_WRITER: usize = 200;

        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let run = |tag: &'static str, barrier: std::sync::Arc<std::sync::Barrier>| {
            let history_dir = history_dir.clone();
            std::thread::spawn(move || {
                let mut journal = Journal::open(&history_dir).expect("abrir journal");
                barrier.wait();
                for i in 0..ENTRIES_PER_WRITER {
                    // `command` muda a cada chamada — nunca agrupa
                    // (ADR 0005 §2), garantindo uma linha por chamada.
                    journal
                        .record(
                            crate::now_unix(),
                            Author::User,
                            format!("insert-{i}"),
                            format!("{tag}.txt"),
                            i,
                            i,
                            "",
                            format!("linha-{tag}-{i}"),
                        )
                        .expect("record");
                    // Força o flush a cada volta — maximiza a chance
                    // de uma gravação concorrente de verdade, em vez
                    // de só um flush grande no final.
                    journal.flush(crate::now_unix()).expect("flush");
                }
            })
        };

        let a = run("a", barrier.clone());
        let b = run("b", barrier);
        a.join().unwrap();
        b.join().unwrap();

        let entries = read_entries(&journal_path(&history_dir)).expect(
            "o journal inteiro deveria continuar sendo um JSONL válido, sem linha misturada",
        );
        assert_eq!(
            entries.len(),
            ENTRIES_PER_WRITER * 2,
            "nenhum evento deveria ter se perdido"
        );

        let count_for = |tag: &str| {
            entries
                .iter()
                .filter(|e| e.file == format!("{tag}.txt"))
                .count()
        };
        assert_eq!(count_for("a"), ENTRIES_PER_WRITER);
        assert_eq!(count_for("b"), ENTRIES_PER_WRITER);
    }

    // ---- Grouped edits (docs/decisions/0017-search-and-replace.md §6) ----

    fn grouped(from: usize, to: usize, removed: &str, inserted: &str) -> GroupedChange {
        GroupedChange {
            from,
            to,
            removed: removed.to_string(),
            inserted: inserted.to_string(),
        }
    }

    // ---- Multi-cursor sessions (docs/decisions/0018-multiple-selections.md §4) ----

    fn session(
        journal: &mut Journal,
        now: u64,
        command: &str,
        group: &str,
        changes: &[GroupedChange],
    ) {
        journal
            .record_in_group(now, Author::User, command, "file.txt", group, changes)
            .unwrap();
    }

    fn checkpoint(history_dir: &Path, now: u64) {
        crate::checkpoint::create(history_dir, "c", Author::User, now, false, &[]).unwrap();
    }

    #[test]
    fn typing_starts_a_new_entry_at_each_new_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        let mut type_char = |now, at, text: &str| {
            journal
                .record(now, Author::User, "insert", "f", at, at, "", text)
                .unwrap();
        };
        type_char(100, 0, "a");
        checkpoint(dir.path(), 100);
        type_char(100, 1, "b");
        type_char(101, 2, "c");
        checkpoint(dir.path(), 101);
        type_char(101, 3, "d");
        journal.flush(101).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        let typed: Vec<&str> = entries.iter().map(|e| e.inserted.as_str()).collect();
        assert_eq!(typed, ["a", "bc", "d"]);
    }

    #[test]
    fn typing_at_two_cursors_starts_new_entries_at_a_new_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        let first = [grouped(1, 1, "", "a"), grouped(6, 6, "", "a")];
        session(&mut journal, 100, "insert", "g1", &first);
        checkpoint(dir.path(), 100);
        let second = [grouped(2, 2, "", "b"), grouped(8, 8, "", "b")];
        session(&mut journal, 100, "insert", "g1", &second);
        journal.flush(101).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        let typed: Vec<&str> = entries.iter().map(|e| e.inserted.as_str()).collect();
        assert_eq!(typed, ["a", "a", "b", "b"]);
    }

    #[test]
    fn typing_at_two_cursors_extends_one_entry_per_region() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        // "a" at 1 and at 5 (6 once the first "a" is in), then "b" after each.
        session(
            &mut journal,
            100,
            "insert",
            "g1",
            &[grouped(1, 1, "", "a"), grouped(6, 6, "", "a")],
        );
        session(
            &mut journal,
            100,
            "insert",
            "g1",
            &[grouped(2, 2, "", "b"), grouped(8, 8, "", "b")],
        );
        journal.flush(101).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!((entries[0].from, entries[0].inserted.as_str()), (1, "ab"));
        assert_eq!((entries[1].from, entries[1].inserted.as_str()), (7, "ab"));
        assert!(entries.iter().all(|e| e.group.as_deref() == Some("g1")));
    }

    #[test]
    fn backspace_at_two_cursors_extends_backward() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        session(
            &mut journal,
            100,
            "delete-backward",
            "g",
            &[grouped(3, 4, "c", ""), grouped(7, 8, "g", "")],
        );
        session(
            &mut journal,
            100,
            "delete-backward",
            "g",
            &[grouped(2, 3, "b", ""), grouped(5, 6, "f", "")],
        );
        journal.flush(101).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(
            (entries[0].from, entries[0].to, entries[0].removed.as_str()),
            (2, 4, "bc")
        );
        assert_eq!(
            (entries[1].from, entries[1].to, entries[1].removed.as_str()),
            (5, 7, "fg")
        );
    }

    #[test]
    fn another_command_starts_new_entries_in_the_same_group() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        session(
            &mut journal,
            100,
            "insert",
            "g",
            &[grouped(1, 1, "", "a"), grouped(6, 6, "", "a")],
        );
        session(
            &mut journal,
            100,
            "paste",
            "g",
            &[grouped(2, 2, "", "zz"), grouped(9, 9, "", "zz")],
        );
        journal.flush(101).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 4);
        assert!(entries.iter().all(|e| e.group.as_deref() == Some("g")));
        let summary = crate::review::journal_group_summary(dir.path(), "g")
            .unwrap()
            .unwrap();
        assert_eq!(summary.command, None);
        assert_eq!(summary.entries, 4);
    }

    #[test]
    fn an_open_session_group_is_closed_whole_by_any_other_record() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        session(
            &mut journal,
            100,
            "insert",
            "g",
            &[grouped(1, 1, "", "a"), grouped(6, 6, "", "a")],
        );
        journal
            .record_group(
                100,
                Author::User,
                "undo",
                "file.txt",
                &[grouped(1, 2, "a", ""), grouped(5, 6, "a", "")],
            )
            .unwrap();
        // A group is written right away, after the session's entries.
        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].group.as_deref(), Some("g"));
        assert_eq!(entries[1].group.as_deref(), Some("g"));
        assert_eq!(entries[2].command, "undo");
        assert_ne!(entries[2].group.as_deref(), Some("g"));
    }

    #[test]
    fn a_pause_longer_than_the_window_starts_new_entries() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        session(
            &mut journal,
            100,
            "insert",
            "g",
            &[grouped(1, 1, "", "a"), grouped(6, 6, "", "a")],
        );
        session(
            &mut journal,
            110,
            "insert",
            "g",
            &[grouped(2, 2, "", "b"), grouped(8, 8, "", "b")],
        );
        journal.flush(111).unwrap();
        assert_eq!(read_entries(&journal_path(dir.path())).unwrap().len(), 4);
    }

    #[test]
    fn record_group_writes_every_region_with_one_shared_id_right_away() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        let group = journal
            .record_group(
                100,
                Author::User,
                "replace",
                "file.txt",
                &[grouped(0, 3, "foo", "x"), grouped(5, 8, "foo", "x")],
            )
            .unwrap()
            .expect("two real changes make a group");

        // No explicit flush: a group is written as soon as it's recorded.
        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(
            entries
                .iter()
                .all(|e| e.group.as_deref() == Some(group.as_str()))
        );
        assert!(entries.iter().all(|e| e.command == "replace"));
        assert_eq!((entries[1].from, entries[1].to), (5, 8));
    }

    #[test]
    fn record_group_never_merges_with_neighbouring_entries() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        // Typing that ends exactly where the group starts, same author,
        // same second — `record` would merge this with a contiguous
        // ungrouped edit.
        user_entry(&mut journal, 100, "replace", 0, 0, "", "ab");
        journal
            .record_group(
                100,
                Author::User,
                "replace",
                "arquivo.txt",
                &[grouped(2, 3, "c", "d")],
            )
            .unwrap();
        user_entry(&mut journal, 100, "replace", 3, 3, "", "e");
        journal.flush(100).unwrap();

        let entries = read_entries(&journal_path(dir.path())).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].group, None);
        assert!(entries[1].group.is_some());
        assert_eq!(entries[2].group, None);
    }

    #[test]
    fn record_group_drops_no_op_changes_and_skips_an_empty_group() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        let group = journal
            .record_group(
                100,
                Author::User,
                "replace",
                "f.txt",
                &[grouped(4, 4, "", "")],
            )
            .unwrap();
        assert_eq!(group, None);
        assert!(read_entries(&journal_path(dir.path())).unwrap().is_empty());
    }

    #[test]
    fn two_groups_get_different_ids() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        let change = [grouped(0, 1, "a", "b")];
        let first = journal
            .record_group(1, Author::User, "replace", "f", &change)
            .unwrap();
        let second = journal
            .record_group(1, Author::User, "undo", "f", &change)
            .unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn entries_without_a_group_field_still_load_and_ungrouped_ones_omit_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = journal_path(dir.path());
        std::fs::write(
            &path,
            concat!(
                r#"{"ts_start":1,"ts_end":1,"author":{"kind":"user"},"command":"edit","file":"a.txt","from":0,"to":0,"removed":"","inserted":"a"}"#,
                "\n"
            ),
        )
        .unwrap();
        let entries = read_entries(&path).unwrap();
        assert_eq!(entries[0].group, None);

        let line = serde_json::to_string(&entries[0]).unwrap();
        assert!(
            !line.contains("group"),
            "ungrouped entries keep the old shape: {line}"
        );
    }
}

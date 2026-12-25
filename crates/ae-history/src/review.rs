//! Modo de revisão: marcas de trecho (aceitar/rejeitar) e o registro
//! de sessão de revisão — docs/decisions/0008-modo-de-revisao.md §5.
//!
//! Dois arquivos, lado a lado com `journal.jsonl`/`permissions_log.jsonl`
//! em `history_dir`: `review_marks.jsonl` (uma linha por decisão sobre
//! um trecho) e `reviews_log.jsonl` (uma linha por sessão de revisão,
//! início/fim/contagens — a métrica de "controle" do §7 da ADR 0006).
//! Mesmo padrão append-only, sem poda automática, que `permissions_log.jsonl`
//! já usa (ADR 0008 §5: "nunca podada automaticamente — é pequena, só
//! texto").

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::author::Author;
use crate::authorship::steps;
use crate::journal::JournalEntry;

/// O que foi decidido sobre um trecho — ADR 0008 §3.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Accepted,
    Rejected,
}

/// Uma linha de `review_marks.jsonl`: quem revisou, contra qual
/// checkpoint ("antes"), qual arquivo, qual trecho (por `hunk_hash`,
/// ver [`hunk_hash`]) e a decisão — ADR 0008 §5.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewMark {
    pub ts: u64,
    /// A mesma serialização de [`Author`] que o journal e os
    /// checkpoints já usam — nunca um texto livre (ADR 0008 §5,
    /// revisão do PR).
    pub reviewer: Author,
    pub from_checkpoint: String,
    pub file: String,
    pub hunk_hash: String,
    pub decision: ReviewDecision,
}

/// Uma linha de `reviews_log.jsonl`: uma sessão de revisão inteira —
/// início, fim (quando ela terminou, de um jeito ou de outro) e as
/// contagens. `accepted + rejected` pode ser menor que `total_hunks`
/// se a revisão foi interrompida antes de terminar — não é um erro
/// (ADR 0008 §5).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReviewLogEntry {
    pub started_at: u64,
    pub ended_at: u64,
    pub from_checkpoint: String,
    pub total_hunks: usize,
    pub accepted: usize,
    pub rejected: usize,
}

/// O caminho de `review_marks.jsonl` dentro de `history_dir`.
pub fn review_marks_path(history_dir: &Path) -> PathBuf {
    history_dir.join("review_marks.jsonl")
}

/// O caminho de `reviews_log.jsonl` dentro de `history_dir`.
pub fn reviews_log_path(history_dir: &Path) -> PathBuf {
    history_dir.join("reviews_log.jsonl")
}

/// Acrescenta uma marca de trecho — mesma trava que todo escritor do
/// histórico já usa (`crate::lock::HistoryLock`), pelo mesmo motivo
/// de `permissions::record_decision`: mais de um processo pode
/// escrever no mesmo projeto ao mesmo tempo.
pub fn record_mark(history_dir: &Path, mark: &ReviewMark) -> io::Result<()> {
    let _lock = crate::lock::HistoryLock::acquire(history_dir)?;
    let line = serde_json::to_string(mark)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(review_marks_path(history_dir))?;
    writeln!(file, "{line}")
}

/// Lê todas as marcas já registradas — vazio se a revisão nunca foi
/// usada neste projeto.
pub fn read_marks(history_dir: &Path) -> io::Result<Vec<ReviewMark>> {
    let content = match fs::read_to_string(review_marks_path(history_dir)) {
        Ok(content) => content,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    content
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            serde_json::from_str(line)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
        })
        .collect()
}

/// As marcas já registradas para uma revisão específica (um
/// `from_checkpoint`) — o que `@ h`/`* h` cruzam contra os
/// trechos recalculados ao reabrir (ADR 0008 §5).
pub fn marks_for_checkpoint(
    history_dir: &Path,
    checkpoint_id: &str,
) -> io::Result<Vec<ReviewMark>> {
    Ok(read_marks(history_dir)?
        .into_iter()
        .filter(|mark| mark.from_checkpoint == checkpoint_id)
        .collect())
}

/// Acrescenta um registro de sessão de revisão.
pub fn record_log_entry(history_dir: &Path, entry: &ReviewLogEntry) -> io::Result<()> {
    let _lock = crate::lock::HistoryLock::acquire(history_dir)?;
    let line = serde_json::to_string(entry)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(reviews_log_path(history_dir))?;
    writeln!(file, "{line}")
}

/// Lê todo o registro de sessões de revisão — vazio se o modo de
/// revisão nunca foi usado neste projeto.
pub fn read_log_entries(history_dir: &Path) -> io::Result<Vec<ReviewLogEntry>> {
    let content = match fs::read_to_string(reviews_log_path(history_dir)) {
        Ok(content) => content,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    content
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            serde_json::from_str(line)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
        })
        .collect()
}

/// A identidade de um trecho, pra marcar e reconhecer de novo ao
/// reabrir a mesma revisão — ADR 0008 §5 (revisão do PR): hash de
/// **cinco** campos, não só o texto "antes". Duas inserções puras
/// (lado "antes" vazio nos dois) em lugares diferentes do mesmo
/// arquivo têm textos "depois" e linhas de início diferentes, então
/// não colidem — só o texto "antes" sozinho colidiria.
///
/// Cada campo entra no hash com o próprio tamanho na frente (um
/// `update` do tamanho em bytes little-endian, depois o conteúdo) —
/// evita qualquer ambiguidade de um delimitador que apareça dentro do
/// próprio texto "antes"/"depois".
pub fn hunk_hash(
    path: &str,
    checkpoint_id: &str,
    before: &str,
    after: &str,
    before_start_line: usize,
) -> String {
    let mut hasher = Sha256::new();
    for field in [path, checkpoint_id, before, after] {
        hasher.update((field.len() as u64).to_le_bytes());
        hasher.update(field.as_bytes());
    }
    hasher.update(before_start_line.to_le_bytes());
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A autoria de um trecho — ADR 0008 §2. `None` quando nenhuma
/// entrada do journal cobre a faixa pedida (histórico podado, ou
/// nunca houve uma entrada ali) — quem chama mostra "autoria
/// desconhecida" nesse caso, em vez de inventar um autor.
/// `[author1, author2, ...]` com mais de um autor distinto significa
/// "misto".
///
/// **Como funciona, sem depender de `helix_core` (ae-history
/// continua independente de `ae-text`, ADR 0005 §9):** em vez de
/// reconstruir o texto inteiro e usar `ChangeSet`/`map_pos` do helix
/// pra remapear posições, mantém uma lista de intervalos com autor —
/// um "mapa de autoria" sobre o espaço de caracteres — e aplica, em
/// ordem cronológica, o mesmo efeito que cada entrada do journal teve
/// sobre o texto: o intervalo que ela tocou vira dela (substituindo o
/// que havia ali antes, se algo havia), e todo intervalo depois do
/// ponto de edição desloca pela diferença de tamanho
/// (`inserted.len() - (to - from)`). No fim, a posição de cada
/// intervalo já está nas coordenadas do texto **atual** — exatamente
/// o que `ChangeSet`/`map_pos` fariam, só que como uma lista de
/// intervalos em vez do tipo do helix (a ADR 0006 §2.1 decide o
/// mecanismo — compor remapeamentos em ordem cronológica — não exige
/// literalmente o tipo `ChangeSet`).
pub fn attribute_hunk(
    history_dir: &Path,
    file: &str,
    since_ts: u64,
    range: (usize, usize),
) -> io::Result<Vec<Author>> {
    Ok(hunk_origin(history_dir, file, since_ts, range)?.authors)
}

/// Where a hunk came from: its authors, as [`attribute_hunk`] gives
/// them, and the journal group it belongs to, if any
/// (docs/decisions/0017-search-and-replace.md §7).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HunkOrigin {
    pub authors: Vec<Author>,
    /// `Some(G)` only when **every** journal entry still touching the
    /// hunk (after the same remapping) belongs to group `G` — a hunk
    /// with mixed origins, or touched by an ungrouped entry, is `None`.
    pub group: Option<String>,
    /// When the last of the entries touching the hunk ended.
    pub last_ts: Option<u64>,
}

/// [`attribute_hunk`], also telling which journal group the hunk
/// belongs to — the same walk over the journal, with each span also
/// remembering the group of the entry that wrote it.
pub fn hunk_origin(
    history_dir: &Path,
    file: &str,
    since_ts: u64,
    range: (usize, usize),
) -> io::Result<HunkOrigin> {
    let mut entries = crate::journal::file_history(history_dir, file)?;

    // `>=`, não `>`: o timestamp tem resolução de segundo
    // (`now_unix`), e o checkpoint da sessão e a primeira entrada
    // dela (a edição que de fato disparou o checkpoint, ADR 0006 §6)
    // costumam cair no mesmo segundo — `>` excluiria exatamente a
    // entrada que a revisão mais precisa (a própria mudança da IA).
    // O preço é incluir, no raro caso de uma entrada de outro autor
    // cair no mesmo segundo por coincidência, uma atribuição de mais
    // — aceitável, mesma ordem de limitação que outros números de
    // resolução por segundo já têm no histórico (ADR 0005 §5).
    //
    // By when an entry ended, not started: the journal starts a new one
    // at each checkpoint (`Journal::close_at_new_checkpoint`), but it
    // can only see a checkpoint once it is on disk, and `since_ts` is
    // from before its files were read. An entry that spans `since_ts`
    // has a key from that moment, which the checkpoint may not have.
    entries.retain(|entry| entry.ts_end >= since_ts);
    Ok(origin_in(&entries, range))
}

/// The entries behind the text that was only in the buffer when a
/// checkpoint read the disk: `file`'s, from its last save before the
/// checkpoint on. For a hunk [`hunk_origin`] finds no author for
/// (docs/decisions/0008-modo-de-revisao.md, amendment of 2026-12-22,
/// text not saved yet); [`origin_in`] then tells who wrote it.
///
/// No save is recorded with its time, but the checkpoint has what it
/// left on the disk: undoing the entries one by one from
/// `current_text`, the save is where the text is `checkpoint_text`
/// again. Empty when that never happens (a pruned journal, a change
/// that isn't in it) — then there is no telling, and no guess.
pub fn entries_since_last_save(
    history_dir: &Path,
    file: &str,
    since_ts: u64,
    checkpoint_text: &str,
    current_text: &str,
) -> io::Result<Vec<JournalEntry>> {
    let entries = crate::journal::file_history(history_dir, file)?;
    Ok(since_last_save(
        entries,
        since_ts,
        checkpoint_text,
        current_text,
    ))
}

/// [`entries_since_last_save`], with the file's entries already read.
pub fn since_last_save(
    mut entries: Vec<JournalEntry>,
    since_ts: u64,
    checkpoint_text: &str,
    current_text: &str,
) -> Vec<JournalEntry> {
    // The journal is in the order it was written: yours can wait in
    // memory while an agent's hook writes its own.
    entries.sort_by_key(|entry| entry.ts_start);

    let saved = |entries: &[JournalEntry]| {
        last_save_before(entries, since_ts, checkpoint_text, current_text)
    };
    if let Some(start) = saved(&entries) {
        return entries.split_off(start);
    }
    // An agent that edits the file while you have unsaved changes edits
    // the disk: your buffer never had those entries.
    entries.retain(|entry| !matches!(entry.author, Author::Ai { .. }));
    match saved(&entries) {
        Some(start) => entries.split_off(start),
        None => Vec::new(),
    }
}

/// How many of `entries` are from before the last save that precedes
/// `since_ts`; see [`entries_since_last_save`].
fn last_save_before(
    entries: &[JournalEntry],
    since_ts: u64,
    checkpoint_text: &str,
    current_text: &str,
) -> Option<usize> {
    let before_checkpoint = entries
        .iter()
        .position(|entry| entry.ts_end >= since_ts)
        .unwrap_or(entries.len());
    let saved: Vec<char> = checkpoint_text.chars().collect();
    let mut text: Vec<char> = current_text.chars().collect();
    for (index, entry) in entries.iter().enumerate().rev() {
        if index < before_checkpoint && text == saved {
            return Some(index + 1);
        }
        let inserted: Vec<char> = entry.inserted.chars().collect();
        let range = entry.from..entry.from + inserted.len();
        if text.get(range.clone()) != Some(&inserted[..]) {
            return None;
        }
        text.splice(range, entry.removed.chars());
    }
    (text == saved).then_some(0)
}

/// How many of `entries`, one file's from before a checkpoint, in order,
/// are surely from before the last save that precedes it: what pruning
/// may drop and [`entries_since_last_save`] still answer the same.
///
/// Pruning has no buffer to walk back from, so it can't tell which save
/// it was. It can tell where it can't have been:
///
/// - not before an entry read from the disk, which was there already;
/// - the entries after it have to apply to `checkpoint_text`, what the
///   save left on the disk.
///
/// This is the earliest place left, never later than the one the review
/// finds.
pub(crate) fn surely_saved(entries: &[JournalEntry], checkpoint_text: &str) -> usize {
    let on_disk = entries
        .iter()
        .rposition(JournalEntry::was_read_from_disk)
        .map_or(0, |last| last + 1);
    let since: Vec<usize> = (on_disk..entries.len()).collect();
    let is_agents = |index: &usize| matches!(entries[*index].author, Author::Ai { .. });
    let earliest = earliest_save(entries, &since, checkpoint_text);
    if !since.iter().any(is_agents) {
        return earliest;
    }
    // The review's second try is without them.
    let yours: Vec<usize> = since
        .into_iter()
        .filter(|index| !is_agents(index))
        .collect();
    earliest.min(earliest_save(entries, &yours, checkpoint_text))
}

/// The first of `indexes` from which on they all apply to `saved`, or
/// how many `entries` there are if not even the last one does.
///
/// Going back from the last one, `needs` is what the text before an
/// entry must have for it and those after it to apply: where, and which
/// characters.
fn earliest_save(entries: &[JournalEntry], indexes: &[usize], saved: &str) -> usize {
    let saved: Vec<char> = saved.chars().collect();
    let texts: Vec<(Vec<char>, Vec<char>)> = indexes
        .iter()
        .map(|&index| &entries[index])
        .map(|entry| {
            (
                entry.removed.chars().collect(),
                entry.inserted.chars().collect(),
            )
        })
        .collect();
    let mut needs: Vec<(usize, &[char])> = Vec::new();
    let mut needed_len = 0;
    let mut earliest = entries.len();
    for (&index, (removed, inserted)) in indexes.iter().zip(&texts).rev() {
        let from = entries[index].from;
        let end = from + inserted.len();
        let mut before = Vec::with_capacity(needs.len() + 1);
        for (start, text) in needs {
            let ahead = from.saturating_sub(start).min(text.len());
            let within = end.saturating_sub(start).min(text.len());
            if within > ahead
                && text[ahead..within] != inserted[start + ahead - from..][..within - ahead]
            {
                return earliest;
            }
            if ahead > 0 {
                before.push((start, &text[..ahead]));
            }
            if within < text.len() {
                let start = start + within - inserted.len() + removed.len();
                before.push((start, &text[within..]));
            }
        }
        if !removed.is_empty() {
            before.push((from, removed));
        }
        needs = before;
        needed_len = (needed_len.max(end) - inserted.len() + removed.len()).max(from);
        let has =
            |(start, text): &(usize, &[char])| saved.get(*start..start + text.len()) == Some(*text);
        if saved.len() >= needed_len && needs.iter().rev().all(has) {
            earliest = index;
        }
    }
    earliest
}

/// Who wrote what is at `range` after `entries`, one file's, in order.
pub fn origin_in(entries: &[JournalEntry], range: (usize, usize)) -> HunkOrigin {
    Origins::after(entries).of(range)
}

/// What `entries`, one file's in order, wrote, and where it is after the
/// last of them: to ask about many ranges with one walk.
pub struct Origins<'a> {
    /// `(start, end, entry)`, in the current text's characters.
    spans: Vec<(usize, usize, &'a JournalEntry)>,
}

impl<'a> Origins<'a> {
    pub fn after(entries: impl IntoIterator<Item = &'a JournalEntry>) -> Self {
        // Intervalos em coordenadas que avançam junto com cada entrada
        // aplicada — começa vazio: nada é "de um autor" até a primeira
        // entrada depois do checkpoint tocar ali.
        let mut spans: Vec<(usize, usize, &JournalEntry)> = Vec::new();
        // By the lines it changed: a reload of the whole file is one entry,
        // and leaves most of the text to who wrote it.
        let places = |entry: &'a JournalEntry| steps(entry).into_iter().map(move |at| (entry, at));
        for (entry, step) in entries.into_iter().flat_map(places) {
            let (from, to) = (step.from, step.from + step.removed.len());
            let inserted_len = step.inserted;
            let delta = inserted_len as isize - (to - from) as isize;

            let mut next = Vec::with_capacity(spans.len() + 1);
            for (start, end, wrote) in spans {
                if end <= from {
                    // Inteiramente antes da edição: não muda.
                    next.push((start, end, wrote));
                } else if start >= to {
                    // Inteiramente depois: desloca pela diferença de
                    // tamanho que a edição introduziu.
                    next.push((shift(start, delta), shift(end, delta), wrote));
                } else {
                    // Sobrepõe a região editada — mantém só a parte fora
                    // de [from, to); a parte dentro foi substituída pelo
                    // texto desta entrada (vira autoria desta entrada,
                    // tratada abaixo).
                    if start < from {
                        next.push((start, from, wrote));
                    }
                    if end > to {
                        next.push((shift(to, delta), shift(end, delta), wrote));
                    }
                }
            }
            next.push((from, from + inserted_len, entry));
            spans = next;
        }
        Origins { spans }
    }

    /// The entries that wrote what is at a range, or took something out
    /// of it; `crate::requests_behind` says what each answers.
    pub fn entries_in(&self, (from, to): (usize, usize)) -> impl Iterator<Item = &'a JournalEntry> {
        let spans = self.spans.iter();
        spans
            .filter(move |&&(start, end, _)| ranges_intersect(start, end, from, to))
            .map(|&(_, _, entry)| entry)
    }

    pub fn of(&self, range: (usize, usize)) -> HunkOrigin {
        let mut authors = Vec::new();
        let mut groups: Vec<&Option<String>> = Vec::new();
        let mut last_ts = None;
        for entry in self.entries_in(range) {
            if !authors.contains(&entry.author) {
                authors.push(entry.author.clone());
            }
            if !groups.contains(&&entry.group) {
                groups.push(&entry.group);
            }
            last_ts = last_ts.max(Some(entry.ts_end));
        }
        let group = match groups.as_slice() {
            [Some(group)] => Some(group.clone()),
            _ => None,
        };
        HunkOrigin {
            authors,
            group,
            last_ts,
        }
    }
}

/// What review needs to label a journal group with one header
/// (docs/decisions/0017-search-and-replace.md §7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalGroupSummary {
    /// The command of every entry, or `None` when they differ — a
    /// multi-cursor session that typed, deleted and pasted
    /// (docs/decisions/0018-multiple-selections.md §4).
    pub command: Option<String>,
    pub author: Author,
    /// How many regions the group changed — a replace's match count.
    pub entries: usize,
    /// The text every entry removed, when it is the same in all of
    /// them (a literal replace); `None` when it varies (a regex).
    pub removed: Option<String>,
    /// The text every entry inserted, likewise.
    pub inserted: Option<String>,
}

/// The summary of journal group `group`, or `None` if no entry in the
/// journal carries it (pruned history).
pub fn journal_group_summary(
    history_dir: &Path,
    group: &str,
) -> io::Result<Option<JournalGroupSummary>> {
    let entries = crate::journal::read_entries(&crate::journal::journal_path(history_dir))?;
    let mut members = entries
        .into_iter()
        .filter(|entry| entry.group.as_deref() == Some(group));
    let Some(first) = members.next() else {
        return Ok(None);
    };
    let mut summary = JournalGroupSummary {
        command: Some(first.command),
        author: first.author,
        entries: 1,
        removed: Some(first.removed),
        inserted: Some(first.inserted),
    };
    for entry in members {
        summary.entries += 1;
        if summary.command.as_ref() != Some(&entry.command) {
            summary.command = None;
        }
        if summary.removed.as_ref() != Some(&entry.removed) {
            summary.removed = None;
        }
        if summary.inserted.as_ref() != Some(&entry.inserted) {
            summary.inserted = None;
        }
    }
    Ok(Some(summary))
}

fn shift(pos: usize, delta: isize) -> usize {
    (pos as isize + delta).max(0) as usize
}

/// Se dois intervalos `[a_start, a_end)`/`[b_start, b_end)` se tocam —
/// tratando um intervalo de **tamanho zero** como um ponto, não como
/// "vazio, nunca toca nada" (ADR 0008, revisão do PR): um trecho que só
/// remove texto tem faixa de tamanho zero no texto atual, e a entrada
/// do journal que fez essa remoção também remapeia pra um span de
/// tamanho zero — o teste de sobreposição de intervalo semi-aberto
/// comum (`a_start < b_end && b_start < a_end`) nunca é verdadeiro
/// quando um dos dois lados (ou os dois) tem tamanho zero, mesmo que os
/// dois "pontos" coincidam exatamente.
///
/// - Dois pontos: só contam se forem exatamente o mesmo (`a_start ==
///   b_start`) — "a borda" dos dois precisa coincidir.
/// - Um ponto contra um intervalo não-vazio: conta se o ponto estiver
///   **dentro, incluindo as duas bordas** do intervalo — precisa ser
///   inclusivo nas bordas pra uma remoção bem no início ou no fim do
///   arquivo ainda contar.
/// - Dois intervalos não-vazios: o teste de sobreposição comum, sem
///   mudança.
fn ranges_intersect(a_start: usize, a_end: usize, b_start: usize, b_end: usize) -> bool {
    let a_zero = a_start == a_end;
    let b_zero = b_start == b_end;
    match (a_zero, b_zero) {
        (true, true) => a_start == b_start,
        (true, false) => b_start <= a_start && a_start <= b_end,
        (false, true) => a_start <= b_start && b_start <= a_end,
        (false, false) => a_start < b_end && b_start < a_end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::Journal;

    #[test]
    fn hash_de_duas_insercoes_vazias_nao_colide() {
        let a = hunk_hash("f.txt", "ck1", "", "nova funcao a()\n", 10);
        let b = hunk_hash("f.txt", "ck1", "", "nova funcao b()\n", 40);
        assert_ne!(
            a, b,
            "duas inserções diferentes, mesmo 'antes' vazio, não deveriam colidir"
        );
    }

    #[test]
    fn hash_e_estavel_e_determinístico() {
        let a = hunk_hash("f.txt", "ck1", "velho", "novo", 3);
        let b = hunk_hash("f.txt", "ck1", "velho", "novo", 3);
        assert_eq!(a, b);
    }

    #[test]
    fn marca_persiste_e_filtra_por_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let mark = ReviewMark {
            ts: 1,
            reviewer: Author::User,
            from_checkpoint: "ck1".to_string(),
            file: "f.txt".to_string(),
            hunk_hash: "abc".to_string(),
            decision: ReviewDecision::Accepted,
        };
        record_mark(dir.path(), &mark).unwrap();

        let other = ReviewMark {
            from_checkpoint: "ck2".to_string(),
            ..mark.clone()
        };
        record_mark(dir.path(), &other).unwrap();

        let marks = marks_for_checkpoint(dir.path(), "ck1").unwrap();
        assert_eq!(marks, vec![mark]);
    }

    #[test]
    fn log_de_sessao_persiste() {
        let dir = tempfile::tempdir().unwrap();
        let entry = ReviewLogEntry {
            started_at: 10,
            ended_at: 20,
            from_checkpoint: "ck1".to_string(),
            total_hunks: 3,
            accepted: 2,
            rejected: 1,
        };
        record_log_entry(dir.path(), &entry).unwrap();
        assert_eq!(read_log_entries(dir.path()).unwrap(), vec![entry]);
    }

    fn ai(session: &str) -> Author {
        Author::Ai {
            agent: "claude-code".to_string(),
            session: session.to_string(),
        }
    }

    #[test]
    fn sem_entrada_nenhuma_devolve_lista_vazia() {
        let dir = tempfile::tempdir().unwrap();
        let authors = attribute_hunk(dir.path(), "f.txt", 0, (0, 10)).unwrap();
        assert!(authors.is_empty());
    }

    #[test]
    fn um_autor_so_quando_so_a_ia_tocou_o_trecho() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        journal
            .record(100, ai("s1"), "edit", "f.txt", 0, 0, "", "ola mundo")
            .unwrap();
        journal.flush(100).unwrap();

        let authors = attribute_hunk(dir.path(), "f.txt", 50, (0, 9)).unwrap();
        assert_eq!(authors, vec![ai("s1")]);
    }

    #[test]
    fn misto_quando_ia_e_usuario_tocam_o_mesmo_trecho() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        // checkpoint em ts=50; a IA insere "ola mundo" em 0 (9 chars).
        journal
            .record(100, ai("s1"), "edit", "f.txt", 0, 0, "", "ola mundo")
            .unwrap();
        journal.flush(100).unwrap();
        // depois, o usuário edita dentro da mesma região (substitui
        // "mundo" por "terra", em [4, 9) -> ainda dentro do trecho).
        journal
            .record(200, Author::User, "edit", "f.txt", 4, 9, "mundo", "terra")
            .unwrap();
        journal.flush(200).unwrap();

        // o trecho inteiro, nas coordenadas atuais ("ola terra" tem 9
        // chars também, mas isso não importa pro teste: só a faixa).
        let authors = attribute_hunk(dir.path(), "f.txt", 50, (0, 9)).unwrap();
        assert_eq!(authors.len(), 2);
        assert!(authors.contains(&ai("s1")));
        assert!(authors.contains(&Author::User));
    }

    #[test]
    fn remocao_pura_da_ia_atribui_a_ela_nao_desconhecida() {
        // Trecho que só remove texto: a entrada do journal tem
        // `inserted` vazio, logo o span remapeado é de tamanho zero —
        // é exatamente o bug corrigido (a faixa consultada, (5, 5),
        // também é de tamanho zero).
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        journal
            .record(100, ai("s1"), "delete", "f.txt", 5, 10, "linha", "")
            .unwrap();
        journal.flush(100).unwrap();

        let authors = attribute_hunk(dir.path(), "f.txt", 50, (5, 5)).unwrap();
        assert_eq!(authors, vec![ai("s1")]);
    }

    #[test]
    fn duas_remocoes_em_pontos_diferentes_nao_sao_misto() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        // IA remove em [5, 8); fica um ponto em 5.
        journal
            .record(100, ai("s1"), "delete", "f.txt", 5, 8, "xyz", "")
            .unwrap();
        journal.flush(100).unwrap();
        // Usuário remove em [20, 23), bem longe — fica um ponto em 20,
        // sem deslocar o ponto da IA (20 >= 8, "inteiramente depois",
        // mas o delta de um ponto não desloca outro ponto que já veio
        // antes dele).
        journal
            .record(200, Author::User, "delete", "f.txt", 20, 23, "abc", "")
            .unwrap();
        journal.flush(200).unwrap();

        assert_eq!(
            attribute_hunk(dir.path(), "f.txt", 50, (5, 5)).unwrap(),
            vec![ai("s1")],
            "o ponto da IA não deveria incluir o autor do ponto do usuário"
        );
        assert_eq!(
            attribute_hunk(dir.path(), "f.txt", 50, (20, 20)).unwrap(),
            vec![Author::User],
            "o ponto do usuário não deveria incluir a IA"
        );
    }

    #[test]
    fn duas_remocoes_no_mesmo_ponto_sao_misto() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        // IA remove em [5, 8) -> ponto em 5.
        journal
            .record(100, ai("s1"), "delete", "f.txt", 5, 8, "xyz", "")
            .unwrap();
        journal.flush(100).unwrap();
        // Usuário remove depois, bem no mesmo ponto 5 (end <= from do
        // span da IA: 5 <= 5 — o span da IA fica intacto, e o novo
        // span do usuário nasce exatamente ali também).
        journal
            .record(200, Author::User, "delete", "f.txt", 5, 7, "no", "")
            .unwrap();
        journal.flush(200).unwrap();

        let authors = attribute_hunk(dir.path(), "f.txt", 50, (5, 5)).unwrap();
        assert_eq!(authors.len(), 2);
        assert!(authors.contains(&ai("s1")));
        assert!(authors.contains(&Author::User));
    }

    #[test]
    fn remocao_no_inicio_e_no_fim_do_arquivo_atribuem_corretamente() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        // IA remove os 2 primeiros caracteres (texto original de 10
        // chars) -> ponto em 0.
        journal
            .record(100, ai("s1"), "delete", "f.txt", 0, 2, "xy", "")
            .unwrap();
        journal.flush(100).unwrap();
        // Usuário remove os 2 últimos caracteres (já nas coordenadas
        // depois da primeira remoção: texto de 8 chars, posições 6-8)
        // -> ponto em 6, que é o fim do arquivo atual (10 - 2 - 2 = 6).
        journal
            .record(200, Author::User, "delete", "f.txt", 6, 8, "zw", "")
            .unwrap();
        journal.flush(200).unwrap();

        // Ponto exato em 0 (início) só a IA.
        assert_eq!(
            attribute_hunk(dir.path(), "f.txt", 50, (0, 0)).unwrap(),
            vec![ai("s1")]
        );
        // Ponto exato em 6 (fim do arquivo atual) só o usuário.
        assert_eq!(
            attribute_hunk(dir.path(), "f.txt", 50, (6, 6)).unwrap(),
            vec![Author::User]
        );
        // A faixa do arquivo inteiro (0, 6) inclui os dois — a borda
        // em 0 e a borda em 6 contam (inclusivas nas duas pontas).
        let authors = attribute_hunk(dir.path(), "f.txt", 50, (0, 6)).unwrap();
        assert_eq!(authors.len(), 2);
        assert!(authors.contains(&ai("s1")));
        assert!(authors.contains(&Author::User));
    }

    /// Typing that goes on while a checkpoint is being written, and stops
    /// before it is on disk: one entry, from before it to after its time.
    #[test]
    fn a_key_typed_while_the_checkpoint_is_written_keeps_its_author() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        let checkpoint_time = 101;
        for (now, at, text) in [(100, 0, "a"), (checkpoint_time, 1, "b")] {
            journal
                .record(now, Author::User, "insert", "f.txt", at, at, "", text)
                .unwrap();
        }
        crate::checkpoint::create(dir.path(), "c", ai("s1"), checkpoint_time, true, &[]).unwrap();
        journal.flush(102).unwrap();

        let authors = attribute_hunk(dir.path(), "f.txt", checkpoint_time, (0, 2)).unwrap();
        assert_eq!(authors, vec![Author::User]);
    }

    /// Journals `(time, author, from, removed, inserted)` in "f".
    fn journal(entries: &[(u64, Author, usize, &str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        for (now, author, from, removed, inserted) in entries {
            let to = from + removed.chars().count();
            journal
                .record(
                    *now,
                    author.clone(),
                    "edit",
                    "f",
                    *from,
                    to,
                    *removed,
                    *inserted,
                )
                .unwrap();
            journal.flush(*now).unwrap();
        }
        dir
    }

    /// What each entry since the last save before a checkpoint at 100
    /// inserted.
    fn since_last_save(dir: &tempfile::TempDir, checkpoint: &str, current: &str) -> Vec<String> {
        entries_since_last_save(dir.path(), "f", 100, checkpoint, current)
            .unwrap()
            .into_iter()
            .map(|entry| entry.inserted)
            .collect()
    }

    #[test]
    fn only_what_was_typed_after_the_last_save_is_looked_at() {
        let you = Author::User;
        let dir = journal(&[
            (10, you.clone(), 0, "", "saved\n"),
            (20, you.clone(), 6, "", "not "),
            (30, you.clone(), 10, "", "saved\n"),
            (110, ai("s1"), 0, "saved", "SAVED"),
        ]);
        let entries = since_last_save(&dir, "saved\n", "SAVED\nnot saved\n");
        assert_eq!(entries, ["not ", "saved\n", "SAVED"]);
        // All of it saved: nothing from before the checkpoint.
        let entries = since_last_save(&dir, "saved\nnot saved\n", "SAVED\nnot saved\n");
        assert_eq!(entries, ["SAVED"]);
    }

    /// The agent's edit is on the disk and your buffer doesn't have it;
    /// it is also in the journal before yours.
    #[test]
    fn an_agents_edit_your_unsaved_buffer_never_had_is_left_out() {
        let dir = journal(&[
            (110, ai("s1"), 0, "", "agent\n"),
            (20, Author::User, 5, "", "yours\n"),
        ]);
        let entries = since_last_save(&dir, "line\n", "line\nyours\n");
        assert_eq!(entries, ["yours\n"]);
    }

    #[test]
    fn no_author_is_guessed_when_the_journal_doesnt_lead_to_the_checkpoint() {
        let dir = journal(&[(20, Author::User, 0, "", "yours")]);
        assert!(since_last_save(&dir, "other", "yours").is_empty());
        assert!(since_last_save(&dir, "", "changed").is_empty());
    }

    fn edit(author: Author, from: usize, removed: &str, inserted: &str) -> JournalEntry {
        JournalEntry {
            ts_start: 10,
            ts_end: 10,
            evidence: crate::Evidence::for_author(&author),
            author,
            command: "edit".to_string(),
            file: "f".to_string(),
            from,
            to: from + removed.chars().count(),
            removed: removed.to_string(),
            inserted: inserted.to_string(),
            group: None,
            tool_use: None,
        }
    }

    #[test]
    fn what_is_surely_saved_ends_where_the_rest_applies_to_the_saved_text() {
        let you = |from, removed, inserted| edit(Author::User, from, removed, inserted);
        // "one" -> "two", "two" -> "three", then " four" and "é" after it.
        let edits = [
            you(0, "one", "two"),
            you(0, "two", "three"),
            you(5, "", " four"),
            you(10, "", "é"),
        ];
        assert_eq!(surely_saved(&edits, "one"), 0);
        assert_eq!(surely_saved(&edits, "two"), 1);
        assert_eq!(surely_saved(&edits, "three"), 2);
        // All of it saved, but it could be " four" twice: it stays.
        assert_eq!(surely_saved(&edits, "three fouré"), 2);
        assert_eq!(surely_saved(&edits, "a"), 4, "none applies");
        assert_eq!(surely_saved(&[], "a"), 0);
    }

    #[test]
    fn an_agents_edit_your_buffer_never_had_doesnt_hide_yours_from_pruning() {
        let edits = [
            edit(Author::User, 0, "a", "b"),
            edit(Author::User, 1, "", "yours"),
            edit(ai("s1"), 0, "b", "agent"),
            edit(Author::User, 1, "y", "Y"),
        ];
        assert_eq!(surely_saved(&edits, "b"), 1);
    }

    #[test]
    fn what_was_read_from_the_disk_is_saved_and_so_is_all_before_it() {
        let hook = JournalEntry {
            command: crate::HOOK_EDIT.to_string(),
            ..edit(ai("s1"), 0, "", "agent ")
        };
        let external = edit(Author::External, 0, "", "pull ");
        for on_disk in [hook, external] {
            let edits = [
                edit(Author::User, 0, "", "a "),
                on_disk,
                edit(Author::User, 0, "", "b "),
            ];
            assert_eq!(surely_saved(&edits, "text"), 2);
        }
    }

    /// Against the review itself: whatever the edits and whichever save,
    /// it finds the same entries with what pruning may drop gone.
    #[test]
    fn dropping_what_is_surely_saved_never_changes_what_the_review_finds() {
        // A small generator, the same numbers every time.
        let mut state = 7u64;
        let mut below = |n: usize| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize % n
        };
        let mut dropped = 0;
        for _ in 0..5_000 {
            let mut texts = vec!["abab".chars().collect::<Vec<char>>()];
            let mut edits = Vec::new();
            for _ in 0..1 + below(8) {
                let mut text = texts.last().unwrap().clone();
                let from = below(text.len() + 1);
                let to = from + below((text.len() - from).min(2) + 1);
                let inserted: String = (0..below(3)).map(|_| ['a', 'b'][below(2)]).collect();
                let removed: String = text.splice(from..to, inserted.chars()).collect();
                edits.push(edit(Author::User, from, &removed, &inserted));
                texts.push(text);
            }
            let saved: String = texts[below(texts.len())].iter().collect();
            let current: String = texts.last().unwrap().iter().collect();

            let gone = surely_saved(&edits, &saved);
            let found = |edits: &[JournalEntry]| {
                let start = last_save_before(edits, 20, &saved, &current);
                start.map(|start| edits[start..].to_vec())
            };
            assert!(found(&edits).is_some());
            assert_eq!(found(&edits[gone..]), found(&edits), "{saved:?} {edits:?}");
            dropped += gone;
        }
        assert!(dropped > 1_000, "{dropped}");
    }

    #[test]
    fn entrada_antes_do_checkpoint_nao_conta() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        journal
            .record(10, Author::User, "edit", "f.txt", 0, 0, "", "antigo")
            .unwrap();
        journal.flush(10).unwrap();
        journal
            .record(100, ai("s1"), "edit", "f.txt", 0, 0, "", "novo-")
            .unwrap();
        journal.flush(100).unwrap();

        // since_ts = 50: só a entrada em ts=100 (da IA) conta.
        let authors = attribute_hunk(dir.path(), "f.txt", 50, (0, 5)).unwrap();
        assert_eq!(authors, vec![ai("s1")]);
    }

    /// A grouped edit (docs/decisions/0017-search-and-replace.md §6) is
    /// journaled in sequential coordinates, so the replay above needs no
    /// knowledge of groups: the user types "foo bar foo" and an AI
    /// replaces both "foo"s with "quux" — the second region's offsets
    /// already account for the first one growing by a character.
    #[test]
    fn grouped_replace_regions_are_attributed_in_sequential_coordinates() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        journal
            .record(10, Author::User, "insert", "f.txt", 0, 0, "", "foo bar foo")
            .unwrap();
        journal.flush(10).unwrap();
        let change = |from, to| crate::GroupedChange {
            from,
            to,
            removed: "foo".to_string(),
            inserted: "quux".to_string(),
        };
        journal
            .record_group(
                100,
                ai("s1"),
                "replace",
                "f.txt",
                &[change(0, 3), change(9, 12)],
            )
            .unwrap();

        // Now "quux bar quux": the second "quux" is [9, 13), " bar " is user text.
        assert_eq!(
            attribute_hunk(dir.path(), "f.txt", 50, (9, 13)).unwrap(),
            vec![ai("s1")]
        );
        assert_eq!(
            attribute_hunk(dir.path(), "f.txt", 50, (0, 4)).unwrap(),
            vec![ai("s1")]
        );
        assert!(
            attribute_hunk(dir.path(), "f.txt", 50, (5, 8))
                .unwrap()
                .is_empty()
        );
    }

    fn grouped(from: usize, to: usize, removed: &str, inserted: &str) -> crate::GroupedChange {
        crate::GroupedChange {
            from,
            to,
            removed: removed.to_string(),
            inserted: inserted.to_string(),
        }
    }

    /// docs/decisions/0017-search-and-replace.md §7: a hunk only a
    /// group touched belongs to it; one with another entry in it too
    /// stays on its own.
    #[test]
    fn a_hunk_touched_only_by_one_group_belongs_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        // "foo x\nfoo y\n" -> replace foo with bar in both lines.
        let group = journal
            .record_group(
                100,
                Author::User,
                "replace",
                "f.txt",
                &[grouped(0, 3, "foo", "bar"), grouped(6, 9, "foo", "bar")],
            )
            .unwrap()
            .expect("a group id");
        // Then typing at the end of the second line, ungrouped.
        journal
            .record(101, Author::User, "insert", "f.txt", 11, 11, "", "!")
            .unwrap();
        journal.flush(101).unwrap();

        let first_line = hunk_origin(dir.path(), "f.txt", 0, (0, 6)).unwrap();
        assert_eq!(first_line.group.as_deref(), Some(group.as_str()));
        assert_eq!(first_line.authors, vec![Author::User]);

        let second_line = hunk_origin(dir.path(), "f.txt", 0, (6, 13)).unwrap();
        assert_eq!(second_line.group, None, "mixed origins stay on their own");

        let untouched = hunk_origin(dir.path(), "f.txt", 0, (20, 25)).unwrap();
        assert_eq!(untouched, HunkOrigin::default());
    }

    #[test]
    fn an_ungrouped_entry_never_makes_a_group() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        journal
            .record(100, ai("s1"), "edit", "f.txt", 0, 0, "", "hello")
            .unwrap();
        journal.flush(100).unwrap();
        let origin = hunk_origin(dir.path(), "f.txt", 0, (0, 5)).unwrap();
        assert_eq!(origin.authors, vec![ai("s1")]);
        assert_eq!(origin.group, None);
    }

    #[test]
    fn a_group_summary_counts_entries_and_keeps_uniform_text() {
        let dir = tempfile::tempdir().unwrap();
        let mut journal = Journal::open(dir.path()).unwrap();
        let literal = journal
            .record_group(
                100,
                ai("s1"),
                "replace",
                "f.txt",
                &[grouped(0, 3, "foo", "bar"), grouped(6, 9, "foo", "bar")],
            )
            .unwrap()
            .unwrap();
        let varied = journal
            .record_group(
                101,
                Author::User,
                "replace",
                "f.txt",
                &[grouped(0, 2, "a1", "1a"), grouped(4, 6, "b2", "2b")],
            )
            .unwrap()
            .unwrap();

        let summary = journal_group_summary(dir.path(), &literal)
            .unwrap()
            .expect("found");
        assert_eq!(summary.command.as_deref(), Some("replace"));
        assert_eq!(summary.author, ai("s1"));
        assert_eq!(summary.entries, 2);
        assert_eq!(summary.removed.as_deref(), Some("foo"));
        assert_eq!(summary.inserted.as_deref(), Some("bar"));

        let summary = journal_group_summary(dir.path(), &varied)
            .unwrap()
            .expect("found");
        assert_eq!((summary.removed, summary.inserted), (None, None));

        assert_eq!(journal_group_summary(dir.path(), "nope").unwrap(), None);
    }

    /// Something outside ae changed one line, and the open buffer was
    /// reloaded: one entry with the whole file.
    #[test]
    fn a_reload_of_the_whole_file_leaves_the_other_lines_to_their_author() {
        let agent = Author::Ai {
            agent: "claude-code".into(),
            session: "s".into(),
        };
        let entry = |author: Author, removed: &str, inserted: &str| JournalEntry {
            ts_start: 1,
            ts_end: 1,
            evidence: crate::Evidence::for_author(&author),
            author,
            command: "edit".into(),
            file: "f".into(),
            from: 0,
            to: removed.chars().count(),
            removed: removed.into(),
            inserted: inserted.into(),
            group: None,
            tool_use: None,
        };
        let entries = [
            entry(agent.clone(), "one\n", "ONE\n"),
            entry(Author::External, "ONE\ntwo\nthree\n", "ONE\ntwo\nTHREE\n"),
        ];
        let origins = Origins::after(&entries);
        assert_eq!(origins.of((0, 4)).authors, [agent]);
        assert_eq!(origins.of((4, 8)).authors, []);
        assert_eq!(origins.of((8, 14)).authors, [Author::External]);
    }
}

//! Estado da aplicação: liga o teclado (crossterm) à máquina de estados
//! do ae-keys e suas ações aos documentos abertos. Atalhos com Ctrl
//! (classe sistema: salvar, sair, abrir arquivo, trocar e fechar
//! buffer) não fazem parte do vocabulário do ae-keys — são tratados
//! aqui, antes de chegar à máquina de estados. Ver docs/keys.md.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use crate::list::Tone;
use ae_config::{BufferKind, ConfigError};
use ae_history::clock;
use ae_history::{
    Author, CheckpointManifest, FileChange, Journal, JournalEntry, ProjectId, format_timestamp,
};
use ae_keys::{
    Action, Key, KeyCode as AeKeyCode, KeySystem, Layout, Machine, ModalState, Object,
    SystemAction, Verb,
};
use ae_text::{Document, OpenError, RegionObject};
use ae_translations::tr;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

mod agents;
mod authorship;
mod config_screen;
#[cfg(test)]
mod fuzz;
mod missing_folder;
pub(crate) use missing_folder::is_yes;
mod notify;
pub(crate) use notify::CONFIG;
mod placement;
mod review_screen;
mod scratchpad;

pub use agents::AgentState;
pub use authorship::ToReview;
pub(crate) use config_screen::{
    CONFIG_SCREEN, ConfigLine, ConfigPicker, ConfigScreen, LineNote, ProjectFile,
};
pub use review_screen::{DiffSign, ReviewCursor, ReviewRow, ReviewScreen, ReviewedHunk, RowState};

use crate::command_line::{
    CommandArgs, CommandLine, CommandLineMode, asks_for_arguments, command_line_spec,
};
use crate::file_selector::FileSelector;
use crate::list::{CheckpointPicker, CheckpointPurpose, ListItem, ListKind, ListTarget, PickList};
use crate::notices::{Message, Notice, Notices};
use crate::palette::{Palette, PaletteMode, PalettePurpose};
use crate::replace::{HistoryEntry, PromptPurpose, ReplaceField, ReplacePreview, ReplacePrompt};

/// Quantos comandos `App::recent_commands` guarda, mais recente
/// primeiro — além disso, o mais antigo é descartado. A paleta só usa
/// os mais recentes com a busca vazia (docs/keys.md, "paleta de
/// comandos"); não precisa de uma lista maior que algumas telas de
/// resultado.
const RECENT_COMMANDS_LIMIT: usize = 20;

/// Quantos arquivos `App::recent_files` guarda, mais recente primeiro
/// — mesma ideia de `RECENT_COMMANDS_LIMIT`, mas pro seletor de
/// arquivos (`Ctrl+o`, docs/keys.md §5.7): com a busca vazia, ele
/// mostra os buffers abertos e depois esta lista, antes do resto do
/// projeto.
const RECENT_FILES_LIMIT: usize = 20;

/// Quantas linhas `App::command_line_history` guarda, mais recente
/// primeiro — maior que `RECENT_COMMANDS_LIMIT`/`RECENT_FILES_LIMIT`
/// porque aqui cada entrada já é uma linha inteira (nome + argumento,
/// docs/decisions/0013-linha-de-comando.md), o equivalente a um
/// histórico de shell, não só "os mais usados".
const COMMAND_LINE_HISTORY_LIMIT: usize = 50;

/// O journal de histórico, compartilhado com o panic hook de
/// `main.rs` (ver `install_panic_hook`) — pra que um pânico também
/// force o flush do que ainda estiver pendente, não só os caminhos
/// normais (sair, fechar buffer, salvar). `None` enquanto não há projeto
/// identificado ou o journal não pôde ser aberto; todos os testes
/// deste módulo usam esse caso, então editam normalmente sem
/// journalar nada.
pub type SharedJournal = Arc<Mutex<Option<Journal>>>;

/// Quanto tempo uma mensagem fica na echo area antes de sumir por
/// conta própria — docs/keys.md regra 8. A outra forma de sumir é a
/// tecla seguinte, qualquer uma (ver `App::handle_key`).
const STATUS_MESSAGE_LIFETIME: Duration = Duration::from_secs(4);

/// What a message in the echo area is: its symbol says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    /// What you asked for was done.
    Done,
    /// It wasn't, or not all of it, or something failed.
    Error,
    /// Neither: a question, a value, something to know.
    Note,
}

#[derive(Debug, Clone)]
pub struct StatusMessage {
    pub kind: Said,
    pub text: String,
    /// The `undo` command takes back what it says was done.
    pub can_undo: bool,
    /// What you typed or a folder, in the text: it stands out, and is
    /// what gets shorter when the line is too narrow.
    pub name: Option<String>,
}

/// How long ae waits for the hook after an agent's edit, from when it saw
/// the file change (docs/decisions/0009-integracao-por-observacao.md).
const HOOK_WAIT: Duration = Duration::from_secs(10);

/// A change on disk that waits for a hook to say whose it is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct HookWait {
    since: Instant,
    /// The file's last save known then: a later one is a hook that came,
    /// and what is on disk now another edit.
    last_save: Option<String>,
}

/// Um buffer aberto: o documento, mais o que é dele independente de
/// qualquer janela (docs/decisions/0015-windows.md §1) — cursor,
/// seleção e rolagem agora vivem em [`crate::window::Window`], uma
/// por janela que mostra este buffer, não aqui.
pub struct Buffer {
    pub document: Document,
    /// Its file changed, maybe by an agent whose hook hasn't said so yet.
    hook_wait: Option<HookWait>,
    /// How far the journal went when the buffer last had its file's text:
    /// who changed the file since is after that.
    journal_read: Option<ae_history::JournalMark>,
    /// `true` só para o buffer sintético da revisão
    /// (docs/decisions/0008-modo-de-revisao.md §2) — nunca lido nem
    /// escrito em disco. Bloqueia `Ctrl+s`/`Ctrl+r` (sem caminho pra
    /// agir); `Ctrl+o`/`Ctrl+q` continuam normais, porque
    /// este buffer nunca tem alteração não salva pra perguntar sobre.
    /// Também nunca quebra linha (`App::effective_wrap`) — um diff
    /// não se beneficia de quebra visual, e simplifica a revisão não
    /// ter que lidar com as duas coisas juntas.
    pub read_only: bool,
    /// The name of a special buffer — one ae generates, not a file
    /// (`intro`, `review`, `sponsor`, `messages`), shown as `*name*`
    /// in the status line and the buffer list, Emacs's convention.
    /// Always read-only. `None` for files and `[no name]`.
    pub special: Option<String>,
    /// What a special buffer is, for the window rules' `kind`; `None`
    /// exactly when `special` is.
    pub kind: Option<BufferKind>,
    /// The Ashilla engine that opened it with `buffer-open`, and the
    /// only one that may bring it up to date: a package's name. `None`
    /// for ae's own buffers and files.
    pub owner: Option<String>,
    /// Stays the same for the buffer's whole life, unlike its index in
    /// `App::buffers`, which shifts when an earlier buffer closes —
    /// what a window's `previous_buffer` and the buffer list point at.
    pub uid: BufferUid,
    /// When the buffer was last shown in the active window — the
    /// buffer list's most-recently-used order (`next_stamp`).
    last_used: u64,
    /// Where a window's cursor/scroll should pick up from the next
    /// time any window switches to show this buffer — this is what
    /// used to be `Document`'s own `cursor`/`Buffer`'s own `scroll`
    /// fields before windows existed (docs/decisions/0015-windows.md
    /// §1): switching a window to a different buffer no longer
    /// carries that window's current cursor along (it belongs to the
    /// buffer it was looking at), so "leave a buffer, come back, the
    /// cursor is where you left it" needs the buffer itself to
    /// remember it. Updated by `App::set_window_buffer` every time a
    /// window stops pointing at this buffer.
    pub(crate) last_cursor: ae_text::Cursor,
    last_scroll: crate::wrap::ScrollAnchor,
    last_scroll_left: usize,
    /// `Some(b)` depois de `/ -` (`toggle-wrap`,
    /// docs/decisions/0011-quebra-de-linha.md §1/§4) neste buffer —
    /// vence o que `config.toml` (`wrap`) decidiria por extensão,
    /// só pra esta sessão (nunca persiste). `None` até a primeira
    /// vez que a tecla for usada: segue a configuração normalmente.
    pub wrap_override: Option<bool>,
    /// Who made each edit that isn't the user's, by undo revision
    /// (`Document::undo_revision`): what a reload brought in from the
    /// disk. Redoing it journals the same author.
    undo_authors: HashMap<usize, Author>,
    /// Destaque de sintaxe deste buffer
    /// (docs/decisions/0010-destaque-de-sintaxe.md) — sempre
    /// construído e mantido em sincronia (`Buffer::sync_highlighter`,
    /// chamado pra **todo** buffer a cada frame, não só o ativo —
    /// revisão do PR #47), mesmo com a opção `syntax` desligada: é
    /// `ui::draw_content` quem decide, a cada frame, se chama
    /// `highlights()` ou não.
    pub highlighter: ae_syntax::Highlighter,
    /// O texto exatamente como `highlighter` o conhece — pra aplicar
    /// a próxima [`ae_text::TextChange`] da fila incrementalmente
    /// (`ae_syntax::Highlighter::apply_edit` precisa do texto
    /// completo *depois* daquela edição específica, não do texto
    /// final depois de várias) sem reler o `Document` a cada passo —
    /// ver `Buffer::sync_highlighter`.
    highlighted_source: String,
    /// A `Document::revision()` já incorporada em `highlighter` —
    /// comparada contra a atual depois de drenar a fila, pra
    /// confirmar que nenhuma edição se perdeu no caminho (nunca
    /// deveria acontecer, dado `Document::take_pending_changes`, mas
    /// uma incompatibilidade aqui é o sinal de que algo mudou o
    /// `Document` por fora dessa fila — reparse completo em vez de
    /// confiar numa sequência incremental que pode estar errada).
    highlighter_revision: u64,
    /// The margin's marks, and what they were worked out from.
    margin: authorship::Margin,
    /// The colours of the text ae wrote in a special buffer: in order,
    /// none over another.
    painted: Vec<PaintedPiece>,
}

/// Characters `from..to` in a scope of the theme.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PaintedPiece {
    pub from: usize,
    pub to: usize,
    pub scope: &'static str,
    pub bold: bool,
}

/// A buffer's identity for its whole life — see `Buffer::uid`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferUid(u64);

impl BufferUid {
    pub(crate) fn raw(self) -> u64 {
        self.0
    }
}

/// A process-wide counter: buffer uids and the most-recently-used
/// order both come from it, so both only ever grow.
fn next_stamp() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// The special buffers' names (`Buffer::special`).
pub(crate) const INTRO: &str = "intro";
pub(crate) const REVIEW: &str = "review";
pub(crate) const SPONSOR: &str = "sponsor";
pub(crate) const MESSAGES: &str = "messages";
pub(crate) const HELP: &str = "help";
/// The palette area of the commands `init.ashl` defines: its title is
/// the catalog key `palette-group-yours`.
const USER_COMMANDS_GROUP: &str = "yours";
/// How much of an expression a failed paste into `>(` quotes.
const PASTED_EXPRESSION_SHOWN: usize = 40;

/// `text` on one line, cut to `most` characters with `…`.
fn shortened(text: &str, most: usize) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= most {
        return one_line;
    }
    let mut cut: String = one_line.chars().take(most).collect();
    cut.push('…');
    cut
}

/// `*scratch*`, a buffer to try Ashilla in (`scratch`).
pub(crate) const SCRATCH: &str = "scratch";

/// What `,` evaluates.
#[derive(Debug, Clone, Copy)]
enum EvaluateWhat {
    Expression,
    Buffer,
    Selection,
}

/// A value `,` evaluated to, and where to show it.
#[derive(Debug, Clone)]
struct EvaluatedNote {
    buffer: BufferUid,
    /// The buffer's revision right after the evaluation: any edit
    /// changes it, and the note is gone.
    revision: u64,
    line: usize,
    value: String,
}

/// An answer of `?` too long for the echo area.
pub(crate) const ANSWER: &str = "answer";
/// The most lines of the echo area an answer takes; a longer one goes to
/// `*answer*` (docs/decisions/0026-placement-notifications-scratchpad.md
/// §2).
const ANSWER_LINES: usize = 3;

/// Where `>(` puts a result too long for the echo area.
pub(crate) const ASHILLA: &str = "ashilla";

/// Something the modeline and the echo line say that a buffer may
/// already show (docs/fossa.md, "What is said once").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Segment {
    /// How many hunks wait for review, and the key that opens them.
    ToReview,
    /// That a config file has an error.
    ConfigProblem,
}

impl Buffer {
    fn already_shows(&self) -> &'static [Segment] {
        match self.special.as_deref() {
            Some(INTRO | REVIEW) => &[Segment::ToReview],
            Some(CONFIG_SCREEN) => &[Segment::ConfigProblem],
            _ => &[],
        }
    }

    /// Where a window that starts to show it puts the cursor: the last
    /// one's, inside the text as it is now, which may have got shorter
    /// since.
    pub(crate) fn cursor_to_resume(&self) -> ae_text::Cursor {
        let len = self.document.len_chars();
        let mut cursor = self.last_cursor;
        cursor.position = cursor.position.min(len);
        cursor.selection_anchor = cursor.selection_anchor.map(|anchor| anchor.min(len));
        cursor
    }

    /// The whole view a window that starts to show it takes: that cursor,
    /// and the scroll that went with it.
    fn view_to_resume(&self) -> crate::window::View {
        crate::window::View {
            cursors: ae_text::Cursors::single(self.cursor_to_resume()),
            scroll: self.last_scroll,
            scroll_left: self.last_scroll_left,
        }
        .inside(&self.document)
    }

    fn new(document: Document) -> Self {
        let (highlighter, highlighted_source, highlighter_revision) = highlighter_for(&document);
        Self {
            document,
            last_cursor: ae_text::Cursor::at_start(),
            last_scroll: crate::wrap::ScrollAnchor::default(),
            last_scroll_left: 0,
            read_only: false,
            special: None,
            kind: None,
            owner: None,
            uid: BufferUid(next_stamp()),
            last_used: next_stamp(),
            wrap_override: None,
            undo_authors: HashMap::new(),
            hook_wait: None,
            journal_read: None,
            highlighter,
            highlighted_source,
            highlighter_revision,
            margin: authorship::Margin::default(),
            painted: Vec::new(),
        }
    }

    /// A special buffer (`Buffer::special`): generated by ae,
    /// read-only, named `*name*`.
    fn new_special(document: Document, name: &str) -> Self {
        let mut buffer = Self::new_read_only(document);
        buffer.special = Some(name.to_string());
        buffer.kind = Some(BufferKind::of(&format!("*{name}*")));
        buffer
    }

    /// Whether closing or quitting should ask about this buffer: it
    /// was edited, and is a file's. A read-only buffer is ae's, never
    /// edited; `*scratch*` is for trying things, as in Emacs.
    fn has_unsaved_changes(&self) -> bool {
        self.document.is_modified() && !self.read_only && self.special.is_none()
    }

    fn new_read_only(document: Document) -> Self {
        let (highlighter, highlighted_source, highlighter_revision) = highlighter_for(&document);
        Self {
            document,
            last_cursor: ae_text::Cursor::at_start(),
            last_scroll: crate::wrap::ScrollAnchor::default(),
            last_scroll_left: 0,
            read_only: true,
            special: None,
            kind: None,
            owner: None,
            uid: BufferUid(next_stamp()),
            last_used: next_stamp(),
            wrap_override: None,
            undo_authors: HashMap::new(),
            hook_wait: None,
            journal_read: None,
            highlighter,
            highlighted_source,
            highlighter_revision,
            margin: authorship::Margin::default(),
            painted: Vec::new(),
        }
    }

    /// Drena as edições pendentes do `Document` deste buffer (em
    /// ordem) e atualiza `highlighter` — chamado pra **todo** buffer
    /// a cada frame (`App::sync_highlighters`), não só o ativo: um
    /// buffer de fundo pode receber mais de uma edição (ex.: duas
    /// `replace_all` ao rejeitar dois trechos de uma revisão) antes
    /// do próximo desenho, e perder a mais antiga desincronizaria a
    /// árvore do texto (cores erradas até a próxima edição daquela
    /// região — bug relatado na revisão do PR #47).
    ///
    /// Até [`MAX_INCREMENTAL_BATCH`] edições, cada uma vira um
    /// `ae_syntax::Edit` aplicado em sequência sobre
    /// `highlighted_source` (que avança junto, uma emenda por vez —
    /// ver `splice_text`); a verificação de revisão agüenta uma fila
    /// maior ou uma incompatibilidade fazendo um reparse completo em
    /// vez de uma sequência incremental.
    fn sync_highlighter(&mut self) {
        let changes = self.document.take_pending_changes();
        if changes.is_empty() {
            return;
        }
        let current_revision = self.document.revision();
        let expected_revision = self.highlighter_revision + changes.len() as u64;

        // One multi-cursor edit (or any queue that reads as one pass
        // over the text, each change starting at or after where the
        // previous one ended): every change's start is the same in the
        // text it was made in and in the current text, so the edits are
        // computed on the document itself and applied with a single
        // reparse, however many there are
        // (docs/decisions/0018-multiple-selections.md §7).
        if expected_revision == current_revision && is_one_pass(&changes) {
            let edits: Vec<ae_syntax::Edit> = changes
                .iter()
                .map(|change| {
                    let start_byte = self.document.char_to_byte(change.from);
                    let line = self.document.char_to_line(change.from);
                    let column = start_byte - self.document.line_to_byte(line);
                    ae_syntax::Edit {
                        start_byte: start_byte as u32,
                        start_point: (line as u32, column as u32),
                        removed: &change.removed,
                        inserted: &change.inserted,
                    }
                })
                .collect();
            let source = self.document.full_text();
            self.highlighter.apply_edits(&edits, &source);
            self.highlighted_source = source;
            self.highlighter_revision = current_revision;
            return;
        }

        if changes.len() > MAX_INCREMENTAL_BATCH || expected_revision != current_revision {
            let source = self.document.full_text();
            self.highlighter = ae_syntax::Highlighter::new(self.document.path(), true, &source);
            self.highlighted_source = source;
            self.highlighter_revision = current_revision;
            return;
        }

        for change in &changes {
            let start_byte = char_to_byte_in(&self.highlighted_source, change.from) as u32;
            let start_point = point_at_char_in(&self.highlighted_source, change.from);
            let new_source = splice_text(
                &self.highlighted_source,
                change.from,
                change.to,
                &change.inserted,
            );
            let edit = ae_syntax::Edit {
                start_byte,
                start_point,
                removed: &change.removed,
                inserted: &change.inserted,
            };
            self.highlighter.apply_edit(&edit, &new_source);
            self.highlighted_source = new_source;
        }
        self.highlighter_revision = current_revision;
    }
}

/// Whether `changes` read as one pass over the text: each one starts
/// at or after the end of what the previous one inserted — true of the
/// regions of one transaction, in sequential coordinates.
fn is_one_pass(changes: &[ae_text::TextChange]) -> bool {
    changes
        .windows(2)
        .all(|pair| pair[1].from >= pair[0].from + pair[0].inserted.chars().count())
}

/// Acima deste tanto de edições enfileiradas num só frame, trocar
/// por um reparse completo é mais simples (e provavelmente mais
/// barato) que emendar uma por uma — ver `Buffer::sync_highlighter`.
/// Na prática, isto só dispara pra um buffer de fundo que recebeu
/// uma rajada de edições (ex.: rejeitar muitos trechos de revisão de
/// uma vez); o caminho comum (digitar no buffer ativo) é sempre uma
/// edição por frame.
const MAX_INCREMENTAL_BATCH: usize = 64;

/// Constrói o destacador inicial de um documento recém-aberto — ver
/// `Buffer::highlighter`. Sempre `enabled: true`: a opção `syntax`
/// (ae-config) é decidida na hora de desenhar, não aqui. Devolve
/// também o texto que o destacador acabou de analisar e a revisão
/// correspondente do documento (0, pra um documento recém-aberto,
/// sem edição nenhuma ainda) — `Buffer::new`/`new_read_only` guardam
/// os dois junto com o `Highlighter`.
fn highlighter_for(document: &Document) -> (ae_syntax::Highlighter, String, u64) {
    let source = document.full_text();
    let highlighter = ae_syntax::Highlighter::new(document.path(), true, &source);
    (highlighter, source, document.revision())
}

/// O deslocamento em bytes do caractere `idx` dentro de `text` — como
/// `ae_text::Document::char_to_byte`, mas sobre uma `&str` comum:
/// `Buffer::sync_highlighter` trabalha sobre `highlighted_source`
/// (uma cópia independente, que pode estar numa revisão diferente da
/// do `Document` enquanto a fila não é totalmente drenada), nunca
/// sobre o rope do documento diretamente.
pub(crate) fn char_to_byte_in(text: &str, idx: usize) -> usize {
    text.char_indices()
        .nth(idx)
        .map(|(byte, _)| byte)
        .unwrap_or(text.len())
}

/// Linha e coluna (em bytes) de `idx` (em caracteres) dentro de
/// `text` — o `start_point` que um `ae_syntax::Edit` precisa,
/// calculado sobre `highlighted_source` pelo mesmo motivo de
/// `char_to_byte_in`.
fn point_at_char_in(text: &str, idx: usize) -> (u32, u32) {
    let byte = char_to_byte_in(text, idx);
    let prefix = &text[..byte];
    let row = prefix.bytes().filter(|&b| b == b'\n').count() as u32;
    let col = match prefix.rfind('\n') {
        Some(newline_byte) => (byte - newline_byte - 1) as u32,
        None => byte as u32,
    };
    (row, col)
}

/// Substitui, em `text`, a região entre os caracteres `from_char` e
/// `to_char` por `inserted` — a mesma emenda que um
/// `ae_text::TextChange` descreve, só que sobre uma `&str` comum
/// (`Buffer::sync_highlighter`, que não tem acesso ao rope do
/// documento) em vez do rope de `ae_text::Document`.
fn splice_text(text: &str, from_char: usize, to_char: usize, inserted: &str) -> String {
    let from_byte = char_to_byte_in(text, from_char);
    let to_byte = char_to_byte_in(text, to_char);
    let mut spliced = String::with_capacity(text.len() - (to_byte - from_byte) + inserted.len());
    spliced.push_str(&text[..from_byte]);
    spliced.push_str(inserted);
    spliced.push_str(&text[to_byte..]);
    spliced
}

/// O que uma linha de entrada está pedindo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    Search,
    GotoLine,
    /// `@ n` — nome do novo checkpoint.
    CheckpointName,
    /// `@ r` — nome (ou trecho do nome/id) do checkpoint a
    /// restaurar.
    RestoreCheckpoint,
    /// `@ z` — requires typing the confirmation word resolved
    /// from the catalog ([`history_delete_confirm_word`]), or
    /// "delete" in any language.
    DeleteHistoryConfirm,
    /// A save in a folder that doesn't exist: whether to create it
    /// ([`App::folder_asked`]). Only a yes does.
    CreateFolder,
}

/// Uma visualização somente-leitura de texto maior que uma linha —
/// diff entre checkpoints, lista de checkpoints, autoria de um
/// arquivo (docs/decisions/0005 §7/§8). Toma a tela inteira enquanto
/// ativa; `j`/`k` (ou as setas) rolam, qualquer outra tecla fecha.
pub struct Overlay {
    pub title: String,
    pub lines: Vec<OverlayLine>,
    pub scroll: u16,
}

/// A line of an [`Overlay`]: its pieces, each in its colour.
pub type OverlayLine = Vec<(String, Tone)>;

/// An overlay's lines without their colours.
#[cfg(test)]
impl Overlay {
    pub fn texts(&self) -> Vec<String> {
        let text = |line: &OverlayLine| line.iter().map(|(text, _)| text.as_str()).collect();
        self.lines.iter().map(text).collect()
    }
}

fn plain_line(text: String) -> OverlayLine {
    vec![(text, Tone::Plain)]
}

/// Um trecho alterado mostrado na revisão
/// (docs/decisions/0008-modo-de-revisao.md §2) — já com a posição
/// (0-indexada, como `Document::cursor_position`) que ele ocupa no
/// buffer sintético, pra mapear o cursor de volta a um trecho.
#[derive(Debug, Clone)]
struct ReviewHunk {
    file: String,
    before: String,
    after: String,
    /// 1-indexada no "depois" — pra `g h`/o cabeçalho exibido. A linha
    /// no "antes" entra só no `hunk_hash` (§5), calculada na hora, sem
    /// precisar ficar guardada aqui.
    after_start_line: usize,
    /// 1-indexed in the "before", for the line numbers of a preview.
    before_start_line: usize,
    hash: String,
    authors: Vec<Author>,
    decision: Option<ae_history::ReviewDecision>,
    header_line: usize,
    body_end_line: usize,
    /// O arquivo existia no checkpoint ("antes") e não existe mais
    /// agora — nem buffer, nem disco (ADR 0008, revisão do PR: "arquivo
    /// removido"). `after` é sempre vazio nesse caso; rejeitar recria o
    /// arquivo em vez de editar uma região dele.
    removed_file: bool,
    /// When the last of its edits was made, if the journal tells.
    when: Option<u64>,
    /// The lines around it as they are now, for the review's panel.
    context: HunkContext,
    /// The journal group this hunk belongs to, when every journal entry
    /// touching it is from that one group
    /// (docs/decisions/0017-search-and-replace.md §7) — a replace, an
    /// undo of one. Its hunks are listed together under one header and
    /// accepted/rejected together. Never set on a removed-file hunk.
    group: Option<ReviewGroup>,
}

/// Up to [`CONTEXT_LINES`] lines before a hunk and after it.
#[derive(Debug, Clone, Default)]
struct HunkContext {
    before: Vec<String>,
    after: Vec<String>,
}

const CONTEXT_LINES: usize = 3;

/// A journal group as review shows it: one header for all its hunks.
#[derive(Debug, Clone)]
struct ReviewGroup {
    id: String,
    summary: ae_history::JournalGroupSummary,
    /// 0-indexed line of the group's header in the review buffer, set
    /// by `render_review_buffer` like `ReviewHunk::header_line`.
    header_line: usize,
}

impl ReviewHunk {
    /// Whether `other` is in the same journal group as this hunk.
    fn same_group(&self, other: &ReviewHunk) -> bool {
        match (&self.group, &other.group) {
            (Some(a), Some(b)) => a.id == b.id && self.file == other.file,
            _ => false,
        }
    }

    /// Where `h k`/`h l` stop for this hunk: its group's header (a
    /// group is one stop), or its own.
    fn stop_line(&self) -> usize {
        self.group
            .as_ref()
            .map_or(self.header_line, |group| group.header_line)
    }
}

/// Uma revisão aberta (`@ h`/`* h`) — docs/decisions/0008-modo-de-revisao.md
/// §1/§5. `buffer_index` é o buffer sintético (sempre o mais recente
/// a ser criado; removido ao sair).
///
/// docs/decisions/0015-windows.md §5 (PR 2) extends this: `window_id`
/// is the window showing that buffer — review is only interactive
/// (accept/reject/navigate) while it's the active window;
/// `App::sync_modal_for_active_window` keeps the modal state in sync
/// with focus. `origin_window` is the window that was active when
/// `@ h` opened this session — `App::review_goto`'s (`g h`)
/// preferred target, as long as it still exists. Removing the buffer
/// itself is now `end_review_session`'s job, not `close_review`'s
/// alone.
struct ReviewSession {
    from_checkpoint: String,
    /// The checkpoint as the review's header tells of it.
    since: review_screen::Since,
    started_at: u64,
    buffer_index: usize,
    window_id: crate::window::WindowId,
    origin_window: crate::window::WindowId,
    hunks: Vec<ReviewHunk>,
    total_hunks: usize,
    accepted: usize,
    rejected: usize,
    /// The hunks rejected in this session, as they were: they aren't
    /// differences anymore, so `hunks` doesn't have them, and the list
    /// still shows them.
    undone: Vec<ReviewHunk>,
    /// Every decision made in this session, by file and hunk hash — a
    /// rejected hunk is gone from `hunks` once the review is rebuilt, so
    /// the summary counts from here. A hunk decided twice counts once,
    /// as its last decision.
    decisions: HashMap<(String, String), ae_history::ReviewDecision>,
    /// `mtime`/tamanho de `journal.jsonl` no momento em que os
    /// trechos foram montados por último — revisão viva (dogfood da
    /// revisão, achado 2): mesmo padrão barato de
    /// `Document::check_external_change`, usado por
    /// `App::check_review_live_update` pra saber se vale a pena
    /// remontar os trechos sem precisar relê-los a cada tick.
    journal_stat: (Option<SystemTime>, Option<u64>),
}

/// What `Ctrl+s` or `Ctrl+r` asked about: the buffer, its text and the
/// file on disk. The same key again confirms only while all three are
/// the same; after an edit or another change on disk, it asks again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AskedAbout {
    buffer: BufferUid,
    /// `Document::revision`: every edit and undo moves it on.
    revision: u64,
    /// `Document::disk_stamp`.
    disk: Option<(SystemTime, u64)>,
}

impl ReviewSession {
    /// How many hunks this session accepted and rejected.
    fn decided_counts(&self) -> (usize, usize) {
        let count = |wanted| self.decisions.values().filter(|&&d| d == wanted).count();
        (
            count(ae_history::ReviewDecision::Accepted),
            count(ae_history::ReviewDecision::Rejected),
        )
    }
}

/// One part of an answer (`App::answer`): keys, shown apart, and what
/// they are. `keys` is empty when there are none to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerPart {
    pub keys: String,
    pub text: String,
}

/// What has changed since a checkpoint: the files, and the first hunk
/// as the review would show it.
pub struct CheckpointPreview {
    pub checkpoint: String,
    /// Each file with the lines added and removed.
    pub files: Vec<(String, usize, usize)>,
    pub first: Option<PreviewHunk>,
}

pub struct PreviewHunk {
    pub file: String,
    /// Which of its file's hunks this is, from 1, and how many there are.
    pub number: usize,
    pub of: usize,
    pub before: String,
    pub before_start_line: usize,
    pub after: String,
    pub after_start_line: usize,
    /// Of its authors, the one that most needs a review.
    pub who: crate::margin::Who,
    /// Their names, each agent's with its session.
    pub authors: String,
}

/// Uma linha de entrada ativa na barra de status — equivalente ao
/// minibuffer do Emacs que Ctrl+o (find-file), líder `f`
/// (isearch-forward) e `g -` (goto-line)
/// abrem no nas-keys real. Enquanto ativa, nenhuma tecla chega à
/// máquina modal: o texto digitado é só o conteúdo do prompt, nunca
/// interpretado como comando do estado Visual.
pub struct Prompt {
    pub kind: PromptKind,
    pub input: String,
    /// Posição do cursor antes da busca começar, pra restaurar se o
    /// usuário cancelar. `None` fora de uma busca.
    search_origin: Option<usize>,
}

pub struct App {
    pub buffers: Vec<Buffer>,
    /// Your session's Ashilla engine, for `>(`, made on first use
    /// (docs/decisions/0025-ashilla-for-the-light-tier.md).
    ashilla: crate::ashilla_host::Session,
    /// Whether `init.ashl` was looked for yet: it loads on first need
    /// (`ensure_init_loaded`), not when ae starts.
    init_looked_for: bool,
    /// The value `,` last evaluated to, drawn dimmed at the end of the
    /// line where its expression ends (`⇒ value`), until the buffer is
    /// edited: it holds the buffer's revision when it was evaluated.
    evaluated: Option<EvaluatedNote>,
    /// Every option, with what each config file last said that was right.
    pub(crate) config_options: Vec<ae_config::ConfigOption>,
    /// `*config*`, while its buffer is open.
    pub(crate) config_screen: Option<ConfigScreen>,
    pub(crate) config_picker: Option<ConfigPicker>,
    /// What the margin is worked out from.
    authorship: authorship::Authorship,
    /// The packages ae ships, by their manifests: loaded on first use.
    official_packages: Vec<crate::packages::Official>,
    /// Every open window, keyed by a monotonic id — docs/decisions/
    /// 0015-windows.md §1. More than one window may point at the
    /// same `buffers` entry, each with its own cursor/scroll.
    pub windows: crate::window::Windows,
    /// The on-screen arrangement of `windows` — a binary tree of
    /// splits (docs/decisions/0015-windows.md §2).
    pub arrangement: crate::window::Arrangement,
    /// Which window receives keys and movement right now.
    pub active_window: crate::window::WindowId,
    /// The last of the splits that was active: from a side column, the
    /// window you came from.
    last_tree_window: crate::window::WindowId,
    /// `# Enter` (docs/decisions/0015-windows.md, i3 amendment): the
    /// one window drawn full-area while zoomed, or `None`. A pure
    /// rendering overlay — the layout tree and every ratio are left
    /// untouched, so un-zooming shows exactly what was there before,
    /// with no restore step needed. Always cleared by
    /// `set_active_window`, so moving focus, splitting, closing a
    /// window or opening review all zoom out first, as that method's
    /// own callers already do for their own reasons.
    pub zoomed: Option<crate::window::WindowId>,
    /// The screen last drawn on has no room for a box: a floating
    /// window takes the whole windows' area.
    pub(crate) small_screen: bool,
    pub modal: Machine,
    /// What `modal` runs on, kept for the reload of `keymap.toml`.
    key_system: KeySystem,
    pub should_quit: bool,
    pub quit_confirm_pending: bool,
    /// `close-buffer` (fechar o buffer atual) foi executado uma vez num
    /// buffer com alterações não salvas; a mesma tecla de novo
    /// confirma. Como `quit_confirm_pending`, não é limpo
    /// incondicionalmente — só por outra tecla qualquer, não por
    /// `close-buffer` de novo.
    /// The buffer whose closing was asked about, waiting to hear it
    /// again. Another buffer is asked about on its own.
    close_confirm_pending: Option<BufferUid>,
    /// Um verbo que apaga ou recorta (`d a`/`x a`) o arquivo inteiro
    /// pediu confirmação — guarda qual verbo, pra só confirmar se a
    /// mesma combinação repetir. Limpo por qualquer ação que não seja
    /// essa mesma repetição.
    whole_buffer_confirm_pending: Option<Verb>,
    status_message: Option<StatusMessage>,
    /// Quando `status_message` foi definida — pra `ui::draw` saber
    /// quando ela expirou (docs/keys.md regra 8: "somem depois de
    /// alguns segundos"). `None` junto com `status_message == None`.
    status_message_set_at: Option<Instant>,
    /// The modeline's sign of an agent at work.
    pub(crate) spinner: crate::modeline::Spinner,
    /// Whether `modeline_arrow = "auto"` is on. `main` says.
    pub(crate) terminal_has_arrows: bool,
    /// Every message, like Emacs's `*Messages*`, and the notifications
    /// on the screen (docs/decisions/
    /// 0026-placement-notifications-scratchpad.md §3).
    pub(crate) notices: Notices,
    /// The notifications are at the bottom, out of the cursor's way.
    pub(crate) notices_low: bool,
    /// How wide a notification's draining border was when last drawn.
    pub(crate) notice_columns: u16,
    /// What the agents' hooks told.
    agents: agents::Agents,
    /// What is put in order starts from the other end: the fuzzer's, to
    /// see that nothing stays in the order it happened to come in.
    #[cfg(test)]
    reversed: bool,
    /// The session each row of `*messages*` can go to the terminal of, by
    /// its notifications' key.
    message_rows: Vec<Option<String>>,
    /// How many hunks the notification about the open review tells of.
    review_update: i64,
    pub prompt: Option<Prompt>,
    /// The last text searched for (`Space f`, `>search`), which `Tab`
    /// and `Shift+Tab` go on looking for.
    last_search: Option<String>,
    /// The `Space r` prompt (docs/decisions/0017-search-and-replace.md
    /// §1), if open — like `prompt`, no key reaches the modal machine
    /// while it is. Always comes with `replace_preview`.
    pub replace_prompt: Option<ReplacePrompt>,
    /// The live preview of a replace (§4) — drawn over the active
    /// window, never written to the buffer. Open with `replace_prompt`,
    /// or alone while `>replace` has its argument typed.
    pub replace_preview: Option<ReplacePreview>,
    /// Past replace queries, most recent first — persisted per project
    /// in `replace_history.json`, browsed with `Up`/`Down` (§1).
    replace_history: Vec<HistoryEntry>,
    /// Why the `>replace` argument being typed can't be read, if it
    /// can't (a bad delimiter, an unknown flag) — shown on the command
    /// line's signature line instead of a count.
    replace_sed_error: Option<crate::replace::SedError>,
    /// Registro interno da área de transferência — sempre atualizado em
    /// copiar/recortar. É o que `y` cola quando a área de transferência
    /// do sistema não está acessível (ex.: SSH sem terminal compatível,
    /// sessão sem display gráfico); quando está, `y` lê de lá primeiro,
    /// pra colar o que foi copiado em outro programa.
    pub clipboard: String,
    /// The parts of the last copy, one per selection, whose joined text
    /// is `clipboard` (docs/decisions/0018-multiple-selections.md §3).
    clipboard_parts: Vec<String>,
    /// Texto que `main.rs` deve escrever na área de transferência do
    /// sistema (OSC 52 + `arboard`) depois desta tecla — `App` não tem
    /// acesso a E/S real, pra ficar testável sem terminal nem display.
    pub pending_clipboard_write: Option<String>,
    /// `y` foi pressionado: `main.rs` deve tentar atualizar `clipboard`
    /// a partir da área de transferência do sistema (`arboard`) e então
    /// chamar `apply_pending_paste`. Mesmo motivo do campo acima — ler
    /// a área de transferência do sistema é E/S de verdade, que `App`
    /// não faz sozinho.
    pub pending_paste: bool,
    /// Journal de histórico do projeto — ver [`SharedJournal`].
    history: SharedJournal,
    /// Projeto identificado e onde fica `$XDG_STATE_HOME` — `None`
    /// sem histórico ligado (todos os testes deste módulo, a menos
    /// que chamem `attach_project`). `ProjectId::ensure_history_dir`
    /// é idempotente, então `history_dir()` pode chamá-lo de novo a
    /// cada comando de checkpoint sem custo relevante — isso também é
    /// o que recria a pasta depois de `@ z` apagar tudo.
    project: Option<(ProjectId, PathBuf)>,
    /// `@ r` encontrou um checkpoint cujos arquivos afetados têm
    /// alterações não salvas — guarda o id do checkpoint, pra só
    /// confirmar se o mesmo nome for restaurado de novo. Mesma ideia
    /// de `whole_buffer_confirm_pending`.
    restore_confirm_pending: Option<String>,
    /// `Ctrl+s` encontrou uma mudança externa não resolvida no buffer
    /// atual — a mesma tecla de novo confirma a sobrescrita
    /// (docs/decisions/0005 §1: "nunca salva por cima de uma mudança
    /// externa sem perguntar"). Mesma ideia de `close_confirm_pending`.
    external_overwrite_confirm_pending: Option<AskedAbout>,
    /// `Ctrl+r` encontrou alterações locais não salvas no buffer atual
    /// — a mesma tecla de novo confirma descartá-las e recarregar.
    reload_confirm_pending: Option<AskedAbout>,
    /// The folder [`PromptKind::CreateFolder`] asks about.
    folder_asked: Option<PathBuf>,
    /// Uma visualização somente-leitura ativa (diff, lista de
    /// checkpoints, autoria) — ver [`Overlay`].
    pub overlay: Option<Overlay>,
    /// A paleta de comandos ativa (`* Espaço`), se
    /// houver uma — ver [`crate::palette::Palette`]. Só abre no
    /// Visual (docs/keys.md); igual a `overlay`/`prompt`, nenhuma
    /// tecla chega à máquina modal enquanto ativa.
    pub palette: Option<Palette>,
    /// A linha de comando direta (`/`, docs/decisions/0014-linha-de-
    /// comando-direta.md), se houver uma — ver
    /// [`crate::command_line::CommandLine`]. Igual a `overlay`/
    /// `prompt`/`palette`: nenhuma tecla chega à máquina modal
    /// enquanto ativa, e nunca coexiste com `palette` (os dois são
    /// portas de entrada diferentes pro mesmo motor de argumentos).
    pub command_line: Option<CommandLine>,
    /// Nomes de comando (`CatalogEntry::name`) executados pela paleta
    /// nesta sessão, mais recente primeiro — é o que faz os "usados
    /// recentemente" aparecerem primeiro na busca vazia (docs/keys.md).
    /// Só rastreia execuções pela própria paleta, não toda tecla do
    /// Visual — rastrear isso exigiria mapear toda `Action` de volta a
    /// um nome de comando, o que nem toda `Action` tem.
    recent_commands: Vec<String>,
    /// Linhas completas (`"{nome real} {argumento}"`) já executadas
    /// pelo modo de argumentos da linha de comando (docs/decisions/
    /// 0013-linha-de-comando.md), mais recente primeiro — persistido
    /// em `command_line_history.json`, mesma ideia de `recent_files`.
    /// Nunca grava o apelido digitado, só o nome real.
    command_line_history: Vec<String>,
    /// Posição em `command_line_history` enquanto `Up`/`Down` navegam
    /// o histórico no modo de argumentos — `None` fora de uma
    /// navegação (ainda editando, não revisitando uma linha antiga).
    command_line_history_cursor: Option<usize>,
    /// De onde a busca incremental da linha de comando partiu (ver
    /// `update_incremental_search`) — só `Some` enquanto a paleta está
    /// em modo de argumentos pro comando "search"; mantido em
    /// `sync_command_line_search_origin`.
    command_line_search_origin: Option<usize>,
    /// O seletor de arquivos ativo (`Ctrl+o`, docs/keys.md §5.7), se
    /// houver um — ver [`crate::file_selector::FileSelector`]. Igual a
    /// `overlay`/`prompt`/`palette`: nenhuma tecla chega à máquina
    /// modal enquanto ativo.
    pub file_selector: Option<FileSelector>,
    /// Caminhos abertos recentemente pelo seletor de arquivos, mais
    /// recente primeiro — persistido em `recent_files.json`, na pasta
    /// de histórico do projeto (`history_dir`), pra sobreviver entre
    /// sessões. Vazio sem projeto ligado (`attach_project` é quem
    /// carrega do disco).
    recent_files: Vec<PathBuf>,
    /// A configuração resolvida (ADR 0007) — `Default` sem nenhum
    /// arquivo de configuração, exatamente o comportamento de antes
    /// desta etapa. `ui::draw` lê `line_numbers`; `apply_action` lê
    /// `tab_width`/`indent_with_spaces` ao tratar `Tab`.
    config: ae_config::Config,
    /// O tema de destaque de sintaxe resolvido (ADR 0010) — `Default`
    /// (tema "fossa" embutido) sem nenhum `theme.toml`, exatamente
    /// como `config`. `ui::draw_content` lê daqui pra colorir cada
    /// `ae_syntax::Scope`.
    theme: ae_config::Theme,
    /// The interface message catalog (ADR 0016) — English when
    /// nothing attaches one, exactly like `config`/`theme`. Call
    /// sites use the `tr!` macro instead of a literal (PR 1: window
    /// management; PR 4a: palette/command line and buffers/files;
    /// checkpoints/history and review are still a hardcoded
    /// Portuguese literal, PR 4b).
    catalog: ae_translations::Catalog,
    /// Os caminhos de `config.toml`/`keymap.toml`/`theme.toml`
    /// (usuário e projeto) que, se salvos de dentro do ae, disparam
    /// um recarregamento automático — ver `reload_config_if_relevant`.
    /// `None` quando `main.rs` não ligou nenhuma configuração
    /// (como em todos os testes deste módulo).
    config_paths: Option<ConfigPaths>,
    /// A revisão aberta (`@ h`/`* h`), se houver uma — ver
    /// [`ReviewSession`]. `docs/decisions/0008-modo-de-revisao.md`.
    review: Option<ReviewSession>,
    /// The list of checkpoints of `* @` or `* h`, while open — see
    /// [`CheckpointPicker`]. Like `overlay`/`prompt`/`palette`, no key
    /// reaches the modal machine while it is.
    pub checkpoint_picker: Option<CheckpointPicker>,
    /// The height of the open list's box.
    pub(crate) list_room: crate::list::Room,
    /// `(width, height)` da área de conteúdo no último
    /// `ensure_cursor_visible` — `(0, 0)` até o primeiro desenho
    /// (nenhum teste deste módulo chama `ensure_cursor_visible`, a
    /// menos que teste rolagem/Page Down/Up de propósito). Página
    /// (`Page Down`/`Page Up`, item 5 do roadmap da etapa
    /// 0011-quebra-de-linha) e o movimento por linha visual (item 4)
    /// precisam saber a largura/altura da tela na hora da tecla, mas
    /// só o desenho (`ui::draw`) sabe o tamanho de verdade do frame
    /// — guardado aqui pra `apply_action` ler sem esperar o próximo
    /// desenho.
    last_viewport: (usize, usize),
    /// The whole window-tree region at the last draw (the root area
    /// minus the global echo area) — `Rect::default()` (zero-sized)
    /// until the first frame. `App::focus_window` needs an actual
    /// `Rect` to compute each window's geometry (`WindowTree::
    /// leaf_rects`) and find the one adjacent to the active window in
    /// a direction; same reasoning as `last_viewport`, just for the
    /// whole tree instead of one window's content area.
    pub(crate) last_window_area: ratatui::layout::Rect,
    /// The start screen's live line (docs/keys.md §5.13), computed by
    /// `show_start_screen` whenever `*intro*` is created or switched
    /// to, and refreshed on the idle tick while `*intro*` is open.
    pub start_screen: Option<crate::start_screen::StartScreen>,
    /// The list of names to choose from, while one is open (`* b`).
    pub pick_list: Option<PickList>,
    /// The answer to the last question (`? d -`, `? Space`), in the echo
    /// area until the next key.
    answer: Option<Vec<AnswerPart>>,
}

/// Os caminhos efetivos de uma carga de configuração — guardados só
/// pra saber, depois de um `Ctrl+s`, se o arquivo salvo era um dos
/// de configuração (ADR 0007, Parte 2, "Recarregar"). A raiz do
/// projeto fica aqui também, porque recarregar precisa saber de novo
/// onde fica `.ae/config.toml`.
#[derive(Clone)]
struct ConfigPaths {
    user_dir: Option<PathBuf>,
    project_root: Option<PathBuf>,
}

impl App {
    /// What the tests open: ae on zigen, as `main` does.
    #[cfg(test)]
    pub fn with_layout(document: Document, layout: Layout) -> Self {
        Self::new(document, layout, crate::load_key_system())
    }

    /// An editor on `document`, with the keys of `key_system`
    /// translated from the physical `layout` (see `AE_KEYBOARD_LAYOUT`
    /// in `main.rs`).
    pub fn new(document: Document, layout: Layout, key_system: KeySystem) -> Self {
        let mut windows = crate::window::Windows::new();
        let window_id = windows.insert(crate::window::Window::new(0));
        Self {
            buffers: vec![Buffer::new(document)],
            windows,
            arrangement: crate::window::Arrangement::only(window_id),
            active_window: window_id,
            last_tree_window: window_id,
            zoomed: None,
            small_screen: false,
            modal: Machine::new(&key_system, layout),
            key_system,
            should_quit: false,
            quit_confirm_pending: false,
            close_confirm_pending: None,
            whole_buffer_confirm_pending: None,
            status_message: None,
            status_message_set_at: None,
            spinner: crate::modeline::Spinner::new(clock::now()),
            terminal_has_arrows: false,
            notices: Notices::default(),
            notices_low: false,
            notice_columns: 1,
            agents: agents::Agents::default(),
            #[cfg(test)]
            reversed: false,
            message_rows: Vec::new(),
            review_update: 0,
            prompt: None,
            last_search: None,
            replace_prompt: None,
            replace_preview: None,
            replace_history: Vec::new(),
            replace_sed_error: None,
            clipboard: String::new(),
            clipboard_parts: Vec::new(),
            pending_clipboard_write: None,
            pending_paste: false,
            history: Arc::new(Mutex::new(None)),
            project: None,
            restore_confirm_pending: None,
            external_overwrite_confirm_pending: None,
            reload_confirm_pending: None,
            folder_asked: None,
            overlay: None,
            palette: None,
            command_line: None,
            recent_commands: Vec::new(),
            command_line_history: Vec::new(),
            command_line_history_cursor: None,
            command_line_search_origin: None,
            file_selector: None,
            recent_files: Vec::new(),
            config: ae_config::Config::default(),
            theme: ae_config::Theme::default(),
            catalog: ae_translations::Catalog::load("en", None).0,
            config_paths: None,
            review: None,
            checkpoint_picker: None,
            list_room: crate::list::Room::default(),
            last_viewport: (0, 0),
            last_window_area: ratatui::layout::Rect::default(),
            start_screen: None,
            pick_list: None,
            answer: None,
            ashilla: crate::ashilla_host::Session::default(),
            init_looked_for: false,
            evaluated: None,
            config_options: ae_config::config_options("", "").unwrap_or_default(),
            config_screen: None,
            config_picker: None,
            authorship: authorship::Authorship::default(),
            official_packages: crate::packages::official(),
        }
    }

    /// Liga a configuração já carregada (ADR 0007) e os caminhos que
    /// a produziram, pra recarregar automaticamente quando um deles
    /// for salvo de dentro do ae. Sem chamar isto (como em todos os
    /// testes deste módulo), vale `Config::default()` — exatamente o
    /// comportamento de antes desta etapa.
    pub fn attach_config(
        &mut self,
        config: ae_config::Config,
        user_dir: Option<PathBuf>,
        project_root: Option<PathBuf>,
    ) {
        self.config = config;
        self.configure_notices();
        let paths = ConfigPaths {
            user_dir,
            project_root,
        };
        if let Some(options) = config_screen::read_options(&paths) {
            self.config_options = options;
        }
        self.config_paths = Some(paths);
    }

    pub fn config(&self) -> &ae_config::Config {
        &self.config
    }

    /// Liga o tema já carregado (ADR 0010) — método próprio, não um
    /// parâmetro extra de `attach_config`, pra não obrigar os
    /// chamadores (e os testes) que só se importam com `Config` a
    /// passar um tema junto. Sem chamar isto, vale `Theme::default()`
    /// (tema "fossa" embutido).
    pub fn attach_theme(&mut self, theme: ae_config::Theme) {
        self.theme = theme;
    }

    pub fn theme(&self) -> &ae_config::Theme {
        &self.theme
    }

    /// Attaches the already-loaded interface catalog
    /// (docs/decisions/0016-i18n.md) — same pattern as
    /// `attach_theme`. Without calling this (as in every test in
    /// this module), the English catalog with no override directory
    /// holds, from `Catalog::load("en", None)` in `with_layout`.
    pub fn attach_catalog(&mut self, catalog: ae_translations::Catalog) {
        self.catalog = catalog;
    }

    /// Used where a `Keymap`/`Machine` hint or catalog method needs
    /// `&ae_translations::Catalog` to translate a command name into a
    /// description (docs/decisions/0016-i18n.md §2) — `ui.rs` never
    /// holds the catalog itself.
    pub fn catalog(&self) -> &ae_translations::Catalog {
        &self.catalog
    }

    /// Depois de salvar `path`: se for um dos arquivos de
    /// configuração ligados por `attach_config`, recarrega as duas
    /// camadas de dados por completo — tudo ou nada (ADR 0007 §3):
    /// com erro, a configuração em uso continua a mesma (devolve a
    /// mensagem de erro, pra quem chama mostrar em vez de "Salvo.");
    /// sem erro, `self.config`/`self.modal` (o keymap) são trocados
    /// de uma vez. `None` quando `path` não é nenhum dos arquivos de
    /// configuração — o `save()` comum, sem nada especial.
    fn reload_config_if_relevant(&mut self, path: &str) -> Option<(Said, String)> {
        let paths = self.config_paths.clone()?;
        // Caminho **canônico** dos dois lados — `path` pode ter sido
        // aberto relativo (ou com `.`/`..`), e os caminhos guardados
        // em `ConfigPaths` são sempre absolutos; comparar como texto
        // cru deixaria passar o mesmo arquivo de configuração aberto
        // por um caminho diferente (revisão do PR #25).
        let saved_canonical = std::fs::canonicalize(path).ok()?;
        if self
            .init_path()
            .and_then(|init| std::fs::canonicalize(init).ok())
            .is_some_and(|init| init == saved_canonical)
        {
            self.init_looked_for = true;
            // It answers the save: a notification about it is over.
            self.notices.withdraw(notify::INIT);
            return Some(match self.load_init() {
                Err(error) => (
                    Said::Error,
                    tr!(self.catalog, "ashilla-init-failed", "error" => error),
                ),
                Ok(()) => (
                    Said::Done,
                    tr!(self.catalog, "ashilla-init-reloaded", "count" => self.ashilla.commands().len()),
                ),
            });
        }
        let is_config_file = paths
            .files()
            .into_iter()
            .filter_map(|config_path| std::fs::canonicalize(&config_path).ok())
            .any(|config_path| config_path == saved_canonical);
        if !is_config_file {
            return None;
        }

        Some(match self.reload_config() {
            Ok(warnings) if warnings.is_empty() => {
                (Said::Done, tr!(self.catalog, "config-saved-and-reloaded"))
            }
            Ok(warnings) => (
                Said::Done,
                tr!(
                    self.catalog,
                    "config-saved-and-reloaded-with-warnings",
                    "warnings" => crate::config_render::render_config_errors(&self.catalog, &warnings)
                ),
            ),
            Err(errors) => (
                Said::Error,
                tr!(
                    self.catalog,
                    "config-saved-not-reloaded",
                    "errors" => crate::config_render::render_config_errors(&self.catalog, &errors)
                ),
            ),
        })
    }

    /// Reads the config files again: all of what they say, or nothing,
    /// and then the errors (ADR 0007 §3). With no error, the warnings.
    /// `*config*` follows either way.
    fn reload_config(&mut self) -> Result<Vec<ConfigError>, Vec<ConfigError>> {
        let Some(paths) = self.config_paths.clone() else {
            return Ok(Vec::new());
        };
        let loaded = ae_config::load(
            paths.user_dir.as_deref(),
            paths.project_root.as_deref(),
            self.key_system.keymap_source(),
        );
        let loaded = match loaded {
            Ok(loaded) => loaded,
            Err(errors) => {
                self.follow_config(&errors, &[]);
                return Err(errors);
            }
        };
        if loaded.config.language != self.config.language {
            let language = loaded.config.language.as_deref();
            self.catalog = crate::load_catalog(language, paths.user_dir.as_deref()).0;
        }
        self.config = loaded.config;
        self.notices.withdraw(notify::CONFIG);
        self.configure_notices();
        self.theme = loaded.theme;
        if let Some(keymap) = loaded.keymap {
            self.modal.set_keymap(keymap);
        }
        // `keyboard_layout` precisa do mesmo tratamento que
        // na abertura (`AE_KEYBOARD_LAYOUT` continua
        // vencendo, ADR 0007, Parte 2).
        self.modal
            .set_layout(crate::keyboard_layout(self.config.keyboard_layout));
        if let Some(options) = config_screen::read_options(&paths) {
            self.config_options = options;
        }
        self.follow_config(&[], &loaded.warnings);
        Ok(loaded.warnings)
    }

    /// Liga este `App` a um journal de histórico compartilhado — o
    /// mesmo `Arc` que `main.rs` guarda pro panic hook, pra que um
    /// pânico também force o flush do que ainda estiver pendente.
    /// Sem chamar isto (como em todos os testes deste módulo), a
    /// edição segue funcionando normalmente, só sem registrar nada no
    /// histórico.
    pub fn attach_history(&mut self, history: SharedJournal) {
        self.history = history;
    }

    /// Liga este `App` ao projeto identificado (raiz do Git ou
    /// diretório atual) e a `$XDG_STATE_HOME` — habilita os comandos
    /// de checkpoint do prefixo `@` (novo, listar, diff,
    /// restaurar, autoria, apagar histórico), que precisam da pasta
    /// de histórico além do journal. Sem chamar isto, esses comandos
    /// respondem "histórico não disponível" em vez de fazer nada.
    pub fn attach_project(&mut self, project: ProjectId, state_home: PathBuf) {
        self.project = Some((project, state_home));
        self.recent_files = self.load_recent_files();
        self.command_line_history = self.load_command_line_history();
        self.replace_history = self.load_replace_history();
        self.start_watching_agents();
    }

    /// A pasta de histórico deste projeto, criando-a se preciso
    /// (`ProjectId::ensure_history_dir` é idempotente) — `None` sem
    /// `attach_project` ou se a pasta não puder ser criada/lida.
    fn history_dir(&self) -> Option<PathBuf> {
        let (project, state_home) = self.project.as_ref()?;
        project.ensure_history_dir(state_home).ok()
    }

    /// A raiz canônica do projeto ligado — `None` sem
    /// `attach_project` (mesma condição de `history_dir`). Usada pra
    /// filtrar uma chave de histórico inválida pra este projeto
    /// (`ae_history::is_valid_project_key` — bug "chaves legadas")
    /// antes de incluí-la numa revisão ou restaurar um checkpoint.
    fn project_root(&self) -> Option<&Path> {
        Some(self.project.as_ref()?.0.root())
    }

    /// A raiz que o seletor de arquivos varre: a do projeto ligado,
    /// ou o diretório atual sem nenhum (docs/keys.md §5.7, "fora de
    /// um projeto, lista a pasta atual").
    fn selector_root(&self) -> PathBuf {
        self.project_root()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
    }

    fn recent_files_path(&self) -> Option<PathBuf> {
        Some(self.history_dir()?.join("recent_files.json"))
    }

    /// Lê `recent_files.json` da pasta de histórico do projeto —
    /// vazio sem projeto ligado, sem o arquivo ainda (primeira vez) ou
    /// se o conteúdo não for uma lista de caminhos válida (ex.:
    /// corrompido por fora do ae).
    fn load_recent_files(&self) -> Vec<PathBuf> {
        let Some(path) = self.recent_files_path() else {
            return Vec::new();
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Vec::new();
        };
        serde_json::from_str::<Vec<String>>(&text)
            .unwrap_or_default()
            .into_iter()
            .map(PathBuf::from)
            .collect()
    }

    fn save_recent_files(&self) {
        let Some(path) = self.recent_files_path() else {
            return;
        };
        let paths: Vec<String> = self
            .recent_files
            .iter()
            .map(|path| path.display().to_string())
            .collect();
        if let Ok(json) = serde_json::to_string_pretty(&paths) {
            let _ = std::fs::write(path, json);
        }
    }

    /// Marca `path` como aberto agora, pra aparecer primeiro na busca
    /// vazia do seletor de arquivos na próxima vez (docs/keys.md
    /// §5.7) — chamado de dentro de `open_file`, então vale pra toda
    /// forma de abrir um arquivo (pelo próprio seletor, ou digitando
    /// um caminho que não bateu em nada e foi criado/aberto direto).
    fn bump_recent_file(&mut self, path: &Path) {
        self.recent_files.retain(|existing| existing != path);
        self.recent_files.insert(0, path.to_path_buf());
        self.recent_files.truncate(RECENT_FILES_LIMIT);
        self.save_recent_files();
    }

    fn command_line_history_path(&self) -> Option<PathBuf> {
        Some(self.history_dir()?.join("command_line_history.json"))
    }

    /// Lê `command_line_history.json` — mesma ideia de
    /// `load_recent_files`, só que cada entrada é a linha completa
    /// (`"{nome real} {argumento}"`) já executada pelo modo de
    /// argumentos da linha de comando (docs/decisions/0013-linha-de-
    /// comando.md), não um caminho.
    fn load_command_line_history(&self) -> Vec<String> {
        let Some(path) = self.command_line_history_path() else {
            return Vec::new();
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Vec::new();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    fn save_command_line_history(&self) {
        let Some(path) = self.command_line_history_path() else {
            return;
        };
        if let Ok(json) = serde_json::to_string_pretty(&self.command_line_history) {
            let _ = std::fs::write(path, json);
        }
    }

    /// Grava `"{nome_real} {arg_input}"` no histórico persistido da
    /// linha de comando — chamado só quando o `Enter` do modo de
    /// argumentos chega a despachar o comando (nunca o apelido
    /// digitado, nunca a busca sem argumento ainda em andamento).
    fn remember_command_line(&mut self, line: String) {
        self.command_line_history
            .retain(|existing| existing != &line);
        self.command_line_history.insert(0, line);
        self.command_line_history
            .truncate(COMMAND_LINE_HISTORY_LIMIT);
        self.save_command_line_history();
    }

    /// Which buffer the active window shows — the replacement for
    /// the old flat `App::active` index (docs/decisions/0015-
    /// windows.md §1): a window's `buffer` field, not a field on
    /// `App` itself.
    fn active_buffer_index(&self) -> usize {
        self.buffer_index_for(self.active_window)
    }

    /// Which buffer `window_id` shows — the window-parametrized form
    /// of `active_buffer_index`, used by every `_for_window` accessor
    /// below so `ui::draw` can render any window, not just the active
    /// one (docs/decisions/0015-windows.md §4).
    fn buffer_index_for(&self, window_id: crate::window::WindowId) -> usize {
        self.windows
            .get(window_id)
            .expect("window_id always points at an existing window")
            .buffer
    }

    /// Changes which buffer the active window shows (`Ctrl+o`,
    /// `Ctrl+b`, opening a file...) — leaves every other window
    /// alone, unlike the old `self.active = index`, which was the
    /// only buffer pointer that existed.
    fn set_active_buffer_index(&mut self, index: usize) {
        self.choose_window_buffer(self.active_window, index);
    }

    /// Points `window_id` at the buffer you chose for it. If it shows
    /// another one, the window becomes an ordinary one of yours: no rule
    /// uses it again, and closing it is an ordinary close
    /// (docs/decisions/0026-placement-notifications-scratchpad.md §2).
    fn choose_window_buffer(&mut self, window_id: crate::window::WindowId, index: usize) {
        if let Some(window) = self.windows.get_mut(window_id)
            && window.buffer != index
        {
            window.placed = None;
            if let Some(floating) = self.arrangement.floating_mut(window_id) {
                floating.over = None;
            }
        }
        // The scratchpad has one window for each buffer.
        let there = self.arrangement.floating(window_id);
        if there.is_some_and(|floating| floating.in_scratchpad())
            && let Some(held) = self.in_scratchpad(index).filter(|held| *held != window_id)
        {
            self.arrangement.remove(held);
            self.windows.remove(held);
        }
        self.set_window_buffer(window_id, index);
    }

    /// Points `window_id` at `new_buffer`, carrying each buffer's own
    /// remembered cursor/scroll across the switch (`Buffer::
    /// last_cursor`/`last_scroll`/`last_scroll_left`) — "leave a
    /// buffer, come back, the cursor is where you left it" (today's
    /// behavior, from when cursor/scroll lived on `Document`/`Buffer`
    /// directly) depends on saving the window's current view into the
    /// buffer it's leaving before adopting the new buffer's saved
    /// view. A no-op if `window_id` already shows `new_buffer`.
    fn set_window_buffer(&mut self, window_id: crate::window::WindowId, new_buffer: usize) {
        let Some(window) = self.windows.get(window_id) else {
            return;
        };
        let old_buffer = window.buffer;
        if old_buffer == new_buffer {
            return;
        }
        // Only the primary is kept for the buffer (docs/decisions/
        // 0018-multiple-selections.md §6): coming back resumes one
        // cursor.
        let (old_cursor, old_scroll, old_scroll_left) =
            (window.cursors.primary(), window.scroll, window.scroll_left);
        self.buffers[old_buffer].last_cursor = old_cursor;
        self.buffers[old_buffer].last_scroll = old_scroll;
        self.buffers[old_buffer].last_scroll_left = old_scroll_left;

        let new_view = self.buffers[new_buffer].view_to_resume();
        let old_uid = self.buffers[old_buffer].uid;
        self.buffers[new_buffer].last_used = next_stamp();
        if let Some(window) = self.windows.get_mut(window_id) {
            window.previous_buffer = Some(old_uid);
            window.buffer = new_buffer;
            window.session_group = None;
            window.set_view(new_view);
        }
    }

    /// `Alt+Shift+;` — splits the active window, putting a new window
    /// showing the same buffer (at the same cursor/scroll — splitting
    /// duplicates the current view, like Emacs/Vim/Helix) to its
    /// right, and gives it focus (docs/decisions/0015-windows.md §3,
    /// amendment 2026-12-12).
    fn split_right(&mut self) {
        self.split(crate::window::Axis::Horizontal, false);
    }

    /// `Alt+Shift+j` — same as `split_right`, but to the left: the new
    /// window becomes `first` in the layout tree instead of `second`.
    fn split_left(&mut self) {
        self.split(crate::window::Axis::Horizontal, true);
    }

    /// `Alt+Shift+k` — same as `split_right`, but below.
    fn split_below(&mut self) {
        self.split(crate::window::Axis::Vertical, false);
    }

    /// `Alt+Shift+l` — same as `split_below`, but above.
    fn split_above(&mut self) {
        self.split(crate::window::Axis::Vertical, true);
    }

    /// Refuses (with a status message) to split the review window —
    /// docs/decisions/0015-windows.md §5 (PR 2): review is only
    /// interactive as a single window, so splitting it would leave a
    /// second window showing the same read-only buffer with no way to
    /// drive the session from it. Applies to all four directions —
    /// the refusal is about the review window's buffer, not which way
    /// the split goes.
    fn split(&mut self, axis: crate::window::Axis, new_window_first: bool) {
        if self
            .review
            .as_ref()
            .is_some_and(|session| session.window_id == self.active_window)
        {
            self.say(
                Said::Error,
                tr!(self.catalog, "window-split-review-refused"),
            );
            return;
        }
        if self.refuse_outside_the_splits() {
            return;
        }
        let source = self
            .windows
            .get(self.active_window)
            .expect("active_window always points at an existing window");
        let mut window = crate::window::Window::new(source.buffer);
        // The new window gets only the primary; the old one keeps its
        // whole set (docs/decisions/0018-multiple-selections.md §6).
        window.cursors.set_single(source.cursors.primary());
        window.scroll = source.scroll;
        window.scroll_left = source.scroll_left;
        let new_window = self.split_from(self.active_window, axis, window, new_window_first, 0.5);
        self.set_active_window(new_window);
    }

    /// Refuses, with a message, what only makes sense for one of the
    /// splits when the active window is a side column or a floating one.
    /// `true` when it refused.
    fn refuse_outside_the_splits(&mut self) -> bool {
        if self.arrangement.in_tree(self.active_window) {
            return false;
        }
        let floats = self.arrangement.floating(self.active_window).is_some();
        self.say(
            Said::Error,
            if floats {
                tr!(self.catalog, "window-floating-not-a-split")
            } else {
                tr!(self.catalog, "window-not-a-split")
            },
        );
        true
    }

    /// Inserts `window` as a new leaf and splits `pivot` in the
    /// layout to make room for it, `axis`-wise — the shared mechanics
    /// behind `split` (duplicates the active window), `open_buffer` (a
    /// window a rule asked for) and `review_goto` (a fresh window for a
    /// file). `share` is the new window's, 0.0 to 1.0. Doesn't touch
    /// `active_window` or the modal state; callers that want the new
    /// window focused call `set_active_window` themselves.
    fn split_from(
        &mut self,
        pivot: crate::window::WindowId,
        axis: crate::window::Axis,
        window: crate::window::Window,
        new_window_first: bool,
        share: f32,
    ) -> crate::window::WindowId {
        let new_window = self.windows.insert(window);
        self.arrangement
            .tree
            .split(pivot, axis, new_window, new_window_first, share);
        new_window
    }

    /// `# q q` — closes the active window; the buffer it showed
    /// stays open (docs/decisions/0015-windows.md §3, like Emacs).
    /// Refuses (with a status message) to close the last window.
    /// Closing the review's own window this way ends the review
    /// session (ADR 0015 §5, PR 2) — same bookkeeping `Esc` or
    /// `only_this_window` trigger, just from the window-management
    /// side instead.
    fn close_window(&mut self) {
        self.close_window_by_id(self.active_window);
    }

    /// Closes `closing`, active or not (docs/decisions/0015-windows.md,
    /// close-prefix amendment). Its buffer stays open; its cursors go
    /// with it. Refuses to close the last window. Closing the active
    /// window moves focus to the first one left; closing another keeps
    /// focus where it is. Either way the zoom ends, and closing the
    /// review's window ends the review session.
    ///
    /// What a rule opened is undone instead (docs/decisions/
    /// 0026-placement-notifications-scratchpad.md §2): a window it
    /// created goes, and focus goes back to where you came from; one it
    /// reused gives back the buffer it had, and stays.
    ///
    /// With the last window on `*config*` goes the one `>config` opened
    /// for your file.
    fn close_window_by_id(&mut self, closing: crate::window::WindowId) {
        let was_config = self.shows_config(closing);
        self.close_one_window(closing);
        if was_config && !self.config_is_on_screen() {
            self.close_config_file_window();
        }
    }

    fn close_one_window(&mut self, closing: crate::window::WindowId) {
        let from = self
            .windows
            .get(closing)
            .and_then(|window| window.placed.as_ref())
            .map(|placed| placed.origin)
            .filter(|from| *from != closing);
        if self.give_buffer_back(closing) {
            if closing == self.active_window && from.is_some() {
                self.focus_back(from);
            }
            return;
        }
        let covered = self.covered_by(closing);
        let back = self.focus_after(closing);
        if !self.arrangement.remove(closing) {
            let only = self.arrangement.window_ids().len() == 1;
            self.say(
                Said::Error,
                if only {
                    tr!(self.catalog, "window-close-only-window")
                } else {
                    tr!(self.catalog, "window-close-last-split")
                },
            );
            return;
        }
        let was_review_window = self
            .review
            .as_ref()
            .is_some_and(|session| session.window_id == closing);
        self.windows.remove(closing);
        let back = self.uncover_or(covered, back);
        if closing == self.active_window {
            self.focus_back(back);
        } else {
            self.zoomed = None;
        }
        if was_review_window {
            self.end_review_session();
        }
    }

    /// `# q j`/`;`/`k`/`l` — closes the window next to the active one
    /// in `direction`, focus staying put. Nothing there: a message.
    fn close_neighbour_window(&mut self, direction: crate::window::Direction) {
        match self.arrangement.focus_in_direction(
            self.last_window_area,
            self.small_screen,
            self.active_window,
            direction,
        ) {
            Some(target) => self.close_window_by_id(target),
            None => self.say(Said::Error, tr!(self.catalog, "window-close-no-window")),
        }
    }

    /// `# q <n>` — closes the window labelled `n`
    /// (`window_label_order`); the active window's own number closes
    /// it, like `# q q`. No such window: a message.
    fn close_numbered_window(&mut self, number: u8) {
        match self.numbered_window(number) {
            Some(target) => self.close_window_by_id(target),
            None => self.say(Said::Error, tr!(self.catalog, "window-close-no-window")),
        }
    }

    /// `# <n>` — goes to the window labelled `n`, the same labels.
    fn focus_numbered_window(&mut self, number: u8) {
        match self.numbered_window(number) {
            Some(target) => self.focus_window_by_id(target),
            None => self.say(Said::Error, tr!(self.catalog, "window-close-no-window")),
        }
    }

    /// Going to the window one is already in changes nothing, a zoom
    /// included.
    fn focus_window_by_id(&mut self, target: crate::window::WindowId) {
        if target != self.active_window {
            self.set_active_window(target);
        }
    }

    fn numbered_window(&self, number: u8) -> Option<crate::window::WindowId> {
        let index = usize::from(number).checked_sub(1)?;
        self.window_label_order().get(index).map(|(id, _)| *id)
    }

    /// Every window with the area it was last drawn in, in label order:
    /// left to right, top to bottom (by the top-left corner — the order
    /// is the layout's alone, so it is the same each time the close
    /// prefix opens), then the floating ones on screen, oldest first,
    /// whichever is on top. Window `n` in the labels is entry `n - 1`.
    pub fn window_label_order(&self) -> Vec<(crate::window::WindowId, ratatui::layout::Rect)> {
        let mut windows = self
            .arrangement
            .visible_rects(self.last_window_area, self.small_screen);
        windows.sort_by_key(|(id, rect)| match self.arrangement.floating(*id) {
            None => (false, rect.y, rect.x, *id),
            Some(_) => (true, 0, 0, *id),
        });
        windows
    }

    /// `# q !` — keeps only the active window, closing every other
    /// one; every buffer stays open, shown or not. If the review
    /// window is one of the ones being closed (review is open, but
    /// some other window is active), this ends the review session —
    /// same reasoning as `close_window` (docs/decisions/0015-windows.md
    /// §5, PR 2). The scratchpad isn't emptied, only hidden.
    fn only_this_window(&mut self) {
        if self.refuse_outside_the_splits() {
            return;
        }
        let active = self.active_window;
        let closes_review = self
            .review
            .as_ref()
            .is_some_and(|session| session.window_id != active);
        let mut scratchpad = self.arrangement.floating.clone();
        scratchpad.retain(|floating| floating.in_scratchpad());
        for floating in &mut scratchpad {
            floating.kind = crate::window::FloatKind::Scratchpad { shown: false };
        }
        for id in self.arrangement.window_ids() {
            if id != active && !scratchpad.iter().any(|floating| floating.window == id) {
                self.windows.remove(id);
            }
        }
        self.arrangement = crate::window::Arrangement::only(active);
        self.arrangement.floating = scratchpad;
        // The only window left isn't a rule's to remove or to use again.
        if !self.is_borrowed(active)
            && let Some(window) = self.windows.get_mut(active)
        {
            window.placed = None;
        }
        if closes_review {
            self.end_review_session();
        }
    }

    /// `grow-window`/`shrink-window` — grows/shrinks the active
    /// window's share of its nearest enclosing split, or a floating
    /// window's own width and height (`# +`/`# -`, `Alt++`/`Alt+-`).
    fn resize_active_window(&mut self, grow: bool) {
        if let Some(floating) = self.arrangement.floating_mut(self.active_window) {
            floating.resize(grow);
            return;
        }
        if self.refuse_outside_the_splits() {
            return;
        }
        let active = self.active_window;
        self.arrangement.tree.resize(active, grow);
    }

    /// `resize-grow-width` and its three siblings — shrinks/grows the active window's width/height
    /// by moving the nearest border of the matching axis, skipping
    /// over any nearer border of the other axis
    /// (`WindowTree::resize_on_axis`). Tells the user instead of
    /// silently doing nothing when the active window already spans
    /// the whole screen on that axis (no such border exists).
    fn resize_border(&mut self, axis: crate::window::Axis, grow: bool) {
        if self.refuse_outside_the_splits() {
            return;
        }
        let active = self.active_window;
        if !self.arrangement.tree.resize_on_axis(active, axis, grow) {
            self.say(Said::Error, tr!(self.catalog, "window-resize-no-border"));
        }
    }

    /// `toggle-split-axis` (`# /`) — flips the split
    /// directly enclosing the active window between side-by-side and
    /// stacked, same two windows, same ratio. Tells the user instead
    /// of doing nothing silently when the active window is the only
    /// one (no enclosing split to flip).
    fn toggle_split_axis(&mut self) {
        if self.refuse_outside_the_splits() {
            return;
        }
        let active = self.active_window;
        if !self.arrangement.tree.toggle_split_axis(active) {
            self.say(
                Said::Error,
                tr!(self.catalog, "window-toggle-axis-only-window"),
            );
        }
    }

    /// `zoom-window` (`# Enter`, like i3's `$mod+f`
    /// fullscreen / tmux's zoom) — toggles whether the active window
    /// fills the whole content area. A pure rendering overlay
    /// (`ui::draw` checks `self.zoomed` before laying out the window
    /// tree): the tree and every ratio are untouched, so zooming back
    /// out restores exactly what was there, with no state to save or
    /// restore by hand.
    fn toggle_zoom(&mut self) {
        self.zoomed = if self.zoomed == Some(self.active_window) {
            None
        } else {
            Some(self.active_window)
        };
    }

    /// Records the whole window-tree region for this frame — called
    /// once by `ui::draw`, which is the only place that knows the
    /// real terminal size; `App::focus_window` reads it back.
    pub fn set_last_window_area(&mut self, area: ratatui::layout::Rect) {
        self.last_window_area = area;
    }

    /// `Alt+j`/`Alt+;`/`Alt+k`/`Alt+l` — moves focus to the window
    /// geometrically adjacent to the active one, in `direction`
    /// (docs/keys.md §5.8). A no-op if there isn't one (only one
    /// window, or nothing that way in an irregular layout) — the
    /// Alt-direction key doing nothing is itself the feedback, same
    /// as any other movement key already at an edge.
    ///
    /// From a floating window a direction always leaves it, without
    /// closing it: with no window that way, back to the one you came
    /// from (docs/decisions/0026-placement-notifications-scratchpad.md
    /// §4).
    fn focus_window(&mut self, direction: crate::window::Direction) {
        if let Some(target) = self.arrangement.focus_in_direction(
            self.last_window_area,
            self.small_screen,
            self.active_window,
            direction,
        ) {
            self.set_active_window(target);
        } else if let Some(floating) = self.arrangement.floating(self.active_window) {
            self.focus_back(Some(floating.origin));
        }
    }

    /// Changes which window is active — every assignment to
    /// `active_window` goes through this, never a bare field write.
    /// Review is only interactive as the active window
    /// (docs/decisions/0015-windows.md §5, PR 2: "modal state follows
    /// focus"), so moving focus has to keep `self.modal` in step with
    /// it, the same way `@ h`/`Esc` already do explicitly.
    /// Clearing `zoomed` here is what makes focus moves, splits,
    /// closing a window and opening review all zoom out first (i3
    /// amendment) — every one of them already calls this to land on
    /// the window they care about, so there's no need to repeat the
    /// clear at each call site.
    fn set_active_window(&mut self, window_id: crate::window::WindowId) {
        let from = self.active_window;
        if self.arrangement.in_tree(from) {
            self.last_tree_window = from;
        }
        // Not from one that just closed or hid.
        if from != window_id && self.arrangement.window_ids().contains(&from) {
            self.arrangement.came_from(window_id, from);
        }
        self.arrangement.raise(window_id);
        self.active_window = window_id;
        if let Some(window) = self.windows.get(window_id)
            && let Some(buffer) = self.buffers.get_mut(window.buffer)
        {
            buffer.last_used = next_stamp();
        }
        self.zoomed = None;
        self.sync_modal_for_active_window();
    }

    /// Puts `self.modal` in the state the active window calls for:
    /// `Review` while it's the review's own window, `Visual`
    /// otherwise — switching either way exactly as a real `Esc` or
    /// `@ h` would (`Machine::enter_review`/`exit_review`,
    /// already idempotent-safe to call redundantly: both reset
    /// `pending`, but only ever get called here when the state is
    /// actually about to change). Called by `set_active_window` and by
    /// `end_review_session` (whose own effect — `self.review` becoming
    /// `None` — can itself flip which state the active window calls
    /// for).
    fn sync_modal_for_active_window(&mut self) {
        let should_be_review = self
            .review
            .as_ref()
            .is_some_and(|session| session.window_id == self.active_window);
        let is_review = self.modal.state() == ModalState::Review;
        if should_be_review && !is_review {
            self.modal.enter_review();
        } else if !should_be_review && is_review {
            self.modal.exit_review();
        }
    }

    pub fn document(&self) -> &Document {
        self.document_for_window(self.active_window)
    }

    /// The document `window_id` shows — used by `ui::draw` to render
    /// every window, not just the active one.
    pub fn document_for_window(&self, window_id: crate::window::WindowId) -> &Document {
        &self.buffers[self.buffer_index_for(window_id)].document
    }

    pub fn document_mut(&mut self) -> &mut Document {
        let index = self.active_buffer_index();
        &mut self.buffers[index].document
    }

    /// The active window's primary cursor.
    pub fn cursor(&self) -> &ae_text::Cursor {
        self.cursor_for_window(self.active_window)
    }

    /// `window_id`'s primary cursor — used by `ui::draw` to place every
    /// window's cursor, not just the active one's.
    pub fn cursor_for_window(&self, window_id: crate::window::WindowId) -> &ae_text::Cursor {
        self.cursors_for_window(window_id).primary_ref()
    }

    /// The active window's every cursor/selection.
    pub fn cursors(&self) -> &ae_text::Cursors {
        self.cursors_for_window(self.active_window)
    }

    /// `window_id`'s every cursor/selection
    /// (docs/decisions/0018-multiple-selections.md §1).
    pub fn cursors_for_window(&self, window_id: crate::window::WindowId) -> &ae_text::Cursors {
        &self
            .windows
            .get(window_id)
            .expect("window_id always points at an existing window")
            .cursors
    }

    /// The active window's document and cursor together — needed
    /// whenever both must be borrowed mutably at once (any movement
    /// or edit): `self.document_mut()` and a separate cursor getter
    /// can't be called in the same expression (both would borrow
    /// `self` mutably), so this does the field-disjoint borrow once,
    /// in one place.
    ///
    /// The window is collapsed to its primary first: whoever asks for
    /// one cursor acts on one cursor — a jump, a prompt, the review
    /// (docs/decisions/0018-multiple-selections.md §6). Anything that
    /// acts on every cursor uses `document_and_cursors_mut`.
    pub(crate) fn document_and_cursor_mut(&mut self) -> (&mut Document, &mut ae_text::Cursor) {
        let (document, window) = self.document_and_window_mut();
        (document, window.cursors.collapsed_mut())
    }

    /// The active window's document and every cursor of it — for the
    /// moves and edits that act on every selection
    /// (docs/decisions/0018-multiple-selections.md §3).
    pub(crate) fn document_and_cursors_mut(&mut self) -> (&mut Document, &mut ae_text::Cursors) {
        let (document, window) = self.document_and_window_mut();
        (document, &mut window.cursors)
    }

    /// `document_and_cursor_mut`, for an arbitrary window — used by
    /// the review-hunk navigation (`review_move_hunk`/`review_move_file`),
    /// which always acts on the review's own window
    /// (`ReviewSession::window_id`), never the active one — the active
    /// window and the review window can differ now that focus can
    /// move away from the review (docs/decisions/0015-windows.md §5,
    /// PR 2).
    fn document_and_cursor_mut_for(
        &mut self,
        window_id: crate::window::WindowId,
    ) -> (&mut Document, &mut ae_text::Cursor) {
        let (document, window) = self.document_and_window_mut_for(window_id);
        (document, window.cursors.collapsed_mut())
    }

    /// The active window's document and full window (cursor, scroll,
    /// scroll_left) together — same reasoning as
    /// `document_and_cursor_mut`, but for callers that also need to
    /// touch scroll (`ensure_cursor_visible`).
    fn document_and_window_mut(&mut self) -> (&mut Document, &mut crate::window::Window) {
        self.document_and_window_mut_for(self.active_window)
    }

    /// `document_and_window_mut`, for an arbitrary window — needed by
    /// `ensure_cursor_visible_for_window` to scroll a window other
    /// than the active one into view (every visible window, not just
    /// the active one, must stay scrolled to its own cursor —
    /// docs/decisions/0015-windows.md §4).
    fn document_and_window_mut_for(
        &mut self,
        window_id: crate::window::WindowId,
    ) -> (&mut Document, &mut crate::window::Window) {
        let buffer = self.buffer_index_for(window_id);
        let App {
            buffers, windows, ..
        } = self;
        let window = windows
            .get_mut(window_id)
            .expect("window_id always points at an existing window");
        (&mut buffers[buffer].document, window)
    }

    /// `window_id`'s own highlighter (really: its buffer's — the
    /// highlighter lives on `Buffer`, shared by every window on it,
    /// per docs/decisions/0015-windows.md §1) — used by `ui::draw` to
    /// render every window, not just the active one.
    pub fn highlighter_for_window(
        &self,
        window_id: crate::window::WindowId,
    ) -> &ae_syntax::Highlighter {
        &self.buffers[self.buffer_index_for(window_id)].highlighter
    }

    /// Whether the buffer `window_id` shows is read-only — generated
    /// by ae (review, the `sponsor` page), never edited, so the status
    /// line never marks it modified. Whether it's drawn as a diff is
    /// `is_review_buffer_for_window`, per window, not the global modal
    /// state (docs/decisions/0015-windows.md §4).
    /// Whether the buffer in `window_id` shows `[+]`
    /// (`Buffer::has_unsaved_changes`).
    pub fn buffer_unsaved_for_window(&self, window_id: crate::window::WindowId) -> bool {
        self.buffers[self.buffer_index_for(window_id)].has_unsaved_changes()
    }

    #[cfg(test)]
    pub fn buffer_read_only_for_window(&self, window_id: crate::window::WindowId) -> bool {
        self.buffers[self.buffer_index_for(window_id)].read_only
    }

    /// Drena as edições pendentes de **todo** buffer, não só o ativo
    /// — chamado uma vez por frame (`ui::draw`, antes de qualquer
    /// coisa ser desenhada). Um buffer que não é o ativo também pode
    /// ter sido editado (ex.: rejeitar um trecho da revisão chama
    /// `replace_all` no buffer do arquivo, que pode não ser o que
    /// está na tela) — sincronizar só o ativo deixaria a fila daquele
    /// outro buffer crescer indefinidamente, e cada `TextChange` nela
    /// guarda o texto removido/inserido daquele instante, não um
    /// resumo que sobreviveria a crescer sem limite (revisão do PR
    /// #47). Cada `Buffer::sync_highlighter` decide, por conta
    /// própria, se aplica a fila incrementalmente ou refaz o parse
    /// do zero.
    pub fn sync_highlighters(&mut self) {
        for buffer in &mut self.buffers {
            buffer.sync_highlighter();
        }
    }

    /// Maps every window on `buffer`'s cursor through `change`,
    /// except `skip` (if given) — the window, if any, whose cursor
    /// was already updated directly by whichever code produced
    /// `change` (docs/decisions/0015-windows.md §1: skip the window
    /// that performed the edit — e.g. `apply_action`'s
    /// `document_and_cursor_mut()` path already moved it forward
    /// through what it just typed; applying `after_change` to it too
    /// would double-move it). Called explicitly, right after an edit,
    /// by every call site that produces a bounded (non-whole-buffer)
    /// `TextChange` — a whole-buffer swap (`reload`, restoring a
    /// checkpoint) uses `clamp_windows_on_buffer` instead, since
    /// diff-shaped mapping doesn't fit a full replace (see its own
    /// doc comment).
    fn propagate_change(
        &mut self,
        buffer: usize,
        change: &ae_text::TextChange,
        skip: Option<crate::window::WindowId>,
    ) {
        self.propagate_changes(buffer, std::slice::from_ref(change), skip);
    }

    /// [`Self::propagate_change`] for every change of one edit at once
    /// — a multi-cursor edit, an undo: each window maps its ranges
    /// through all of them in one pass (`Cursors::after_changes`,
    /// docs/decisions/0018-multiple-selections.md §1). A window left
    /// with one cursor ends its multi-cursor session.
    fn propagate_changes(
        &mut self,
        buffer: usize,
        changes: &[ae_text::TextChange],
        skip: Option<crate::window::WindowId>,
    ) {
        let uid = self.buffers[buffer].uid;
        for (id, window) in self.windows.iter_mut() {
            if let Some(kept) = window.kept_cursors(uid) {
                kept.after_changes(changes);
            }
            if window.buffer != buffer || Some(id) == skip {
                continue;
            }
            window.cursors.after_changes(changes);
            if !window.cursors.is_multi() {
                window.session_group = None;
            }
        }
    }

    /// `propagate_change` for an edit the *active* window just
    /// performed on its own buffer — the common case (every
    /// interactive edit in `apply_action`).
    fn propagate_active_edit(&mut self, change: &ae_text::TextChange) {
        self.propagate_active_edits(std::slice::from_ref(change));
    }

    /// [`Self::propagate_active_edit`] for every change of one edit.
    fn propagate_active_edits(&mut self, changes: &[ae_text::TextChange]) {
        let buffer = self.active_buffer_index();
        let active_window = self.active_window;
        self.propagate_changes(buffer, changes, Some(active_window));
    }

    /// Clamps every window showing `buffer` to the document's current
    /// length — the right fix-up after a whole-buffer swap
    /// (`reload`, external-change auto-reload) rather than
    /// `Cursor::after_change`: those replace the *entire* content in
    /// one shot (`from: 0, to: <old length>`), so a diff-shaped
    /// mapping would collapse every cursor that wasn't at the very
    /// start/end to position `0` — not what "reload the file" should
    /// do to a window that wasn't even involved. A simple clamp
    /// (`position.min(new_length)`) is exactly what the single-window
    /// code already did before `Cursor` existed as its own type.
    fn clamp_windows_on_buffer(&mut self, buffer: usize) {
        let len = self.buffers[buffer].document.len_chars();
        let uid = self.buffers[buffer].uid;
        for (_, window) in self.windows.iter_mut() {
            if let Some(kept) = window.kept_cursors(uid) {
                kept.clamp(len);
            }
            if window.buffer != buffer {
                continue;
            }
            window.cursors.clamp(len);
        }
    }

    pub fn scroll_left(&self) -> usize {
        self.scroll_left_for_window(self.active_window)
    }

    /// `window_id`'s own horizontal scroll — used by `ui::draw` to
    /// render every window, not just the active one.
    pub fn scroll_left_for_window(&self, window_id: crate::window::WindowId) -> usize {
        self.windows
            .get(window_id)
            .expect("window_id always points at an existing window")
            .scroll_left
    }

    /// Se a quebra de linha visual vale pro buffer ativo —
    /// docs/decisions/0011-quebra-de-linha.md §1: a opção `wrap` do
    /// `config.toml` (`Auto` decide pela extensão — `.md`/`.txt`
    /// ligado, resto desligado; `On`/`Off` forçam um lado, em
    /// qualquer arquivo), com `Buffer::wrap_override` (`/ -`) por
    /// cima, só pra esta sessão. Um buffer somente leitura (revisão,
    /// ADR 0008 §2) nunca quebra — um diff não se beneficia disso.
    pub fn effective_wrap(&self) -> bool {
        self.effective_wrap_for_window(self.active_window)
    }

    /// `effective_wrap`, for the buffer shown by `window_id` — used by
    /// `ui::draw` so wrapping respects each window's own buffer
    /// (`wrap_override` lives on `Buffer`, not `Window`), not just the
    /// active window's (docs/decisions/0015-windows.md §1/§4).
    pub fn effective_wrap_for_window(&self, window_id: crate::window::WindowId) -> bool {
        let buffer = &self.buffers[self.buffer_index_for(window_id)];
        if buffer.read_only {
            return false;
        }
        if let Some(wrap) = buffer.wrap_override {
            return wrap;
        }
        match self.config.wrap {
            ae_config::AutoSwitch::On => true,
            ae_config::AutoSwitch::Off => false,
            // `.txt` também liga (mas nunca ganha indentação
            // pendurada — isso é só pra Markdown, `wrap::is_markdown`).
            ae_config::AutoSwitch::Auto => {
                crate::wrap::is_markdown(buffer.document.path())
                    || matches!(
                        buffer
                            .document
                            .path()
                            .and_then(|p| p.extension())
                            .and_then(|e| e.to_str()),
                        Some("txt")
                    )
            }
        }
    }

    /// The visual rows that fit a `width` x `height` screen for an
    /// arbitrary window — base for gutter, content and cursor
    /// placement (`ui::draw`), never computed twice with a different
    /// result for the same frame. Every visible window wraps/scrolls
    /// at its own `Rect`'s width/height, not just the active window's
    /// (docs/decisions/0015-windows.md §4/§6: this is still a pure
    /// function of `(text, width)`, so showing N windows on one
    /// buffer costs N cheap calls here, not N re-parses).
    pub fn visible_visual_rows_for_window(
        &self,
        window_id: crate::window::WindowId,
        width: usize,
        height: usize,
    ) -> Vec<crate::wrap::VisualRow> {
        let buffer = &self.buffers[self.buffer_index_for(window_id)];
        let scroll = self
            .windows
            .get(window_id)
            .expect("window_id always points at an existing window")
            .scroll;
        crate::wrap::forward_rows(
            &buffer.document,
            self.effective_wrap_for_window(window_id),
            width,
            scroll,
            height,
        )
    }

    /// How many rows the window's whole text takes, up to `most`.
    pub(crate) fn text_height(
        &self,
        window_id: crate::window::WindowId,
        width: usize,
        most: usize,
    ) -> usize {
        let document = self.document_for_window(window_id);
        let wraps = self.effective_wrap_for_window(window_id);
        let top = crate::wrap::ScrollAnchor::default();
        crate::wrap::forward_rows(document, wraps, width, top, most).len()
    }

    /// A mensagem ativa na echo area, se houver uma — `None` depois
    /// de expirar (ver `expire_status_message_if_needed`) ou de uma
    /// tecla qualquer tê-la descartado.
    pub fn status_message(&self) -> Option<&str> {
        self.status_message.as_ref().map(|said| said.text.as_str())
    }

    pub fn said(&self) -> Option<&StatusMessage> {
        self.status_message.as_ref()
    }

    /// O histórico de mensagens, mais antiga primeiro — como o
    /// `*Messages*` do Emacs (docs/keys.md regra 8): a mensagem
    /// inteira, mesmo que a echo area só mostre uma versão cortada.
    /// `* >` (`show_message_history`) abre uma visualização dele.
    pub fn message_history(&self) -> &[Message] {
        self.notices.record()
    }

    /// Define a mensagem da echo area, com a marca de tempo pra ela
    /// expirar por conta própria, e acrescenta ao histórico
    /// consultável (guardando a mensagem inteira, mesmo que a echo
    /// area mostre uma versão cortada).
    pub(crate) fn say(&mut self, kind: Said, text: impl Into<String>) {
        let text = text.into();
        self.notices.echo(text.clone(), notify::time_of_day());
        self.status_message = Some(StatusMessage {
            kind,
            text,
            can_undo: false,
            name: None,
        });
        self.status_message_set_at = Some(clock::now());
    }

    /// What was just said to be done, `undo` in this window undoes.
    fn offer_undo(&mut self) {
        if let Some(said) = &mut self.status_message {
            said.can_undo = true;
        }
    }

    /// Whether the modeline's blocks end in an arrow.
    pub fn has_arrows(&self) -> bool {
        match self.config.modeline_arrow {
            ae_config::AutoSwitch::Auto => self.terminal_has_arrows,
            ae_config::AutoSwitch::On => true,
            ae_config::AutoSwitch::Off => false,
        }
    }

    pub fn tick_spinner(&mut self, now: Instant) {
        let moves = self.config.spinner && self.notices.is_focused();
        self.spinner.tick(now, moves);
    }

    /// How long until the spinner needs the screen drawn again. `None`
    /// when it stands still or no agent works.
    pub fn next_spinner_frame(&self, now: Instant) -> Option<Duration> {
        let works = |(_, state): &(&str, AgentState)| *state == AgentState::Working;
        let moves = self.config.spinner && self.notices.is_focused();
        (moves && self.agents_now().iter().any(works)).then(|| self.spinner.next_frame(now))
    }

    /// Limpa a mensagem da echo area se já se passou
    /// `STATUS_MESSAGE_LIFETIME` desde que foi definida — chamado a
    /// cada desenho da tela (`ui::draw`), então a mensagem some sozinha
    /// mesmo sem nenhuma tecla ser apertada nesse intervalo (docs/keys.md
    /// regra 8: "somem depois de alguns segundos").
    pub fn expire_status_message_if_needed(&mut self) {
        self.expire_status_message_at(clock::now());
    }

    /// A lógica de verdade de `expire_status_message_if_needed`,
    /// recebendo "agora" explicitamente — pra testar sem precisar
    /// dormir de verdade pelos `STATUS_MESSAGE_LIFETIME` inteiros
    /// (mesma ideia do `now: u64` explícito do `ae_history::Journal`).
    fn expire_status_message_at(&mut self, now: Instant) {
        if let Some(set_at) = self.status_message_set_at
            && now.duration_since(set_at) >= STATUS_MESSAGE_LIFETIME
        {
            self.status_message = None;
            self.status_message_set_at = None;
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        // Qualquer tecla descarta uma mensagem pendente da echo area
        // (docs/keys.md regra 8: "ou na tecla seguinte") — se quem
        // tratar esta mesma tecla quiser mostrar uma mensagem nova,
        // define de novo durante este mesmo tratamento.
        self.status_message = None;
        self.status_message_set_at = None;
        self.answer = None;

        if self.overlay.is_some() {
            self.handle_overlay_key(key);
            return;
        }

        if self.checkpoint_picker.is_some() {
            self.handle_checkpoint_picker_key(key);
            return;
        }

        if self.text_line_open()
            && !key.modifiers.contains(KeyModifiers::CONTROL)
            && let Some(ae_key) = translate_key(key)
            && self.modal.universal_action(ae_key) == Some(Action::Paste)
        {
            let text = self.clipboard.clone();
            self.paste_into_text_line(&text);
            return;
        }

        if self.palette.is_some() {
            self.handle_palette_key(key);
            return;
        }

        if self.command_line.is_some() {
            self.handle_command_line_key(key);
            return;
        }

        if self.replace_prompt.is_some() {
            self.handle_replace_key(key);
            return;
        }

        if self.file_selector.is_some() {
            self.handle_file_selector_key(key);
            return;
        }

        if self.pick_list.is_some() {
            self.handle_pick_list_key(key);
            return;
        }

        if self.prompt.is_some() {
            self.handle_prompt_key(key);
            return;
        }

        if self.config_picker.is_some() {
            self.handle_config_picker_key(key);
            return;
        }

        if self.is_typing_a_number() {
            self.handle_number_key(key);
            return;
        }

        if key.modifiers.contains(KeyModifiers::CONTROL) {
            self.handle_system_key(key);
            return;
        }

        let Some(ae_key) = translate_key(key) else {
            return;
        };

        // In a list to read there is nothing to insert: `Enter` chooses.
        if key.code == KeyCode::Enter
            && key.modifiers.is_empty()
            && self.modal.state() == ModalState::Visual
            && !self.modal.is_pending()
            && self.shows_config(self.active_window)
        {
            self.activate_option();
            return;
        }

        let window = self.active_window;
        let line_before = self.document().cursor_position(self.cursor()).line;
        let has_selection = self.cursors().has_selection();
        self.modal.set_multiple_cursors(self.cursors().is_multi());
        let was_insert = self.modal.state() == ModalState::Insert;
        for action in self.modal.handle_key(ae_key, has_selection) {
            self.apply_action(action);
        }
        // Entering Insert on *intro* (`Enter`, `Alt+Space`) starts a
        // new text: a new empty [no name] buffer, already in Insert.
        if !was_insert
            && self.modal.state() == ModalState::Insert
            && self.active_buffer_special() == Some(INTRO)
        {
            self.start_new_text();
        }
        if window == self.active_window {
            self.settle_config_cursor(line_before);
        }
        self.end_session_if_single_cursor();
    }

    /// A multi-cursor session ends when the active window is back to
    /// one cursor (docs/decisions/0018-multiple-selections.md §4): the
    /// next time it has several, their edits start a new group.
    fn end_session_if_single_cursor(&mut self) {
        if let Some(window) = self.windows.get_mut(self.active_window)
            && !window.cursors.is_multi()
        {
            window.session_group = None;
        }
    }

    /// While an `Overlay` is up: the keys that move down and up in
    /// Visual, or the arrows, scroll it; any other key (`Esc` too)
    /// closes it.
    fn handle_overlay_key(&mut self, key: KeyEvent) {
        let Some(overlay) = &mut self.overlay else {
            return;
        };
        let direction = translate_key(key)
            .filter(|_| !key.modifiers.contains(KeyModifiers::CONTROL))
            .and_then(|key| self.modal.scroll_direction(key));
        match direction {
            Some(true) => overlay.scroll = overlay.scroll.saturating_add(1),
            Some(false) => overlay.scroll = overlay.scroll.saturating_sub(1),
            None => self.overlay = None,
        }
    }

    /// Ctrl + key: the system class (docs/keys.md §5.7), resolved by
    /// the keymap's `[system]`. A key it doesn't hold (`Ctrl+t` since
    /// the history keys moved to `@`) does nothing.
    fn handle_system_key(&mut self, key: KeyEvent) {
        let Some(ae_key) = translate_key(key) else {
            return;
        };
        // "? Ctrl+q" asks about it; it doesn't quit.
        if self.modal.is_explaining() {
            for action in self.modal.explain_ctrl(ae_key) {
                self.apply_action(action);
            }
            return;
        }
        let Some(system_action) = self.modal.system_action(ae_key) else {
            return;
        };
        self.dispatch_system_action(system_action);
    }

    /// The keys that run command `name`, written as the start screen
    /// writes them (`start_screen::key_label`: "@ r", "ctrl+s"), or the
    /// command line (">name") when the keymap binds it to no key.
    pub(crate) fn command_key_label(&self, name: &str) -> String {
        self.modal
            .command_catalog(&self.catalog)
            .into_iter()
            .find(|entry| entry.name == name && !entry.keys.is_empty())
            .map(|entry| crate::start_screen::key_label(self, &entry))
            .unwrap_or_else(|| format!(">{name}"))
    }

    /// `Quit`, `CloseBuffer`, `Save` e `ReloadBuffer` cuidam da própria
    /// confirmação (campos de pendência que não devem ser limpos pela
    /// repetição da mesma tecla); os demais limpam qualquer
    /// mensagem/confirmação pendente antes de agir.
    fn dispatch_system_action(&mut self, action: SystemAction) {
        // `list-buffers`/`open-file`/`close-buffer` now act on the active window only
        // (docs/decisions/0015-windows.md §5, PR 2) — they only end an
        // open review session when the active window *is* the
        // review's own window (switching/closing/opening a file in
        // the *code* window beside it leaves review running
        // untouched). Unlike `Esc` (`close_review`), ending the
        // session this way doesn't collapse the split: the window
        // stays — `end_review_session`'s own fallback already pointed
        // it at another buffer, and the action below (open a file,
        // switch buffer, close the buffer) reuses that same window,
        // same as it would for any other window. `Ctrl+q` always ends
        // it regardless of focus — the whole app is going away, not
        // just one window.
        // docs/decisions/0008-modo-de-revisao.md §5: "switch-buffer"/"close-buffer"/
        // "Ctrl+q" continuam funcionando normalmente, mas a revisão não
        // fica um buffer órfão na lista depois.
        let ends_review_from_active_window = self
            .review
            .as_ref()
            .is_some_and(|session| session.window_id == self.active_window)
            && matches!(action, SystemAction::OpenFile | SystemAction::CloseBuffer);
        // Reloading asks first, and is about one file: `reload_buffer`
        // tells when it really ran. Going to an agent is about one, and
        // may not find it.
        if !matches!(action, SystemAction::ReloadBuffer | SystemAction::GoToAgent) {
            self.notices.command_ran(action.command_name(), None);
        }

        if ends_review_from_active_window || (self.review.is_some() && action == SystemAction::Quit)
        {
            self.end_review_session();
        }

        if action == SystemAction::Quit {
            self.handle_quit_request();
            return;
        }
        if action == SystemAction::CloseBuffer {
            self.close_buffer();
            return;
        }
        if action == SystemAction::Save {
            self.save();
            return;
        }
        if action == SystemAction::ReloadBuffer {
            self.reload_buffer();
            return;
        }

        self.quit_confirm_pending = false;
        self.close_confirm_pending = None;
        self.status_message = None;

        match action {
            SystemAction::OpenFile => self.open_file_selector(),
            SystemAction::CheckpointNew => self.open_prompt(PromptKind::CheckpointName),
            SystemAction::ListCheckpoints => self.checkpoint_list(),
            SystemAction::CheckpointDiff => self.checkpoint_diff(),
            SystemAction::CheckpointRestore => self.open_prompt(PromptKind::RestoreCheckpoint),
            SystemAction::CheckpointBlame => self.checkpoint_blame(),
            SystemAction::HistoryDelete => self.open_prompt(PromptKind::DeleteHistoryConfirm),
            SystemAction::ListMessages => self.show_message_history(),
            SystemAction::ReviewOpen => self.open_review(None),
            SystemAction::ListHunks => self.open_checkpoint_picker(CheckpointPurpose::Review),
            SystemAction::Sponsor => self.open_sponsor_page(),
            SystemAction::Scratch => self.open_scratch(),
            SystemAction::Intro => self.open_intro(),
            SystemAction::Config => self.open_config(),
            SystemAction::Help => self.open_help(),
            SystemAction::HelpCommand => self.open_palette_for(PalettePurpose::Explain),
            SystemAction::ListLists => self.open_list_of_lists(),
            SystemAction::ListWindows => self.open_window_list(),
            SystemAction::DismissNotifications => self.dismiss_notifications(),
            SystemAction::DoNotDisturb => self.do_not_disturb(""),
            SystemAction::GoToAgent => self.go_to_agent(),
            SystemAction::Quit
            | SystemAction::CloseBuffer
            | SystemAction::Save
            | SystemAction::ReloadBuffer => {
                unreachable!()
            }
        }
    }

    fn apply_action(&mut self, action: Action) {
        let repeats_whole_buffer_confirm = matches!(
            action,
            Action::VerbObject(verb, Object::WholeBuffer)
                if Some(verb) == self.whole_buffer_confirm_pending
        );
        if !repeats_whole_buffer_confirm {
            self.whole_buffer_confirm_pending = None;
        }

        // The screen's own changes, which are in your `config.toml`.
        if action == Action::Undo && self.shows_config(self.active_window) {
            self.undo_option();
            return;
        }

        if Self::edits_text(action) && self.refuse_read_only_edit() {
            return;
        }

        // A command an official package provides runs there, whatever
        // key or name reached it (docs/ashilla.md, "Packages").
        if let Some(name) = action.command_name()
            && let Some(official) = self.official_package_for(name)
        {
            self.run_package_command(&official, name);
            return;
        }

        match action {
            Action::MoveLeft => self.move_cursors(Document::move_left),
            Action::MoveRight => self.move_cursors(Document::move_right),
            Action::MoveUp => self.move_vertical_visual(false),
            Action::MoveDown => self.move_vertical_visual(true),
            Action::MoveLineStart => self.move_cursors(Document::move_to_line_start),
            Action::MoveLineEnd => self.move_cursors(Document::move_to_line_end),
            Action::MoveBufferStart => self.move_cursors(Document::move_to_buffer_start),
            Action::MoveBufferEnd => self.move_cursors(Document::move_to_buffer_end),
            Action::MoveWordForward => self.move_cursors(Document::move_word_forward),
            Action::MoveWordBackward => self.move_cursors(Document::move_word_backward),
            Action::MoveParagraphForward => self.move_cursors(Document::move_paragraph_forward),
            Action::MoveParagraphBackward => self.move_cursors(Document::move_paragraph_backward),
            Action::DeleteForward => {
                let was_multi = self.cursors().is_multi();
                let (doc, cursors) = self.document_and_cursors_mut();
                let changes = doc.delete_forward_at_cursors(cursors);
                self.record_cursor_edit("delete-forward", changes, was_multi);
            }
            Action::DeleteBackward => {
                let was_multi = self.cursors().is_multi();
                let (doc, cursors) = self.document_and_cursors_mut();
                let changes = doc.delete_backward_at_cursors(cursors);
                self.record_cursor_edit("delete-backward", changes, was_multi);
            }
            Action::Undo => self.undo(),
            Action::UndoToSaved => self.undo_to_saved(),
            Action::Redo => self.redo(false),
            Action::RedoAll => self.redo(true),
            // The `lines` package's (above).
            Action::MoveLineDown | Action::MoveLineUp => {}
            Action::OpenLineBelow => self.open_line(false),
            Action::OpenLineAbove => self.open_line(true),
            Action::HalfPageDown => self.scroll_screen(true, true),
            Action::HalfPageUp => self.scroll_screen(false, true),
            Action::PageDown => self.scroll_screen(true, false),
            Action::PageUp => self.scroll_screen(false, false),
            Action::SearchNext => self.search_again(true),
            Action::SearchPrevious => self.search_again(false),
            Action::InsertChar(c) => {
                // ADR 0007-configuracao-em-camadas.md, Parte 2:
                // `tab_width`/`indent_with_spaces` parametrizam o que
                // `Tab` já faz hoje (inserir algo) — os N espaços numa
                // transação só, um `u` (revisão do PR #25).
                let text = if c == '\t' && self.config.indent_with_spaces {
                    " ".repeat(self.config.tab_width)
                } else {
                    c.to_string()
                };
                let was_multi = self.cursors().is_multi();
                let (doc, cursors) = self.document_and_cursors_mut();
                let changes = doc.insert_at_cursors(cursors, &text);
                self.record_cursor_edit("insert", changes, was_multi);
            }
            Action::InsertNewline => {
                let was_multi = self.cursors().is_multi();
                let (doc, cursors) = self.document_and_cursors_mut();
                let changes = doc.insert_newline_at_cursors(cursors);
                self.record_cursor_edit("insert", changes, was_multi);
            }
            Action::PromptSearch => {
                let origin = self.cursor().position;
                self.prompt = Some(Prompt {
                    kind: PromptKind::Search,
                    input: String::new(),
                    search_origin: Some(origin),
                });
            }
            Action::PromptGotoLine => self.open_prompt(PromptKind::GotoLine),
            Action::PromptReplace => self.open_replace_prompt(),
            Action::ListCommands => self.open_command_palette(),
            Action::OpenCommandLine => self.open_command_line(),
            Action::StartSelection => self.move_cursors(|doc, cursor| doc.start_selection(cursor)),
            Action::SelectAll => {
                let (doc, cursor) = self.document_and_cursor_mut();
                doc.select_all(cursor);
            }
            Action::Copy => self.copy(),
            Action::Cut => self.cut(),
            Action::DeleteSelection => self.delete_selection_action(),
            Action::Paste => self.pending_paste = true,
            Action::VerbObject(verb, object) => self.apply_verb_object(verb, object),
            Action::ClearSelection => {
                let (_, cursors) = self.document_and_cursors_mut();
                cursors.clear_anchors();
            }
            Action::ReviewAccept => self.review_accept(),
            Action::ReviewReject => self.review_reject(),
            Action::ReviewAcceptRest => self.review_accept_rest(),
            Action::ReviewRejectRest => self.review_reject_rest(),
            Action::ReviewNextHunk => self.review_move_hunk(1),
            Action::ReviewPrevHunk => self.review_move_hunk(-1),
            Action::ReviewNextFile => self.review_move_file(1),
            Action::ReviewPrevFile => self.review_move_file(-1),
            Action::ReviewExit => self.close_review(),
            Action::ReviewActionBlocked => {
                self.say(Said::Error, tr!(self.catalog, "review-action-blocked"));
            }
            Action::GotoHunk => self.review_goto(),
            Action::ToggleWrap => self.toggle_wrap(),
            Action::EvaluateExpression => self.evaluate_in_buffer(EvaluateWhat::Expression),
            Action::EvaluateBuffer => self.evaluate_in_buffer(EvaluateWhat::Buffer),
            Action::EvaluateSelection => self.evaluate_in_buffer(EvaluateWhat::Selection),
            Action::SwitchBuffer => self.switch_to_previous_buffer(),
            Action::ListBuffers => self.open_buffer_list(),
            Action::System(action) => self.dispatch_system_action(action),
            Action::FocusWindowLeft => self.focus_window(crate::window::Direction::Left),
            Action::FocusWindowRight => self.focus_window(crate::window::Direction::Right),
            Action::FocusWindowDown => self.focus_window(crate::window::Direction::Down),
            Action::FocusWindowUp => self.focus_window(crate::window::Direction::Up),
            Action::SplitLeft => self.split_left(),
            Action::SplitRight => self.split_right(),
            Action::SplitBelow => self.split_below(),
            Action::SplitAbove => self.split_above(),
            Action::CloseWindow => self.close_window(),
            Action::CloseWindowLeft => self.close_neighbour_window(crate::window::Direction::Left),
            Action::CloseWindowRight => {
                self.close_neighbour_window(crate::window::Direction::Right)
            }
            Action::CloseWindowDown => self.close_neighbour_window(crate::window::Direction::Down),
            Action::CloseWindowUp => self.close_neighbour_window(crate::window::Direction::Up),
            Action::CloseWindowNumber(number) => self.close_numbered_window(number),
            Action::FocusWindowNumber(number) => self.focus_numbered_window(number),
            Action::ShowExplanation => self.show_explanation(),
            Action::OnlyWindow => self.only_this_window(),
            Action::ReservedKey => {
                self.say(Said::Error, tr!(self.catalog, "key-reserved"));
            }
            Action::EqualizeWindows => self.arrangement.tree.equalize(),
            Action::GrowWindow => self.resize_active_window(true),
            Action::ShrinkWindow => self.resize_active_window(false),
            Action::ZoomWindow => self.toggle_zoom(),
            Action::ToggleSplitAxis => self.toggle_split_axis(),
            Action::ScratchpadShow => self.show_or_hide_scratchpad(),
            Action::ScratchpadSend => self.send_to_scratchpad(),
            Action::ScratchpadReturn => self.return_from_scratchpad(),
            Action::ResizeShrinkWidth => self.resize_border(crate::window::Axis::Horizontal, false),
            Action::ResizeGrowWidth => self.resize_border(crate::window::Axis::Horizontal, true),
            Action::ResizeGrowHeight => self.resize_border(crate::window::Axis::Vertical, true),
            Action::ResizeShrinkHeight => self.resize_border(crate::window::Axis::Vertical, false),
            Action::AddCursorBelow => self.add_cursor_on_adjacent_line(true),
            Action::AddCursorAbove => self.add_cursor_on_adjacent_line(false),
            Action::SelectNextOccurrence => self.select_next_occurrence(),
            Action::RotatePrimaryForward => self.document_and_cursors_mut().1.rotate_primary(true),
            Action::RotatePrimaryBackward => {
                self.document_and_cursors_mut().1.rotate_primary(false)
            }
            Action::RemovePrimarySelection => {
                if !self.document_and_cursors_mut().1.remove_primary() {
                    self.say(Said::Error, tr!(self.catalog, "selections-only-one"));
                }
            }
            Action::KeepPrimarySelection => self.document_and_cursors_mut().1.collapse(),
            Action::SelectMatches => self.open_pattern_prompt(PromptPurpose::SelectMatches),
            Action::KeepMatchingSelections => self.open_pattern_prompt(PromptPurpose::KeepMatching),
            Action::RemoveMatchingSelections => {
                self.open_pattern_prompt(PromptPurpose::RemoveMatching)
            }
            Action::SelectAllOccurrences => {
                let result = self
                    .document()
                    .select_all_occurrences(self.cursors(), ae_text::MAX_SELECTIONS);
                self.set_selections(result);
            }
            Action::InvertSelections => {
                let result = self
                    .document()
                    .invert_selections(self.cursors(), ae_text::MAX_SELECTIONS);
                self.set_selections(result);
            }
            Action::SplitSelectionsIntoLines => {
                let result = self
                    .document()
                    .split_selections_into_lines(self.cursors(), ae_text::MAX_SELECTIONS);
                self.set_selections(result);
            }
        }
    }

    /// `/ -` (docs/decisions/0011-quebra-de-linha.md §1/§4) — liga ou
    /// desliga a quebra de linha visual só no buffer ativo, por cima
    /// do que `config.toml` já decidiu. A mensagem avisa o estado
    /// novo (regra 8, "descobrível") — sem isso, a tecla pareceria
    /// não ter feito nada numa linha curta que já cabia na tela.
    fn toggle_wrap(&mut self) {
        let was_wrapped = self.effective_wrap();
        let index = self.active_buffer_index();
        self.buffers[index].wrap_override = Some(!was_wrapped);
        let message = if was_wrapped {
            "Quebra de linha desligada neste buffer."
        } else {
            "Quebra de linha ligada neste buffer."
        };
        self.say(Said::Done, message.to_string());
    }

    /// `p k`/`p l` (`half`) and `P k`/`P l`/`Page Down`/`Page Up`:
    /// scrolls the active window and moves its cursor along, by the same
    /// number of rows, keeping the screen column. The view stops when the
    /// last line is at the bottom; the cursor goes on to the edge of the
    /// text. How tall a screen is comes from the last draw
    /// (docs/decisions/0011-quebra-de-linha.md §5): before the first one
    /// there is nothing to scroll by.
    fn scroll_screen(&mut self, forward: bool, half: bool) {
        let (width, height) = self.last_viewport;
        if height == 0 {
            return;
        }
        let rows = if half { (height / 2).max(1) } else { height };
        let wrap = self.effective_wrap();
        let (doc, window) = self.document_and_window_mut();
        let top = window.scroll;
        window.scroll = if forward {
            let last_line = doc.len_lines() - 1;
            let last_sub = crate::wrap::segments_for_line(doc, wrap, width, last_line).len() - 1;
            let lowest =
                crate::wrap::backward_anchor(doc, wrap, width, last_line, last_sub, height);
            let moved = crate::wrap::forward_rows(doc, wrap, width, top, rows + 1);
            let wanted = match moved.last() {
                Some(row) => crate::wrap::ScrollAnchor {
                    line: row.logical_line,
                    sub: crate::wrap::segments_for_line(doc, wrap, width, row.logical_line)
                        .iter()
                        .position(|segment| *segment == row.segment)
                        .unwrap_or(0),
                },
                None => top,
            };
            let key = |anchor: crate::wrap::ScrollAnchor| (anchor.line, anchor.sub);
            if key(wanted) <= key(lowest) {
                wanted
            } else if key(lowest) > key(top) {
                lowest
            } else {
                top
            }
        } else {
            crate::wrap::backward_anchor(doc, wrap, width, top.line, top.sub, rows + 1)
        };
        self.move_cursor_by_rows(forward, rows);
    }

    /// Moves the active window's cursor `rows` screen rows down
    /// (`forward`) or up, keeping its screen column.
    fn move_cursor_by_rows(&mut self, forward: bool, rows: usize) {
        let (width, _) = self.last_viewport;
        let wrap = self.effective_wrap();
        let (doc, cursor) = self.document_and_cursor_mut();

        let position = doc.cursor_position(cursor);
        let cursor_global = cursor.position;
        let line_start = doc.line_start_offset(position.line);
        let local_char = cursor_global - line_start;
        let segments = crate::wrap::segments_for_line(doc, wrap, width, position.line);
        let cur_idx = crate::wrap::segment_index_for_char(&segments, local_char);
        let seg = segments[cur_idx];
        let local_visual = doc.visual_width_between(line_start + seg.start_char, cursor_global);
        let screen_col = crate::wrap::screen_column(&seg, local_visual);

        let (target_line, target_seg) = if forward {
            let anchor = crate::wrap::ScrollAnchor {
                line: position.line,
                sub: cur_idx,
            };
            let reached = crate::wrap::forward_rows(doc, wrap, width, anchor, rows + 1);
            match reached.last() {
                Some(row) => (row.logical_line, row.segment),
                None => (position.line, seg),
            }
        } else {
            let back =
                crate::wrap::backward_anchor(doc, wrap, width, position.line, cur_idx, rows + 1);
            let target_segments = crate::wrap::segments_for_line(doc, wrap, width, back.line);
            let idx = back.sub.min(target_segments.len() - 1);
            (back.line, target_segments[idx])
        };

        let target_local = crate::wrap::local_column(&target_seg, screen_col);
        let target_line_start = doc.line_start_offset(target_line);
        let from = target_line_start + target_seg.start_char;
        let to = target_line_start + target_seg.end_char;
        let offset = doc.char_offset_for_visual_column(from, to, target_local);
        doc.set_cursor(cursor, offset);
    }

    /// `Action::MoveUp`/`MoveDown` — com a quebra ligada
    /// (docs/decisions/0011-quebra-de-linha.md §4), anda por linha
    /// **visual**, não lógica (como `gj`/`gk` do Vim: o natural pra
    /// ler um parágrafo quebrado em várias linhas da tela). Sem
    /// quebra, cai no `Document::move_up`/`move_down` de sempre —
    /// idêntico ao comportamento de antes desta etapa.
    fn move_vertical_visual(&mut self, forward: bool) {
        let wrap = self.effective_wrap();
        let (width, _) = self.last_viewport;
        // Every cursor moves (docs/decisions/0018-multiple-selections.md §3).
        self.move_cursors(|doc, cursor| {
            if wrap {
                move_vertical_wrapped(doc, cursor, width, forward);
            } else if forward {
                doc.move_down(cursor);
            } else {
                doc.move_up(cursor);
            }
        });
    }

    fn open_prompt(&mut self, kind: PromptKind) {
        self.prompt = Some(Prompt {
            kind,
            input: String::new(),
            search_origin: None,
        });
    }

    /// Abre a paleta de comandos a partir do catálogo atual do keymap
    /// (`Machine::command_catalog`) — já com o keymap do usuário
    /// aplicado (ADR 0007), e as teclas já traduzidas pro layout
    /// físico em uso (docs/keys.md: "no ABNT2, ç e não ;"). A busca
    /// vazia inicial já ordena pelos mais usados recentemente, via
    /// `self.recent_commands`.
    fn open_command_palette(&mut self) {
        self.open_palette_for(PalettePurpose::Run);
    }

    fn open_palette_for(&mut self, purpose: PalettePurpose) {
        self.ensure_init_loaded();
        let catalog = self.modal.command_catalog(&self.catalog);
        self.palette = Some(Palette::new(purpose, catalog, &self.recent_commands));
    }

    /// `/`, docs/decisions/0014-linha-de-comando-direta.md — abre a
    /// linha de comando direta na echo area, sem tela cheia (ao
    /// contrário da paleta). Começa em `CommandLineMode::Name`, vazio.
    fn open_command_line(&mut self) {
        self.command_line = Some(CommandLine::new());
    }

    /// `Esc` fecha sem executar nada. No modo de busca (lista
    /// visível): `Up`/`Down` movem a seleção; `Tab` completa o nome
    /// selecionado e entra em modo de argumentos direto, se ele pedir
    /// algum; `Enter` executa o item selecionado; qualquer caractere
    /// normal entra na busca. No modo de argumentos (docs/decisions/
    /// 0013-linha-de-comando.md, sem lista): `Up`/`Down` navegam
    /// `command_line_history`; `Tab` completa o argumento pelo tipo
    /// (`complete_active_argument`); `Enter` valida e despacha
    /// (`execute_command_line_arguments`). Nunca chega à máquina modal
    /// enquanto a paleta está ativa, em nenhum dos dois modos (mesmo
    /// princípio de `handle_prompt_key`).
    fn handle_palette_key(&mut self, key: KeyEvent) {
        let in_arguments = matches!(
            self.palette.as_ref().map(Palette::mode),
            Some(PaletteMode::Arguments(_))
        );
        match key.code {
            KeyCode::Esc => self.palette = None,
            KeyCode::Up if in_arguments => self.recall_command_line_history(1),
            KeyCode::Down if in_arguments => self.recall_command_line_history(-1),
            KeyCode::Up => {
                if let Some(palette) = &mut self.palette {
                    palette.move_selection(-1);
                }
            }
            KeyCode::Down => {
                if let Some(palette) = &mut self.palette {
                    palette.move_selection(1);
                }
            }
            KeyCode::Tab => self.handle_palette_tab(),
            KeyCode::Enter if in_arguments => self.execute_command_line_arguments(),
            KeyCode::Enter => self.execute_palette_entry(),
            KeyCode::Backspace => {
                self.command_line_history_cursor = None;
                if let Some(palette) = &mut self.palette {
                    palette.backspace(&self.recent_commands);
                }
                self.update_command_line_search();
            }
            // "(" as the **first** character, with the palette still
            // empty, starts an Ashilla line (docs/decisions/
            // 0013-linha-de-comando.md §7): the palette closes and the
            // direct command line opens with `(` typed, where `Enter`
            // evaluates it. No
            // meio do nome ou de um argumento já em andamento, "("
            // é um caractere normal — cai no braço geral abaixo (ex.:
            // buscar "fn foo(" ou nomear um checkpoint "antes (v2)"
            // continuam funcionando).
            KeyCode::Char('(')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && self.palette.as_ref().is_some_and(|palette| {
                        palette.query.is_empty() && palette.purpose == PalettePurpose::Run
                    })
                    && !in_arguments =>
            {
                self.palette = None;
                let mut command_line = CommandLine::new();
                command_line.push_char('(');
                self.command_line = Some(command_line);
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.command_line_history_cursor = None;
                if let Some(palette) = &mut self.palette {
                    palette.push_char(c, &self.recent_commands);
                }
                self.sync_command_line_mode();
                self.update_command_line_search();
            }
            _ => {}
        }
        self.sync_command_line_search_origin();
        self.sync_command_line_replace_preview();
    }

    /// Mesmo papel de `handle_palette_key`, pra linha de comando
    /// direta (docs/decisions/0014-linha-de-comando-direta.md) — sem
    /// o braço de `(` à parte: `CommandLine::push_char` já decide os
    /// três sinais (`(`/`!`/`?`) sozinho, porque é ele quem sabe se
    /// `typed` está vazio (primeiro caractere da linha).
    fn handle_command_line_key(&mut self, key: KeyEvent) {
        let in_arguments = matches!(
            self.command_line.as_ref().map(CommandLine::mode),
            Some(CommandLineMode::Arguments(_))
        );
        match key.code {
            KeyCode::Esc => self.command_line = None,
            KeyCode::Up if in_arguments => self.recall_command_line_history(1),
            KeyCode::Down if in_arguments => self.recall_command_line_history(-1),
            KeyCode::Tab => self.handle_command_line_tab(),
            KeyCode::Enter if in_arguments => self.execute_command_line_arguments(),
            KeyCode::Enter
                if matches!(
                    self.command_line.as_ref().map(CommandLine::mode),
                    Some(CommandLineMode::Ashilla(_))
                ) =>
            {
                self.execute_command_line_ashilla()
            }
            KeyCode::Enter => self.execute_command_line_name(),
            KeyCode::Backspace => {
                self.command_line_history_cursor = None;
                if let Some(command_line) = &mut self.command_line {
                    command_line.backspace();
                }
                self.update_command_line_search();
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.command_line_history_cursor = None;
                self.push_command_line_char(c);
                self.sync_direct_command_line_mode();
                self.update_command_line_search();
            }
            _ => {}
        }
        self.sync_command_line_search_origin();
        self.sync_command_line_replace_preview();
    }

    /// Types a character on the direct command line and, when it has
    /// just chosen shell (`!`) or AI (`?`) as the first character
    /// (`CommandLine::push_char`), shows their fixed notice once: the
    /// next key doesn't, since the text after the sign is no longer
    /// empty. `(` needs no notice: `Enter` evaluates the line.
    fn push_command_line_char(&mut self, c: char) {
        let Some(command_line) = &mut self.command_line else {
            return;
        };
        command_line.push_char(c);
        let key = match command_line.mode() {
            CommandLineMode::Shell(text) if text.is_empty() => {
                Some("command-line-shell-not-implemented")
            }
            CommandLineMode::Ai(text) if text.is_empty() => Some("command-line-ai-not-implemented"),
            _ => None,
        };
        if let Some(key) = key {
            self.say(Said::Error, self.catalog.get(key));
        }
    }

    /// O `CommandArgs` do modo de argumentos ativo — da paleta ou da
    /// linha de comando direta, nunca as duas ao mesmo tempo. Ponto
    /// único de leitura pra toda lógica compartilhada entre os dois
    /// hosts (assinatura, validação, busca incremental).
    fn active_arguments(&self) -> Option<&CommandArgs> {
        self.palette
            .as_ref()
            .and_then(Palette::arguments)
            .or_else(|| self.command_line.as_ref().and_then(CommandLine::arguments))
    }

    /// A versão mutável de `active_arguments` — pra completar (`Tab`)
    /// e recuperar do histórico (`Up`/`Down`), que mudam o argumento
    /// sem trocar de modo.
    fn active_arguments_mut(&mut self) -> Option<&mut CommandArgs> {
        if let Some(palette) = &mut self.palette
            && let Some(args) = palette.arguments_mut()
        {
            return Some(args);
        }
        self.command_line
            .as_mut()
            .and_then(CommandLine::arguments_mut)
    }

    /// Se `text` (até o primeiro espaço, depois de resolver um
    /// eventual apelido) bate com um nome que tem assinatura
    /// (`command_line_spec`), entra em modo de argumentos — o resto
    /// de `text`, se houver, vira o argumento inicial. Compartilhado
    /// por `sync_command_line_mode` (paleta) e
    /// `sync_direct_command_line_mode` (linha de comando direta) —
    /// a única diferença entre os dois hosts é de onde `text` vem.
    fn try_enter_arguments_from_text(&mut self, text: &str) -> bool {
        let Some((typed_name, rest)) = text.split_once(' ') else {
            return false;
        };
        let real_name = self.modal.resolve_command_alias(typed_name).to_string();
        if command_line_spec(&real_name).is_none() {
            return false;
        }
        self.enter_command_line_arguments(real_name, rest.to_string());
        true
    }

    /// Depois de toda tecla que muda `palette.query` no modo de
    /// busca: ver `try_enter_arguments_from_text`. Sem espaço nenhum
    /// ainda, ou nome que não bate com nada conhecido, não faz nada
    /// (continua no modo de busca normal).
    fn sync_command_line_mode(&mut self) {
        let Some(palette) = &self.palette else { return };
        if !matches!(palette.mode(), PaletteMode::Search)
            || palette.purpose == PalettePurpose::Explain
        {
            return;
        }
        let query = palette.query.clone();
        self.try_enter_arguments_from_text(&query);
    }

    /// Mesma ideia de `sync_command_line_mode`, pro modo `Name` da
    /// linha de comando direta.
    fn sync_direct_command_line_mode(&mut self) {
        let Some(command_line) = &self.command_line else {
            return;
        };
        let Some(typed) = command_line.typed() else {
            return;
        };
        let typed = typed.to_string();
        self.try_enter_arguments_from_text(&typed);
    }

    /// Entra em modo de argumentos — ponto único (também usado por
    /// `try_enter_arguments_from_text`, `handle_palette_tab`,
    /// `handle_command_line_tab` e `recall_command_line_history`) pra
    /// zerar o cursor de histórico de uma navegação anterior, que só
    /// `recall_command_line_history` deve preservar entre teclas.
    /// Escreve em qualquer host que esteja ativo — no máximo um dos
    /// dois (`palette`/`command_line`) é `Some` por vez.
    fn enter_command_line_arguments(&mut self, command_name: String, arg_input: String) {
        if let Some(palette) = &mut self.palette {
            palette.enter_arguments(command_name.clone(), arg_input.clone());
        }
        if let Some(command_line) = &mut self.command_line {
            command_line.enter_arguments(command_name, arg_input);
        }
        self.command_line_history_cursor = None;
    }

    /// `Tab`: no modo de busca, completa o nome **selecionado** (nome
    /// real, nunca o apelido que eventualmente trouxe esta entrada
    /// pra lista — `palette.selected_entry().name`) e já entra em
    /// modo de argumentos, sem precisar terminar de digitar o nome
    /// nem apertar espaço — só quando esse nome pede argumento
    /// (`command_line_spec`); senão não faz nada. No modo de
    /// argumentos, completa o valor digitado pelo tipo
    /// (`complete_active_argument`).
    fn handle_palette_tab(&mut self) {
        let Some(palette) = &self.palette else { return };
        match palette.mode() {
            PaletteMode::Search if palette.purpose == PalettePurpose::Explain => {}
            PaletteMode::Search => {
                let Some(entry) = palette.selected_entry() else {
                    return;
                };
                let name = entry.name.clone();
                if command_line_spec(&name).is_none() {
                    return;
                }
                self.enter_command_line_arguments(name, String::new());
            }
            PaletteMode::Arguments(_) => self.complete_active_argument(),
        }
    }

    /// `Tab` na linha de comando direta: no modo `Name`, completa o
    /// texto digitado por prefixo contra o catálogo
    /// (`CommandLine::complete_name`) — se isso resolveu pra um nome
    /// exato que pede argumento, já entra em modo de argumentos
    /// direto, mesma UX de `handle_palette_tab`. No modo de
    /// argumentos, completa pelo tipo (`complete_active_argument`,
    /// compartilhado com a paleta). Nos três sinais (Ashilla/shell/IA),
    /// não faz nada — não há nada pra completar.
    fn handle_command_line_tab(&mut self) {
        let Some(command_line) = &self.command_line else {
            return;
        };
        match command_line.mode() {
            CommandLineMode::Name { .. } => {
                self.ensure_init_loaded();
                let catalog = self.modal.command_catalog(&self.catalog);
                if let Some(command_line) = &mut self.command_line {
                    command_line.complete_name(&catalog);
                }
                let Some(typed) = self.command_line.as_ref().and_then(CommandLine::typed) else {
                    return;
                };
                let real_name = self.modal.resolve_command_alias(typed).to_string();
                if command_line_spec(&real_name).is_some() {
                    self.enter_command_line_arguments(real_name, String::new());
                }
            }
            CommandLineMode::Arguments(_) => self.complete_active_argument(),
            CommandLineMode::Ashilla(_) | CommandLineMode::Shell(_) | CommandLineMode::Ai(_) => {}
        }
    }

    /// Completa o argumento ativo (paleta ou linha de comando direta)
    /// pelo `ArgKind` do comando — só `Checkpoint` tem fonte de
    /// completar nesta etapa; as outras (`Number`/`FreeText`) não
    /// fazem nada (`CommandArgs::complete` já sabe disso, mas evita
    /// ler o histórico de checkpoints do disco sem necessidade).
    fn complete_active_argument(&mut self) {
        if !self
            .active_arguments()
            .is_some_and(CommandArgs::needs_checkpoint_candidates)
        {
            return;
        }
        let checkpoint_names = self.checkpoint_names();
        if let Some(args) = self.active_arguments_mut() {
            args.complete(&checkpoint_names);
        }
    }

    /// Os nomes de todo checkpoint do projeto — fonte de completar de
    /// `ArgKind::Checkpoint` (`complete_active_argument`). Vazio sem
    /// projeto ligado.
    fn checkpoint_names(&self) -> Vec<String> {
        let Some(history_dir) = self.history_dir() else {
            return Vec::new();
        };
        let checkpoints = ae_history::list_checkpoints(&history_dir).unwrap_or_default();
        checkpoints
            .iter()
            .map(|checkpoint| checkpoint_title(&self.catalog, checkpoint, &checkpoints))
            .collect()
    }

    /// `Up`/`Down` no modo de argumentos (paleta ou linha de comando
    /// direta): navega `command_line_history` (mais recente no
    /// índice 0) — `delta` positivo vai pra uma linha mais antiga
    /// (índice maior), negativo pra uma mais recente. Sem navegação
    /// em andamento (`command_line_history_cursor` em `None`), só
    /// `delta` positivo começa, na linha mais recente (índice 0) — a
    /// tecla "mais nova" não faz nada quando já se está editando, não
    /// navegando.
    fn recall_command_line_history(&mut self, delta: isize) {
        let len = self.command_line_history.len();
        if len == 0 {
            return;
        }
        let next = match self.command_line_history_cursor {
            None if delta > 0 => 0,
            None => return,
            Some(current) => {
                let candidate = current as isize + delta;
                if candidate < 0 || candidate as usize >= len {
                    return;
                }
                candidate as usize
            }
        };
        let line = self.command_line_history[next].clone();
        let (name, arg_input) = line.split_once(' ').unwrap_or((line.as_str(), ""));
        let (name, arg_input) = (name.to_string(), arg_input.to_string());
        if let Some(args) = self.active_arguments_mut() {
            args.set(name, arg_input);
        }
        self.command_line_history_cursor = Some(next);
    }

    /// Mantém `command_line_search_origin` em `Some` só enquanto o
    /// modo de argumentos ativo (paleta ou linha de comando direta) é
    /// pro comando "search" — lazy: só define na primeira vez que o
    /// modo bate (pra guardar a posição real do cursor no instante em
    /// que "search" foi selecionado, nunca recalculada depois, igual
    /// `Action::PromptSearch` já fazia com `Prompt::search_origin`).
    /// Chamado ao fim de todo `handle_palette_key`/
    /// `handle_command_line_key`, então nunca fica desatualizado por
    /// uma tecla que mudou o modo sem passar por um dos métodos que
    /// já cuidam disso.
    fn sync_command_line_search_origin(&mut self) {
        let is_search = self.active_arguments().map(CommandArgs::command_name) == Some("search");
        if !is_search {
            self.command_line_search_origin = None;
        } else if self.command_line_search_origin.is_none() {
            self.command_line_search_origin = Some(self.cursor().position);
        }
    }

    /// A busca incremental da linha de comando — mesma lógica de
    /// `update_incremental_search`, só que a partir do argumento ativo
    /// (`active_arguments`) em vez de `self.prompt`. Sem efeito fora
    /// do modo de argumentos pro comando "search", ou antes de
    /// `command_line_search_origin` existir.
    fn update_command_line_search(&mut self) {
        let Some(args) = self.active_arguments() else {
            return;
        };
        if args.command_name() != "search" {
            return;
        }
        let query = args.arg_input().to_string();
        let Some(origin) = self.command_line_search_origin else {
            return;
        };
        if let Some(pos) = self.document().find_from(origin, &query) {
            let (doc, cursor) = self.document_and_cursor_mut();
            doc.set_cursor(cursor, pos);
        }
    }

    /// `Enter` no modo de argumentos (paleta ou linha de comando
    /// direta): valida pelo `ArgKind` (`CommandArgs::validation_error`
    /// — só `Number`, `goto-line`, tem validação própria, porque é a
    /// única cuja falha não deveria fechar a UI; item 1 da ADR 0013:
    /// "um erro de argumento aparece ali mesmo, sem fechar").
    /// `FreeText`/`Checkpoint` sempre despacham (a recusa de nome
    /// vazio em `checkpoint_new`, por exemplo, já existe no comando
    /// em si). Despacha pro mesmo método que `confirm_prompt` já usa
    /// pra cada `PromptKind` — nunca o `ae_commands::Registry` (ADR
    /// 0009). Grava `"{nome_real} {argumento}"` em
    /// `command_line_history`.
    fn execute_command_line_arguments(&mut self) {
        let Some(args) = self.active_arguments().cloned() else {
            return;
        };
        if command_line_spec(args.command_name()).is_none() {
            self.palette = None;
            self.command_line = None;
            return;
        }
        if let Some(message) = args.validation_error(&self.catalog) {
            self.say(Said::Error, message);
            return;
        }
        if args.command_name() == "replace" {
            self.execute_replace_line(&args);
            return;
        }

        self.palette = None;
        self.command_line = None;
        self.remember_recent_command(args.command_name().to_string());
        self.remember_command_line(args.history_line());
        match args.command_name() {
            "goto-line" => self.goto_line(args.arg_input()),
            "checkpoint-new" => self.checkpoint_new(args.arg_input()),
            "checkpoint-restore" => self.restore_checkpoint(args.arg_input()),
            "do-not-disturb" => self.do_not_disturb(args.arg_input()),
            // já atualizado incrementalmente, tecla a tecla, por
            // `update_command_line_search` — `Enter` só confirma a
            // posição onde o cursor já está.
            "search" => self.remember_search(args.arg_input()),
            _ => {}
        }
    }

    /// `Enter` no modo `Name` da linha de comando direta (nunca
    /// acontece na paleta, que sempre tem uma seleção pra
    /// `execute_palette_entry` despachar) — docs/decisions/0014-
    /// linha-de-comando-direta.md, item 4: um nome exato **com**
    /// `ArgSpec` entra em modo de argumentos (nunca abre o prompt
    /// antigo, mesmo sem o espaço digitado); um nome exato **sem**
    /// `ArgSpec` despacha direto, igual a selecionar esse nome na
    /// paleta sem argumento (`execute_catalog_command`); um nome que
    /// não bate com nada mostra erro, sem fechar.
    /// `>(` and `Enter`: evaluates the line in your session's Ashilla
    /// engine (`crate::ashilla_host::Session`). The value goes to the
    /// echo area, or to `*ashilla*` when it doesn't fit there; a
    /// failure is a message, and never stops ae.
    fn execute_command_line_ashilla(&mut self) {
        let Some(CommandLineMode::Ashilla(text)) =
            self.command_line.as_ref().map(CommandLine::mode)
        else {
            return;
        };
        let source = format!("({text}");
        self.command_line = None;
        let outcome = self.evaluate_ashilla(&source);
        self.show_ashilla_outcome(outcome);
    }

    /// `*scratch*`: a buffer to try Ashilla in, where `,` evaluates.
    /// Not a file; it lives as long as ae, like Emacs's.
    fn open_scratch(&mut self) {
        let index = self.scratch_index_or_create();
        self.open_buffer(self.buffers[index].uid);
    }

    /// *scratch*'s index, creating it when it isn't open: empty but for
    /// one comment line, the cursor on the line after it.
    fn scratch_index_or_create(&mut self) -> usize {
        if let Some(index) = self
            .buffers
            .iter()
            .position(|b| b.special.as_deref() == Some(SCRATCH))
        {
            return index;
        }
        let mut document = Document::empty();
        let mut cursor = ae_text::Cursor::at_start();
        let intro = format!("{}\n", self.catalog.get("scratch-intro"));
        document.replace_all(&mut cursor, &intro);
        let mut buffer = Buffer::new_special(document, SCRATCH);
        buffer.read_only = false;
        let mut end = ae_text::Cursor::at_start();
        end.position = buffer.document.len_chars();
        buffer.last_cursor = end;
        self.buffers.push(buffer);
        self.buffers.len() - 1
    }

    /// At startup, like Emacs: *scratch* is there from the start, in
    /// the buffer list, behind whatever ae opened on. The
    /// `scratch_at_start` option turns it off.
    pub fn start_with_scratch(&mut self) {
        if self.config.scratch_at_start {
            self.scratch_index_or_create();
        }
    }

    /// Whether `,` evaluates in the active buffer: a `.ashl` file, or
    /// `*scratch*`. Anywhere else a comma means nothing yet.
    fn active_buffer_is_ashilla(&self) -> bool {
        let buffer = &self.buffers[self.active_buffer_index()];
        buffer.special.as_deref() == Some(SCRATCH)
            || buffer
                .document
                .path()
                .and_then(Path::extension)
                .is_some_and(|extension| extension == "ashl")
    }

    /// `, ,`, `, a`, and `,` on a selection: evaluates part of the
    /// buffer in your session's engine, as the `>(` line does, and
    /// shows the value at the end of the line where it ends.
    fn evaluate_in_buffer(&mut self, what: EvaluateWhat) {
        if !self.active_buffer_is_ashilla() {
            self.say(Said::Error, self.catalog.get("ashilla-not-here"));
            return;
        }
        let document = self.document();
        let source = document.full_text();
        let cursor = self.cursors().primary();
        let range = match what {
            EvaluateWhat::Buffer => Some((0, source.len())),
            EvaluateWhat::Selection => document
                .selection_range(&cursor)
                .map(|(from, to)| (document.char_to_byte(from), document.char_to_byte(to))),
            EvaluateWhat::Expression => {
                let at = document.char_to_byte(cursor.position);
                ashilla::locate::expression_at(&source, at)
            }
        };
        let Some((from, to)) = range.filter(|(from, to)| !source[*from..*to].trim().is_empty())
        else {
            self.say(Said::Error, self.catalog.get("ashilla-nothing-at-cursor"));
            return;
        };
        let end_line = document.char_to_line(
            source[..from + source[from..to].trim_end().len()]
                .chars()
                .count()
                .saturating_sub(1),
        );
        let uid = self.buffers[self.active_buffer_index()].uid;
        let outcome = self.evaluate_ashilla(&source[from..to]);
        self.evaluated = None;
        if let crate::ashilla_host::Outcome::Value(value) = &outcome
            && *value != ashilla::Data::Unspecified
            && let Some(buffer) = self.buffers.iter().find(|b| b.uid == uid)
        {
            self.evaluated = Some(EvaluatedNote {
                buffer: uid,
                revision: buffer.document.revision(),
                line: end_line.min(buffer.document.len_lines().saturating_sub(1)),
                value: value.to_string(),
            });
        }
        self.show_ashilla_outcome(outcome);
    }

    /// What `,` evaluated, for the line `line` of the buffer in
    /// `window_id`: the text to draw dimmed after it. Gone once the
    /// buffer is edited.
    pub fn evaluated_note_for(
        &self,
        window_id: crate::window::WindowId,
        line: usize,
    ) -> Option<&str> {
        let note = self.evaluated.as_ref()?;
        let buffer = &self.buffers[self.buffer_index_for(window_id)];
        (note.buffer == buffer.uid
            && note.line == line
            && note.revision == buffer.document.revision())
        .then_some(note.value.as_str())
    }

    fn show_ashilla_outcome(&mut self, outcome: crate::ashilla_host::Outcome) {
        match outcome {
            crate::ashilla_host::Outcome::Value(value) => self.show_ashilla_value(&value),
            crate::ashilla_host::Outcome::Failed(message) => {
                self.say(
                    Said::Error,
                    tr!(self.catalog, "ashilla-failed", "error" => message),
                );
            }
            crate::ashilla_host::Outcome::Bug(message) => {
                tracing::error!(error = %message, "a bug in the Ashilla VM");
                self.say(
                    Said::Error,
                    tr!(self.catalog, "ashilla-bug", "error" => message),
                );
            }
        }
    }

    /// Runs `source` in the session engine, with ae's buffers lent to
    /// Ashilla's host for the call, and enters what it edited into the
    /// history.
    fn evaluate_ashilla(&mut self, source: &str) -> crate::ashilla_host::Outcome {
        let (lent, active) = self.lend_to_ashilla();
        let (outcome, lent) = self.ashilla.eval(source, lent, active);
        self.take_back_from_ashilla(lent, None);
        outcome
    }

    /// ae's buffers and the active window's cursors, lent to Ashilla's
    /// host for one call, and the active buffer's id.
    fn lend_to_ashilla(&mut self) -> (crate::ashilla_host::Lent, u64) {
        let active = self.buffers[self.active_buffer_index()].uid.raw();
        let cursors = self.cursors().clone();
        let lent = crate::ashilla_host::Lent {
            buffers: std::mem::take(&mut self.buffers),
            project_root: self.project_root().map(Path::to_path_buf),
            history_dir: self.history_dir(),
            applied: Vec::new(),
            shown: Vec::new(),
            selections: Some(crate::ashilla_host::Active {
                buffer: active,
                cursors,
            }),
        };
        (lent, active)
    }

    /// Takes back what `lend_to_ashilla` lent: the buffers, the active
    /// window's cursors where the call left them, and its edits, into
    /// the history. `journal_as` names the command a key ran, with
    /// whether it ran at several cursors, for its edits to the active
    /// buffer to be journaled as that command's.
    fn take_back_from_ashilla(
        &mut self,
        lent: crate::ashilla_host::Lent,
        journal_as: Option<(&str, bool)>,
    ) {
        self.buffers = lent.buffers;
        let edited_active = lent
            .applied
            .iter()
            .any(|edit| Some(edit.buffer) == lent.selections.as_ref().map(|a| a.buffer));
        if let Some(active) = lent.selections {
            *self.document_and_cursors_mut().1 = active.cursors;
        }
        if edited_active
            && journal_as.is_none()
            && !self.cursors().is_multi()
            && let Some(window) = self.windows.get_mut(self.active_window)
        {
            window.session_group = None;
        }
        self.enter_ashilla_edits(lent.applied, journal_as);
        for shown in lent.shown {
            let index = self.special_buffer(&shown.name, &shown.text);
            self.buffers[index].owner = Some(shown.owner);
            self.open_buffer(self.buffers[index].uid);
        }
    }

    /// Each edit an Ashilla call made, as any other edit: windows
    /// follow it, undo knows its author, the journal records it.
    fn enter_ashilla_edits(
        &mut self,
        applied: Vec<crate::ashilla_host::Applied>,
        journal_as: Option<(&str, bool)>,
    ) {
        let active = self.active_buffer_index();
        for edit in applied {
            let Some(index) = self.buffers.iter().position(|b| b.uid.raw() == edit.buffer) else {
                continue;
            };
            // The active window's cursors already came back where the
            // call left them.
            let skip = (index == active).then_some(self.active_window);
            self.propagate_changes(index, &edit.changes, skip);
            if edit.author != Author::User {
                let buffer = &mut self.buffers[index];
                let revision = buffer.document.undo_revision();
                buffer.undo_authors.insert(revision, edit.author.clone());
            }
            match journal_as {
                Some((command, true)) if index == active && edit.author == Author::User => {
                    self.journal_session(command, edit.changes);
                }
                Some((command, false)) if index == active && edit.author == Author::User => {
                    self.journal_changes(command, edit.changes);
                }
                _ => {
                    let file = history_key(&self.buffers[index].document);
                    self.journal_group_by(edit.author, file, "ashilla", edit.changes);
                }
            }
        }
    }

    /// The official package that provides the command `name`, if one
    /// does (docs/ashilla.md, "Packages").
    fn official_package_for(&self, name: &str) -> Option<crate::packages::Official> {
        self.official_packages
            .iter()
            .find(|official| official.manifest.commands.iter().any(|c| c == name))
            .cloned()
    }

    /// Runs the command `name` of an official package, as a key ran it:
    /// loaded on first use, its edits yours and journaled as `name`, the
    /// string it returns its message.
    fn run_package_command(&mut self, official: &crate::packages::Official, name: &str) {
        let was_multi = self.cursors().is_multi();
        let language = self.catalog.language().to_string();
        let (lent, active) = self.lend_to_ashilla();
        let (outcome, mut lent) = self
            .ashilla
            .run_package(official, name, &language, lent, active);
        for edit in &mut lent.applied {
            edit.author = Author::User;
        }
        self.take_back_from_ashilla(lent, Some((name, was_multi)));
        self.show_command_outcome(outcome);
    }

    fn show_ashilla_value(&mut self, value: &ashilla::Data) {
        if *value == ashilla::Data::Unspecified {
            return;
        }
        let written = value.to_string();
        let width = match self.last_window_area.width {
            0 => 80,
            w => w as usize,
        };
        let multi_line = matches!(value, ashilla::Data::Str(s) if s.contains('\n'));
        if !multi_line && unicode_width::UnicodeWidthStr::width(written.as_str()) <= width {
            self.say(Said::Note, written);
            return;
        }
        let text = match value {
            ashilla::Data::Str(s) => s.clone(),
            _ => written,
        };
        self.open_special_buffer(ASHILLA, &text);
        self.say(Said::Note, tr!(self.catalog, "ashilla-value-in-buffer"));
    }

    fn execute_command_line_name(&mut self) {
        let Some(command_line) = &self.command_line else {
            return;
        };
        let Some(typed) = command_line.typed() else {
            return;
        };
        let typed = typed.trim().to_string();
        if typed.is_empty() {
            return;
        }
        self.ensure_init_loaded();
        let real_name = self.modal.resolve_command_alias(&typed).to_string();
        if asks_for_arguments(&real_name) {
            self.enter_command_line_arguments(real_name, String::new());
            return;
        }
        let catalog = self.modal.command_catalog(&self.catalog);
        if !catalog.iter().any(|entry| entry.name == real_name) {
            self.say(
                Said::Error,
                tr!(self.catalog, "command-line-unknown-command", "typed" => typed.clone()),
            );
            if let Some(said) = &mut self.status_message {
                said.name = Some(typed);
            }
            return;
        }
        self.command_line = None;
        self.execute_catalog_command(&real_name);
    }

    /// A assinatura do comando ativo no modo de argumentos — "{nome}:
    /// {tipo legível}" de cada `ArgSpec`, pra `ui::draw_palette`/
    /// `ui::echo_area_lines` desenharem (docs/decisions/0013-linha-de-
    /// comando.md, item 1: "a echo area mostra a assinatura"). `None`
    /// fora do modo de argumentos.
    pub(crate) fn command_line_signature(&self) -> Option<String> {
        self.active_arguments()?.signature(&self.catalog)
    }

    /// Despacha um comando do catálogo **pelo nome**, sem precisar de
    /// nenhuma seleção numa lista — a mesma lógica que
    /// `execute_palette_entry` já tinha (replicar a tecla, se houver;
    /// senão despachar via `CommandTarget`), extraída pra servir
    /// também a linha de comando direta (`execute_command_line_name`,
    /// docs/decisions/0014-linha-de-comando-direta.md). Devolve
    /// `false` se `name` não é um nome do catálogo atual — quem chama
    /// já resolveu qualquer apelido antes.
    fn execute_catalog_command(&mut self, name: &str) -> bool {
        let catalog = self.modal.command_catalog(&self.catalog);
        let Some(entry) = catalog.into_iter().find(|entry| entry.name == name) else {
            return false;
        };
        let keys = entry.keys;
        let ctrl = entry.ctrl;
        let target = entry.target;
        self.remember_recent_command(entry.name);

        // In Insert the keys are text: `Alt+*` opens the palette there.
        if !keys.is_empty() && self.modal.state() != ModalState::Insert {
            for (i, key) in keys.into_iter().enumerate() {
                self.handle_key(synthesize_key_event(key, ctrl && i == 0));
            }
            return true;
        }

        let Some(target) = target else {
            return true;
        };
        match target {
            ae_keys::CommandTarget::Modal(binding) => {
                for action in self.modal.dispatch(binding) {
                    self.apply_action(action);
                }
            }
            ae_keys::CommandTarget::System(action) => self.dispatch_system_action(action),
            ae_keys::CommandTarget::Host(name) => self.run_user_command(&name),
        }
        true
    }

    /// Where `init.ashl` lives: next to `config.toml`, in the user's
    /// configuration directory. Never in a project: a project can't
    /// run code in ae.
    fn init_path(&self) -> Option<PathBuf> {
        let dir = self.config_paths.as_ref()?.user_dir.as_ref()?;
        Some(dir.join("init.ashl"))
    }

    /// Loads `init.ashl` the first time something needs its commands:
    /// the palette, `? Space`, or a name on the command line. Its
    /// errors are an alarm, since you asked for something else; ae runs
    /// on without its commands.
    fn ensure_init_loaded(&mut self) {
        if self.init_looked_for {
            return;
        }
        self.init_looked_for = true;
        if let Err(error) = self.load_init() {
            self.notify(Notice::error(notify::INIT, error).about(notify::INIT));
        }
    }

    /// (Re)loads `init.ashl` and registers its commands. What went wrong
    /// if it failed; `Ok` if it loaded, or there is none.
    fn load_init(&mut self) -> Result<(), String> {
        let Some(path) = self.init_path() else {
            return Ok(());
        };
        let source = match std::fs::read_to_string(&path) {
            Ok(source) => source,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(format!("{}: {err}", path.display())),
        };
        let project_root = self.project_root().map(Path::to_path_buf);
        let result = self.ashilla.load_init(&source, project_root.as_deref());
        self.register_user_commands();
        result.map(|_| ()).map_err(|error| error.to_string())
    }

    /// The commands `init.ashl` defined, into the catalog: the palette,
    /// the command line and `? Space` find them there.
    fn register_user_commands(&mut self) {
        let commands = self
            .ashilla
            .commands()
            .iter()
            .map(|command| ae_keys::HostCommand {
                name: command.name.clone(),
                description: command.description.clone(),
                group: USER_COMMANDS_GROUP.to_string(),
            })
            .collect();
        self.modal.set_host_commands(commands);
    }

    /// Runs a command `init.ashl` defined, as `>(` runs a line: ae's
    /// buffers lent for the call, its edits entered into the history.
    fn run_user_command(&mut self, name: &str) {
        let (lent, active) = self.lend_to_ashilla();
        let (outcome, lent) = self.ashilla.run_command(name, lent, active);
        self.take_back_from_ashilla(lent, None);
        if matches!(outcome, crate::ashilla_host::Outcome::Bug(_)) {
            self.register_user_commands();
        }
        self.show_command_outcome(outcome);
    }

    /// What a command from `init.ashl` or a package says when it ends:
    /// a string it returns is its message, on purpose; any other value
    /// (a number, a list, the version `buffer-edit` returns) says
    /// nothing. An error says what went wrong, as on the `>(` line.
    fn show_command_outcome(&mut self, outcome: crate::ashilla_host::Outcome) {
        match outcome {
            crate::ashilla_host::Outcome::Value(ashilla::Data::Str(message)) => {
                self.show_command_message(message);
            }
            crate::ashilla_host::Outcome::Value(_) => {}
            outcome => self.show_ashilla_outcome(outcome),
        }
    }

    /// A command's message, in the echo area, or in `*ashilla*` when it
    /// has several lines or doesn't fit.
    fn show_command_message(&mut self, message: String) {
        let width = match self.last_window_area.width {
            0 => 80,
            w => w as usize,
        };
        if !message.contains('\n')
            && unicode_width::UnicodeWidthStr::width(message.as_str()) <= width
        {
            self.say(Said::Note, message);
            return;
        }
        self.open_special_buffer(ASHILLA, &message);
        self.say(Said::Note, tr!(self.catalog, "ashilla-value-in-buffer"));
    }

    /// `Enter` na paleta, no modo de busca: fecha a sobreposição e
    /// despacha o item selecionado por nome (`execute_catalog_command`
    /// — "executar pela paleta faz exatamente o mesmo que a tecla",
    /// docs/keys.md, incluindo abrir um prompt se o comando pedir
    /// algo via tecla composta, ou armar um verbo/unidade pendente).
    /// Sem nada selecionado (lista vazia), só fecha, sem marcar nada
    /// como usado.
    fn execute_palette_entry(&mut self) {
        let Some(name) = self
            .palette
            .as_ref()
            .and_then(Palette::selected_entry)
            .map(|entry| entry.name.clone())
        else {
            self.palette = None;
            return;
        };
        let purpose = self.palette.take().map(|palette| palette.purpose);
        match purpose {
            Some(PalettePurpose::Explain) => self.explain_command(&name),
            _ => {
                self.execute_catalog_command(&name);
            }
        }
    }

    pub(crate) fn answer(&self) -> Option<&[AnswerPart]> {
        self.answer.as_deref()
    }

    /// Shows an answer: in the echo area, until the next key, or in
    /// `*answer*` when it would take more than [`ANSWER_LINES`] there.
    fn show_answer(&mut self, parts: Vec<AnswerPart>) {
        let screen = match self.last_window_area.width {
            0 => 80,
            width => usize::from(width),
        };
        let screen = screen.saturating_sub(crate::echo::INDENT.len());
        if crate::ui::answer_lines(&self.theme, &parts, screen).len() <= ANSWER_LINES {
            self.answer = Some(parts);
            return;
        }
        // One part to a line, wrapped to the window it will open under,
        // less the line numbers.
        let under = self.window_to_split();
        let window = self
            .arrangement
            .tiled_rects(self.last_window_area)
            .into_iter()
            .find(|(id, _)| *id == under)
            .map_or(screen, |(_, rect)| usize::from(rect.width));
        let width = window.saturating_sub(4).max(10);
        let mut text = String::new();
        for part in &parts {
            for line in crate::ui::answer_lines(&self.theme, std::slice::from_ref(part), width) {
                text.push_str(&line.to_string());
                text.push('\n');
            }
        }
        self.open_special_buffer(ANSWER, &text);
    }

    /// `? <keys>`, once they resolve: what they do together, then what
    /// each one means, as the key system tells it.
    fn show_explanation(&mut self) {
        let Some(explanation) = self.modal.explanation(&self.catalog) else {
            return;
        };
        let label = |key: &ae_keys::ExplainedKey| crate::ui::key_text(key.key, key.ctrl);
        let keys: Vec<String> = explanation.keys.iter().map(label).collect();
        let mut parts = vec![AnswerPart {
            keys: keys.join(" "),
            text: explanation
                .does
                .unwrap_or_else(|| tr!(self.catalog, "explain-nothing")),
        }];
        parts.extend(explanation.keys.iter().filter_map(|key| {
            Some(AnswerPart {
                keys: label(key),
                text: key.meaning.clone()?,
            })
        }));
        // One key that does just what it means is said once.
        if let [whole, only] = parts.as_slice()
            && whole == only
        {
            parts.pop();
        }
        self.show_answer(parts);
    }

    /// `? Space`, with a command chosen: its description, every way to
    /// reach it, and the effect it declares.
    fn explain_command(&mut self, name: &str) {
        let catalog = self.modal.command_catalog(&self.catalog);
        let Some(entry) = catalog.into_iter().find(|entry| entry.name == name) else {
            return;
        };
        let Some(target) = &entry.target else {
            return;
        };
        let mut reached: Vec<String> = self
            .modal
            .shortcuts_of(name)
            .into_iter()
            .map(|(keys, ctrl)| crate::ui::keys_text(&keys, ctrl))
            .collect();
        reached.push(format!(">{name}"));
        let effects = match target {
            ae_keys::CommandTarget::Host(name) => self
                .ashilla
                .command(name)
                .map(|command| {
                    command
                        .effects
                        .iter()
                        .map(|effect| crate::ashilla_host::ae_effect(*effect))
                        .collect()
                })
                .unwrap_or_default(),
            target => vec![crate::command_effects::effect_of(target)],
        };
        let effects = if effects.is_empty() {
            vec![ae_commands::Effect::Pure]
        } else {
            effects
        };
        let effect = effects
            .into_iter()
            .map(|effect| {
                self.catalog
                    .get(crate::command_effects::catalog_key(effect))
            })
            .collect::<Vec<_>>()
            .join(", ");
        let text = |text: String| AnswerPart {
            keys: String::new(),
            text,
        };
        let mut parts = vec![text(format!("{name}: {}", entry.description))];
        parts.extend(reached.into_iter().map(|keys| AnswerPart {
            keys,
            text: String::new(),
        }));
        parts.push(text(
            tr!(self.catalog, "explain-effect", "effect" => effect),
        ));
        self.show_answer(parts);
    }

    /// `? ?`, `F1`, `>help`: the key system's manual, read-only.
    fn open_help(&mut self) {
        let Some(manual) = self.modal.manual().map(str::to_string) else {
            self.say(Said::Error, tr!(self.catalog, "help-not-available"));
            return;
        };
        self.open_special_buffer(HELP, &manual);
        // Prose, whatever the `wrap` option says of code.
        if let Some(help) = self
            .buffers
            .iter_mut()
            .find(|b| b.special.as_deref() == Some(HELP))
        {
            help.wrap_override.get_or_insert(true);
        }
    }

    /// Mais recente primeiro, sem repetir — um comando já na lista é
    /// movido pro início, não duplicado.
    fn remember_recent_command(&mut self, name: String) {
        self.recent_commands.retain(|existing| existing != &name);
        self.recent_commands.insert(0, name);
        self.recent_commands.truncate(RECENT_COMMANDS_LIMIT);
    }

    /// Um verbo agindo sobre um objeto (docs/keys.md §4.3). `d a`/`x a`
    /// (apagar/recortar o arquivo inteiro) pedem confirmação antes de
    /// executar — a mesma combinação repetida confirma.
    fn apply_verb_object(&mut self, verb: Verb, object: Object) {
        if object == Object::WholeBuffer && matches!(verb, Verb::Delete | Verb::Cut) {
            if self.whole_buffer_confirm_pending == Some(verb) {
                self.whole_buffer_confirm_pending = None;
            } else {
                self.whole_buffer_confirm_pending = Some(verb);
                let key = match verb {
                    Verb::Cut => "buffer-confirm-cut-whole",
                    _ => "buffer-confirm-delete-whole",
                };
                self.say(Said::Note, self.catalog.get(key));
                return;
            }
        }

        // The whole buffer is one region, whatever the cursors.
        if object == Object::WholeBuffer {
            self.document_and_cursors_mut().1.collapse();
        }
        let region = to_region_object(object);
        match verb {
            Verb::Copy => {
                let texts = self.document().object_texts(self.cursors(), region);
                self.write_clipboard_parts(texts);
            }
            Verb::Delete | Verb::Cut => {
                let was_multi = self.cursors().is_multi();
                let (doc, cursors) = self.document_and_cursors_mut();
                let (changes, texts) = doc.delete_object_at_cursors(cursors, region);
                let command = format!("{}:{}", verb.command_name(), object.command_name());
                self.record_cursor_edit(&command, changes, was_multi);
                self.write_clipboard_parts(texts);
            }
        }
    }

    /// Every cursor moved by `step` (a `Document` movement), then
    /// merged where they meet (docs/decisions/0018-multiple-selections.md
    /// §3).
    fn move_cursors(&mut self, mut step: impl FnMut(&mut Document, &mut ae_text::Cursor)) {
        let (doc, cursors) = self.document_and_cursors_mut();
        cursors.update(|cursor| step(doc, cursor));
    }

    /// After the active window edited at its cursors: maps every other
    /// window on the buffer through `changes` and journals them — under
    /// the window's multi-cursor session group when the edit was made
    /// with several cursors (`was_multi`, counted before the edit:
    /// cursors that met during it still made a multi-cursor edit),
    /// the usual way otherwise (docs/decisions/0018-multiple-selections.md
    /// §4). Nothing changed, nothing recorded.
    fn record_cursor_edit(
        &mut self,
        command: &str,
        changes: Vec<ae_text::TextChange>,
        was_multi: bool,
    ) {
        if changes.is_empty() {
            return;
        }
        self.propagate_active_edits(&changes);
        if was_multi {
            self.journal_session(command, changes);
        } else {
            self.journal_changes(command, changes);
        }
    }

    /// `- Enter`/`- Shift+Enter`: a new line below or above each
    /// cursor's, and Insert.
    fn open_line(&mut self, above: bool) {
        let was_multi = self.cursors().is_multi();
        let (doc, cursors) = self.document_and_cursors_mut();
        let changes = doc.open_line_at_cursors(cursors, above);
        let command = if above {
            "open-line-above"
        } else {
            "open-line-below"
        };
        self.record_cursor_edit(command, changes, was_multi);
        self.modal.dispatch(ae_keys::Binding::EnterInsert);
    }

    /// Journals one multi-cursor edit of the active window into its
    /// session group, starting one if there is none
    /// (`Journal::record_in_group`, docs/decisions/0018-multiple-selections.md
    /// §4).
    fn journal_session(&mut self, command: &str, changes: Vec<ae_text::TextChange>) {
        let Some(window) = self.windows.get_mut(self.active_window) else {
            return;
        };
        let group = window
            .session_group
            .get_or_insert_with(ae_history::new_group_id)
            .clone();
        let file = history_key(self.document());
        if file != UNNAMED_HISTORY_KEY
            && let Some(history_dir) = self.history_dir()
        {
            let disk_content = std::fs::read(&file).ok();
            let _ = ae_history::ensure_tracked(&history_dir, &file, disk_content.as_deref());
        }
        let Ok(mut guard) = self.history.lock() else {
            return;
        };
        let Some(journal) = guard.as_mut() else {
            return;
        };
        let grouped: Vec<ae_history::GroupedChange> = changes
            .into_iter()
            .map(|change| ae_history::GroupedChange {
                from: change.from,
                to: change.to,
                removed: change.removed,
                inserted: change.inserted,
            })
            .collect();
        let _ = journal.record_in_group(
            ae_history::now_unix(),
            Author::User,
            command,
            file,
            &group,
            &grouped,
        );
    }

    /// `| k`/`| l` (docs/decisions/0018-multiple-selections.md §2): a
    /// copy of the primary one line down/up becomes the new primary.
    fn add_cursor_on_adjacent_line(&mut self, down: bool) {
        if self.at_selection_cap() {
            return;
        }
        let primary = *self.cursor();
        match self.document().cursor_on_adjacent_line(&primary, down) {
            Some(cursor) => self.document_and_cursors_mut().1.push_primary(cursor),
            None => {
                let key = if down {
                    "selections-no-line-below"
                } else {
                    "selections-no-line-above"
                };
                self.say(Said::Error, self.catalog.get(key));
            }
        }
    }

    /// `| Tab` (docs/decisions/0018-multiple-selections.md §2): without
    /// selections, every cursor selects the word under it; with them,
    /// the next occurrence of the primary's text — a whole word when
    /// the primary is exactly one — is added as the new primary,
    /// wrapping around and skipping occurrences already selected.
    fn select_next_occurrence(&mut self) {
        let primary = *self.cursor();
        if self
            .document()
            .selection_range(&primary)
            .is_some_and(|(from, to)| from < to)
            && self.at_selection_cap()
        {
            return;
        }
        let selected = self
            .document()
            .selection_range(&primary)
            .filter(|(from, to)| from < to);
        let Some((from, to)) = selected else {
            self.select_words_under_cursors();
            return;
        };
        let document = self.document();
        let text = document.text_in(from, to);
        let whole_word = document.is_whole_word(from, to);
        let taken: std::collections::HashSet<(usize, usize)> = self
            .cursors()
            .ranges()
            .iter()
            .filter_map(|range| document.selection_range(range))
            .collect();
        let mut after = to;
        let mut found = None;
        for _ in 0..=taken.len() {
            let Some(occurrence) = document.find_occurrence(&text, after, whole_word) else {
                break;
            };
            if !taken.contains(&occurrence) {
                found = Some(occurrence);
                break;
            }
            after = occurrence.1;
        }
        match found {
            Some((start, end)) => self
                .document_and_cursors_mut()
                .1
                .push_primary(ae_text::Cursor {
                    position: end,
                    selection_anchor: Some(start),
                }),
            None => self.say(Said::Note, tr!(self.catalog, "selections-all-occurrences")),
        }
    }

    /// Whether the active window already holds the most selections a
    /// command may make ([`ae_text::MAX_SELECTIONS`]) — then `| k`,
    /// `| l` and `| Tab` add nothing, and say so (ADR 0018 §7).
    fn at_selection_cap(&mut self) -> bool {
        if self.cursors().len() < ae_text::MAX_SELECTIONS {
            return false;
        }
        self.refuse_selections(ae_text::SelectionRefusal::TooMany);
        true
    }

    /// Puts the set a selection command built on the active window, or
    /// says why there is none — nothing changes then.
    fn set_selections(&mut self, result: Result<ae_text::Cursors, ae_text::SelectionRefusal>) {
        match result {
            Ok(cursors) => *self.document_and_cursors_mut().1 = cursors,
            Err(refusal) => self.refuse_selections(refusal),
        }
    }

    fn refuse_selections(&mut self, refusal: ae_text::SelectionRefusal) {
        use ae_text::SelectionRefusal as R;
        let message = match refusal {
            R::TooMany => tr!(
                self.catalog,
                "selections-too-many",
                "limit" => ae_text::MAX_SELECTIONS
            ),
            R::NoMatch => tr!(self.catalog, "selections-no-match"),
            R::NoneLeft => tr!(self.catalog, "selections-none-left"),
            R::NoSelections => tr!(self.catalog, "selections-none"),
            R::NoWord => tr!(self.catalog, "selections-no-word"),
        };
        self.say(Said::Error, message);
    }

    /// `| f`, `| Enter`, `| U` (docs/decisions/0018-multiple-selections.md
    /// §2): the replace prompt with only its search field — the same
    /// option keys, history and live highlight — over the selections
    /// (for `| f` with none, the whole buffer). Filtering needs
    /// selections to filter. The selections prefix stays armed after
    /// a key; the prompt takes the keys from here, so it is disarmed.
    fn open_pattern_prompt(&mut self, purpose: PromptPurpose) {
        self.modal.cancel_pending();
        if purpose != PromptPurpose::SelectMatches && !self.cursors().has_selection() {
            self.refuse_selections(ae_text::SelectionRefusal::NoSelections);
            return;
        }
        self.start_replace_preview();
        self.replace_prompt = Some(ReplacePrompt::for_purpose(purpose));
    }

    /// `Enter` in a pattern prompt: builds the new set from the
    /// selections the prompt opened over. Nothing to build — an empty
    /// or invalid pattern, no match, past the cap, nothing left — keeps
    /// the prompt open; its first line already says why.
    fn confirm_pattern_prompt(&mut self) {
        let (Some(prompt), Some(preview)) = (&self.replace_prompt, &self.replace_preview) else {
            return;
        };
        let Some(buffer) = self.windows.get(preview.window).map(|w| w.buffer) else {
            return;
        };
        let query = prompt.query();
        let Ok(compiled) = query.compile() else {
            return;
        };
        let document = &self.buffers[buffer].document;
        let result = match prompt.purpose {
            PromptPurpose::SelectMatches => {
                document.select_matches(&preview.origin, &compiled, ae_text::MAX_SELECTIONS)
            }
            PromptPurpose::KeepMatching => {
                document.filter_selections(&preview.origin, &compiled, true)
            }
            PromptPurpose::RemoveMatching => {
                document.filter_selections(&preview.origin, &compiled, false)
            }
            PromptPurpose::Replace => return,
        };
        let Ok(cursors) = result else {
            return;
        };
        let window = preview.window;
        self.replace_prompt = None;
        self.replace_preview = None;
        self.remember_replace(&query);
        self.place_window_cursors(window, cursors);
    }

    /// The first `| Tab`: each cursor selects the word it touches. A
    /// cursor touching no word gets an empty selection where it is, so
    /// every range still has an anchor (ADR 0018 §1's invariant).
    fn select_words_under_cursors(&mut self) {
        let words: Vec<Option<(usize, usize)>> = self
            .cursors()
            .ranges()
            .iter()
            .map(|range| self.document().word_at(range.position))
            .collect();
        if words.iter().all(Option::is_none) {
            self.say(Said::Error, tr!(self.catalog, "selections-no-word"));
            return;
        }
        let (_, cursors) = self.document_and_cursors_mut();
        let mut words = words.into_iter();
        cursors.update(|cursor| match words.next().flatten() {
            Some((start, end)) => {
                cursor.selection_anchor = Some(start);
                cursor.position = end;
            }
            None => cursor.selection_anchor = Some(cursor.position),
        });
    }

    /// Journals a change the user made to `file`, which may not be the
    /// active buffer (`restore_file`: a restored file that isn't open
    /// has no buffer at all). Does nothing with no journal attached
    /// (`attach_history` never called, as in most tests here) or when
    /// the change changed nothing.
    ///
    /// Também é aqui que um arquivo passa a ser **rastreado**
    /// (`ae_history::ensure_tracked`): na primeira vez que `file`
    /// aparece — e só nessa vez — captura o conteúdo que já estava no
    /// disco, antes desta edição. Isto é seguro porque nenhuma ação
    /// comum de editar escreve em disco (só `save`/`restore_file`, que
    /// só tocam arquivos já rastreados); se já fosse tarde pra capturar
    /// o original, `ensure_tracked` não teria como saber.
    fn journal_record_for(
        &mut self,
        file: String,
        command: &str,
        from: usize,
        to: usize,
        removed: String,
        inserted: String,
    ) {
        let change = ae_text::TextChange {
            from,
            to,
            removed,
            inserted,
        };
        self.journal_record_by(Author::User, file, command, change);
    }

    fn journal_record_by(
        &mut self,
        author: Author,
        file: String,
        command: &str,
        change: ae_text::TextChange,
    ) {
        let ae_text::TextChange {
            from,
            to,
            removed,
            inserted,
        } = change;
        if from == to && removed.is_empty() && inserted.is_empty() {
            return;
        }
        if file != UNNAMED_HISTORY_KEY
            && let Some(history_dir) = self.history_dir()
        {
            let disk_content = std::fs::read(&file).ok();
            let _ = ae_history::ensure_tracked(&history_dir, &file, disk_content.as_deref());
        }
        let Ok(mut guard) = self.history.lock() else {
            return;
        };
        let Some(journal) = guard.as_mut() else {
            return;
        };
        let now = ae_history::now_unix();
        let _ = journal.record(
            now,
            author,
            command.to_string(),
            file,
            from,
            to,
            removed,
            inserted,
        );
    }

    /// Força o flush do journal de histórico — chamado nos pontos em
    /// que o ae pode terminar ou perder o buffer em memória: sair
    /// (Ctrl+q), fechar um buffer e salvar (Ctrl+s). Um
    /// pânico também força o flush, via o mesmo `Arc` compartilhado
    /// com o panic hook de `main.rs`.
    pub(crate) fn flush_history(&mut self) {
        if let Ok(mut guard) = self.history.lock()
            && let Some(journal) = guard.as_mut()
        {
            let _ = journal.flush(ae_history::now_unix());
        }
    }

    /// One register entry per selection (docs/decisions/
    /// 0018-multiple-selections.md §3): `clipboard_parts` keeps them,
    /// and the system clipboard gets them joined with `\n`. Nothing
    /// is written when every part is empty.
    fn write_clipboard_parts(&mut self, parts: Vec<String>) {
        if parts.iter().all(String::is_empty) {
            return;
        }
        let text = parts.join("\n");
        self.clipboard = text.clone();
        self.clipboard_parts = parts;
        self.pending_clipboard_write = Some(text);
    }

    /// What a paste inserts: the parts last copied while the clipboard
    /// still holds exactly their joined text, otherwise the clipboard
    /// as one part — something else was copied since, here or in
    /// another program.
    fn paste_parts(&self, text: &str) -> Vec<String> {
        if self.clipboard_parts.join("\n") == text {
            self.clipboard_parts.clone()
        } else {
            vec![text.to_string()]
        }
    }

    /// Insere o conteúdo atual de `clipboard` no documento, e desarma
    /// `pending_paste`. Chamado por `main.rs` depois de tentar atualizar
    /// `clipboard` a partir da área de transferência do sistema — se
    /// essa tentativa falhar (sem display, terminal sem suporte), o
    /// registro interno (o que já estava em `clipboard`) é quem cola.
    /// Com uma seleção ativa, substitui a seleção (docs/keys.md §4.2).
    /// Não faz nada se não houver um `y` pendente.
    pub fn apply_pending_paste(&mut self) {
        if !std::mem::take(&mut self.pending_paste) {
            return;
        }
        let text = self.clipboard.clone();
        let parts = self.paste_parts(&text);
        self.paste_parts_at_cursors(&parts);
        self.end_session_if_single_cursor();
    }

    /// Pastes `parts` at every cursor, replacing the selections — one
    /// transaction, one undo step, for one cursor too
    /// (docs/decisions/0018-multiple-selections.md §3).
    fn paste_parts_at_cursors(&mut self, parts: &[String]) {
        if self.refuse_read_only_edit() {
            return;
        }
        let was_multi = self.cursors().is_multi();
        let (doc, cursors) = self.document_and_cursors_mut();
        let changes = doc.paste_at_cursors(cursors, parts);
        self.record_cursor_edit("paste", changes, was_multi);
    }

    fn copy(&mut self) {
        let texts = self.document().selected_texts(self.cursors());
        self.write_clipboard_parts(texts);
        self.document_and_cursors_mut().1.clear_anchors();
    }

    fn cut(&mut self) {
        let was_multi = self.cursors().is_multi();
        let (doc, cursors) = self.document_and_cursors_mut();
        let (changes, texts) = doc.delete_selections(cursors);
        self.record_cursor_edit("cut", changes, was_multi);
        self.write_clipboard_parts(texts);
    }

    /// Deletes the selection right away without touching the clipboard
    /// — `d` with an active selection (docs/keys.md §4.2). Every
    /// selection, with several cursors.
    fn delete_selection_action(&mut self) {
        let was_multi = self.cursors().is_multi();
        let (doc, cursors) = self.document_and_cursors_mut();
        let (changes, _) = doc.delete_selections(cursors);
        self.record_cursor_edit("delete", changes, was_multi);
    }

    /// Whether a line that takes text has the keys: the palette, the
    /// command line, search, replace, a list's filter, the file
    /// selector.
    fn text_line_open(&self) -> bool {
        self.palette.is_some()
            || self.command_line.is_some()
            || self.replace_prompt.is_some()
            || self.pick_list.is_some()
            || self.prompt.is_some()
            || self.file_selector.is_some()
            || self.is_typing_a_number()
    }

    /// Pastes `text` into the open text line, as if typed: `Alt+y` with
    /// ae's clipboard, or the terminal's paste. A line is one line, so
    /// a line break is a space, except in search and replace, which
    /// look for text as it is. On the `>(` line, text of more than one
    /// line is a list of expressions to evaluate
    /// (`evaluate_pasted_expressions`).
    fn paste_into_text_line(&mut self, text: &str) {
        if let Some(command_line) = &self.command_line
            && text.contains('\n')
        {
            let typed = match command_line.mode() {
                CommandLineMode::Ashilla(typed) => Some(format!("({typed}")),
                CommandLineMode::Name { typed, .. } if typed.is_empty() => {
                    text.trim_start().starts_with('(').then(String::new)
                }
                _ => None,
            };
            if let Some(typed) = typed {
                self.command_line = None;
                self.evaluate_pasted_expressions(&format!("{typed}{text}"));
                return;
            }
        }
        if text.contains('\n')
            && text.trim_start().starts_with('(')
            && self.palette.as_ref().is_some_and(|palette| {
                palette.query.is_empty()
                    && palette.purpose == PalettePurpose::Run
                    && palette.arguments().is_none()
            })
        {
            self.palette = None;
            self.evaluate_pasted_expressions(text);
            return;
        }
        if self.palette.is_some() || self.command_line.is_some() {
            let line = text.replace('\r', "").replace('\n', " ");
            let mut rest = line.as_str();
            while let Some(c) = rest.chars().next() {
                rest = &rest[c.len_utf8()..];
                let key = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
                if self.palette.is_some() {
                    self.handle_palette_key(key);
                } else if self.command_line.is_some() {
                    self.handle_command_line_key(key);
                }
                // Typing the last one looks for the whole text: looking
                // again after each would take as long as the text squared.
                let last = rest.chars().next_back().map_or(0, char::len_utf8);
                let ahead = &rest[..rest.len() - last];
                if let Some(args) = self.active_arguments_mut() {
                    args.push_str(ahead);
                } else if let Some(palette) = &mut self.palette {
                    palette.query.push_str(ahead);
                } else {
                    continue;
                }
                rest = &rest[ahead.len()..];
            }
            return;
        }
        if self.pick_list.is_some() || self.file_selector.is_some() {
            let one_line: String = text
                .chars()
                .filter(|c| *c != '\r')
                .map(|c| if c == '\n' { ' ' } else { c })
                .collect();
            self.handle_paste(one_line);
            return;
        }
        self.handle_paste(text.to_string());
    }

    /// Several lines pasted into the `>(` line: each expression in
    /// order, in your session's engine, stopping at the first that
    /// fails and saying which one. The last value shows as one line's
    /// would.
    fn evaluate_pasted_expressions(&mut self, source: &str) {
        let expressions = ashilla::locate::expressions(source);
        let count = expressions.len();
        let mut last = None;
        for (number, (from, to)) in expressions.into_iter().enumerate() {
            let expression = &source[from..to];
            match self.evaluate_ashilla(expression) {
                crate::ashilla_host::Outcome::Value(value) => last = Some(value),
                outcome => {
                    let error = match outcome {
                        crate::ashilla_host::Outcome::Failed(error) => error,
                        crate::ashilla_host::Outcome::Bug(error) => {
                            tracing::error!(error = %error, "a bug in the Ashilla VM");
                            error
                        }
                        crate::ashilla_host::Outcome::Value(_) => unreachable!(),
                    };
                    self.say(
                        Said::Error,
                        tr!(
                            self.catalog,
                            "ashilla-pasted-failed",
                            "number" => number + 1,
                            "count" => count,
                            "expression" => shortened(expression, PASTED_EXPRESSION_SHOWN),
                            "error" => error
                        ),
                    );
                    return;
                }
            }
        }
        if let Some(value) = last {
            self.show_ashilla_value(&value);
        }
    }

    pub fn handle_paste(&mut self, text: String) {
        if self.palette.is_some() || self.command_line.is_some() {
            self.paste_into_text_line(&text);
            return;
        }
        if let Some(list) = &mut self.pick_list {
            list.push_str(&text);
            return;
        }
        if let Some(prompt) = &mut self.replace_prompt {
            // The confirm step has no text to paste into.
            if self
                .replace_preview
                .as_ref()
                .is_some_and(|preview| preview.decisions.is_some())
            {
                return;
            }
            prompt.focused_mut().push_str(&text);
            prompt.history_cursor = None;
            self.refresh_replace_preview();
            return;
        }
        if self.prompt.is_some() {
            if let Some(prompt) = &mut self.prompt {
                prompt.input.push_str(&text);
            }
            self.update_incremental_search();
            return;
        }
        if let Some(selector) = &mut self.file_selector {
            selector.push_str(&text);
            return;
        }
        if self.is_typing_a_number() {
            self.type_in_number(&text);
            return;
        }
        if self.config_picker.is_some() {
            return;
        }
        // Pasting on *intro* starts a new text with it.
        if self.active_buffer_special() == Some(INTRO) {
            self.start_new_text();
        }
        self.paste_parts_at_cursors(&[text]);
        self.end_session_if_single_cursor();
    }

    /// Enquanto uma linha de entrada está ativa, só ela recebe teclas —
    /// nada chega à máquina modal (equivalente ao `minibuffer-setup-hook`
    /// do nas-keys real, que troca pra Insert, mas aqui é mais simples
    /// nem repassar pra máquina nenhuma).
    fn handle_prompt_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.cancel_prompt(),
            KeyCode::Enter => self.confirm_prompt(),
            KeyCode::Backspace => {
                if let Some(prompt) = &mut self.prompt {
                    prompt.input.pop();
                }
                self.update_incremental_search();
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                if let Some(prompt) = &mut self.prompt {
                    prompt.input.push(c);
                }
                self.update_incremental_search();
            }
            _ => {}
        }
    }

    /// A cada tecla da busca, refaz a busca inteira a partir de onde ela
    /// começou (não de onde o cursor está agora, que já pode ter saltado
    /// pro match anterior) — assim apagar um caractere da consulta pode
    /// achar uma ocorrência mais cedo no documento.
    fn update_incremental_search(&mut self) {
        let Some(prompt) = &self.prompt else { return };
        let (PromptKind::Search, Some(origin)) = (prompt.kind, prompt.search_origin) else {
            return;
        };
        let query = prompt.input.clone();
        if let Some(pos) = self.document().find_from(origin, &query) {
            let (doc, cursor) = self.document_and_cursor_mut();
            doc.set_cursor(cursor, pos);
        }
    }

    /// Keeps a confirmed search for `Tab`/`Shift+Tab`. An empty one
    /// searched nothing, and leaves the last one in place.
    fn remember_search(&mut self, query: &str) {
        if !query.is_empty() {
            self.last_search = Some(query.to_string());
        }
    }

    /// `Tab`/`Shift+Tab` in Visual: the next (`forward`) or previous
    /// match of the last search, wrapping around.
    fn search_again(&mut self, forward: bool) {
        let Some(query) = self.last_search.clone() else {
            self.say(Said::Error, tr!(self.catalog, "search-none-yet"));
            return;
        };
        let here = self.cursor().position;
        let found = if forward {
            self.document().find_from(here + 1, &query)
        } else {
            self.document().find_before(here, &query)
        };
        match found {
            Some(pos) => {
                let (doc, cursor) = self.document_and_cursor_mut();
                doc.set_cursor(cursor, pos);
            }
            None => self.say(
                Said::Error,
                tr!(self.catalog, "search-no-match", "query" => query),
            ),
        }
    }

    fn confirm_prompt(&mut self) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        match prompt.kind {
            // O cursor já está no último match encontrado (ou de volta
            // na posição original, se nada bateu) — só sair do prompt.
            PromptKind::Search => self.remember_search(&prompt.input),
            PromptKind::GotoLine => self.goto_line(&prompt.input),
            PromptKind::CheckpointName => self.checkpoint_new(&prompt.input),
            PromptKind::RestoreCheckpoint => self.restore_checkpoint(&prompt.input),
            PromptKind::DeleteHistoryConfirm => self.confirm_delete_history(&prompt.input),
            PromptKind::CreateFolder => self.answer_create_folder(&prompt.input),
        }
    }

    fn cancel_prompt(&mut self) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        if let Some(origin) = prompt.search_origin {
            let (doc, cursor) = self.document_and_cursor_mut();
            doc.set_cursor(cursor, origin);
        }
        if prompt.kind == PromptKind::CreateFolder {
            self.answer_create_folder("");
        }
    }

    // --- Search and replace (docs/decisions/0017-search-and-replace.md) ---

    fn replace_history_path(&self) -> Option<PathBuf> {
        Some(self.history_dir()?.join("replace_history.json"))
    }

    /// Reads `replace_history.json` — the same per-project pattern as
    /// `load_command_line_history`; a missing or unreadable file is an
    /// empty history.
    fn load_replace_history(&self) -> Vec<HistoryEntry> {
        let Some(path) = self.replace_history_path() else {
            return Vec::new();
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Vec::new();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }

    fn save_replace_history(&self) {
        let Some(path) = self.replace_history_path() else {
            return;
        };
        if let Ok(json) = serde_json::to_string_pretty(&self.replace_history) {
            let _ = std::fs::write(path, json);
        }
    }

    /// Most recent first, without repeats — called when a replace is
    /// applied, whichever way it was started.
    fn remember_replace(&mut self, query: &ae_text::ReplaceQuery) {
        let entry = HistoryEntry::from(query);
        self.replace_history.retain(|existing| existing != &entry);
        self.replace_history.insert(0, entry);
        self.replace_history.truncate(crate::replace::HISTORY_LIMIT);
        self.save_replace_history();
    }

    /// `Space r` (and the palette's `replace`, which presses the same
    /// key): the prompt in the echo area, with the live preview over
    /// the active window (§1). Refused in a read-only buffer — the
    /// review — like any other edit there.
    fn open_replace_prompt(&mut self) {
        if self.buffers[self.active_buffer_index()].read_only {
            self.say(Said::Error, tr!(self.catalog, "replace-read-only"));
            return;
        }
        self.start_replace_preview();
        self.replace_prompt = Some(ReplacePrompt::new());
    }

    /// Opens an empty preview over the active window. The selection,
    /// if any, becomes the scope (§3) and is cleared while the preview
    /// is open: the cursor jumps from match to match to keep the
    /// current one in view, and a live anchor would stretch the
    /// selection along with it. `Esc` puts the cursor — selection
    /// included — back as it was.
    ///
    /// With several selections, each one is a scope of its own
    /// (docs/decisions/0018-multiple-selections.md §6) and `Esc` puts
    /// the whole set back; empty selections are no scope. With no
    /// selection, the whole buffer.
    fn start_replace_preview(&mut self) {
        let origin = self.cursors().clone();
        let document = self.document();
        let scopes: Vec<(usize, usize)> = origin
            .ranges()
            .iter()
            .filter_map(|range| document.selection_range(range))
            .filter(|(from, to)| from < to)
            .collect();
        let scopes = (!scopes.is_empty()).then_some(scopes);
        let window = self.active_window;
        let position = origin.primary_ref().position;
        self.document_and_cursors_mut()
            .1
            .set_single(ae_text::Cursor {
                position,
                selection_anchor: None,
            });
        self.replace_preview = Some(ReplacePreview::new(scopes, window, origin));
    }

    /// `Esc` from the prompt, or the command line leaving `>replace`:
    /// drops the preview and puts the cursor back. The buffer was never
    /// touched, so its revision is unchanged (§1).
    fn cancel_replace(&mut self) {
        self.replace_prompt = None;
        self.replace_sed_error = None;
        if let Some(preview) = self.replace_preview.take() {
            self.place_window_cursors(preview.window, preview.origin);
        }
    }

    /// Puts a whole cursor set back on `window`, clamped to its buffer
    /// — `Esc` from a prompt that collapsed it.
    fn place_window_cursors(
        &mut self,
        window: crate::window::WindowId,
        mut cursors: ae_text::Cursors,
    ) {
        let Some(buffer) = self.windows.get(window).map(|w| w.buffer) else {
            return;
        };
        cursors.clamp(self.buffers[buffer].document.len_chars());
        if let Some(target) = self.windows.get_mut(window) {
            target.cursors = cursors;
        }
    }

    /// Puts `cursor` on `window`, clamped to its buffer — the document
    /// may have changed under the preview (an external reload).
    fn place_window_cursor(&mut self, window: crate::window::WindowId, cursor: ae_text::Cursor) {
        let Some(buffer) = self.windows.get(window).map(|w| w.buffer) else {
            return;
        };
        let len = self.buffers[buffer].document.len_chars();
        if let Some(target) = self.windows.get_mut(window) {
            target.cursors.set_single(ae_text::Cursor {
                position: cursor.position.min(len),
                selection_anchor: cursor.selection_anchor.map(|anchor| anchor.min(len)),
            });
        }
    }

    /// Keeps the cursor on the current match while a preview is open,
    /// so the window scrolls to it (§4); on the origin when there's no
    /// match.
    fn follow_current_match(&mut self) {
        let Some(preview) = &self.replace_preview else {
            return;
        };
        let position = preview
            .current_position()
            .unwrap_or(preview.origin.primary_ref().position);
        let window = preview.window;
        self.place_window_cursor(
            window,
            ae_text::Cursor {
                position,
                selection_anchor: None,
            },
        );
    }

    /// The preview's query from the prompt's fields and options.
    fn refresh_replace_preview(&mut self) {
        let Some(prompt) = &self.replace_prompt else {
            return;
        };
        let query = prompt.query();
        let show = prompt.shows_replacement();
        self.update_replace_preview(query, show);
    }

    fn update_replace_preview(&mut self, query: ae_text::ReplaceQuery, show_replacement: bool) {
        let Some(preview) = &mut self.replace_preview else {
            return;
        };
        let Some(buffer) = self.windows.get(preview.window).map(|w| w.buffer) else {
            return;
        };
        preview.show_replacement = show_replacement;
        preview.set_query(query, &self.buffers[buffer].document, clock::now());
        self.follow_current_match();
    }

    /// Whether a debounced preview is waiting — `main.rs` polls more
    /// often meanwhile, so it shows up shortly after the keys stop.
    pub fn replace_preview_pending(&self) -> bool {
        self.replace_preview
            .as_ref()
            .is_some_and(ReplacePreview::is_pending)
    }

    /// Recomputes a debounced preview once the keys have stopped, or
    /// one whose buffer changed underneath it (§3) — called from the
    /// event loop when no key arrives.
    pub fn poll_replace_preview(&mut self) {
        let Some(preview) = &mut self.replace_preview else {
            return;
        };
        let Some(buffer) = self.windows.get(preview.window).map(|w| w.buffer) else {
            return;
        };
        if preview.poll(&self.buffers[buffer].document, clock::now()) {
            self.follow_current_match();
        }
    }

    /// The preview marks between characters `from` and `to` of the
    /// buffer `window_id` shows — empty unless that window is the
    /// active one and holds an up-to-date preview (§4: only the
    /// active window shows it).
    pub(crate) fn replace_marks_for_window(
        &self,
        window_id: crate::window::WindowId,
        from: usize,
        to: usize,
    ) -> Vec<crate::replace::PreviewMark> {
        let Some(preview) = &self.replace_preview else {
            return Vec::new();
        };
        if preview.window != window_id
            || window_id != self.active_window
            || preview.is_stale(self.document_for_window(window_id))
        {
            return Vec::new();
        }
        preview.marks_in(from, to)
    }

    /// The count, or why there is none, for the prompt's first line
    /// and `>replace`'s signature line (§4) — `None` while nothing is
    /// typed, or while a debounced search is still waiting.
    pub(crate) fn replace_status(&self) -> Option<(String, crate::replace::ReplaceTone)> {
        use crate::replace::ReplaceTone;
        if let Some(err) = &self.replace_sed_error {
            let text = self.catalog.get_args(
                err.catalog_key(),
                Some(&ae_translations::args_from(err.catalog_args())),
            );
            return Some((text, ReplaceTone::Error));
        }
        let preview = self.replace_preview.as_ref()?;
        if preview.is_pending() || preview.query.pattern.is_empty() {
            return None;
        }
        if let Some(err) = &preview.error {
            let text = self.catalog.get_args(
                err.catalog_key(),
                Some(&ae_translations::args_from(err.catalog_args())),
            );
            return Some((text, ReplaceTone::Error));
        }
        if let Some(prompt) = &self.replace_prompt
            && prompt.purpose != PromptPurpose::Replace
        {
            return Some(self.pattern_prompt_status(prompt.purpose, preview));
        }
        let Some(current) = preview.current else {
            return Some((
                tr!(self.catalog, "replace-no-matches"),
                ReplaceTone::Warning,
            ));
        };
        let (current, total) = (current + 1, preview.matches.len());
        let mut text = if preview.truncated {
            tr!(self.catalog, "replace-count-capped", "current" => current, "total" => total)
        } else {
            tr!(self.catalog, "replace-count", "current" => current, "total" => total)
        };
        if preview.decisions.is_some() {
            let (accepted, skipped) = preview.tally();
            text.push_str("  ·  ");
            text.push_str(&tr!(
                self.catalog,
                "replace-step-progress",
                "accepted" => accepted,
                "skipped" => skipped
            ));
        }
        Some((text, ReplaceTone::Count))
    }

    /// A pattern prompt's first-line status: how many selections `| f`
    /// would make (or that it would pass the cap), how many `| Enter`
    /// keeps or `| U` removes — from the live matches, so it follows
    /// the pattern as it's typed.
    fn pattern_prompt_status(
        &self,
        purpose: PromptPurpose,
        preview: &ReplacePreview,
    ) -> (String, crate::replace::ReplaceTone) {
        use crate::replace::ReplaceTone;
        if purpose == PromptPurpose::SelectMatches {
            let count = preview.matches.iter().filter(|m| m.from < m.to).count();
            if preview.truncated || count > ae_text::MAX_SELECTIONS {
                return (
                    tr!(
                        self.catalog,
                        "selections-too-many",
                        "limit" => ae_text::MAX_SELECTIONS
                    ),
                    ReplaceTone::Error,
                );
            }
            if count == 0 {
                return (
                    tr!(self.catalog, "replace-no-matches"),
                    ReplaceTone::Warning,
                );
            }
            return (
                tr!(self.catalog, "selections-prompt-select-count", "count" => count),
                ReplaceTone::Count,
            );
        }
        // The preview's matches answer for every searched range it
        // covers; an empty selection (never searched) or one past where
        // the preview stopped is searched on its own, the way
        // `filter_selections` does, so the count is what Enter does.
        let document = self.document_for_window(preview.window);
        let compiled = preview.query.compile().ok();
        let covered_to = if preview.truncated {
            preview.matches.last().map_or(0, |m| m.from)
        } else {
            usize::MAX
        };
        let total = preview.origin.len();
        let matched = preview
            .origin
            .ranges()
            .iter()
            .filter(|range| {
                let (from, to) = document
                    .selection_range(range)
                    .unwrap_or((range.position, range.position));
                if from == to || to > covered_to {
                    return compiled.as_ref().is_some_and(|query| {
                        !document
                            .find_replacements(query, Some((from, to)), 1)
                            .items
                            .is_empty()
                    });
                }
                let first = preview.matches.partition_point(|m| m.from < from);
                preview.matches[first..]
                    .first()
                    .is_some_and(|m| m.from <= to && m.to <= to)
            })
            .count();
        let kept = if purpose == PromptPurpose::KeepMatching {
            matched
        } else {
            total - matched
        };
        if kept == 0 {
            return (
                tr!(self.catalog, "selections-none-left"),
                ReplaceTone::Warning,
            );
        }
        let text = if purpose == PromptPurpose::KeepMatching {
            tr!(self.catalog, "selections-prompt-keep-count", "kept" => kept, "total" => total)
        } else {
            tr!(
                self.catalog,
                "selections-prompt-remove-count",
                "removed" => total - kept,
                "total" => total
            )
        };
        (text, ReplaceTone::Count)
    }

    /// Whether the replace prompt is in its confirm step.
    pub(crate) fn replace_stepping(&self) -> bool {
        self.replace_prompt.is_some()
            && self
                .replace_preview
                .as_ref()
                .is_some_and(|preview| preview.decisions.is_some())
    }

    /// Keys while the `Space r` prompt is open: `Esc` always cancels;
    /// otherwise `[replace]` (fields) or `[replace_step]` (confirm
    /// step) first, through the keymap — and in the fields, anything
    /// those don't claim edits the focused field (§1). Ctrl keys do
    /// nothing here.
    fn handle_replace_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Esc {
            self.cancel_replace();
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            return;
        }
        let stepping = self.replace_stepping();
        if let Some(ae_key) = translate_key(key)
            && let Some(action) = self.modal.replace_action(ae_key, stepping)
        {
            self.run_replace_action(action);
            return;
        }
        if stepping {
            return;
        }
        let Some(prompt) = &mut self.replace_prompt else {
            return;
        };
        match key.code {
            KeyCode::Backspace => {
                prompt.focused_mut().pop();
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::ALT) => {
                prompt.focused_mut().push(c);
            }
            _ => return,
        }
        prompt.history_cursor = None;
        self.refresh_replace_preview();
    }

    fn run_replace_action(&mut self, action: ae_keys::ReplaceAction) {
        use ae_keys::ReplaceAction as A;
        let purpose = self
            .replace_prompt
            .as_ref()
            .map_or(PromptPurpose::Replace, |prompt| prompt.purpose);
        match action {
            A::Confirm if purpose != PromptPurpose::Replace => self.confirm_pattern_prompt(),
            A::Step if purpose != PromptPurpose::Replace => {}
            A::Confirm
                if self
                    .replace_prompt
                    .as_ref()
                    .is_some_and(|prompt| prompt.field == ReplaceField::Replacement) =>
            {
                self.replace_all();
            }
            A::Step => self.enter_replace_step(),
            A::HistoryOlder => self.recall_replace_history(1),
            A::HistoryNewer => self.recall_replace_history(-1),
            A::Accept => self.decide_replace(true),
            A::Skip => self.decide_replace(false),
            A::NextMatch | A::PreviousMatch => {
                if let Some(preview) = &mut self.replace_preview {
                    preview.move_current(action == A::NextMatch);
                }
                self.follow_current_match();
            }
            A::AcceptRest | A::SkipRest => {
                if let Some(preview) = &mut self.replace_preview {
                    preview.decide_rest(action == A::AcceptRest);
                }
                self.finish_replace_step();
            }
            A::BackToFields => self.leave_replace_step(),
            A::Confirm
            | A::NextField
            | A::PreviousField
            | A::ToggleRegex
            | A::CycleCase
            | A::ToggleWholeWord => {
                let Some(prompt) = &mut self.replace_prompt else {
                    return;
                };
                match action {
                    A::ToggleRegex => prompt.regex = !prompt.regex,
                    A::CycleCase => prompt.case = crate::replace::next_case(prompt.case),
                    A::ToggleWholeWord => prompt.whole_word = !prompt.whole_word,
                    _ => prompt.switch_field(),
                }
                self.refresh_replace_preview();
            }
        }
    }

    /// `Up`/`Down` in the fields: the same walk as the command line's
    /// history (`recall_command_line_history`), over past replace
    /// queries — fields and options together.
    fn recall_replace_history(&mut self, delta: isize) {
        let len = self.replace_history.len();
        let Some(prompt) = &mut self.replace_prompt else {
            return;
        };
        if len == 0 {
            return;
        }
        let next = match prompt.history_cursor {
            None if delta > 0 => 0,
            None => return,
            Some(current) => {
                let candidate = current as isize + delta;
                if candidate < 0 || candidate as usize >= len {
                    return;
                }
                candidate as usize
            }
        };
        prompt.load(&self.replace_history[next]);
        prompt.history_cursor = Some(next);
        self.refresh_replace_preview();
    }

    /// `Enter` in the replacement field: every match, with no cap, as
    /// one transaction (§1/§5). With nothing to replace — an empty or
    /// invalid search, no matches — the prompt stays open; the reason
    /// is already on its first line.
    fn replace_all(&mut self) {
        let Some(preview) = &self.replace_preview else {
            return;
        };
        let Some(buffer) = self.windows.get(preview.window).map(|w| w.buffer) else {
            return;
        };
        let Ok(matches) = preview.all_matches(&self.buffers[buffer].document) else {
            return;
        };
        if matches.is_empty() {
            return;
        }
        let query = preview.query.clone();
        self.apply_replace(query, matches, None);
    }

    /// `Alt+Enter`: the confirm step over every match, starting at the
    /// first one at or after the cursor (§1). Resumes the decisions
    /// `Tab` kept, if the query and the buffer are still the same.
    fn enter_replace_step(&mut self) {
        let (Some(prompt), Some(preview)) = (&mut self.replace_prompt, &mut self.replace_preview)
        else {
            return;
        };
        let Some(buffer) = self.windows.get(preview.window).map(|w| w.buffer) else {
            return;
        };
        let document = &self.buffers[buffer].document;
        let query = prompt.query();
        preview.show_replacement = true;
        preview.set_query(query.clone(), document, clock::now());
        if query.pattern.is_empty() {
            return;
        }
        let kept = prompt
            .kept_step
            .take()
            .filter(|(kept_query, revision, _)| {
                *kept_query == query && *revision == document.revision()
            })
            .map(|(_, _, decisions)| decisions);
        preview.enter_step(document, kept);
        if preview.matches.is_empty() {
            preview.leave_step();
            return;
        }
        prompt.field = ReplaceField::Replacement;
        self.follow_current_match();
    }

    /// `Tab` in the confirm step: back to the fields, keeping the
    /// decisions for a return with the same query (§1).
    fn leave_replace_step(&mut self) {
        let (Some(prompt), Some(preview)) = (&mut self.replace_prompt, &mut self.replace_preview)
        else {
            return;
        };
        let Some(buffer) = self.windows.get(preview.window).map(|w| w.buffer) else {
            return;
        };
        let revision = self.buffers[buffer].document.revision();
        if let Some(decisions) = preview.leave_step() {
            prompt.kept_step = Some((preview.query.clone(), revision, decisions));
        }
        self.follow_current_match();
    }

    fn decide_replace(&mut self, accept: bool) {
        let done = self
            .replace_preview
            .as_mut()
            .is_some_and(|preview| preview.decide(accept));
        if done {
            self.finish_replace_step();
        } else {
            self.follow_current_match();
        }
    }

    /// No undecided match left: the accepted ones are applied together,
    /// as one transaction (§5).
    fn finish_replace_step(&mut self) {
        let Some(preview) = &self.replace_preview else {
            return;
        };
        let accepted = preview.accepted();
        let total = preview.matches.len();
        let query = preview.query.clone();
        self.apply_replace(query, accepted, Some(total));
    }

    /// Closes the prompt/preview and applies `replacements` to the
    /// active buffer as **one** transaction — one undo step, one
    /// journal group with command `replace` (§5/§6). The cursor goes
    /// back to where it was before the preview, mapped through the
    /// edit. `stepped_total` is the number of matches the confirm step
    /// walked, for its message; `None` for replace-all.
    fn apply_replace(
        &mut self,
        query: ae_text::ReplaceQuery,
        replacements: Vec<ae_text::Replacement>,
        stepped_total: Option<usize>,
    ) {
        self.replace_prompt = None;
        self.replace_sed_error = None;
        if let Some(preview) = self.replace_preview.take() {
            self.place_window_cursor(
                preview.window,
                ae_text::Cursor {
                    selection_anchor: None,
                    ..preview.origin.primary()
                },
            );
        }
        self.remember_replace(&query);
        let count = replacements.len();
        if count > 0 {
            let (doc, cursor) = self.document_and_cursor_mut();
            let changes = doc.apply_replacements(cursor, &replacements);
            for change in &changes {
                self.propagate_active_edit(change);
            }
            self.journal_group("replace", changes);
        }
        let message = match stepped_total {
            Some(total) => {
                tr!(self.catalog, "replace-done-step", "count" => count, "total" => total)
            }
            None => tr!(self.catalog, "replace-done", "count" => count),
        };
        self.say(Said::Done, message);
        if count > 0 {
            self.offer_undo();
        }
    }

    /// While `>replace` (or the palette's `replace `) has its argument
    /// typed, keeps a preview of it open over the active window (§8:
    /// the same preview as the prompt); drops it, cursor restored, as
    /// soon as the command line leaves that state.
    fn sync_command_line_replace_preview(&mut self) {
        let argument = self
            .active_arguments()
            .filter(|args| args.command_name() == "replace")
            .map(|args| args.arg_input().to_string());
        let Some(argument) = argument else {
            if self.replace_prompt.is_none() && self.replace_preview.is_some() {
                self.cancel_replace();
            }
            self.replace_sed_error = None;
            return;
        };
        if self.buffers[self.active_buffer_index()].read_only {
            return;
        }
        if self.replace_preview.is_none() {
            self.start_replace_preview();
        }
        let (query, show) = match crate::replace::parse_sed(&argument) {
            Ok(Some(expression)) => {
                self.replace_sed_error = None;
                (expression.query, expression.has_replacement)
            }
            Ok(None) => {
                self.replace_sed_error = None;
                (ae_text::ReplaceQuery::default(), false)
            }
            Err(err) => {
                self.replace_sed_error = Some(err);
                (ae_text::ReplaceQuery::default(), false)
            }
        };
        self.update_replace_preview(query, show);
    }

    /// `Enter` on `>replace <argument>` (§8): an empty argument opens
    /// the `Space r` prompt; anything that can't be replaced (a bad
    /// expression, an invalid pattern, no matches) says why on the
    /// command line without closing it; otherwise every match is
    /// replaced, like `Enter` in the prompt's replacement field.
    fn execute_replace_line(&mut self, args: &CommandArgs) {
        let expression = match crate::replace::parse_sed(args.arg_input()) {
            Ok(Some(expression)) => expression,
            Ok(None) => {
                self.palette = None;
                self.command_line = None;
                self.cancel_replace();
                self.open_replace_prompt();
                return;
            }
            Err(err) => {
                let text = self.catalog.get_args(
                    err.catalog_key(),
                    Some(&ae_translations::args_from(err.catalog_args())),
                );
                self.say(Said::Error, text);
                return;
            }
        };
        if self.buffers[self.active_buffer_index()].read_only {
            self.palette = None;
            self.command_line = None;
            self.cancel_replace();
            self.say(Said::Error, tr!(self.catalog, "replace-read-only"));
            return;
        }
        let matches = match expression.query.compile() {
            Ok(compiled) => {
                let scopes = self
                    .replace_preview
                    .as_ref()
                    .and_then(|preview| preview.scopes.clone());
                self.document()
                    .find_replacements_in(&compiled, scopes.as_deref(), usize::MAX)
                    .items
            }
            Err(err) => {
                let text = self.catalog.get_args(
                    err.catalog_key(),
                    Some(&ae_translations::args_from(err.catalog_args())),
                );
                self.say(Said::Error, text);
                return;
            }
        };
        if matches.is_empty() {
            self.say(Said::Error, tr!(self.catalog, "replace-no-matches"));
            return;
        }
        self.palette = None;
        self.command_line = None;
        self.remember_recent_command(args.command_name().to_string());
        self.remember_command_line(args.history_line());
        if self.replace_preview.is_none() {
            self.start_replace_preview();
        }
        self.apply_replace(expression.query, matches, None);
    }

    /// Abre `path` num buffer novo — ou troca pro buffer já aberto com
    /// esse caminho, se houver um. Não recusa por causa de alterações
    /// não salvas: o buffer atual continua intacto em segundo plano.
    fn open_file(&mut self, path: &str) {
        let path = path.trim();
        if path.is_empty() {
            self.say(Said::Error, tr!(self.catalog, "buffer-no-file-given"));
            return;
        }
        match self.resolve_or_open_buffer(path) {
            Ok(index) => {
                self.set_active_buffer_index(index);
                self.notify_external_change_active();
                self.tell_missing_folder();
            }
            Err(err) => self.say(Said::Error, err),
        }
    }

    /// The buffer index for `path` — the one already open under that
    /// path (or an equivalent canonical key), if there is one, else a
    /// new one read from disk. Doesn't decide which window shows the
    /// result, or touch any window at all — `open_file` (the active
    /// window) and `review_goto` (the sibling window,
    /// docs/decisions/0015-windows.md §5, PR 2) each make that call
    /// their own way. Assumes `path` isn't empty (a caller passing
    /// user input, like `open_file`, already checked).
    fn resolve_or_open_buffer(&mut self, path: &str) -> Result<usize, String> {
        let resolved = expand_path(path);

        if let Some(index) = self.find_buffer_by_path(&resolved) {
            self.bump_recent_file(&resolved);
            return Ok(index);
        }

        // Caminho exato não bateu com nenhum buffer — mas pode ainda
        // ser o mesmo arquivo doutro jeito (`src/x.rs` vs `./src/x.rs`,
        // ou um caminho que atravessa um link simbólico): compara
        // pela chave canônica antes de abrir um segundo buffer do
        // mesmo arquivo (revisão do PR "observacao 1b").
        let key = ae_history::canonicalize_lenient(&resolved)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| resolved.display().to_string());
        if let Some(index) = self.find_buffer_by_key(&key) {
            self.bump_recent_file(&resolved);
            return Ok(index);
        }

        match Document::open(&resolved) {
            Ok(document) => {
                self.buffers.push(Buffer::new(document));
                let index = self.buffers.len() - 1;
                self.bump_recent_file(&resolved);
                Ok(index)
            }
            Err(err) => Err(open_error_text(&self.catalog, path, &err)),
        }
    }

    /// Abre o seletor de arquivos (`Ctrl+o`, docs/keys.md §5.7) —
    /// varre a raiz do projeto ligado (ou o diretório atual, fora de
    /// um) numa thread separada; a busca vazia mostra primeiro os
    /// buffers abertos, depois os arquivos recentes, antes do resto do
    /// projeto (`file_selector_initial_order`).
    fn open_file_selector(&mut self) {
        let root = self.selector_root();
        let initial = self.file_selector_initial_order(&root);
        self.file_selector = Some(FileSelector::new(root, initial));
    }

    /// `main.rs` chama isto a cada volta do loop de eventos enquanto o
    /// seletor de arquivos está varrendo (`file_selector_is_scanning`)
    /// — absorve o que a thread de varredura já entregou, pra a lista
    /// crescer na tela mesmo sem o usuário apertar nenhuma tecla.
    pub fn poll_file_selector(&mut self) {
        if let Some(selector) = &mut self.file_selector {
            selector.poll_scan();
        }
    }

    /// Se vale a pena `main.rs` encurtar o timeout do `poll` do
    /// terminal (ver `EXTERNAL_CHANGE_CHECK_INTERVAL`/
    /// `FILE_SELECTOR_POLL_INTERVAL`) — sem o seletor aberto, ou já com
    /// a varredura dele terminada, o timeout normal (mais longo) basta.
    pub fn file_selector_is_scanning(&self) -> bool {
        self.file_selector
            .as_ref()
            .is_some_and(FileSelector::is_scanning)
    }

    /// `Esc` fecha sem abrir nada; `Up`/`Down` movem a seleção; `Enter`
    /// abre o item selecionado (`confirm_file_selector`); qualquer
    /// caractere normal entra na busca — mesmo princípio de
    /// `handle_palette_key`, nenhuma tecla chega à máquina modal
    /// enquanto o seletor está ativo.
    fn handle_file_selector_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => self.file_selector = None,
            KeyCode::Up => {
                if let Some(selector) = &mut self.file_selector {
                    selector.move_selection(-1);
                }
            }
            KeyCode::Down => {
                if let Some(selector) = &mut self.file_selector {
                    selector.move_selection(1);
                }
            }
            KeyCode::Enter => self.confirm_file_selector(),
            KeyCode::Backspace => {
                if let Some(selector) = &mut self.file_selector {
                    selector.backspace();
                }
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                if let Some(selector) = &mut self.file_selector {
                    selector.push_char(c);
                }
            }
            _ => {}
        }
    }

    /// Com um item selecionado (a lista não está vazia), abre esse
    /// caminho — exatamente como `open_file` já fazia pelo prompt
    /// antigo. Sem nenhum item (a busca não bateu em nada), e o texto
    /// digitado parece um caminho (começa com `~` ou tem uma `/`),
    /// abre ou cria esse caminho direto — docs/keys.md §5.7.
    fn confirm_file_selector(&mut self) {
        let Some(selector) = self.file_selector.take() else {
            return;
        };
        if let Some(path) = selector.selected_path() {
            self.open_file(&path.display().to_string());
            return;
        }
        let query = selector.query;
        if looks_like_path(&query) {
            self.open_file(&query);
        } else {
            self.say(
                Said::Error,
                tr!(self.catalog, "buffer-selector-no-file-found"),
            );
        }
    }

    /// A ordem inicial do seletor de arquivos com a busca vazia: os
    /// buffers abertos agora, depois os arquivos recentes
    /// (`recent_files`) que não estejam já na primeira parte — ambos
    /// convertidos pra caminho relativo à raiz quando possível
    /// (`to_display_path`), pra combinar com os caminhos que a
    /// varredura também produz.
    fn file_selector_initial_order(&self, root: &Path) -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        let mut order = Vec::new();
        for buffer in &self.buffers {
            if let Some(path) = buffer.document.path() {
                let display = to_display_path(path, root);
                if seen.insert(display.clone()) {
                    order.push(display);
                }
            }
        }
        for path in &self.recent_files {
            let display = to_display_path(path, root);
            if seen.insert(display.clone()) {
                order.push(display);
            }
        }
        order
    }

    fn find_buffer_by_path(&self, path: &Path) -> Option<usize> {
        self.buffers
            .iter()
            .position(|b| b.document.path() == Some(path))
    }

    /// Acha o buffer aberto cuja chave de histórico (`history_key`) é
    /// `key` — pra comparar com um caminho que já vem canonicalizado
    /// do histórico (um `hunk.file` de revisão, o arquivo de um
    /// checkpoint sendo restaurado). Essas chaves são sempre
    /// canônicas (ADR 0009 §5); comparar com `document.path()` direto
    /// (`find_buffer_by_path`) ou com `buffer_name` (o nome de
    /// exibição, nunca canonicalizado) erra sempre que o buffer foi
    /// aberto por um caminho relativo ou que atravessa um link
    /// simbólico — duas strings diferentes pro mesmo arquivo, a
    /// mesma causa da issue #28 que `history_key` corrige do outro
    /// lado (gravar), agora do lado de achar um buffer já aberto
    /// (revisão do PR "observacao 1b").
    fn find_buffer_by_key(&self, key: &str) -> Option<usize> {
        self.buffers
            .iter()
            .position(|b| history_key(&b.document) == key)
    }

    fn goto_line(&mut self, input: &str) {
        match input.trim().parse::<usize>() {
            Ok(line) if line >= 1 => {
                let (doc, cursor) = self.document_and_cursor_mut();
                doc.goto_line(cursor, line);
            }
            _ => self.say(Said::Error, tr!(self.catalog, "goto-invalid-line-number")),
        }
    }

    /// Fecha o buffer atual — `close-buffer`. Pede confirmação se ele tiver
    /// alterações não salvas (a mesma tecla de novo confirma). Fechar
    /// o último buffer aberto deixa um `[sem nome]` vazio no lugar: o
    /// ae sempre tem pelo menos um buffer.
    fn close_buffer(&mut self) {
        let again = self.command_key_label("close-buffer");
        self.close_buffer_at(self.active_buffer_index(), again);
    }

    /// Closes the buffer at `removed`, whichever windows show it.
    /// `again` is what to do again to confirm, for the question.
    fn close_buffer_at(&mut self, removed: usize, again: String) {
        // Another window may show the review's buffer too.
        let review = self.review.as_ref();
        if review.is_some_and(|session| session.buffer_index == removed) {
            self.close_review();
            return;
        }
        let buffer = &self.buffers[removed];
        let uid = buffer.uid;
        if buffer.has_unsaved_changes() && self.close_confirm_pending != Some(uid) {
            self.close_confirm_pending = Some(uid);
            self.say(
                Said::Note,
                tr!(
                    self.catalog,
                    "buffer-close-unsaved-confirm",
                    "name" => buffer_name(&self.buffers[removed].document, &self.catalog),
                    "close" => again
                ),
            );
            return;
        }
        self.close_confirm_pending = None;
        self.status_message = None;

        // Closing a buffer shown in more than one window (docs/
        // decisions/0015-windows.md §1): every window pointing at
        // `removed` falls back to the last remaining buffer (the
        // most recently opened one — `open_file` always pushes new
        // buffers at the end), same as the single-window case always
        // did when it closed its only buffer; every window pointing
        // *past* `removed` shifts its index down by one, since
        // `Vec::remove` shifts the whole tail.
        let removed_special = self.buffers[removed].special.clone();
        let about = notify::about_disk(&self.buffers[removed].document);
        self.notices.withdraw(&about);
        self.buffers.remove(removed);
        if let Some(session) = &mut self.review
            && session.buffer_index > removed
        {
            session.buffer_index -= 1;
        }

        // Closing the last real buffer (a file or [no name]) brings
        // *intro* back, unless the start_screen option is off or it was
        // *intro* itself being closed (docs/keys.md §5.13). Otherwise
        // a window that showed the closed buffer goes back to its own
        // previous buffer, or to the last one opened.
        let no_real_buffer = self.buffers.iter().all(|b| b.special.is_some());
        let bring_back_intro =
            no_real_buffer && self.config.start_screen && removed_special.as_deref() != Some(INTRO);
        let intro = if bring_back_intro {
            Some(self.intro_index_or_create())
        } else {
            None
        };
        if self.buffers.is_empty() {
            self.buffers.push(Buffer::new(Document::empty()));
        }
        let last = self.buffers.len() - 1;
        let mut window_ids: Vec<_> = self.windows.iter_mut().map(|(id, _)| id).collect();
        // Yours last: what it shows now is the buffer used last.
        window_ids.sort_by_key(|id| *id == self.active_window);
        let mut focus_lost = None;
        let mut uncovered = None;
        for id in window_ids {
            // Its window in the scratchpad goes with it, unless a rule
            // only borrowed that window (docs/decisions/
            // 0026-placement-notifications-scratchpad.md §4).
            if self.buffer_index_for(id) == removed && self.is_scratchpads_own(id) {
                let back = self.focus_after(id);
                uncovered = uncovered.or(self.covered_by(id));
                self.arrangement.remove(id);
                self.windows.remove(id);
                if id == self.active_window {
                    focus_lost = Some(back);
                }
                continue;
            }
            let Some(window) = self.windows.get(id) else {
                continue;
            };
            if window.buffer == removed {
                let target = intro
                    .or_else(|| {
                        window
                            .previous_buffer
                            .and_then(|uid| self.buffer_index_by_uid(uid))
                    })
                    .unwrap_or(last);
                let view = self.buffers[target].view_to_resume();
                self.buffers[target].last_used = next_stamp();
                let window = self.windows.get_mut(id).expect("checked above");
                window.buffer = target;
                window.session_group = None;
                window.set_view(view);
            } else if window.buffer > removed
                && let Some(window) = self.windows.get_mut(id)
            {
                window.buffer -= 1;
            }
        }
        self.settle_borrowed_windows();
        let back = self.uncover_or(uncovered, focus_lost.flatten());
        if focus_lost.is_some() {
            self.focus_back(back);
        }
        if intro.is_some() {
            self.show_start_screen();
        }
        if removed_special.as_deref() == Some(CONFIG_SCREEN) {
            self.close_config_file_window();
            self.config_screen = None;
            self.config_picker = None;
        }
        self.notify_external_change_active();
        self.flush_history();
    }

    /// Adjusts an arbitrary window's scroll so its own cursor stays
    /// visible in a `width` x `height` area — every visible window
    /// must stay scrolled to its own cursor every frame, not just the
    /// active one (docs/decisions/0015-windows.md §4); only updates
    /// `last_viewport` for the active window, since that field exists
    /// purely so keyboard-driven movement (Page Up/Down, visual-line
    /// Up/Down) on the active window knows its own last-drawn size
    /// without waiting for the next frame.
    pub fn ensure_cursor_visible_for_window(
        &mut self,
        window_id: crate::window::WindowId,
        width: usize,
        height: usize,
    ) {
        if window_id == self.active_window {
            self.last_viewport = (width, height);
        }
        let wrap = self.effective_wrap_for_window(window_id);
        let (document, window) = self.document_and_window_mut_for(window_id);

        if !wrap {
            let position = document.cursor_position(window.cursors.primary_ref());
            let visual_column = document.cursor_visual_column(window.cursors.primary_ref());

            if position.line < window.scroll.line {
                window.scroll = crate::wrap::ScrollAnchor {
                    line: position.line,
                    sub: 0,
                };
            } else if position.line >= window.scroll.line + height {
                window.scroll = crate::wrap::ScrollAnchor {
                    line: position.line + 1 - height,
                    sub: 0,
                };
            }

            if visual_column < window.scroll_left {
                window.scroll_left = visual_column;
            } else if width > 0 && visual_column >= window.scroll_left + width {
                window.scroll_left = visual_column + 1 - width;
            }
            return;
        }

        // Com a quebra ligada, nunca rola pro lado — a própria
        // quebra evita que uma linha precise disso (item 5 do
        // roadmap da etapa 0011-quebra-de-linha).
        window.scroll_left = 0;
        // An edit may have left fewer lines than it was scrolled by.
        let last_line = document.len_lines().saturating_sub(1);
        window.scroll.line = window.scroll.line.min(last_line);

        let position = document.cursor_position(window.cursors.primary_ref());
        let cursor_global = window.cursors.primary().position;
        let line_start = document.line_start_offset(position.line);
        let local_char = cursor_global - line_start;
        let segments = crate::wrap::segments_for_line(document, true, width, position.line);
        let cursor_sub = crate::wrap::segment_index_for_char(&segments, local_char);

        let anchor_start = crate::wrap::anchor_start_offset(document, true, width, window.scroll);
        if cursor_global < anchor_start {
            window.scroll = crate::wrap::ScrollAnchor {
                line: position.line,
                sub: cursor_sub,
            };
            return;
        }

        // Pode estar visível ou abaixo da janela — percorre pra
        // frente, no máximo `height` linhas visuais (nunca o
        // documento inteiro, item 7 do roadmap), pra descobrir qual
        // dos dois. Também se corrige por conta própria se a âncora
        // guardada estiver de alguma forma inválida (ex.: depois de
        // uma edição que encurtou o documento) — o mesmo caminho de
        // "não visível" resolve.
        let cursor_row_start = segments[cursor_sub].start_char;
        let visible = crate::wrap::forward_rows(document, true, width, window.scroll, height);
        let already_visible = visible.iter().any(|row| {
            row.logical_line == position.line && row.segment.start_char == cursor_row_start
        });
        if !already_visible {
            window.scroll = crate::wrap::backward_anchor(
                document,
                true,
                width,
                position.line,
                cursor_sub,
                height,
            );
        }
    }

    /// Pergunta só se algum buffer tiver alterações não salvas,
    /// dizendo quais — Ctrl+s só salva o buffer atual, então a mensagem
    /// deixa isso claro quando há mais de um.
    fn handle_quit_request(&mut self) {
        let modified: Vec<String> = self
            .buffers
            .iter()
            // A read-only buffer (review, the `sponsor` page) has no
            // file to save, so nothing to ask about.
            .filter(|b| b.has_unsaved_changes())
            .map(|b| buffer_name(&b.document, &self.catalog))
            .collect();

        if modified.is_empty() || self.quit_confirm_pending {
            self.should_quit = true;
            self.flush_history();
            return;
        }
        self.quit_confirm_pending = true;
        self.say(
            Said::Note,
            tr!(
                self.catalog,
                "buffer-quit-unsaved-confirm",
                "names" => modified.join(", "),
                "quit" => self.command_key_label("quit"),
                "save" => self.command_key_label("save")
            ),
        );
    }

    /// What a question about the active buffer is about, right now.
    fn asked_about_active(&self) -> AskedAbout {
        let buffer = &self.buffers[self.active_buffer_index()];
        AskedAbout {
            buffer: buffer.uid,
            revision: buffer.document.revision(),
            disk: buffer.document.disk_stamp(),
        }
    }

    /// Ctrl+s. Confere antes se o arquivo mudou no disco desde a
    /// última leitura/escrita do ae (docs/decisions/0005 §1) — se
    /// mudou, pede confirmação (repetir a tecla) em vez de
    /// sobrescrever direto; a própria mudança externa já foi
    /// journalada no momento em que foi detectada, independente de
    /// confirmar ou não a sobrescrita aqui. A file that can't be
    /// checked (no longer UTF-8, unreadable) counts as changed.
    fn save(&mut self) {
        self.quit_confirm_pending = false;
        self.close_confirm_pending = None;

        if self.buffers[self.active_buffer_index()].read_only {
            self.say(Said::Error, tr!(self.catalog, "buffer-read-only"));
            return;
        }

        // Before the check: a change that lands in between asks again.
        let about = self.asked_about_active();
        let active = self.active_buffer_index();
        let found = self.check_external_change_at(active);
        let unchecked = found.is_err();
        let waits = self.buffers[active].hook_wait.is_some();
        if (unchecked || waits || self.document().external_change_pending())
            && self.external_overwrite_confirm_pending != Some(about)
        {
            self.external_overwrite_confirm_pending = Some(about);
            self.say(
                Said::Note,
                tr!(
                    self.catalog,
                    "buffer-save-overwrite-confirm",
                    "name" => buffer_name(self.document(), &self.catalog),
                    "save" => self.command_key_label("save"),
                    "reload" => self.command_key_label("reload-buffer")
                ),
            );
            return;
        }
        // After the question above, whose answer is kept: a yes here
        // saves again from the start.
        if let Some(folder) = missing_folder::missing_folder(self.document()) {
            if let Ok(Some(notice)) = found {
                self.notify(notice);
            }
            self.ask_to_create_folder(folder);
            return;
        }
        self.external_overwrite_confirm_pending = None;
        self.reload_confirm_pending = None;
        // You write over it: no hook will find it there.
        if waits && let Ok(Some(change)) = self.document_mut().check_external_change() {
            self.journal_disk_change(active, history_key(self.document()), change);
        }
        // With the question above, a notification would say it twice.
        if let Ok(Some(notice)) = found {
            self.notify(notice);
        }

        let file = buffer_name(self.document(), &self.catalog);
        let (kind, message) = match self.save_buffer(self.active_buffer_index()) {
            Ok(true) => {
                let (kind, saved) = self
                    .reload_config_if_relevant(&file)
                    .unwrap_or_else(|| (Said::Done, tr!(self.catalog, "buffer-save-ok")));
                let not_kept = self.document().permissions_not_kept();
                (kind, saved_message(&self.catalog, saved, not_kept))
            }
            Ok(false) => (Said::Error, tr!(self.catalog, "buffer-save-no-name")),
            Err(err) => (
                Said::Error,
                tr!(self.catalog, "buffer-save-error", "error" => error_text(&self.catalog, &err)),
            ),
        };
        self.say(kind, message);
        self.flush_history();
    }

    /// Writes buffer `index` to its file, and tells the history it is
    /// yours. `false` if it has no name. Every save of a buffer goes
    /// through here.
    fn save_buffer(&mut self, index: usize) -> io::Result<bool> {
        let journal = self.journal_mark();
        let saved = self.buffers[index].document.save()?;
        if saved {
            self.buffers[index].journal_read = journal;
            // What it waited for is written over: a later change is another.
            self.buffers[index].hook_wait = None;
            self.record_last_save(&self.buffers[index].document);
            let about = notify::about_disk(&self.buffers[index].document);
            self.notices.withdraw_alarm(&about);
        }
        Ok(saved)
    }

    /// `document` was just saved: an agent's hook that finds this
    /// content on the disk knows it for yours, already in the journal,
    /// and doesn't record it again as an external change
    /// (`ae_history::record_last_save`, as `ae --mcp` does). A failure
    /// is only that duplicate, never a failed save.
    fn record_last_save(&self, document: &Document) {
        if let Some(history_dir) = self.history_dir() {
            let _ = ae_history::record_last_save(
                &history_dir,
                &history_key(document),
                document.full_text().as_bytes(),
                Author::User,
            );
        }
    }

    /// Ctrl+r: recarrega o buffer atual a partir do disco — resolve
    /// de propósito uma mudança externa detectada, ou simplesmente
    /// "sei que mudei isto fora do ae". Pede confirmação (repetir a
    /// tecla) se houver alterações locais não salvas, já que
    /// recarregar as descarta — mesmo risco que fechar o buffer.
    fn reload_buffer(&mut self) {
        self.quit_confirm_pending = false;
        self.close_confirm_pending = None;

        if self.buffers[self.active_buffer_index()].read_only {
            self.say(Said::Error, tr!(self.catalog, "buffer-read-only"));
            return;
        }

        let about = self.asked_about_active();
        if self.document().is_modified() && self.reload_confirm_pending != Some(about) {
            self.reload_confirm_pending = Some(about);
            self.say(
                Said::Note,
                tr!(
                    self.catalog,
                    "buffer-reload-confirm",
                    "name" => buffer_name(self.document(), &self.catalog),
                    "reload" => self.command_key_label("reload-buffer")
                ),
            );
            return;
        }
        self.reload_confirm_pending = None;
        self.external_overwrite_confirm_pending = None;

        self.notices.command_ran(
            SystemAction::ReloadBuffer.command_name(),
            Some(&notify::about_disk(self.document())),
        );
        let file = history_key(self.document());
        let buffer = self.active_buffer_index();
        let journal = self.journal_mark();
        match self.document_mut().reload() {
            Ok(Some(change)) => {
                self.buffers[buffer].journal_read = journal;
                self.buffers[buffer].hook_wait = None;
                self.clamp_windows_on_buffer(buffer);
                self.journal_record_for(
                    file,
                    "reload",
                    change.from,
                    change.to,
                    change.removed,
                    change.inserted,
                );
                self.say(Said::Done, tr!(self.catalog, "buffer-reload-ok"));
            }
            Ok(None) => self.say(Said::Note, tr!(self.catalog, "buffer-reload-already-synced")),
            Err(err) => self.say(Said::Error,
                tr!(self.catalog, "buffer-reload-error", "error" => error_text(&self.catalog, &err)),
            ),
        }
    }

    /// The active buffer was opened, or shown again: tells if its file
    /// changed on the disk meanwhile.
    fn notify_external_change_active(&mut self) {
        let index = self.active_buffer_index();
        if let Ok(Some(notice)) = self.check_external_change_at(index) {
            self.notify(notice);
        }
    }

    /// Confere **todo buffer aberto** contra o disco — um `stat` por
    /// buffer, barato (docs/decisions/0005 §1: "de forma leve, a cada
    /// poucos segundos"). Chamado pela checagem periódica e por
    /// `handle_focus_gained`. One notification for each buffer whose
    /// file changed.
    pub fn check_external_changes(&mut self) {
        for index in 0..self.buffers.len() {
            if let Ok(Some(notice)) = self.check_external_change_at(index) {
                self.notify(notice);
            }
        }
        self.check_config_files();
    }

    /// O terminal recuperou o foco (`Event::FocusGained` do
    /// crossterm) — o caso mais comum de um editor externo ou um
    /// `git checkout` acontecerem enquanto o usuário estava noutra
    /// janela (docs/decisions/0005 §1).
    pub fn handle_focus_gained(&mut self) {
        self.notices.set_focused(true, clock::now());
        self.check_external_changes();
    }

    /// The terminal lost the focus: from now on, what ae says also goes
    /// to the desktop.
    pub fn handle_focus_lost(&mut self) {
        self.notices.set_focused(false, clock::now());
    }

    /// A conferência de verdade pra um buffer: `stat`, e só lê o
    /// conteúdo se `mtime`/tamanho mudaram. Se uma mudança externa for
    /// confirmada, journala como `Author::External` na hora (mesmo que
    /// o usuário nunca chegue a recarregar) e devolve a notificação pra
    /// avisar (docs/decisions/0026-placement-notifications-scratchpad.md
    /// §3): an alarm when you must do something, an info when it
    /// reloaded, and none if the change was an agent's save, which the
    /// agent's own notification covers. Nothing happens while a hook may
    /// still say the change is an agent's
    /// ([`Self::waits_for_the_hook`]). Falha de E/S ao conferir (ex.:
    /// pasta removida) não trava a interface: only `save` acts on the
    /// error, by asking first.
    fn check_external_change_at(&mut self, index: usize) -> io::Result<Option<Notice>> {
        let file = buffer_name(&self.buffers[index].document, &self.catalog);
        let key = history_key(&self.buffers[index].document);
        let about = notify::about_disk(&self.buffers[index].document);
        if self.waits_for_the_hook(index, &key) {
            return Ok(None);
        }
        // Asked before the file is read: what comes after is for next time.
        let journal = self.journal_mark();
        let Some(change) = self.buffers[index].document.check_external_change()? else {
            let buffer = &mut self.buffers[index];
            if !buffer.document.external_change_pending() {
                buffer.journal_read = journal;
            }
            return Ok(None);
        };
        let steps = self.journal_disk_change(index, key, change);

        if self.buffers[index].document.is_modified() {
            let text = tr!(self.catalog, "buffer-external-change-pending", "file" => file);
            let notice = Notice::alarm(notify::DISK, text);
            return Ok(Some(notice.action("reload-buffer").about(about)));
        }

        // Buffer limpo: não há edição local pra perder, então
        // recarrega sozinho em vez de só avisar e esperar `Ctrl+r`
        // (revisão da etapa 3c) — o evento em si já foi journalado
        // acima como `Author::External`; isto só sincroniza a
        // memória com o que `check_external_change` já confirmou que
        // o disco tem.
        // One undo step for each author.
        let (_, between) = steps.split_last().expect("somebody changed it");
        let between: Vec<_> = between.iter().map(|step| step.text.as_str()).collect();
        let buffer = &mut self.buffers[index];
        let notice = match buffer.document.reload_through(&between) {
            Ok(reloaded) => {
                buffer.journal_read = journal;
                let by_agents = steps
                    .iter()
                    .all(|step| matches!(step.author, Author::Ai { .. }));
                if let Some((_, revisions)) = reloaded {
                    let authors = steps.into_iter().map(|step| step.author);
                    buffer
                        .undo_authors
                        .extend(revisions.into_iter().zip(authors));
                }
                self.clamp_windows_on_buffer(index);
                // Whatever an alarm said about this file is over.
                self.notices.withdraw_alarm(&about);
                if by_agents {
                    return Ok(None);
                }
                Notice::info(
                    notify::DISK,
                    tr!(self.catalog, "buffer-external-change-auto-reloaded", "file" => file),
                )
            }
            Err(err) => Notice::error(
                notify::DISK,
                tr!(
                    self.catalog,
                    "buffer-external-change-reload-failed",
                    "file" => file,
                    "error" => error_text(&self.catalog, &err)
                ),
            ),
        };
        Ok(Some(notice.about(about)))
    }

    /// Whether the file of buffer `index` changed, nobody known did it, and
    /// an agent's edit of it is pending: the hook after it is about to say.
    /// For [`HOOK_WAIT`] at most from when ae saw the change, not from the
    /// record, which a permission prompt holds for minutes with the file
    /// as it was.
    fn waits_for_the_hook(&mut self, index: usize, file: &str) -> bool {
        let began = self.buffers[index].hook_wait.take();
        let Ok(Some(content)) = self.buffers[index].document.changed_on_disk() else {
            return false;
        };
        let Some(history_dir) = self.history_dir() else {
            return false;
        };
        // Before the last save: the hook writes that one first.
        if !ae_history::is_pending(&history_dir, file, content.as_bytes()).unwrap_or(false) {
            return false;
        }
        let last_save = ae_history::get_last_save(&history_dir, file)
            .ok()
            .flatten()
            .map(|last| last.hash);
        if last_save.as_deref() == Some(&ae_history::hash_content(content.as_bytes())) {
            return false;
        }
        let now = clock::now();
        let wait = began
            .filter(|wait| wait.last_save == last_save)
            .unwrap_or(HookWait {
                since: now,
                last_save,
            });
        let waits = now.saturating_duration_since(wait.since) < HOOK_WAIT;
        if waits {
            self.buffers[index].hook_wait = Some(wait);
        }
        waits
    }

    /// How far the journal goes now.
    fn journal_mark(&self) -> Option<ae_history::JournalMark> {
        ae_history::JournalMark::now(&self.history_dir()?)
    }

    /// Journals what nobody recorded yet of a change found in the file of
    /// buffer `index`: an agent's hook, or `ae --mcp`, records its own
    /// edits (issue #28). Returns the whole change by author, from the
    /// buffer's text if you didn't edit it, else from the file's.
    fn journal_disk_change(
        &mut self,
        index: usize,
        file: String,
        change: ae_text::TextChange,
    ) -> Vec<ae_history::DiskStep> {
        // What ae itself recorded has to be there to read.
        self.flush_history();
        let buffer = &self.buffers[index];
        let old = if buffer.document.is_modified() {
            change.removed.clone()
        } else {
            buffer.document.full_text()
        };
        let split = self.history_dir().and_then(|history_dir| {
            let since = buffer.journal_read.as_ref();
            ae_history::split_disk_change(&history_dir, &file, since, &old, &change.inserted).ok()
        });
        let Some(split) = split else {
            let step = ae_history::DiskStep {
                author: Author::External,
                text: change.inserted.clone(),
            };
            self.journal_record_external(file, change);
            return vec![step];
        };
        if split.journaled != change.inserted {
            let unrecorded = ae_text::TextChange {
                from: 0,
                to: split.journaled.chars().count(),
                removed: split.journaled,
                inserted: change.inserted,
            };
            self.journal_record_external(file, unrecorded);
        }
        split.steps
    }

    /// Registra uma mudança externa no journal — como `journal_record_for`,
    /// mas com `Author::External` em vez de `Author::User`, e sem
    /// marcar `file` como rastreado (`ae_history::ensure_tracked`):
    /// uma mudança externa não é uma edição do ae, então não deveria
    /// iniciar o rastreamento de um arquivo que o ae ainda não tinha
    /// tocado (docs/decisions/0005 §4) — só a primeira edição de
    /// verdade (`journal_record_for`) faz isso.
    fn journal_record_external(&mut self, file: String, change: ae_text::TextChange) {
        // From here on this is what the disk is known to have: the
        // agent's hook would record the same change again, and a change
        // back to your last save would pass for one already recorded.
        if let Some(history_dir) = self.history_dir() {
            let _ = ae_history::record_last_save(
                &history_dir,
                &file,
                change.inserted.as_bytes(),
                Author::External,
            );
        }
        let Ok(mut guard) = self.history.lock() else {
            return;
        };
        let Some(journal) = guard.as_mut() else {
            return;
        };
        let now = ae_history::now_unix();
        let _ = journal.record(
            now,
            Author::External,
            "external-change".to_string(),
            file,
            change.from,
            change.to,
            change.removed,
            change.inserted,
        );
    }

    /// Undoes the last edit of the active buffer and puts back the
    /// selections it started from — every cursor of a multi-cursor
    /// edit (docs/decisions/0018-multiple-selections.md §3). An undo is
    /// journaled as its own change (a group, with several regions) and
    /// ends the window's multi-cursor session: the next edit starts a
    /// new group (ADR 0018 §4).
    fn undo(&mut self) {
        let (doc, cursors) = self.document_and_cursors_mut();
        match doc.undo_cursors(cursors) {
            Some(changes) => self.record_history_travel(Author::User, "undo", changes),
            None => self.say(Said::Error, tr!(self.catalog, "buffer-undo-none")),
        }
    }

    /// `U`: every edit since the last save or load undone, as one
    /// change in the journal. `! U` brings them back.
    fn undo_to_saved(&mut self) {
        let (doc, cursors) = self.document_and_cursors_mut();
        match doc.undo_to_saved(cursors) {
            Some(changes) => self.record_history_travel(Author::User, "undo", changes),
            None => self.say(Said::Error, tr!(self.catalog, "buffer-undo-to-saved-none")),
        }
    }

    /// `! u`, or `! U` (`all`): brings back one undone edit, or every
    /// one. Each is journaled as its own change by the author of the
    /// edit it brings back; `all` journals a run of edits by the same
    /// author as one.
    fn redo(&mut self, all: bool) {
        let authors = self.buffers[self.active_buffer_index()]
            .undo_authors
            .clone();
        let author_of = |revision| authors.get(&revision).cloned().unwrap_or(Author::User);
        let mut redone = false;
        while let Some(next) = self.document_mut().redo_revision() {
            let author = author_of(next);
            let (doc, cursors) = self.document_and_cursors_mut();
            let Some(changes) =
                doc.redo_while(cursors, |revision| all && author_of(revision) == author)
            else {
                break;
            };
            self.record_history_travel(author, "redo", changes);
            redone = true;
            if !all {
                break;
            }
        }
        if !redone {
            self.say(Said::Error, tr!(self.catalog, "buffer-redo-none"));
        }
    }

    /// After an undo or a redo of the active buffer: the other windows
    /// follow it, the journal records it, and the window's multi-cursor
    /// session ends.
    fn record_history_travel(
        &mut self,
        author: Author,
        command: &str,
        changes: Vec<ae_text::TextChange>,
    ) {
        self.propagate_active_edits(&changes);
        self.journal_changes_by(author, command, changes);
        if let Some(window) = self.windows.get_mut(self.active_window) {
            window.session_group = None;
        }
    }

    /// Journals what one edit of the active buffer did: a single region
    /// the usual way (`journal_record_by`, which may merge it with
    /// contiguous typing), several regions — undoing a replace-all — as
    /// one group (docs/decisions/0017-search-and-replace.md §6).
    fn journal_changes(&mut self, command: &str, changes: Vec<ae_text::TextChange>) {
        self.journal_changes_by(Author::User, command, changes);
    }

    fn journal_changes_by(
        &mut self,
        author: Author,
        command: &str,
        mut changes: Vec<ae_text::TextChange>,
    ) {
        let file = history_key(self.document());
        if changes.len() > 1 {
            self.journal_group_by(author, file, command, changes);
        } else if let Some(change) = changes.pop() {
            self.journal_record_by(author, file, command, change);
        }
    }

    /// Journals every region of one edit of the active buffer as one
    /// group (docs/decisions/0017-search-and-replace.md §6) — never
    /// merged with typing around it, even with a single region (a
    /// replace with one match is still one replace).
    fn journal_group(&mut self, command: &str, changes: Vec<ae_text::TextChange>) {
        let file = history_key(self.document());
        self.journal_group_for(file, command, changes);
    }

    /// [`Self::journal_group`] for any buffer's history key — review's
    /// group reject edits a buffer that may not be the active one.
    fn journal_group_for(
        &mut self,
        file: String,
        command: &str,
        changes: Vec<ae_text::TextChange>,
    ) {
        self.journal_group_by(Author::User, file, command, changes);
    }

    fn journal_group_by(
        &mut self,
        author: Author,
        file: String,
        command: &str,
        changes: Vec<ae_text::TextChange>,
    ) {
        if changes.is_empty() {
            return;
        }
        if file != UNNAMED_HISTORY_KEY
            && let Some(history_dir) = self.history_dir()
        {
            let disk_content = std::fs::read(&file).ok();
            let _ = ae_history::ensure_tracked(&history_dir, &file, disk_content.as_deref());
        }
        let Ok(mut guard) = self.history.lock() else {
            return;
        };
        let Some(journal) = guard.as_mut() else {
            return;
        };
        let grouped: Vec<ae_history::GroupedChange> = changes
            .into_iter()
            .map(|change| ae_history::GroupedChange {
                from: change.from,
                to: change.to,
                removed: change.removed,
                inserted: change.inserted,
            })
            .collect();
        let _ = journal.record_group(ae_history::now_unix(), author, command, file, &grouped);
    }

    /// `@ n`: cria um checkpoint nomeado com o estado atual de
    /// **todo arquivo rastreado** do projeto — não só os que mudaram
    /// desde o checkpoint anterior (correção de
    /// docs/decisions/0005 §4: só assim restaurar um checkpoint antigo
    /// sabe o estado de um arquivo tocado por primeira vez depois
    /// dele). O conteúdo vem do buffer aberto, se houver um, senão do
    /// disco (`current_content_for`) — um arquivo rastreado que não
    /// está mais aberto como buffer ainda entra no checkpoint. Faz
    /// flush do journal antes, pra que todo arquivo editado até agora
    /// já esteja rastreado.
    fn checkpoint_new(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            self.say(Said::Error, tr!(self.catalog, "checkpoint-no-name-given"));
            return;
        }
        let Some(history_dir) = self.history_dir() else {
            self.say(Said::Error, tr!(self.catalog, "history-not-available"));
            return;
        };
        self.flush_history();

        // Before the files are read: an agent's edit made meanwhile is
        // then never older than a checkpoint that doesn't have it.
        let now = ae_history::now_unix();
        let tracked = ae_history::list_tracked(&history_dir).unwrap_or_default();
        let files: Vec<(String, Vec<u8>)> = tracked
            .iter()
            .filter_map(|entry| {
                let content = self.current_content_for(&entry.path)?;
                Some((entry.path.clone(), content))
            })
            .collect();

        if files.is_empty() {
            self.say(
                Said::Error,
                tr!(self.catalog, "checkpoint-no-tracked-files"),
            );
            return;
        }

        match ae_history::create_checkpoint(&history_dir, name, Author::User, now, false, &files) {
            Ok(created) => self.say(
                Said::Done,
                checkpoint_created_message(&self.catalog, &created),
            ),
            Err(err) => self.say(
                Said::Error,
                tr!(
                    self.catalog,
                    "checkpoint-create-error",
                    "error" => error_text(&self.catalog, &err)
                ),
            ),
        }
    }

    /// `* @`: the project's checkpoints, newest first, to filter and
    /// pick from, with the same preview as `* h`. `Enter` compares the
    /// selected one with now, `Alt+Enter` restores it.
    fn checkpoint_list(&mut self) {
        self.open_checkpoint_picker(CheckpointPurpose::Browse);
    }

    /// `* @`'s `Enter`: what has changed since `checkpoint`, as text to
    /// read. The same comparison the review makes: the open buffers,
    /// or the disk, against the checkpoint.
    fn compare_checkpoint_with_now(
        &mut self,
        checkpoint: &CheckpointManifest,
        all: &[CheckpointManifest],
    ) {
        let Some(history_dir) = self.history_dir() else {
            self.say(Said::Error, tr!(self.catalog, "history-not-available"));
            return;
        };
        let mut hunks = self.gather_review_hunks(checkpoint, &history_dir);
        self.relative_hunk_files(&mut hunks);
        let mut lines = Vec::new();
        let mut file: Option<&str> = None;
        for hunk in &hunks {
            if file != Some(hunk.file.as_str()) {
                if file.is_some() {
                    lines.push(String::new());
                }
                lines.push(format!("=== {} ===", hunk.file));
                file = Some(&hunk.file);
            }
            lines.push(format!(
                "@@ -{} +{} @@",
                hunk.before_start_line, hunk.after_start_line
            ));
            lines.extend(hunk.before.lines().map(|line| format!("-{line}")));
            lines.extend(hunk.after.lines().map(|line| format!("+{line}")));
        }
        if lines.is_empty() {
            lines.push(tr!(self.catalog, "checkpoint-diff-now-empty"));
        }
        self.overlay = Some(Overlay {
            title: tr!(
                self.catalog,
                "checkpoint-diff-now-title",
                "from" => checkpoint_title(&self.catalog, checkpoint, all)
            ),
            lines: lines.into_iter().map(plain_line).collect(),
            scroll: 0,
        });
    }

    /// `@ =`: diff entre os dois checkpoints mais recentes, num
    /// `Overlay`. Comparar dois checkpoints quaisquer (escolhidos pelo
    /// usuário) fica pra quando houver uma lista navegável — por ora,
    /// os dois últimos já cobrem o caso comum de revisar a última
    /// tarefa.
    fn checkpoint_diff(&mut self) {
        let Some(history_dir) = self.history_dir() else {
            self.say(Said::Error, tr!(self.catalog, "history-not-available"));
            return;
        };
        let checkpoints = ae_history::list_checkpoints(&history_dir).unwrap_or_default();
        if checkpoints.len() < 2 {
            self.say(Said::Error, tr!(self.catalog, "checkpoint-diff-need-two"));
            return;
        }
        let from = &checkpoints[checkpoints.len() - 2];
        let to = &checkpoints[checkpoints.len() - 1];
        match ae_history::diff(&history_dir, &from.id, &to.id) {
            Ok(diffs) => {
                let mut lines = Vec::new();
                for d in diffs.iter().filter(|d| d.change != FileChange::Unchanged) {
                    lines.push(format!("=== {} ({:?}) ===", d.path, d.change));
                    lines.extend(d.unified.lines().map(str::to_string));
                    lines.push(String::new());
                }
                if lines.is_empty() {
                    lines.push(tr!(self.catalog, "checkpoint-diff-empty"));
                }
                self.overlay = Some(Overlay {
                    title: tr!(
                        self.catalog,
                        "checkpoint-diff-title",
                        "from" => checkpoint_title(&self.catalog, from, &checkpoints),
                        "to" => checkpoint_title(&self.catalog, to, &checkpoints)
                    ),
                    lines: lines.into_iter().map(plain_line).collect(),
                    scroll: 0,
                });
            }
            Err(err) => self.say(
                Said::Error,
                tr!(
                    self.catalog,
                    "checkpoint-diff-error",
                    "error" => error_text(&self.catalog, &err)
                ),
            ),
        }
    }

    /// `@ -`: autoria (histórico de edições) do arquivo do
    /// buffer ativo, num `Overlay` — ver `ae_history::file_history`.
    fn checkpoint_blame(&mut self) {
        let Some(history_dir) = self.history_dir() else {
            self.say(Said::Error, tr!(self.catalog, "history-not-available"));
            return;
        };
        let file = buffer_name(self.document(), &self.catalog);
        let key = history_key(self.document());
        self.flush_history();
        match ae_history::file_history(&history_dir, &key) {
            Ok(entries) if entries.is_empty() => {
                self.say(
                    Said::Note,
                    tr!(
                        self.catalog,
                        "checkpoint-blame-empty",
                        "file" => file
                    ),
                );
            }
            Ok(entries) => {
                let commits = match self.authorship.commits.is_on() {
                    true => crate::last_commit::commits_of(Path::new(&key)),
                    false => Vec::new(),
                };
                let lines = blame_lines(&self.catalog, &entries, &commits);
                self.overlay = Some(Overlay {
                    title: tr!(self.catalog, "checkpoint-blame-title", "file" => file),
                    lines,
                    scroll: 0,
                });
            }
            Err(err) => self.say(
                Said::Error,
                tr!(
                    self.catalog,
                    "checkpoint-blame-error",
                    "error" => error_text(&self.catalog, &err)
                ),
            ),
        }
    }

    /// O checkpoint "antes" padrão (ADR 0008 §1): o automático mais
    /// recente cujo autor é `Author::Ai { .. }` — a sessão de IA mais
    /// recente. `None` se não houver nenhum ainda.
    fn default_review_checkpoint(checkpoints: &[CheckpointManifest]) -> Option<String> {
        checkpoints
            .iter()
            .rev()
            .find(|c| c.automatic && matches!(c.author, Author::Ai { .. }))
            .map(|c| c.id.clone())
    }

    /// The hunks, synthetic-buffer text and accept/reject counts for
    /// reviewing `checkpoint` — shared by `open_review` (building a
    /// review session from scratch, or loading a different checkpoint
    /// into an already-open one) and `rebuild_review` (recomputing
    /// the same session's checkpoint after an edit/accept/reject).
    fn compute_review_contents(
        &self,
        checkpoint: &CheckpointManifest,
        history_dir: &Path,
    ) -> (Vec<ReviewHunk>, String, usize, usize, usize) {
        let mut hunks = self.gather_review_hunks(checkpoint, history_dir);
        let decided = self
            .review
            .as_ref()
            .filter(|session| session.from_checkpoint == checkpoint.id)
            .map(ReviewSession::decided_counts)
            .unwrap_or_default();
        let text = render_review_buffer(&self.catalog, &mut hunks, decided);
        let total_hunks = hunks.len();
        let accepted = hunks
            .iter()
            .filter(|h| h.decision == Some(ae_history::ReviewDecision::Accepted))
            .count();
        let rejected = hunks
            .iter()
            .filter(|h| h.decision == Some(ae_history::ReviewDecision::Rejected))
            .count();
        (hunks, text, total_hunks, accepted, rejected)
    }

    /// `@ h`: abre a revisão numa janela nova, ao lado da janela
    /// ativa (docs/decisions/0015-windows.md §5, PR 2) — no checkpoint
    /// padrão, sem lista. `checkpoint_override` (`Some`, de
    /// `* h`) troca o "antes" por outro checkpoint escolhido. Se
    /// já há uma revisão aberta, não cria uma segunda janela/buffer:
    /// carrega o checkpoint (o mesmo, ou outro escolhido via
    /// `* h`) na janela já existente e só dá foco a ela.
    fn open_review(&mut self, checkpoint_override: Option<String>) {
        let Some(history_dir) = self.history_dir() else {
            self.say(Said::Error, tr!(self.catalog, "history-not-available"));
            return;
        };
        let checkpoints = ae_history::list_checkpoints(&history_dir).unwrap_or_default();
        let checkpoint_id = match checkpoint_override {
            Some(id) => id,
            None => match Self::default_review_checkpoint(&checkpoints) {
                Some(id) => id,
                None => {
                    self.say(Said::Error, tr!(self.catalog, "review-no-ai-session"));
                    return;
                }
            },
        };
        let Some(checkpoint) = checkpoints.iter().find(|c| c.id == checkpoint_id) else {
            self.say(
                Said::Error,
                tr!(
                    self.catalog,
                    "checkpoint-not-found-by-id",
                    "id" => checkpoint_id
                ),
            );
            return;
        };

        let since = review_screen::Since::of(&self.catalog, checkpoint, &checkpoints);

        // What you last typed may still be in memory, and the review
        // looks for authors in the journal on disk.
        self.flush_history();
        let (hunks, text, total_hunks, accepted, rejected) =
            self.compute_review_contents(checkpoint, &history_dir);

        if let Some(session) = &mut self.review {
            if session.from_checkpoint != checkpoint_id {
                session.decisions.clear();
                session.undone.clear();
            }
            session.from_checkpoint = checkpoint_id;
            session.since = since;
            session.hunks = hunks;
            session.total_hunks = total_hunks;
            session.accepted = accepted;
            session.rejected = rejected;
            session.journal_stat = journal_stat(&history_dir);
            let buffer_index = session.buffer_index;
            let uid = self.buffers[buffer_index].uid;
            let mut scratch = ae_text::Cursor::at_start();
            self.buffers[buffer_index]
                .document
                .replace_all(&mut scratch, &text);
            self.clamp_windows_on_buffer(buffer_index);
            self.select_first_review_hunk();
            self.open_buffer(uid);
            self.status_message = None;
            return;
        }

        let mut document = Document::empty();
        let mut scratch = ae_text::Cursor::at_start();
        document.replace_all(&mut scratch, &text);
        document.set_cursor(&mut scratch, 0);
        self.buffers.push(Buffer::new_special(document, REVIEW));
        let buffer_index = self.buffers.len() - 1;

        let uid = self.buffers[buffer_index].uid;
        let Some(opened) = self.open_buffer(uid) else {
            return;
        };

        let journal_stat = journal_stat(&history_dir);
        self.review = Some(ReviewSession {
            from_checkpoint: checkpoint_id,
            since,
            started_at: ae_history::now_unix(),
            buffer_index,
            window_id: opened.window,
            origin_window: opened.origin,
            hunks,
            total_hunks,
            accepted,
            rejected,
            undone: Vec::new(),
            decisions: HashMap::new(),
            journal_stat,
        });
        self.select_first_review_hunk();
        self.sync_modal_for_active_window();
        self.status_message = None;
    }

    /// Puts the review's cursor on the first hunk still to decide, or on
    /// the first there is.
    fn select_first_review_hunk(&mut self) {
        let Some(session) = &self.review else {
            return;
        };
        let (window, buffer) = (session.window_id, session.buffer_index);
        let left = |hunk: &&ReviewHunk| hunk.decision != Some(ae_history::ReviewDecision::Accepted);
        let first = session.hunks.iter().find(left).or(session.hunks.first());
        let line = first.map_or(0, ReviewHunk::stop_line);
        let document = &self.buffers[buffer].document;
        let offset = document.line_start_offset(line);
        if let Some(window) = self.windows.get_mut(window) {
            document.set_cursor(window.cursors.collapsed_mut(), offset);
        }
    }

    /// `* @` and `* h`: the checkpoints, newest first, to pick from.
    /// The review's starts on its default one (above).
    fn open_checkpoint_picker(&mut self, purpose: CheckpointPurpose) {
        let Some(history_dir) = self.history_dir() else {
            self.say(Said::Error, tr!(self.catalog, "history-not-available"));
            return;
        };
        let checkpoints = match ae_history::list_checkpoints(&history_dir) {
            Ok(checkpoints) => checkpoints,
            Err(err) => {
                self.say(
                    Said::Error,
                    tr!(
                        self.catalog,
                        "checkpoint-list-error",
                        "error" => error_text(&self.catalog, &err)
                    ),
                );
                return;
            }
        };
        if checkpoints.is_empty() {
            self.say(Said::Note, tr!(self.catalog, "checkpoint-list-empty"));
            return;
        }
        let default_id = match purpose {
            CheckpointPurpose::Review => Self::default_review_checkpoint(&checkpoints),
            CheckpointPurpose::Browse => None,
        };
        let mut ordered = checkpoints;
        ordered.reverse();
        let selected = default_id
            .as_ref()
            .and_then(|id| ordered.iter().position(|c| c.id == *id))
            .unwrap_or(0);
        let names = ordered
            .iter()
            .map(|checkpoint| {
                format!(
                    "{} {}",
                    checkpoint_label(&self.catalog, checkpoint, &ordered),
                    format_author(&self.catalog, &checkpoint.author)
                )
            })
            .collect();
        let mut picker = CheckpointPicker::new(purpose, ordered, names, selected);
        picker.default = default_id;
        self.checkpoint_picker = Some(picker);
        self.refresh_review_preview();
    }

    /// A history key is the file's full path: shown from the project.
    fn relative_hunk_files(&self, hunks: &mut [ReviewHunk]) {
        if let Some(root) = self.project_root() {
            for hunk in hunks {
                if let Ok(relative) = Path::new(&hunk.file).strip_prefix(root) {
                    hunk.file = relative.display().to_string();
                }
            }
        }
    }

    /// Works out the preview of the checkpoint selected in `* @` or
    /// `* h`, unless it is already the one shown.
    fn refresh_review_preview(&mut self) {
        let Some(history_dir) = self.history_dir() else {
            return;
        };
        let Some(picker) = &self.checkpoint_picker else {
            return;
        };
        let Some(checkpoint) = picker.selected_checkpoint() else {
            return;
        };
        if picker
            .preview
            .as_ref()
            .is_some_and(|preview| preview.checkpoint == checkpoint.id)
        {
            return;
        }
        let mut hunks = self.gather_review_hunks(checkpoint, &history_dir);
        self.relative_hunk_files(&mut hunks);
        let mut files: Vec<(String, usize, usize)> = Vec::new();
        for hunk in &hunks {
            let added = hunk.after.lines().count();
            let removed = hunk.before.lines().count();
            match files.iter_mut().find(|(file, ..)| *file == hunk.file) {
                Some((_, a, r)) => {
                    *a += added;
                    *r += removed;
                }
                None => files.push((hunk.file.clone(), added, removed)),
            }
        }
        let first = hunks.first().map(|hunk| PreviewHunk {
            file: hunk.file.clone(),
            number: 1,
            of: hunks.iter().filter(|h| h.file == hunk.file).count(),
            before: hunk.before.clone(),
            before_start_line: hunk.before_start_line,
            after: hunk.after.clone(),
            after_start_line: hunk.after_start_line,
            who: crate::margin::Who::first_of(&hunk.authors),
            authors: authors_with_sessions(&self.catalog, &hunk.authors),
        });
        let preview = CheckpointPreview {
            checkpoint: checkpoint.id.clone(),
            files,
            first,
        };
        if let Some(picker) = &mut self.checkpoint_picker {
            picker.preview = Some(preview);
        }
    }

    /// While `* @` or `* h` is open. Typing filters; `Esc` closes.
    fn handle_checkpoint_picker_key(&mut self, key: KeyEvent) {
        let Some(picker) = &mut self.checkpoint_picker else {
            return;
        };
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.checkpoint_picker = None,
            KeyCode::Down => picker.move_selection(1),
            KeyCode::Up => picker.move_selection(-1),
            KeyCode::Backspace => picker.backspace(),
            KeyCode::Char(c) if !alt && !ctrl => picker.push_char(c),
            KeyCode::Enter => {
                let purpose = picker.purpose;
                let Some(checkpoint) = picker.selected_checkpoint().cloned() else {
                    return;
                };
                let all = picker.all().to_vec();
                match (purpose, alt) {
                    (CheckpointPurpose::Review, false) => {
                        self.checkpoint_picker = None;
                        self.open_review(Some(checkpoint.id));
                    }
                    (CheckpointPurpose::Browse, false) => {
                        self.checkpoint_picker = None;
                        self.compare_checkpoint_with_now(&checkpoint, &all);
                    }
                    (CheckpointPurpose::Browse, true) => {
                        let again = tr!(
                            self.catalog,
                            "checkpoint-restore-confirm-again",
                            "key" => crate::ui::key_text(Key::with_alt(AeKeyCode::Enter), false)
                        );
                        if self.restore_found_checkpoint(checkpoint, &all, again) {
                            self.checkpoint_picker = None;
                        }
                    }
                    (CheckpointPurpose::Review, true) => {}
                }
                return;
            }
            _ => return,
        }
        self.refresh_review_preview();
    }

    /// Monta os trechos de uma revisão: para cada arquivo que o
    /// checkpoint rastreia, compara o texto de lá ("antes") contra o
    /// estado atual ("depois" — buffer aberto, se houver, senão o
    /// disco), via `ae_history::text_hunks`; cada trecho ganha
    /// autoria (`attribute_hunk`, "misto" incluído) e a marca já
    /// registrada, se houver (ADR 0008 §2/§5). Sem posição de buffer
    /// ainda — `render_review_buffer` preenche isso ao desenhar o
    /// texto.
    fn gather_review_hunks(
        &self,
        checkpoint: &CheckpointManifest,
        history_dir: &Path,
    ) -> Vec<ReviewHunk> {
        let marks =
            ae_history::marks_for_checkpoint(history_dir, &checkpoint.id).unwrap_or_default();

        // Todo arquivo rastreado, não só os que o manifesto do
        // checkpoint lista — mesma correção que `ae_history::restore`
        // já faz (ADR 0005 §4): um arquivo tocado pela primeira vez
        // **depois** do checkpoint (ex.: a primeira edição de uma
        // sessão de IA, que só rastreia o arquivo dentro do próprio
        // comando, depois do checkpoint automático já ter sido
        // preparado) não aparece em `checkpoint.files`, mas ainda tem
        // um original guardado em `crate::originals` desde a primeira
        // vez que foi tocado em todo o histórico do projeto — isso
        // nunca inclui arquivo demais: um arquivo rastreado há muito
        // tempo e sem mudança nenhuma desde então só dá `old == new`
        // mais abaixo, e é pulado.
        //
        // Uma chave inválida pra este projeto (relativa, de antes da
        // chave canônica, ou de um arquivo fora da raiz —
        // `ae_history::is_valid_project_key`) é ignorada aqui, nos
        // dois lados (`checkpoint.files` pode já carregar uma chave
        // dessas de um checkpoint de sessão antigo, de antes deste
        // filtro existir) — bug "chaves legadas": sem isto, ela
        // apareceria em toda revisão como "arquivo removido", e
        // aceitar/rejeitar esse trecho recriaria um arquivo no lugar
        // errado.
        let project_root = self.project_root();
        let originals = ae_history::list_tracked(history_dir).unwrap_or_default();
        let mut paths: Vec<String> = checkpoint
            .files
            .iter()
            .map(|f| f.path.clone())
            .chain(originals.iter().map(|o| o.path.clone()))
            .filter(|path| {
                let valid =
                    project_root.is_some_and(|root| ae_history::is_valid_project_key(root, path));
                if !valid {
                    tracing::debug!(
                        key = %path,
                        "revisão: chave de histórico inválida pra este projeto, ignorada"
                    );
                }
                valid
            })
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        paths.sort_unstable();

        let mut hunks = Vec::new();
        let mut group_summaries: HashMap<String, Option<ae_history::JournalGroupSummary>> =
            HashMap::new();
        for path in &paths {
            let old_text = text_before_review(history_dir, checkpoint, &originals, path);

            let Some(new_bytes) = self.current_content_for(path) else {
                // Arquivo rastreado pelo checkpoint, agora ausente —
                // nem buffer, nem disco. Se nunca teve conteúdo (não
                // existia nem no "antes"), não há nada pra revisar;
                // senão é um "arquivo removido" — um trecho só, com o
                // conteúdo antigo inteiro do lado "-" (ADR 0008,
                // revisão do PR).
                if old_text.is_empty() {
                    continue;
                }
                hunks.push(removed_file_hunk(
                    history_dir,
                    checkpoint,
                    path,
                    old_text,
                    &marks,
                ));
                continue;
            };
            let new_text = String::from_utf8_lossy(&new_bytes).into_owned();
            if old_text == new_text {
                continue;
            }

            let entries = ae_history::file_history(history_dir, path).unwrap_or_default();
            let entries: Vec<_> = entries.iter().collect();
            let file_hunks = hunks_since(checkpoint, path, &old_text, &new_text, &entries, &marks)
                .into_iter()
                .map(|(hunk, group)| {
                    let group = group.and_then(|id| {
                        let summary = group_summaries
                            .entry(id.clone())
                            .or_insert_with(|| {
                                ae_history::journal_group_summary(history_dir, &id).unwrap_or(None)
                            })
                            .clone()?;
                        Some(ReviewGroup {
                            id,
                            summary,
                            header_line: 0,
                        })
                    });
                    ReviewHunk { group, ..hunk }
                })
                .collect();
            hunks.extend(group_hunks_together(file_hunks));
        }
        hunks
    }

    /// Works the open review out again, from the same checkpoint: after
    /// a hunk was accepted or rejected (ADR 0008 §3), or when the
    /// history changed. The session goes on.
    ///
    /// The cursor stays on its hunk, by `hash` (the same in every
    /// rebuild, ADR 0008 §5). If that one is gone, on the one now in its
    /// place in the list, which was the next.
    fn rebuild_review(&mut self) {
        let Some(history_dir) = self.history_dir() else {
            return;
        };
        let Some(checkpoint_id) = self.review.as_ref().map(|s| s.from_checkpoint.clone()) else {
            return;
        };
        let current_idx = self.current_review_hunk();
        let current_hash = current_idx.and_then(|idx| {
            self.review
                .as_ref()
                .map(|session| session.hunks[idx].hash.clone())
        });

        let checkpoints = ae_history::list_checkpoints(&history_dir).unwrap_or_default();
        let Some(checkpoint) = checkpoints.iter().find(|c| c.id == checkpoint_id) else {
            return;
        };
        self.flush_history();
        let (hunks, text, total_hunks, accepted, rejected) =
            self.compute_review_contents(checkpoint, &history_dir);

        let Some(session) = &mut self.review else {
            return;
        };
        session.hunks = hunks;
        session.total_hunks = total_hunks;
        session.accepted = accepted;
        session.rejected = rejected;
        session.journal_stat = journal_stat(&history_dir);
        let buffer_index = session.buffer_index;
        let window_id = session.window_id;

        let restore_idx = current_hash
            .and_then(|hash| session.hunks.iter().position(|h| h.hash == hash))
            .or(current_idx)
            .filter(|_| !session.hunks.is_empty())
            .map(|idx| idx.min(session.hunks.len() - 1));
        let header_line = restore_idx.map(|idx| session.hunks[idx].header_line);
        // `session` isn't read again below — the rest only needs
        // `buffer_index`/`window_id`/`header_line`, already copied
        // out, so `self.buffers`/`self.windows` (disjoint fields from
        // `self.review`) can be reached directly.

        // The buffer's own cursor result doesn't matter here — it's
        // a throwaway: the real window cursor is set explicitly right
        // below, from `header_line`.
        let mut scratch = ae_text::Cursor::at_start();
        self.buffers[buffer_index]
            .document
            .replace_all(&mut scratch, &text);
        // Any *other* window also showing the review buffer (e.g. one
        // left over from an edge case, not the normal flow) stays
        // within the rebuilt document's bounds; the review window's
        // own cursor is set explicitly right below, overriding
        // whatever this clamp gave it.
        self.clamp_windows_on_buffer(buffer_index);

        let offset = match header_line {
            Some(line) => self.buffers[buffer_index].document.line_start_offset(line),
            None => 0,
        };
        if let Some(window) = self.windows.get_mut(window_id) {
            self.buffers[buffer_index]
                .document
                .set_cursor(window.cursors.collapsed_mut(), offset);
        }
    }

    /// Enquanto a revisão está aberta, confere se o histórico do
    /// projeto mudou desde a última vez que os trechos foram montados
    /// — revisão viva (dogfood da revisão, achado 2): sem isto, uma
    /// sessão de `ae hook` rodando em paralelo (ADR 0009 §5) grava
    /// novas entradas no journal sem que nada avise o `ae`, e a
    /// revisão aberta fica presa no instante em que foi aberta até o
    /// usuário fechar e abrir de novo. Mesmo padrão de
    /// `check_external_changes`: `stat` barato (`journal_stat`) antes
    /// de pagar o custo de remontar os trechos de verdade
    /// (`rebuild_review` relê todo arquivo rastreado). Só
    /// chamada pela checagem periódica do laço principal, nunca no
    /// meio do tratamento de uma tecla — então nunca interrompe um
    /// aceitar/rejeitar em andamento (eles terminam, de um jeito ou
    /// de outro, antes do próximo tick rodar).
    pub fn check_review_live_update(&mut self) {
        let Some(history_dir) = self.history_dir() else {
            return;
        };
        let Some(session) = &self.review else {
            return;
        };
        let stat = journal_stat(&history_dir);
        if stat == session.journal_stat {
            return;
        }

        let old_total = session.total_hunks;
        self.rebuild_review();

        let Some(session) = &self.review else {
            return;
        };
        let delta = session.total_hunks as i64 - old_total as i64;
        if delta != 0 {
            self.notify_review_update(delta);
        }
    }

    fn note_review_decision(&mut self, hunk: &ReviewHunk, decision: ae_history::ReviewDecision) {
        if let Some(session) = &mut self.review {
            session
                .decisions
                .insert((hunk.file.clone(), hunk.hash.clone()), decision);
        }
    }

    /// Whether the open review still lists a hunk — with none, its keys
    /// have nothing to act on and the echo area doesn't offer them.
    pub(crate) fn review_has_hunks(&self) -> bool {
        self.review
            .as_ref()
            .is_some_and(|session| !session.hunks.is_empty())
    }

    /// The review's selected hunk: the one under the cursor of the
    /// review's own window (`ReviewSession::window_id`), never the active
    /// one, which may be another (docs/decisions/0015-windows.md §5). On a
    /// line that is no hunk's, the one before it, or the first. `None`
    /// only with no hunk at all.
    fn current_review_hunk(&self) -> Option<usize> {
        let session = self.review.as_ref()?;
        let cursor_line = self
            .document_for_window(session.window_id)
            .cursor_position(self.cursor_for_window(session.window_id))
            .line;
        let under = session.hunks.iter().position(|h| {
            (h.header_line..=h.body_end_line).contains(&cursor_line)
                || h.group
                    .as_ref()
                    .is_some_and(|g| g.header_line == cursor_line)
        });
        under.or_else(|| self.current_review_hunk_overall())
    }

    /// The review decision recorded at `line` (0-indexed, same
    /// convention as `ReviewHunk::header_line`) — `Some` only when
    /// `line` is exactly a hunk's header line and that hunk already
    /// carries a mark. `ui::review_line` uses this, not the
    /// catalog-translated "[reviewed]"/"[rejected]" text baked into
    /// the line itself, to decide the bold styling: a user's own
    /// `~/.config/ae/i18n/<language>.ftl` override can change that
    /// text, and styling must never depend on what a catalog string
    /// says (PR 4b review).
    #[cfg(test)]
    pub(crate) fn review_decision_at_line(
        &self,
        line: usize,
    ) -> Option<ae_history::ReviewDecision> {
        let session = self.review.as_ref()?;
        if let Some(first) = session
            .hunks
            .iter()
            .position(|h| h.group.as_ref().is_some_and(|g| g.header_line == line))
        {
            return group_decision(&session.hunks, first);
        }
        session
            .hunks
            .iter()
            .find(|h| h.header_line == line)
            .and_then(|h| h.decision)
    }

    /// `Enter`, dentro da revisão: aceita o trecho sob o cursor —
    /// marca como revisado (persiste), sem tocar em nenhum arquivo.
    fn review_accept(&mut self) {
        let Some(idx) = self.current_review_hunk() else {
            self.say(
                Said::Error,
                tr!(self.catalog, "review-no-hunk-under-cursor"),
            );
            return;
        };
        let Some(history_dir) = self.history_dir() else {
            return;
        };
        let Some(session) = &self.review else {
            return;
        };
        // A grouped hunk is accepted with its whole group
        // (docs/decisions/0017-search-and-replace.md §7).
        let members = review_group_members(&session.hunks, idx);
        for &member in &members {
            let hunk = &session.hunks[member];
            let mark = ae_history::ReviewMark {
                ts: ae_history::now_unix(),
                reviewer: Author::User,
                from_checkpoint: session.from_checkpoint.clone(),
                file: hunk.file.clone(),
                hunk_hash: hunk.hash.clone(),
                decision: ae_history::ReviewDecision::Accepted,
            };
            let _ = ae_history::record_mark(&history_dir, &mark);
        }
        let grouped = session.hunks[idx].group.is_some();
        let accepted: Vec<ReviewHunk> = members
            .iter()
            .map(|&member| session.hunks[member].clone())
            .collect();
        for hunk in &accepted {
            self.note_review_decision(hunk, ae_history::ReviewDecision::Accepted);
        }
        self.rebuild_review();
        let message = if grouped {
            tr!(self.catalog, "review-group-accepted", "count" => members.len())
        } else {
            tr!(self.catalog, "review-hunk-accepted")
        };
        self.say(Said::Done, message);
    }

    /// The hunks of the review not dealt with yet. A rejected one that
    /// is still listed is back (its rejection was undone in the file),
    /// so it counts.
    fn review_hunks_left(&self) -> Vec<ReviewHunk> {
        self.review
            .iter()
            .flat_map(|session| &session.hunks)
            .filter(|hunk| hunk.decision != Some(ae_history::ReviewDecision::Accepted))
            .cloned()
            .collect()
    }

    /// Records `decision` for `hunks`: the persisted mark, and this
    /// session's count.
    fn mark_review_hunks(&mut self, hunks: &[ReviewHunk], decision: ae_history::ReviewDecision) {
        let (Some(history_dir), Some(session)) = (self.history_dir(), &self.review) else {
            return;
        };
        let from_checkpoint = session.from_checkpoint.clone();
        for hunk in hunks {
            let mark = ae_history::ReviewMark {
                ts: ae_history::now_unix(),
                reviewer: Author::User,
                from_checkpoint: from_checkpoint.clone(),
                file: hunk.file.clone(),
                hunk_hash: hunk.hash.clone(),
                decision,
            };
            let _ = ae_history::record_mark(&history_dir, &mark);
            self.note_review_decision(hunk, decision);
        }
        if decision == ae_history::ReviewDecision::Rejected
            && let Some(session) = &mut self.review
        {
            session.undone.extend_from_slice(hunks);
        }
    }

    /// `a` in the review: accepts every hunk left, like `a` in the
    /// replace prompt's confirm step.
    fn review_accept_rest(&mut self) {
        let left = self.review_hunks_left();
        if left.is_empty() {
            self.say(Said::Note, tr!(self.catalog, "review-nothing-left"));
            return;
        }
        self.mark_review_hunks(&left, ae_history::ReviewDecision::Accepted);
        self.rebuild_review();
        self.say(
            Said::Done,
            tr!(self.catalog, "review-rest-accepted", "count" => left.len()),
        );
    }

    /// `U` in the review: rejects every hunk left. Each file gets one
    /// change (one undo step, one journal group), with the same checks as
    /// `u`: a hunk whose text isn't exactly what was left is refused,
    /// with its whole group, and the others go on. The message says how
    /// many were rejected, which files have it unsaved, and what was
    /// refused.
    fn review_reject_rest(&mut self) {
        let left = self.review_hunks_left();
        if left.is_empty() {
            self.say(Said::Note, tr!(self.catalog, "review-nothing-left"));
            return;
        }
        let mut rejected = 0;
        let mut refused = 0;
        let mut unsaved = Vec::new();
        let mut refused_files = Vec::new();
        // The hunks of one file are next to each other.
        for hunks in left.chunk_by(|a, b| a.file == b.file) {
            let file = &hunks[0].file;
            let result = if hunks[0].removed_file {
                self.recreate_removed_file(&hunks[0]).map(|open| (1, open))
            } else {
                let intact = self.review_hunks_intact(hunks);
                if intact.is_empty() {
                    Ok((0, false))
                } else {
                    self.restore_review_hunks(&intact)
                        .map(|open| (intact.len(), open))
                }
            };
            let done = match result {
                Ok((count, already_open)) => {
                    if already_open {
                        unsaved.push(self.review_file_name(file));
                    }
                    count
                }
                Err(_) => 0,
            };
            rejected += done;
            if done < hunks.len() {
                refused += hunks.len() - done;
                refused_files.push(self.review_file_name(file));
            }
        }

        self.rebuild_review();
        let mut message = vec![tr!(self.catalog, "review-rest-rejected", "count" => rejected)];
        if !unsaved.is_empty() {
            message.push(tr!(
                self.catalog,
                "review-rest-unsaved",
                "files" => unsaved.join(", ")
            ));
        }
        if refused > 0 {
            message.push(tr!(
                self.catalog,
                "review-rest-refused",
                "count" => refused,
                "files" => refused_files.join(", ")
            ));
        }
        let kind = match refused {
            0 => Said::Done,
            _ => Said::Error,
        };
        self.say(kind, message.join(" "));
    }

    /// The hunks a review of the same checkpoint would list now.
    fn fresh_review_hunks(&self) -> Vec<ReviewHunk> {
        let (Some(history_dir), Some(session)) = (self.history_dir(), &self.review) else {
            return Vec::new();
        };
        ae_history::list_checkpoints(&history_dir)
            .unwrap_or_default()
            .iter()
            .find(|checkpoint| checkpoint.id == session.from_checkpoint)
            .map(|checkpoint| self.compute_review_contents(checkpoint, &history_dir).0)
            .unwrap_or_default()
    }

    /// A reviewed file as a message names it: from the project's root.
    fn review_file_name(&self, file: &str) -> String {
        let path = Path::new(file);
        self.project_root()
            .and_then(|root| path.strip_prefix(root).ok())
            .unwrap_or(path)
            .display()
            .to_string()
    }

    /// The hunks of one file whose text is still exactly where the
    /// review found it. A group with one that isn't is left out whole.
    /// A deletion left no text to compare, so a new diff has to show it
    /// in the same place: put back blindly, it could land anywhere.
    fn review_hunks_intact(&self, hunks: &[ReviewHunk]) -> Vec<ReviewHunk> {
        let Some(bytes) = self.current_content_for(&hunks[0].file) else {
            return Vec::new();
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let chars: Vec<char> = text.chars().collect();
        let fresh = if hunks.iter().any(|hunk| hunk.after.is_empty()) {
            self.fresh_review_hunks()
        } else {
            Vec::new()
        };
        let intact = |hunk: &ReviewHunk| {
            if hunk.after.is_empty() {
                fresh.iter().any(|now| {
                    now.file == hunk.file
                        && now.hash == hunk.hash
                        && now.after_start_line == hunk.after_start_line
                })
            } else {
                review_replacement(&text, &chars, hunk).is_some()
            }
        };
        hunks
            .iter()
            .filter(|hunk| {
                intact(hunk)
                    && hunks
                        .iter()
                        .all(|other| !hunk.same_group(other) || intact(other))
            })
            .cloned()
            .collect()
    }

    /// `u`, dentro da revisão: rejeita o trecho sob o cursor — desfaz
    /// aquela mudança no arquivo real (como uma edição do usuário),
    /// só se o texto atual ainda for exatamente o que a IA deixou
    /// (ADR 0006 §3/0008 §3), where the review found it or, if edits
    /// elsewhere moved it, in the one place that has it. The file's
    /// buffer stays open, so `u` outside the review undoes this; a file
    /// that wasn't open is also saved, since nobody would know there was
    /// a buffer to save. Um trecho "arquivo removido"
    /// (ADR 0008, revisão do PR) vai por [`Self::review_reject_removed_file`]
    /// — recriar um arquivo não é "achar o texto depois e substituir".
    fn review_reject(&mut self) {
        let Some(idx) = self.current_review_hunk() else {
            self.say(
                Said::Error,
                tr!(self.catalog, "review-no-hunk-under-cursor"),
            );
            return;
        };
        let Some(session) = &self.review else {
            return;
        };
        let hunk = session.hunks[idx].clone();

        if hunk.removed_file {
            self.review_reject_removed_file(hunk);
            return;
        }
        if hunk.group.is_some() {
            let members: Vec<ReviewHunk> = review_group_members(&session.hunks, idx)
                .into_iter()
                .map(|member| session.hunks[member].clone())
                .collect();
            self.review_reject_group(members);
            return;
        }

        let hunk = self.follow_moved_hunk(hunk);
        if self.current_content_for(&hunk.file).is_none() {
            self.say(
                Said::Error,
                tr!(self.catalog, "review-file-gone", "file" => hunk.file),
            );
            return;
        }
        if self
            .review_hunks_intact(std::slice::from_ref(&hunk))
            .is_empty()
        {
            self.say(
                Said::Error,
                tr!(
                    self.catalog,
                    "review-file-changed-since-review",
                    "file" => hunk.file
                ),
            );
            return;
        }
        match self.restore_review_hunks(&[hunk]) {
            Ok(already_open) => {
                self.rebuild_review();
                self.say(
                    Said::Done,
                    review_reject_message(&self.catalog, already_open),
                );
            }
            Err(message) => self.say(Said::Error, message),
        }
    }

    /// `hunk` where its lines are now, if edits elsewhere in the file
    /// moved them since the review was built: only when the same lines
    /// are in exactly one place.
    fn follow_moved_hunk(&self, mut hunk: ReviewHunk) -> ReviewHunk {
        if hunk.after.is_empty() {
            return hunk;
        }
        let Some(bytes) = self.current_content_for(&hunk.file) else {
            return hunk;
        };
        let text = String::from_utf8_lossy(&bytes);
        let chars: Vec<char> = text.chars().collect();
        if review_replacement(&text, &chars, &hunk).is_some() {
            return hunk;
        }
        let mut places = text
            .match_indices(hunk.after.as_str())
            .map(|(at, _)| at)
            .filter(|&at| at == 0 || text[..at].ends_with('\n'));
        if let (Some(at), None) = (places.next(), places.next()) {
            hunk.after_start_line = text[..at].matches('\n').count() + 1;
        }
        hunk
    }

    /// `u` on a grouped hunk (docs/decisions/0017-search-and-replace.md
    /// §7): restores every hunk of the group in **one** transaction —
    /// one undo step in the file, one journal group (`review-reject`).
    /// The same "still exactly what was left" check as a single hunk,
    /// per hunk: each one's "after" text must still sit exactly where
    /// the review found it — by position, not by searching for it, since
    /// a replace leaves many identical lines that a search can't tell
    /// apart. Any one failing refuses the whole group; nothing changes.
    fn review_reject_group(&mut self, members: Vec<ReviewHunk>) {
        if self.current_content_for(&members[0].file).is_some()
            && self.review_hunks_intact(&members).len() < members.len()
        {
            self.say(
                Said::Error,
                tr!(
                    self.catalog,
                    "review-file-changed-since-review",
                    "file" => members[0].file.clone()
                ),
            );
            return;
        }
        let already_open = match self.restore_review_hunks(&members) {
            Ok(already_open) => already_open,
            Err(message) => {
                self.say(Said::Error, message);
                return;
            }
        };
        self.rebuild_review();
        let message = if already_open {
            tr!(self.catalog, "review-group-reject-unsaved", "count" => members.len())
        } else {
            tr!(self.catalog, "review-group-reject-saved", "count" => members.len())
        };
        self.say(Said::Done, message);
    }

    /// Puts back what `members`, hunks of one file, replaced, as one
    /// change, and marks them rejected. Whether the file was already open
    /// (then it is left unsaved), or why nothing was done.
    fn restore_review_hunks(&mut self, members: &[ReviewHunk]) -> Result<bool, String> {
        let file = members[0].file.clone();
        let Some(current_bytes) = self.current_content_for(&file) else {
            return Err(tr!(self.catalog, "review-file-gone", "file" => file));
        };
        let current_text = String::from_utf8_lossy(&current_bytes).into_owned();
        let current_chars: Vec<char> = current_text.chars().collect();

        let mut replacements = Vec::with_capacity(members.len());
        for hunk in members {
            let Some(replacement) = review_replacement(&current_text, &current_chars, hunk) else {
                return Err(tr!(
                    self.catalog,
                    "review-file-changed-since-review",
                    "file" => file
                ));
            };
            replacements.push(replacement);
        }
        replacements.sort_by_key(|r| r.from);

        let already_open = self.find_buffer_by_key(&file).is_some();
        let buffer_index = self.resolve_or_open_buffer(&file)?;
        let changes = {
            let mut scratch = ae_text::Cursor::at_start();
            self.buffers[buffer_index]
                .document
                .apply_replacements(&mut scratch, &replacements)
        };
        // Sequential coordinates (each change assumes the earlier ones
        // applied), so propagating them in order is exact.
        for change in &changes {
            self.propagate_change(buffer_index, change, None);
        }
        if !already_open && let Err(err) = self.save_buffer(buffer_index) {
            return Err(tr!(
                self.catalog,
                "review-save-error",
                "file" => file,
                "error" => error_text(&self.catalog, &err)
            ));
        }
        if members.len() == 1 && members[0].group.is_none() {
            for change in changes {
                self.journal_record_by(Author::User, file.clone(), "review-reject", change);
            }
        } else {
            self.journal_group_for(file, "review-reject", changes);
        }
        self.mark_review_hunks(members, ae_history::ReviewDecision::Rejected);
        Ok(already_open)
    }

    /// Rejeitar um trecho "arquivo removido" (ADR 0008, revisão do
    /// PR): recria o arquivo com o conteúdo do checkpoint — mesmo
    /// caminho de `restore_file` (substitui o conteúdo inteiro do
    /// buffer, salva se for um buffer novo, journala como edição do
    /// usuário). Recusa se o arquivo já não estiver mais ausente (algo
    /// o recriou com outro conteúdo desde que a revisão foi montada) —
    /// mesma cautela de `review_reject`, só que a condição é "ainda
    /// está removido", não "o texto ainda bate".
    fn review_reject_removed_file(&mut self, hunk: ReviewHunk) {
        match self.recreate_removed_file(&hunk) {
            Ok(already_open) => {
                self.rebuild_review();
                self.say(
                    Said::Done,
                    review_reject_message(&self.catalog, already_open),
                );
            }
            Err(message) => self.say(Said::Error, message),
        }
    }

    /// The work of [`Self::review_reject_removed_file`]: whether the file
    /// was already open (then it is left unsaved), or why nothing was
    /// done.
    fn recreate_removed_file(&mut self, hunk: &ReviewHunk) -> Result<bool, String> {
        if self.current_content_for(&hunk.file).is_some() {
            return Err(tr!(
                self.catalog,
                "review-file-changed-since-review",
                "file" => hunk.file.clone()
            ));
        }

        let already_open = self.find_buffer_by_key(&hunk.file).is_some();
        let buffer_index = match self.find_buffer_by_key(&hunk.file) {
            Some(index) => index,
            None => {
                let document = Document::open(&hunk.file)
                    .map_err(|err| open_error_text(&self.catalog, &hunk.file, &err))?;
                self.buffers.push(Buffer::new(document));
                self.buffers.len() - 1
            }
        };
        let change = {
            let mut scratch = ae_text::Cursor::at_start();
            self.buffers[buffer_index]
                .document
                .replace_all(&mut scratch, &hunk.before)
        };
        // Whole-buffer swap (recreating a removed file) — clamp every
        // window on it rather than `propagate_change`/`after_change`,
        // same reasoning as `clamp_windows_on_buffer`'s doc comment.
        self.clamp_windows_on_buffer(buffer_index);
        if !already_open && let Err(err) = self.save_buffer(buffer_index) {
            return Err(tr!(
                self.catalog,
                "review-save-error",
                "file" => hunk.file.clone(),
                "error" => error_text(&self.catalog, &err)
            ));
        }
        self.journal_record_by(Author::User, hunk.file.clone(), "review-reject", change);
        self.mark_review_hunks(
            std::slice::from_ref(hunk),
            ae_history::ReviewDecision::Rejected,
        );
        Ok(already_open)
    }

    /// `g h`, dentro da revisão: manda o trecho sob o cursor pra
    /// janela irmã (docs/decisions/0015-windows.md §5, PR 2) — a
    /// revisão continua aberta e com o foco, só a janela irmã muda de
    /// arquivo/linha. A janela-alvo é, em ordem de preferência: a
    /// janela que estava ativa quando `@ h` abriu esta sessão
    /// (`ReviewSession::origin_window`), se ainda existir; senão a
    /// irmã da própria janela de revisão na árvore de layout
    /// (`WindowTree::sibling`); sem nenhuma das duas (ex.: a revisão
    /// ficou sendo a única janela via `# q !`), cria uma nova
    /// divisão pra mostrar o arquivo. Sem trecho atual, não tem
    /// efeito. Um trecho "arquivo removido" não tem arquivo nenhum pra
    /// abrir — avisa em vez de abrir um buffer vazio numa "linha" que
    /// não existe (ADR 0008, revisão do PR).
    fn review_goto(&mut self) {
        let Some(idx) = self.current_review_hunk() else {
            self.say(
                Said::Error,
                tr!(self.catalog, "review-no-hunk-under-cursor"),
            );
            return;
        };
        let Some(session) = &self.review else {
            return;
        };
        if session.hunks[idx].removed_file {
            self.say(
                Said::Error,
                tr!(self.catalog, "review-removed-file-no-destination"),
            );
            return;
        }
        let file = session.hunks[idx].file.clone();
        let line = session.hunks[idx].after_start_line;
        let review_window = session.window_id;
        let origin_window = session.origin_window;

        let buffer_index = match self.resolve_or_open_buffer(&file) {
            Ok(index) => index,
            Err(err) => {
                self.say(Said::Error, err);
                return;
            }
        };

        // Opened in the window it came from, the review is all there is
        // there: the file goes beside it.
        let origin_shows = self.arrangement.window_ids().contains(&origin_window);
        let target = if origin_window != review_window && origin_shows {
            self.choose_window_buffer(origin_window, buffer_index);
            origin_window
        } else if let Some(sibling) = self.arrangement.tree.sibling(review_window) {
            self.choose_window_buffer(sibling, buffer_index);
            sibling
        } else if !self.arrangement.in_tree(review_window) {
            // A review in a side column, or floating, has no split to
            // divide.
            let first = self.arrangement.first_in_tree();
            self.choose_window_buffer(first, buffer_index);
            first
        } else {
            self.split_from(
                review_window,
                crate::window::Axis::Horizontal,
                crate::window::Window::new(buffer_index),
                false,
                0.5,
            )
        };

        let (doc, cursor) = self.document_and_cursor_mut_for(target);
        doc.goto_line(cursor, line);
    }

    /// O índice do primeiro trecho de cada arquivo tocado, na ordem
    /// em que aparecem na revisão — pra `H k`/`H l` saltarem entre
    /// arquivos.
    fn review_file_start_indices(&self) -> Vec<usize> {
        let Some(session) = &self.review else {
            return Vec::new();
        };
        let mut starts = Vec::new();
        let mut last_file: Option<&str> = None;
        for (i, hunk) in session.hunks.iter().enumerate() {
            if last_file != Some(hunk.file.as_str()) {
                starts.push(i);
                last_file = Some(hunk.file.as_str());
            }
        }
        starts
    }

    /// O trecho mais próximo, na posição atual do cursor da própria
    /// janela de revisão (`ReviewSession::window_id`, não a janela
    /// ativa — mesma razão de `current_review_hunk`: o último cujo
    /// cabeçalho vem antes ou no cursor) — ponto de partida pra `h`/`H`
    /// navegarem por delta.
    fn current_review_hunk_overall(&self) -> Option<usize> {
        let session = self.review.as_ref()?;
        if session.hunks.is_empty() {
            return None;
        }
        let cursor_line = self
            .document_for_window(session.window_id)
            .cursor_position(self.cursor_for_window(session.window_id))
            .line;
        let mut best = 0;
        for (i, hunk) in session.hunks.iter().enumerate() {
            if hunk.stop_line() <= cursor_line {
                best = i;
            }
        }
        Some(best)
    }

    /// `h k`/`h l`: próximo/anterior trecho, dando a volta nas pontas
    /// — sempre na janela de revisão (como `current_review_hunk_overall`).
    ///
    /// A journal group is one stop, at its header
    /// (docs/decisions/0017-search-and-replace.md §7).
    fn review_move_hunk(&mut self, delta: isize) {
        let Some(session) = self.review.as_ref() else {
            return;
        };
        let window_id = session.window_id;
        let mut stops: Vec<usize> = session.hunks.iter().map(ReviewHunk::stop_line).collect();
        stops.dedup();
        if stops.is_empty() {
            return;
        }
        let cursor_line = self
            .document_for_window(window_id)
            .cursor_position(self.cursor_for_window(window_id))
            .line;
        // Above the first stop (the summary line), forward goes to the
        // first one, not past it.
        let target = match stops.iter().rposition(|&stop| stop <= cursor_line) {
            Some(current) => current as isize + delta,
            None if delta > 0 => delta - 1,
            None => delta,
        }
        .rem_euclid(stops.len() as isize) as usize;
        let line = stops[target];
        let offset = self.document_for_window(window_id).line_start_offset(line);
        let (doc, cursor) = self.document_and_cursor_mut_for(window_id);
        doc.set_cursor(cursor, offset);
    }

    /// `H k`/`H l`: próximo/anterior arquivo, dando a volta nas
    /// pontas — sempre na janela de revisão.
    fn review_move_file(&mut self, delta: isize) {
        let Some(window_id) = self.review.as_ref().map(|s| s.window_id) else {
            return;
        };
        let starts = self.review_file_start_indices();
        if starts.is_empty() {
            return;
        }
        let current_overall = self.current_review_hunk_overall().unwrap_or(0);
        let current_group = starts
            .iter()
            .rposition(|&start| start <= current_overall)
            .unwrap_or(0);
        let target_group =
            (current_group as isize + delta).rem_euclid(starts.len() as isize) as usize;
        let target_hunk = starts[target_group];
        let line = self.review.as_ref().unwrap().hunks[target_hunk].stop_line();
        let offset = self.document_for_window(window_id).line_start_offset(line);
        let (doc, cursor) = self.document_and_cursor_mut_for(window_id);
        doc.set_cursor(cursor, offset);
    }

    /// Termina a sessão de revisão: registra o fim
    /// (`reviews_log.jsonl`, ADR 0008 §5) e remove o buffer sintético
    /// — qualquer janela que ainda apontasse pra ele (normalmente só a
    /// própria janela de revisão, mas também qualquer outra, no caso
    /// raro de ela ter sido dividida) cai pro buffer mais
    /// recentemente aberto, o mesmo fallback que `close_buffer` usa
    /// (docs/decisions/0015-windows.md §5, PR 2, item 4). Sem efeito
    /// se não houver revisão aberta. Só a contabilidade — não toca na
    /// árvore de janelas nem no `active_window`; quem chama
    /// (`close_review`, `close_window`, `only_this_window`) decide o
    /// que fazer com a janela de revisão, cada um à sua maneira.
    fn end_review_session(&mut self) {
        let Some(session) = self.review.take() else {
            return;
        };
        // O estado modal pode já estar em `Visual` (ex.: a janela de
        // revisão não era a ativa quando a sessão terminou) —
        // `sync_modal_for_active_window` só troca se precisar,
        // evitando apagar um prefixo/verbo pendente de quem estiver
        // digitando na janela ativa de verdade.
        self.sync_modal_for_active_window();
        if let Some(history_dir) = self.history_dir() {
            let entry = ae_history::ReviewLogEntry {
                started_at: session.started_at,
                ended_at: ae_history::now_unix(),
                from_checkpoint: session.from_checkpoint,
                total_hunks: session.total_hunks,
                accepted: session.accepted,
                rejected: session.rejected,
            };
            let _ = ae_history::record_log_entry(&history_dir, &entry);
        }
        if session.buffer_index < self.buffers.len() {
            self.buffers.remove(session.buffer_index);
            if self.buffers.is_empty() {
                self.buffers.push(Buffer::new(Document::empty()));
            }
            // Same index-shift reasoning as `close_buffer` — removing
            // a buffer shifts every later index down by one.
            let fallback = self.buffers.len() - 1;
            let fallback_view = self.buffers[fallback].view_to_resume();
            for (_, window) in self.windows.iter_mut() {
                if window.buffer == session.buffer_index {
                    window.buffer = fallback;
                    window.session_group = None;
                    window.set_view(fallback_view.clone());
                } else if window.buffer > session.buffer_index {
                    window.buffer -= 1;
                }
            }
            self.settle_borrowed_windows();
        }
    }

    /// `Esc` dentro da revisão, ou saindo dela via `Ctrl+b`/`Ctrl+o`/
    /// `close-buffer`/`Ctrl+q` com a janela de revisão ativa
    /// (`dispatch_system_action`): termina a sessão
    /// (`end_review_session`) e também fecha a divisão — remove a
    /// própria janela de revisão da árvore, a menos que seja a única
    /// janela restante (nesse caso o fallback do `end_review_session`
    /// já apontou ela pra outro buffer, igual o `close-buffer` faria —
    /// não resta nada mais a fazer).
    fn close_review(&mut self) {
        let Some(window_id) = self.review.as_ref().map(|s| s.window_id) else {
            return;
        };
        if self.give_buffer_back(window_id) {
            return;
        }
        let back = self.focus_after(window_id);
        // One of yours whose own buffer closed meanwhile: it stays, on
        // the buffer the end of the session gives it.
        let borrowed = self.is_borrowed(window_id);
        self.end_review_session();
        if !borrowed && self.arrangement.remove(window_id) {
            self.windows.remove(window_id);
            if self.active_window == window_id {
                self.focus_back(back);
            }
        }
    }

    /// Computes the start screen's live line (docs/keys.md §5.13) —
    /// whenever *intro* is created or switched to. `main` starts ae on
    /// *intro* after the project and history are attached, so the live
    /// line can read them.
    pub fn show_start_screen(&mut self) {
        let journal_stat = self
            .history_dir()
            .map_or((None, None), |dir| journal_stat(&dir));
        self.start_screen = Some(crate::start_screen::StartScreen {
            pending: self.pending_ai_review(),
            journal_stat,
        });
    }

    /// Recomputes the start screen's live line when the journal changed
    /// since it was last computed — the same cheap `mtime`/size check
    /// as `check_review_live_update`, run from the same idle tick.
    pub fn refresh_start_screen(&mut self) {
        let Some(screen) = &self.start_screen else {
            return;
        };
        if self.intro_index().is_none() {
            return;
        }
        let Some(history_dir) = self.history_dir() else {
            return;
        };
        let stat = journal_stat(&history_dir);
        if stat == screen.journal_stat {
            return;
        }
        let pending = self.pending_ai_review();
        if let Some(screen) = &mut self.start_screen {
            screen.pending = pending;
            screen.journal_stat = stat;
        }
    }

    /// The AI hunks still waiting for review since the review
    /// checkpoint — the same checkpoint and hunks `@ h` opens on
    /// (`default_review_checkpoint`, `gather_review_hunks`): those with
    /// no accept/reject mark that aren't the user's own edits alone.
    /// With the agent whose session made the checkpoint.
    fn pending_review_hunks(&self) -> Option<(String, Vec<ReviewHunk>)> {
        let history_dir = self.history_dir()?;
        let checkpoints = ae_history::list_checkpoints(&history_dir).ok()?;
        let id = Self::default_review_checkpoint(&checkpoints)?;
        let checkpoint = checkpoints.iter().find(|c| c.id == id)?;
        let Author::Ai { agent, .. } = &checkpoint.author else {
            return None;
        };
        let pending = self
            .gather_review_hunks(checkpoint, &history_dir)
            .into_iter()
            .filter(|hunk| hunk.decision.is_none())
            .filter(|hunk| {
                hunk.authors.is_empty()
                    || hunk
                        .authors
                        .iter()
                        .any(|author| !matches!(author, Author::User))
            })
            .collect();
        Some((agent.clone(), pending))
    }

    /// How many hunks wait for review ([`Self::pending_review_hunks`]).
    /// One counts as the agent's own only with nothing unknown in it.
    /// `None` when there's nothing to review.
    pub(crate) fn pending_ai_review(&self) -> Option<crate::start_screen::PendingReview> {
        let (agent, pending) = self.pending_review_hunks()?;
        let agent = &agent;
        let by_agent = pending
            .iter()
            .filter(|hunk| {
                let is_agent =
                    |author: &Author| matches!(author, Author::Ai { agent: a, .. } if a == agent);
                let is_known = |author: &Author| {
                    ae_history::Evidence::for_author(author) == ae_history::Evidence::Confirmed
                };
                hunk.authors.iter().any(is_agent) && hunk.authors.iter().all(is_known)
            })
            .count();
        (!pending.is_empty()).then(|| crate::start_screen::PendingReview {
            agent: agent.clone(),
            hunks: pending.len(),
            by_agent,
        })
    }

    /// Whether `action` changes the active buffer's text — what a
    /// read-only buffer refuses (`refuse_read_only_edit`).
    fn edits_text(action: Action) -> bool {
        match action {
            Action::DeleteForward
            | Action::DeleteBackward
            | Action::Undo
            | Action::InsertChar(_)
            | Action::InsertNewline
            | Action::Cut
            | Action::DeleteSelection => true,
            Action::VerbObject(verb, _) => matches!(verb, Verb::Delete | Verb::Cut),
            _ => action.is_edit(),
        }
    }

    /// A read-only buffer (review, the `sponsor` page) is generated by
    /// ae, never typed: any edit is refused with a message. `true`
    /// when it refused.
    fn refuse_read_only_edit(&mut self) -> bool {
        if !self.buffers[self.active_buffer_index()].read_only {
            return false;
        }
        self.say(Said::Error, tr!(self.catalog, "buffer-read-only"));
        true
    }

    /// Where *intro* is in `buffers`, if it's open.
    fn intro_index(&self) -> Option<usize> {
        self.buffers
            .iter()
            .position(|b| b.special.as_deref() == Some(INTRO))
    }

    /// *intro*'s index, creating it (empty, read-only — the start
    /// screen is drawn over it) when it isn't open.
    fn intro_index_or_create(&mut self) -> usize {
        if let Some(index) = self.intro_index() {
            return index;
        }
        self.buffers
            .push(Buffer::new_special(Document::empty(), INTRO));
        self.buffers.len() - 1
    }

    /// ae opening with no file: its first buffer becomes *intro*.
    pub fn start_on_intro(&mut self) {
        let index = self.active_buffer_index();
        if self.buffers[index].document.path().is_none()
            && self.buffers[index].document.len_chars() == 0
        {
            self.buffers[index] = Buffer::new_special(Document::empty(), INTRO);
        }
        self.show_start_screen();
    }

    /// `intro` (palette and `>intro`), like Vim's `:intro`: switches
    /// the active window to *intro*, creating it if it was closed.
    /// Whatever the `start_screen` option says: it was asked for.
    fn open_intro(&mut self) {
        let index = self.intro_index_or_create();
        self.open_buffer(self.buffers[index].uid);
        self.show_start_screen();
    }

    /// "Start a new text" from *intro*: a new empty [no name] buffer
    /// in the active window. *intro* stays open behind it.
    fn start_new_text(&mut self) {
        self.buffers.push(Buffer::new(Document::empty()));
        let index = self.buffers.len() - 1;
        self.set_active_buffer_index(index);
    }

    /// What the buffer in `window` already shows: the modeline and the
    /// echo line leave it out there.
    pub(crate) fn already_shown_in(&self, window: crate::window::WindowId) -> &'static [Segment] {
        self.buffers[self.buffer_index_for(window)].already_shows()
    }

    /// The special name of the active window's buffer, if any.
    fn active_buffer_special(&self) -> Option<&str> {
        self.buffers[self.active_buffer_index()].special.as_deref()
    }

    /// Whether `window_id` shows *intro* — `ui::draw` draws the start
    /// screen over it.
    pub fn shows_intro(&self, window_id: crate::window::WindowId) -> bool {
        self.buffers[self.buffer_index_for(window_id)]
            .special
            .as_deref()
            == Some(INTRO)
    }

    fn buffer_index_by_uid(&self, uid: BufferUid) -> Option<usize> {
        self.buffers.iter().position(|b| b.uid == uid)
    }

    /// Switches the active window to `buffers[index]`. Leaving the
    /// review's own window this way ends the review session, as
    /// `Ctrl+o`/`close-buffer` from it do — the review buffer goes away.
    fn switch_active_window_to(&mut self, index: usize) {
        if index == self.active_buffer_index() {
            return;
        }
        let uid = self.buffers[index].uid;
        if self
            .review
            .as_ref()
            .is_some_and(|session| session.window_id == self.active_window)
        {
            self.end_review_session();
        }
        let Some(index) = self.buffer_index_by_uid(uid) else {
            return;
        };
        self.set_active_buffer_index(index);
        if self.active_buffer_special() == Some(INTRO) {
            self.show_start_screen();
        }
        self.notify_external_change_active();
    }

    /// `Alt+b`: the active window's previous buffer — pressing it
    /// again comes back, since switching records the buffer left as
    /// the new previous one. Each window remembers its own.
    fn switch_to_previous_buffer(&mut self) {
        let target = self
            .windows
            .get(self.active_window)
            .and_then(|window| window.previous_buffer)
            .and_then(|uid| self.buffer_index_by_uid(uid));
        match target {
            Some(index) => self.switch_active_window_to(index),
            None => self.say(Said::Error, tr!(self.catalog, "buffer-no-previous")),
        }
    }

    /// A buffer's name as the status line and the buffer list show it:
    /// `*name*` for a special buffer, else its path or "[no name]".
    fn display_name(&self, buffer: &Buffer) -> String {
        match &buffer.special {
            Some(name) => format!("*{name}*"),
            None => buffer_name(&buffer.document, &self.catalog),
        }
    }

    /// `* b`: every open buffer, most recently used first. The
    /// selection starts on the second, the buffer used just before this
    /// one, the one most often wanted (like Alt+Tab).
    fn open_buffer_list(&mut self) {
        self.close_confirm_pending = None;
        let items = self.buffer_items();
        let selected = usize::from(items.len() > 1);
        self.pick_list = Some(PickList::new(ListKind::Buffers, items, selected));
    }

    fn buffer_items(&self) -> Vec<ListItem> {
        let mut order: Vec<usize> = (0..self.buffers.len()).collect();
        #[cfg(test)]
        if self.reversed {
            order.reverse();
        }
        let current = self.active_buffer_index();
        order.sort_by_key(|&index| {
            (
                index != current,
                std::cmp::Reverse(self.buffers[index].last_used),
            )
        });
        let windows = self.window_label_order();
        let item = |index: usize| {
            let keys = self.keys_to_windows_showing(index, &windows);
            self.buffer_item(index, keys, ListTarget::Buffer)
        };
        order.into_iter().map(item).collect()
    }

    /// The keys that go to each window showing the buffer at `index`:
    /// `# 2`, or `# 1 # 3`. None when there is only one window to be in,
    /// and none past the ninth, which has no number to press. Last, if
    /// it is hidden in the scratchpad, what shows that: `# s`.
    fn keys_to_windows_showing(
        &self,
        index: usize,
        windows: &[(crate::window::WindowId, ratatui::layout::Rect)],
    ) -> Option<String> {
        let mut keys: Vec<_> = (1..=9)
            .zip(windows)
            .filter(|(_, (id, _))| windows.len() > 1 && self.buffer_index_for(*id) == index)
            .map(|(number, _)| self.command_key_label(&format!("focus-window-{number}")))
            .collect();
        let shows = |id| self.buffer_index_for(id) == index;
        if self.arrangement.hidden_ids().any(shows) {
            keys.push(self.command_key_label("scratchpad-show"));
        }
        (!keys.is_empty()).then(|| keys.join(" "))
    }

    /// The buffer at `index` as a list shows it.
    fn buffer_item(
        &self,
        index: usize,
        key: Option<String>,
        target: impl Fn(BufferUid) -> ListTarget,
    ) -> ListItem {
        let buffer = &self.buffers[index];
        ListItem {
            target: target(buffer.uid),
            key,
            command: None,
            name: self.display_name(buffer),
            modified: buffer.has_unsaved_changes(),
            special: buffer.special.is_some(),
        }
    }

    /// `* #`: every window, by the number `#` shows on it, then the
    /// ones hidden in the scratchpad. The selection starts on the active
    /// one.
    fn open_window_list(&mut self) {
        let order = self.window_label_order();
        let active = order.iter().position(|(id, _)| *id == self.active_window);
        let item = |id, key| {
            let index = self.buffer_index_for(id);
            self.buffer_item(index, Some(key), |_| ListTarget::Window(id))
        };
        let catalog = self.modal.command_catalog(&self.catalog);
        let command = |name: String| catalog.iter().any(|c| c.name == name).then_some(name);
        let numbered = order.iter().enumerate().map(|(n, (id, _))| ListItem {
            command: command(format!("focus-window-{}", n + 1)),
            ..item(*id, (n + 1).to_string())
        });
        let show = self.command_key_label("scratchpad-show");
        // `scratchpad-show` shows the next one, when none is on screen.
        let next = match self.shown_in_scratchpad() {
            Some(_) => None,
            None => self.arrangement.next_in_scratchpad(),
        };
        let hidden = self.arrangement.hidden_ids().map(|id| ListItem {
            command: command("scratchpad-show".to_string()).filter(|_| next == Some(id)),
            ..item(id, show.clone())
        });
        let items = numbered.chain(hidden).collect();
        self.pick_list = Some(PickList::new(ListKind::Windows, items, active.unwrap_or(0)));
    }

    /// `* *`: the other lists, whatever the keymap has next to this one,
    /// each by the title of its box (`list-title-<command>`), or by its
    /// description when it has no box.
    fn open_list_of_lists(&mut self) {
        let items = self
            .modal
            .commands_beside("list-lists", &self.catalog)
            .into_iter()
            .map(|entry| {
                let title_key = format!("list-title-{}", entry.name);
                let title = self.catalog.get(&title_key);
                ListItem {
                    key: Some(crate::ui::keys_text(&entry.keys, entry.ctrl)),
                    // A missing key comes back as itself.
                    name: if title == title_key {
                        entry.description
                    } else {
                        title
                    },
                    command: Some(entry.name.clone()),
                    target: ListTarget::Command(entry.name),
                    modified: false,
                    special: false,
                }
            })
            .collect();
        self.pick_list = Some(PickList::new(ListKind::Lists, items, 0));
    }

    /// `Delete` in the buffer list: closes the highlighted buffer, and
    /// the list stays open. Asks first, like `close-buffer`, if it has
    /// unsaved changes.
    fn close_listed_buffer(&mut self) {
        let selected = self.pick_list.as_ref().and_then(PickList::selected_item);
        let Some(ListTarget::Buffer(uid)) = selected.map(|item| item.target.clone()) else {
            return;
        };
        let Some(index) = self.buffer_index_by_uid(uid) else {
            return;
        };
        if self
            .review
            .as_ref()
            .is_some_and(|session| session.buffer_index == index)
        {
            self.close_review();
        } else {
            self.close_buffer_at(index, tr!(self.catalog, "key-delete"));
        }
        let items = self.buffer_items();
        if let Some(list) = &mut self.pick_list {
            list.refresh(items);
        }
    }

    /// While a [`PickList`] is open: it takes every key.
    fn handle_pick_list_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Delete {
            self.close_listed_buffer();
            return;
        }
        // Any other key is a no to a question about closing.
        self.close_confirm_pending = None;
        let Some(list) = &mut self.pick_list else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.pick_list = None,
            KeyCode::Up => list.move_selection(-1),
            KeyCode::Down => list.move_selection(1),
            KeyCode::Tab => list.complete(),
            KeyCode::Backspace => list.backspace(),
            KeyCode::Enter => {
                let target = list.selected_item().map(|item| item.target.clone());
                self.pick_list = None;
                if let Some(target) = target {
                    self.go_to_list_target(target);
                }
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                list.push_char(c);
            }
            _ => {}
        }
    }

    fn go_to_list_target(&mut self, target: ListTarget) {
        match target {
            ListTarget::Buffer(uid) => {
                if let Some(index) = self.buffer_index_by_uid(uid) {
                    self.switch_active_window_to(index);
                }
            }
            ListTarget::Window(id) => {
                if self.arrangement.window_ids().contains(&id) {
                    self.focus_window_by_id(id);
                } else if self.windows.get(id).is_some() {
                    self.show_in_scratchpad(id);
                }
            }
            ListTarget::Command(name) => {
                self.execute_catalog_command(&name);
            }
        }
    }

    /// Whether the window shows the review's own buffer — the one
    /// drawn as a diff (`ui::draw_content`). Other read-only buffers
    /// (the `sponsor` page) are drawn as plain text.
    pub fn is_review_buffer_for_window(&self, window_id: crate::window::WindowId) -> bool {
        self.review
            .as_ref()
            .is_some_and(|session| session.buffer_index == self.buffer_index_for(window_id))
    }

    /// `sponsor` (palette and `>sponsor`): opens the read-only "How to
    /// support ae" page in the active window — or goes back to it,
    /// when it's already open.
    fn open_sponsor_page(&mut self) {
        let text = crate::sponsor::page_text(&self.catalog);
        self.open_special_buffer(SPONSOR, &text);
    }

    /// Opens the special buffer `name` with `text`: the one already
    /// open (its text brought up to date), or a new one. The window
    /// rules say where it goes.
    pub(crate) fn open_special_buffer(&mut self, name: &str, text: &str) {
        let index = self.special_buffer(name, text);
        self.open_buffer(self.buffers[index].uid);
    }

    /// The special buffer `name`, created or brought up to date with
    /// `text`: its index.
    fn special_buffer(&mut self, name: &str, text: &str) -> usize {
        match self
            .buffers
            .iter()
            .position(|b| b.special.as_deref() == Some(name))
        {
            Some(index) => {
                let document = &mut self.buffers[index].document;
                if document.full_text() != text {
                    let mut scratch = ae_text::Cursor::at_start();
                    document.replace_all(&mut scratch, text);
                    // A package's buffer keeps your place in it.
                    if self.buffers[index].owner.is_none() {
                        self.buffers[index].last_cursor = ae_text::Cursor::at_start();
                    }
                    self.buffers[index].last_scroll = crate::wrap::ScrollAnchor::default();
                    self.clamp_windows_on_buffer(index);
                    if self.buffers[index].kind == Some(BufferKind::Output) {
                        self.show_from_the_top(index);
                    }
                }
                index
            }
            None => {
                let mut document = Document::empty();
                let mut scratch = ae_text::Cursor::at_start();
                document.replace_all(&mut scratch, text);
                self.buffers.push(Buffer::new_special(document, name));
                self.buffers.len() - 1
            }
        }
    }

    /// Every window on the buffer at `index` goes to its start: what it
    /// says now has nothing to do with what was there.
    fn show_from_the_top(&mut self, index: usize) {
        for (_, window) in self.windows.iter_mut() {
            if window.buffer == index {
                window.cursors.set_single(ae_text::Cursor::at_start());
                window.scroll = crate::wrap::ScrollAnchor::default();
            }
        }
    }

    /// The name the status line shows for the buffer in `window_id`
    /// (`display_name`).
    pub fn buffer_display_name_for_window(&self, window_id: crate::window::WindowId) -> String {
        // The screen beside it calls it that too.
        if self.shows_config_file(window_id) {
            return "config.toml".to_string();
        }
        self.display_name(&self.buffers[self.buffer_index_for(window_id)])
    }

    /// The colours of what ae wrote in the window's buffer.
    pub(crate) fn painted_for_window(&self, window: crate::window::WindowId) -> &[PaintedPiece] {
        &self.buffers[self.buffer_index_for(window)].painted
    }

    fn show_message_history(&mut self) {
        if self.message_history().is_empty() {
            self.say(Said::Note, tr!(self.catalog, "message-history-empty"));
            return;
        }
        let (text, painted, rows) = self.messages_text();
        self.message_rows = rows;
        self.notices.see_all();
        let index = self.special_buffer(MESSAGES, &text);
        self.buffers[index].painted = painted;
        self.open_buffer(self.buffers[index].uid);
    }

    /// `@ r`: restaura o checkpoint cujo nome (ou id) contém
    /// `query` — o mais recente, se mais de um bater. Pede
    /// confirmação (repetir com o mesmo `query`) se algum arquivo
    /// afetado tiver um buffer aberto com alterações não salvas.
    fn restore_checkpoint(&mut self, query: &str) {
        let query = query.trim();
        if query.is_empty() {
            self.say(
                Said::Error,
                tr!(self.catalog, "checkpoint-no-checkpoint-given"),
            );
            return;
        }
        let Some(history_dir) = self.history_dir() else {
            self.say(Said::Error, tr!(self.catalog, "history-not-available"));
            return;
        };
        let checkpoints = ae_history::list_checkpoints(&history_dir).unwrap_or_default();
        let Some(checkpoint) = checkpoints.iter().rev().find(|c| {
            checkpoint_title(&self.catalog, c, &checkpoints).contains(query) || c.id.contains(query)
        }) else {
            self.say(
                Said::Error,
                tr!(
                    self.catalog,
                    "checkpoint-not-found-by-query",
                    "query" => query.to_string()
                ),
            );
            return;
        };
        let checkpoint = checkpoint.clone();
        let key = self.command_key_label("checkpoint-restore");
        let again = tr!(self.catalog, "checkpoint-restore-confirm-suffix", "key" => key);
        self.restore_found_checkpoint(checkpoint, &checkpoints, again);
    }

    /// Restores `checkpoint`, one of `checkpoints`, unless an unsaved
    /// buffer or a file it doesn't have asks for a confirmation first:
    /// then it says so, ending with `again`, how to confirm, and the
    /// same checkpoint asked for once more goes ahead. Whether it
    /// restored.
    fn restore_found_checkpoint(
        &mut self,
        checkpoint: CheckpointManifest,
        checkpoints: &[CheckpointManifest],
        again: String,
    ) -> bool {
        let Some(history_dir) = self.history_dir() else {
            self.say(Said::Error, tr!(self.catalog, "history-not-available"));
            return false;
        };
        let title = checkpoint_title(&self.catalog, &checkpoint, checkpoints);

        let unsaved: Vec<String> = self
            .buffers
            .iter()
            .filter(|b| {
                let name = buffer_name(&b.document, &self.catalog);
                b.document.is_modified() && checkpoint.files.iter().any(|f| f.path == name)
            })
            .map(|b| buffer_name(&b.document, &self.catalog))
            .collect();
        let extra = files_not_in_checkpoint(&history_dir, &checkpoint);

        if (!unsaved.is_empty() || !extra.is_empty())
            && self.restore_confirm_pending.as_deref() != Some(&checkpoint.id)
        {
            self.restore_confirm_pending = Some(checkpoint.id.clone());
            let mut warning = Vec::new();
            if !unsaved.is_empty() {
                warning.push(tr!(
                    self.catalog,
                    "checkpoint-restore-confirm-unsaved",
                    "files" => unsaved.join(", ")
                ));
            }
            if !extra.is_empty() {
                warning.push(tr!(
                    self.catalog,
                    "checkpoint-restore-confirm-untracked",
                    "files" => extra.join(", ")
                ));
            }
            warning.push(again);
            self.say(Said::Note, warning.join(" "));
            return false;
        }
        self.restore_confirm_pending = None;

        self.perform_restore(&history_dir, &checkpoint, &title);
        true
    }

    /// A restauração de verdade, depois de resolvida qualquer
    /// confirmação — restaura o **projeto inteiro** pro estado do
    /// checkpoint, não só os arquivos que ele lista
    /// (docs/decisions/0005 §4/§7). O algoritmo em si (checkpoint
    /// automático "antes de restaurar", original/lixeira pros
    /// arquivos fora do checkpoint) é `ae_history::restore` — a
    /// mesma função que `ae-commands::checkpoint_restore` usa
    /// (docs/decisions/0006, "restaurar sem duplicação"); `App`
    /// só sabe escrever num buffer aberto ou direto no disco, via
    /// `RestoreTarget` (implementado abaixo).
    /// `title` is how the checkpoint is called in the final message.
    fn perform_restore(
        &mut self,
        history_dir: &Path,
        checkpoint: &CheckpointManifest,
        title: &str,
    ) {
        let Some(project_root) = self.project_root().map(Path::to_path_buf) else {
            self.say(Said::Error, tr!(self.catalog, "history-not-available"));
            return;
        };
        let report = ae_history::restore(
            history_dir,
            &project_root,
            checkpoint,
            Author::User,
            ae_history::now_unix(),
            // Stored only; `checkpoint_label` builds what is shown.
            &format!("before restoring {}", checkpoint.name),
            self,
        )
        .unwrap_or_default();

        self.flush_history();
        let kind = match report.skipped.is_empty() && report.failed.is_empty() {
            true => Said::Done,
            false => Said::Error,
        };
        self.say(
            kind,
            restore_summary_message(
                &self.catalog,
                title,
                &report.restored,
                &report.trashed,
                &report.skipped,
                &report.failed,
            ),
        );
    }

    /// O conteúdo atual de `path` — do buffer aberto, se houver um; senão,
    /// do próprio arquivo em disco. `None` se não há buffer aberto e o
    /// arquivo não existe (ou não pode ser lido) em disco. `path` é
    /// sempre uma chave do histórico (um `hunk.file` de revisão, o
    /// arquivo de um checkpoint) — já canônica; acha o buffer por
    /// `find_buffer_by_key`, nunca comparando a string crua (revisão
    /// do PR "observacao 1b").
    ///
    /// Se as duas tentativas acima falharem, recanonicaliza `path`
    /// (`canonicalize_lenient`) e tenta de novo — a resolução plena de
    /// hoje pode diferir da que a chave guarda se algo no caminho
    /// mudou desde que ela foi capturada (um ancestral que não
    /// existia virou link simbólico depois, por exemplo): o arquivo
    /// pode existir "no mesmo lugar", só não achável pela string
    /// literal (revisão do bug "chaves legadas"). Sem efeito (mesma
    /// string, mesmo resultado) quando `path` já é a forma canônica
    /// atual — o caso comum.
    fn current_content_for(&self, path: &str) -> Option<Vec<u8>> {
        if let Some(index) = self.find_buffer_by_key(path) {
            return Some(self.buffers[index].document.full_text().into_bytes());
        }
        if let Ok(bytes) = std::fs::read(path) {
            return Some(bytes);
        }

        let recanonical = ae_history::canonicalize_lenient(Path::new(path))
            .ok()?
            .display()
            .to_string();
        if recanonical == path {
            return None;
        }
        if let Some(index) = self.find_buffer_by_key(&recanonical) {
            return Some(self.buffers[index].document.full_text().into_bytes());
        }
        std::fs::read(&recanonical).ok()
    }

    /// Escreve `content` em `path` (uma chave do histórico, já
    /// canônica — mesma convenção de `current_content_for`): se há um
    /// buffer aberto com essa chave (`find_buffer_by_key`), substitui
    /// o conteúdo dele (via `replace_all`, que entra no desfazer por
    /// tecla do buffer) e salva; senão, abre o arquivo como um
    /// `Document` descartável só pra escrever — restaurar afeta o
    /// arquivo, não só um buffer que porventura esteja aberto. Em
    /// ambos os casos, salvar também grava o arquivo em disco de uma
    /// vez, sem deixar o resultado "só na memória". Journala como
    /// `"restore-checkpoint"`. Propaga qualquer erro de gravação (ex.:
    /// sem permissão de escrita) — nunca ignorado, quem chama reporta
    /// qual arquivo falhou e por quê.
    fn restore_file(&mut self, path: &str, content: &str) -> io::Result<()> {
        if let Some(index) = self.find_buffer_by_key(path) {
            let change = {
                let mut scratch = ae_text::Cursor::at_start();
                self.buffers[index]
                    .document
                    .replace_all(&mut scratch, content)
            };
            // Whole-buffer swap — clamp every window on it, same
            // reasoning as `clamp_windows_on_buffer`'s doc comment.
            self.clamp_windows_on_buffer(index);
            self.save_buffer(index)?;
            self.journal_record_for(
                path.to_string(),
                "restore-checkpoint",
                change.from,
                change.to,
                change.removed,
                change.inserted,
            );
            return Ok(());
        }
        let mut doc = Document::open(path)?;
        let mut scratch = ae_text::Cursor::at_start();
        let change = doc.replace_all(&mut scratch, content);
        doc.save()?;
        self.record_last_save(&doc);
        self.journal_record_for(
            path.to_string(),
            "restore-checkpoint",
            change.from,
            change.to,
            change.removed,
            change.inserted,
        );
        Ok(())
    }

    /// Move `path` pra lixeira do sistema (nunca apaga de vez) — um
    /// arquivo rastreado que o checkpoint sendo restaurado não
    /// conhece e que não existia originalmente.
    fn trash_file(&self, path: &str) -> io::Result<()> {
        ae_history::move_to_trash(Path::new(path))
    }

    /// `@ z`: apaga o histórico do projeto inteiro — only if
    /// `input` matches [`history_delete_confirm_word`], or "delete"
    /// in any language (docs/decisions/0005 §5, docs/decisions/
    /// 0016-i18n.md "Status of the migration"). Reabre um journal
    /// novo na pasta recriada, pra que edições seguintes continuem
    /// sendo registradas.
    fn confirm_delete_history(&mut self, input: &str) {
        let Some(history_dir) = self.history_dir() else {
            self.say(Said::Error, tr!(self.catalog, "history-not-available"));
            return;
        };
        let expected = history_delete_confirm_word(&self.catalog);
        match ae_history::delete_project_history(&history_dir, input.trim(), &expected) {
            Ok(()) => {
                self.say(Said::Done, tr!(self.catalog, "history-deleted"));
                // `delete_project_history` removeu a pasta inteira —
                // `history_dir()` de novo a recria (ensure_history_dir
                // é idempotente) antes de abrir o journal nela.
                if let Some(recreated) = self.history_dir()
                    && let Ok(journal) = Journal::open(&recreated)
                    && let Ok(mut guard) = self.history.lock()
                {
                    *guard = Some(journal);
                }
            }
            Err(_) => {
                self.say(
                    Said::Error,
                    tr!(self.catalog, "history-delete-wrong-confirmation"),
                );
            }
        }
    }
}

/// Como `App` escreve durante uma restauração (`ae_history::restore`,
/// docs/decisions/0006 "restaurar sem duplicação") — `current_content`
/// e `write` só chamam os métodos que já existiam antes desta etapa
/// (`current_content_for`/`restore_file`), e `trash` usa o padrão da
/// trait (que já é `trash_file`, por coincidência de assinatura).
impl ae_history::RestoreTarget for App {
    fn current_content(&self, path: &str) -> Option<Vec<u8>> {
        self.current_content_for(path)
    }

    fn write(&mut self, path: &str, content: &str) -> io::Result<()> {
        self.restore_file(path, content)
    }

    fn trash(&self, path: &str) -> io::Result<()> {
        self.trash_file(path)
    }
}

/// Mensagem de status pra um checkpoint recém-criado — avisa quais
/// arquivos ficaram de fora de `objects/` (grandes demais ou
/// não-UTF8), se algum (docs/decisions/0005 §5: "nunca falha
/// silenciosamente nem finge que o checkpoint capturou tudo").
/// Os caminhos rastreados que `checkpoint` não lista — tocados pela
/// primeira vez depois dele; `perform_restore` reverte ao original ou
/// joga na lixeira cada um, e `restore_checkpoint` avisa sobre eles
/// antes de pedir confirmação.
fn files_not_in_checkpoint(history_dir: &Path, checkpoint: &CheckpointManifest) -> Vec<String> {
    let in_checkpoint: HashSet<&str> = checkpoint.files.iter().map(|f| f.path.as_str()).collect();
    ae_history::list_tracked(history_dir)
        .unwrap_or_default()
        .into_iter()
        .map(|e| e.path)
        .filter(|p| !in_checkpoint.contains(p.as_str()))
        .collect()
}

/// Mensagem final de uma restauração — nunca esconde o que deu
/// errado: cada arquivo que falhou aparece com o motivo
/// (docs/decisions/0005, correção: "nenhum erro de gravação pode ser
/// ignorado"). Each optional piece (trashed/skipped/failed) is its
/// own complete sentence with its own punctuation, instead of a
/// fragment that only makes sense before the next one (ADR 0016 §2,
/// pattern 3, PR 4b).
fn restore_summary_message(
    catalog: &ae_translations::Catalog,
    checkpoint_name: &str,
    restored: &[String],
    trashed: &[String],
    skipped: &[String],
    failed: &[(String, ae_history::RestoreFailure)],
) -> String {
    let mut message = tr!(
        catalog,
        "checkpoint-restore-done",
        "name" => checkpoint_name.to_string(),
        "count" => restored.len()
    );
    if !trashed.is_empty() {
        message.push(' ');
        message.push_str(&tr!(
            catalog,
            "checkpoint-restore-trashed",
            "files" => trashed.join(", ")
        ));
    }
    if !skipped.is_empty() {
        message.push(' ');
        message.push_str(&tr!(
            catalog,
            "checkpoint-restore-skipped",
            "files" => skipped.join(", ")
        ));
    }
    if !failed.is_empty() {
        let details: Vec<String> = failed
            .iter()
            .map(|(path, failure)| {
                let reason = match &failure.error {
                    Some(error) => history_error_text(catalog, error),
                    None => failure.message.clone(),
                };
                format!("{path} ({reason})")
            })
            .collect();
        message.push(' ');
        message.push_str(&tr!(
            catalog,
            "checkpoint-restore-failed",
            "details" => details.join(", ")
        ));
    }
    message
}

/// Why `path` didn't open, through the catalog.
fn open_error_text(catalog: &ae_translations::Catalog, path: &str, err: &OpenError) -> String {
    match err {
        OpenError::NotUtf8 => tr!(catalog, "buffer-open-not-utf8", "path" => path.to_string()),
        OpenError::Io(err) => tr!(
            catalog,
            "buffer-open-error",
            "path" => path.to_string(),
            "error" => error_text(catalog, err)
        ),
    }
}

/// `saved`, and a second sentence if the save couldn't keep the file's
/// permissions.
fn saved_message(
    catalog: &ae_translations::Catalog,
    saved: String,
    not_kept: Option<ae_text::PermissionsNotKept>,
) -> String {
    let Some(ae_text::PermissionsNotKept { original, new }) = not_kept else {
        return saved;
    };
    let warning = tr!(
        catalog,
        "buffer-save-permissions-not-kept",
        "original" => format!("{original:o}"),
        "new" => format!("{new:o}")
    );
    format!("{saved} {warning}")
}

/// An io error as a person reads it: one of the history's own
/// ([`ae_history::HistoryError`]) or a save refused for the file's
/// permissions through the catalog, anything else as the OS worded it
/// (docs/decisions/0016-i18n.md §2).
pub(crate) fn error_text(catalog: &ae_translations::Catalog, err: &io::Error) -> String {
    if let Some(ae_text::PermissionsNotKept { original, new }) =
        ae_text::PermissionsNotKept::of(err)
    {
        return tr!(
            catalog,
            "buffer-save-permissions-refused",
            "original" => format!("{original:o}"),
            "new" => format!("{new:o}")
        );
    }
    match ae_history::HistoryError::of(err) {
        Some(error) => history_error_text(catalog, error),
        None => err.to_string(),
    }
}

fn history_error_text(
    catalog: &ae_translations::Catalog,
    error: &ae_history::HistoryError,
) -> String {
    catalog.get_args(
        error.catalog_key(),
        Some(&ae_translations::args_from(error.catalog_args())),
    )
}

/// The word `@ z` asks for before it deletes a project's entire
/// history, resolved from the catalog so the prompt and the check in
/// [`App::confirm_delete_history`] always agree
/// (docs/decisions/0016-i18n.md "Status of the migration"). Falls
/// back to "delete" if a language override leaves the catalog entry
/// empty or all whitespace — the most destructive action in `ae`
/// must never end up confirmed by an empty string.
pub(crate) fn history_delete_confirm_word(catalog: &ae_translations::Catalog) -> String {
    let word = tr!(catalog, "history-delete-confirm-word");
    if word.trim().is_empty() {
        "delete".to_string()
    } else {
        word
    }
}

/// Same complete-sentence pattern as `restore_summary_message` — the
/// list of files left out of the content (too large or not UTF-8) is
/// a second, optional sentence, not a fragment stitched onto the
/// first.
fn checkpoint_created_message(
    catalog: &ae_translations::Catalog,
    created: &ae_history::CreatedCheckpoint,
) -> String {
    let mut message = tr!(
        catalog,
        "checkpoint-created",
        "name" => created.manifest.name.clone(),
        "count" => created.manifest.files.len()
    );
    if !created.excluded.is_empty() {
        let excluded: Vec<String> = created
            .excluded
            .iter()
            .map(|e| {
                let reason = catalog.get_args(
                    e.reason.catalog_key(),
                    Some(&ae_translations::args_from(e.reason.catalog_args())),
                );
                format!("{} ({reason})", e.path)
            })
            .collect();
        message.push(' ');
        message.push_str(&tr!(
            catalog,
            "checkpoint-created-excluded",
            "excluded" => excluded.join(", ")
        ));
    }
    message
}

/// How far apart two edits by the same author are still one block of
/// `@ -`, in seconds.
const BLAME_BLOCK: u64 = 10 * 60;

/// `@ -`'s lines, the newest first: `entries`, one file's in order, and
/// between them the commits that changed it. Edits one after the other by
/// the same author are a block, which says who and when on its first line
/// and goes on with a │ in the author's colour.
fn blame_lines(
    catalog: &ae_translations::Catalog,
    entries: &[JournalEntry],
    commits: &[crate::last_commit::Commit],
) -> Vec<OverlayLine> {
    use unicode_width::UnicodeWidthStr;
    let minute = |ts: u64| {
        let mut time = format_timestamp(ts);
        time.truncate("YYYY-MM-DD HH:MM".len());
        time
    };
    // The names are in one column, with an agent's ◆ before it.
    let name = |author: &Author| {
        let name = short_author(catalog, author);
        match crate::margin::Who::of(author) {
            who @ crate::margin::Who::Agent => who.signed(&name),
            _ => format!("  {name}"),
        }
    };
    let width = |texts: &mut dyn Iterator<Item = usize>| texts.max().unwrap_or(0);
    let name_width = width(&mut entries.iter().map(|entry| name(&entry.author).width()));
    let command_width = width(&mut entries.iter().map(|entry| entry.command.width()));

    let mut lines: Vec<OverlayLine> = Vec::new();
    let mut commits = commits.iter().peekable();
    let commit_line = |commit: &crate::last_commit::Commit| {
        let said = format!(
            "{}  {}  {}",
            commit.hash,
            minute(commit.time),
            commit.subject
        );
        vec![(said, Tone::Dim)]
    };
    let mut above: Option<&JournalEntry> = None;
    for entry in entries.iter().rev() {
        while let Some(commit) = commits.next_if(|commit| commit.time >= entry.ts_end) {
            lines.push(commit_line(commit));
            above = None;
        }
        let goes_on = above.is_some_and(|above| {
            above.author == entry.author
                && above.ts_start.saturating_sub(entry.ts_end) <= BLAME_BLOCK
        });
        above = Some(entry);
        let tone = Tone::of(&entry.author);
        let when = minute(entry.ts_start);
        let mut line = if goes_on {
            let rest = " ".repeat(name_width - 1 + 2 + when.width());
            vec![("│".to_string(), tone), (rest, Tone::Dim)]
        } else {
            let name = name(&entry.author);
            let pad = " ".repeat(name_width - name.width() + 2);
            vec![(name, tone), (format!("{pad}{when}"), Tone::Dim)]
        };
        let pad = " ".repeat(command_width - entry.command.width());
        line.push((format!("  {}{pad}", entry.command), Tone::Plain));
        // Where it was goes last: the first to be cut in a narrow box.
        let evidence = if goes_on {
            String::new()
        } else {
            format!("  {}", format_evidence(catalog, entry.evidence))
        };
        let place = format!("{evidence}  [{}, {})", entry.from, entry.to);
        line.push((place, Tone::Dim));
        lines.push(line);
    }
    lines.extend(commits.map(commit_line));
    lines
}

/// An author's name alone: the colour says what it is.
pub(crate) fn short_author(catalog: &ae_translations::Catalog, author: &Author) -> String {
    match author {
        Author::Ai { agent, .. } => agent.clone(),
        Author::Extension { name } => name.clone(),
        Author::User | Author::External => format_author(catalog, author),
    }
}

/// A hunk's authors, each agent with its session: "claude-code · session
/// a1b2".
fn authors_with_sessions(catalog: &ae_translations::Catalog, authors: &[Author]) -> String {
    let name = |author: &Author| match author {
        Author::Ai { agent, session } if !session.is_empty() => {
            let session = tr!(catalog, "author-session", "session" => short_session(session));
            format!("{agent} · {session}")
        }
        author => short_author(catalog, author),
    };
    if authors.is_empty() {
        return tr!(catalog, "author-unknown");
    }
    authors.iter().map(name).collect::<Vec<_>>().join(" + ")
}

/// What a session is called where there is little room: its first
/// letters.
pub(crate) fn short_session(session: &str) -> String {
    session.chars().take(4).collect()
}

/// What a checkpoint is called in the interface. A named one keeps the
/// name the user gave it. An automatic one is labelled here, in the
/// interface's language, from what its manifest says it is — its stored
/// name is text in whichever language ae used that day, and is ignored.
/// `all` is the project's list, to name the checkpoint a restore was
/// about to bring back.
pub(crate) fn checkpoint_label(
    catalog: &ae_translations::Catalog,
    checkpoint: &CheckpointManifest,
    all: &[CheckpointManifest],
) -> String {
    if !checkpoint.automatic {
        return checkpoint.name.clone();
    }
    if let Author::Ai { agent, .. } = &checkpoint.author
        && checkpoint.is_session_start()
    {
        return tr!(catalog, "checkpoint-session-name", "agent" => agent.clone());
    }
    let restored = checkpoint
        .before_restoring
        .as_ref()
        .and_then(|id| all.iter().find(|c| &c.id == id));
    match restored {
        // An empty list: one level is enough, "before restoring before
        // restoring ..." would only get longer.
        Some(restored) => tr!(
            catalog,
            "checkpoint-pre-restore-name",
            "name" => checkpoint_title(catalog, restored, &[])
        ),
        None => tr!(catalog, "checkpoint-pre-restore-unknown"),
    }
}

/// [`checkpoint_label`], plus the time on an automatic checkpoint: for
/// the places with no time column next to it, where every session of one
/// agent would otherwise read the same. Also what `@ r` searches and
/// completes.
fn checkpoint_title(
    catalog: &ae_translations::Catalog,
    checkpoint: &CheckpointManifest,
    all: &[CheckpointManifest],
) -> String {
    let label = checkpoint_label(catalog, checkpoint, all);
    if !checkpoint.automatic {
        return label;
    }
    tr!(
        catalog,
        "checkpoint-label-with-time",
        "label" => label,
        "timestamp" => format_timestamp(checkpoint.created_at)
    )
}

/// An author's name as the terminal shows it, in the checkpoint lists
/// and the review.
pub(crate) fn format_author(catalog: &ae_translations::Catalog, author: &Author) -> String {
    match author {
        Author::User => tr!(catalog, "author-you"),
        Author::Ai { agent, .. } => tr!(catalog, "author-ai", "agent" => agent.clone()),
        Author::Extension { name } => tr!(catalog, "author-extension", "name" => name.clone()),
        Author::External => tr!(catalog, "author-external"),
    }
}

/// O nível de certeza, por extenso — docs/decisions/0009 §4: ao lado
/// do autor na revisão e em `@ -`, não só "quem", mas "com que
/// certeza".
fn format_evidence(catalog: &ae_translations::Catalog, evidence: ae_history::Evidence) -> String {
    match evidence {
        ae_history::Evidence::Confirmed => tr!(catalog, "evidence-confirmed"),
        ae_history::Evidence::Unknown => tr!(catalog, "evidence-unknown"),
    }
}

/// A autoria de um cabeçalho de trecho, na revisão — "autoria
/// desconhecida" sem nenhum autor, o nome de um autor só (com a
/// sessão, se for a IA — ADR 0008 §2: "IA (claude-code, sessão
/// a1b2)"), com o nível de certeza da evidência ao lado (ADR 0009
/// §4), ou "misto (A + B)" com mais de um.
fn format_hunk_authors(catalog: &ae_translations::Catalog, authors: &[Author]) -> String {
    if authors.is_empty() {
        return tr!(catalog, "author-unknown");
    }
    let parts: Vec<String> = authors
        .iter()
        .map(|author| {
            let name = match author {
                Author::Ai { agent, session } => tr!(
                    catalog,
                    "author-ai-with-session",
                    "agent" => agent.clone(),
                    "session" => session.clone()
                ),
                other => format_author(catalog, other),
            };
            let evidence = format_evidence(catalog, ae_history::Evidence::for_author(author));
            format!("{name} [{evidence}]")
        })
        .collect();
    if parts.len() == 1 {
        parts.into_iter().next().expect("checado acima")
    } else {
        tr!(catalog, "authors-mixed", "parts" => parts.join(" + "))
    }
}

/// A mensagem da echo area depois de um `review_reject` com sucesso —
/// ADR 0008, revisão do PR: distingue se a rejeição já está em disco
/// ou só pendente no buffer. `already_open` é exatamente a condição
/// que decide isso em `review_reject`/`review_reject_removed_file`: um
/// buffer que já estava aberto não é salvo automaticamente (o usuário
/// decide quando salvar, como qualquer outra edição sua), então a
/// rejeição fica como alteração não salva; um buffer novo, aberto só
/// pra esta rejeição, é salvo na hora — senão o arquivo real nunca
/// mudaria.
fn review_reject_message(catalog: &ae_translations::Catalog, already_open: bool) -> String {
    if already_open {
        tr!(catalog, "review-reject-unsaved")
    } else {
        tr!(catalog, "review-reject-saved")
    }
}

/// `mtime`/tamanho de `journal.jsonl` pra este projeto — mesmo padrão
/// de `Document::check_external_change` (`fs::metadata`, barato,
/// compara antes de reler), usado por `App::check_review_live_update`
/// pra saber se o histórico mudou desde a última vez que a revisão
/// montou seus trechos. Qualquer edição que a revisão precisa
/// perceber (do agente via `ae hook`, ou de `ae --mcp`) passa por
/// `Journal::record`/`flush`, que sempre grava aqui — não precisa
/// conferir `last_saves/` em separado.
fn journal_stat(history_dir: &Path) -> (Option<SystemTime>, Option<u64>) {
    match std::fs::metadata(ae_history::journal_path(history_dir)) {
        Ok(metadata) => (metadata.modified().ok(), Some(metadata.len())),
        Err(_) => (None, None),
    }
}

/// O deslocamento em caracteres do início da linha `line` (1-indexada,
/// como `ae_history::TextHunk::new_start_line`) dentro de `text` —
/// pra converter a posição de um trecho (em linhas) pra um intervalo
/// de caracteres (o que `ae_history::attribute_hunk` espera, porque o
/// journal registra posições em caracteres, ADR 0005 §1).
fn char_offset_of_line(text: &str, line: usize) -> usize {
    text.split_inclusive('\n')
        .take(line.saturating_sub(1))
        .map(|l| l.chars().count())
        .sum()
}

/// Monta o texto do buffer sintético da revisão (ADR 0008 §2): um
/// resumo, depois um bloco por arquivo, cada trecho em diff unificado
/// (`-`/`+`) com um cabeçalho — arquivo, linha, autoria, e "[revisado]"
/// se já tiver uma marca. Preenche `header_line`/`body_end_line` de
/// cada `ReviewHunk` (0-indexados, como `Document::cursor_position`)
/// com a posição que ele ocupa no texto gerado — é assim que o cursor
/// na revisão volta a apontar pra um trecho.
///
/// `decided` is how many hunks this session accepted and rejected. Once
/// it decided something and nothing is left, the summary says that
/// instead of counting what remains.
fn render_review_buffer(
    catalog: &ae_translations::Catalog,
    hunks: &mut [ReviewHunk],
    decided: (usize, usize),
) -> String {
    let total = hunks.len();
    let reviewed = hunks.iter().filter(|h| h.decision.is_some()).count();
    let files = hunks
        .iter()
        .map(|h| h.file.as_str())
        .collect::<HashSet<_>>()
        .len();
    // Arquivos removidos entram na contagem de arquivos/trechos acima
    // (são `ReviewHunk`s como qualquer outro) — esta conta é só pra
    // destacar quantos deles são remoção de arquivo inteiro, não uma
    // contagem paralela (ADR 0008, revisão do PR: "o resumo do topo
    // conta arquivos removidos").
    let removed_files = hunks.iter().filter(|h| h.removed_file).count();
    let removed_note = if removed_files > 0 {
        format!(
            ", {}",
            tr!(catalog, "review-removed-count", "count" => removed_files)
        )
    } else {
        String::new()
    };

    let done = review_done(catalog, hunks, decided);
    let is_done = done.is_some();
    let summary = done.unwrap_or_else(|| {
        tr!(
            catalog,
            "review-summary",
            "files" => files,
            "removed_note" => removed_note,
            "total" => total,
            "reviewed" => reviewed
        )
    });
    let mut lines: Vec<String> = vec![summary, String::new()];

    let reviewed_marker = tr!(catalog, "review-marker-reviewed");
    let rejected_marker = tr!(catalog, "review-marker-rejected");
    let push_marker = |header: &mut String, decision: Option<ae_history::ReviewDecision>| {
        let marker = match decision {
            Some(ae_history::ReviewDecision::Accepted) => &reviewed_marker,
            Some(ae_history::ReviewDecision::Rejected) => &rejected_marker,
            None => return,
        };
        header.push_str("  ");
        header.push_str(marker);
    };

    let mut current_file: Option<String> = None;
    for index in 0..hunks.len() {
        if current_file.as_deref() != Some(hunks[index].file.as_str()) {
            if current_file.is_some() {
                lines.push(String::new());
            }
            lines.push(format!("=== {} ===", hunks[index].file));
            current_file = Some(hunks[index].file.clone());
        }

        // A journal group's hunks are adjacent (`group_hunks_together`)
        // and share one header (docs/decisions/0017-search-and-replace.md
        // §7); each hunk then gets only a short "line N" sub-header. The
        // decision marker goes on the group header when the whole group
        // agrees — accept/reject always act on all of it — and on each
        // sub-header otherwise (marks from before the hunks were grouped).
        let first_in_group = hunks[index].group.is_some()
            && (index == 0 || !hunks[index - 1].same_group(&hunks[index]));
        if first_in_group {
            let decision = group_decision(hunks, index);
            let summary = &hunks[index].group.as_ref().expect("checked above").summary;
            let mut header = review_group_header(catalog, summary);
            push_marker(&mut header, decision);
            let header_line = lines.len();
            lines.push(header);
            for member in review_group_members(hunks, index) {
                if let Some(group) = hunks[member].group.as_mut() {
                    group.header_line = header_line;
                }
            }
        }
        let group_agrees = group_decision(hunks, index).is_some();
        let hunk = &mut hunks[index];
        if hunk.group.is_some() {
            let mut sub_header = format!(
                "  {}",
                tr!(catalog, "review-group-hunk-at", "line" => hunk.after_start_line)
            );
            if !group_agrees {
                push_marker(&mut sub_header, hunk.decision);
            }
            hunk.header_line = lines.len();
            lines.push(sub_header);
            for line in hunk.before.lines() {
                lines.push(format!("-{line}"));
            }
            for line in hunk.after.lines() {
                lines.push(format!("+{line}"));
            }
            hunk.body_end_line = lines.len() - 1;
            continue;
        }

        let mut header = if hunk.removed_file {
            tr!(
                catalog,
                "review-hunk-removed-file",
                "file" => hunk.file.clone(),
                "authors" => format_hunk_authors(catalog, &hunk.authors)
            )
        } else {
            tr!(
                catalog,
                "review-hunk-at",
                "file" => hunk.file.clone(),
                "line" => hunk.after_start_line,
                "authors" => format_hunk_authors(catalog, &hunk.authors)
            )
        };
        push_marker(&mut header, hunk.decision);
        hunk.header_line = lines.len();
        lines.push(header);

        for line in hunk.before.lines() {
            lines.push(format!("-{line}"));
        }
        for line in hunk.after.lines() {
            lines.push(format!("+{line}"));
        }
        hunk.body_end_line = lines.len() - 1;
    }

    if hunks.is_empty() && !is_done {
        lines.push(tr!(catalog, "review-empty"));
    }

    lines.join("\n")
}

/// What the review says once this session decided something and nothing
/// is left, from how many hunks it accepted and rejected (`decided`).
fn review_done(
    catalog: &ae_translations::Catalog,
    hunks: &[ReviewHunk],
    decided: (usize, usize),
) -> Option<String> {
    // A rejected hunk still listed is back (its rejection was undone in
    // the file), so only accepted ones count as dealt with.
    let nothing_left = hunks
        .iter()
        .all(|h| h.decision == Some(ae_history::ReviewDecision::Accepted));
    match decided {
        _ if !nothing_left => None,
        (0, 0) => None,
        (accepted, 0) => Some(tr!(catalog, "review-done-accepted", "accepted" => accepted)),
        (0, rejected) => Some(tr!(catalog, "review-done-rejected", "rejected" => rejected)),
        (accepted, rejected) => Some(tr!(
            catalog,
            "review-done-both",
            "accepted" => accepted,
            "rejected" => rejected
        )),
    }
}

/// The replacement that puts back what `hunk` replaced, if its "after"
/// text is still exactly where the review found it — by position, since
/// many lines can be identical. `chars` is `text`'s characters.
fn review_replacement(
    text: &str,
    chars: &[char],
    hunk: &ReviewHunk,
) -> Option<ae_text::Replacement> {
    let from = char_offset_of_line(text, hunk.after_start_line);
    let to = from + hunk.after.chars().count();
    let still_there = chars
        .get(from..to)
        .is_some_and(|here| here.iter().copied().eq(hunk.after.chars()));
    still_there.then(|| ae_text::Replacement {
        from,
        to,
        text: hunk.before.clone(),
    })
}

/// The indices of every hunk in `index`'s journal group, `index`
/// included, in order — just `[index]` for an ungrouped hunk.
fn review_group_members(hunks: &[ReviewHunk], index: usize) -> Vec<usize> {
    if hunks[index].group.is_none() {
        return vec![index];
    }
    (0..hunks.len())
        .filter(|&other| other == index || hunks[index].same_group(&hunks[other]))
        .collect()
}

/// The decision every hunk of `index`'s group shares, if they all
/// share one.
fn group_decision(hunks: &[ReviewHunk], index: usize) -> Option<ae_history::ReviewDecision> {
    let members = review_group_members(hunks, index);
    let first = hunks[members[0]].decision?;
    members
        .iter()
        .all(|&member| hunks[member].decision == Some(first))
        .then_some(first)
}

/// What `path` had when the review of `checkpoint` starts: in the
/// checkpoint, or, first edited after it, before that edit.
fn text_before_review(
    history_dir: &Path,
    checkpoint: &CheckpointManifest,
    originals: &[ae_history::OriginalEntry],
    path: &str,
) -> String {
    let in_checkpoint = ae_history::text_in_checkpoint(history_dir, checkpoint, path);
    in_checkpoint.unwrap_or(None).unwrap_or_else(|| {
        originals
            .iter()
            .find(|original| original.path == path)
            .filter(|original| original.existed)
            .and_then(|original| original.content_hash.as_deref())
            .and_then(|hash| ae_history::read_object(history_dir, hash).ok())
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default()
    })
}

/// The hunk of a file that is gone: all it had.
fn removed_file_hunk(
    history_dir: &Path,
    checkpoint: &CheckpointManifest,
    path: &str,
    old_text: String,
    marks: &[ae_history::ReviewMark],
) -> ReviewHunk {
    let hash = ae_history::hunk_hash(path, &checkpoint.id, &old_text, "", 1);
    // Nothing is left to say who wrote it: whoever removed it did, by
    // the entry that ends at (0, 0).
    let origin = ae_history::hunk_origin(history_dir, path, checkpoint.created_at, (0, 0))
        .unwrap_or_default();
    let decision = marks
        .iter()
        .find(|mark| mark.file == path && mark.hunk_hash == hash)
        .map(|mark| mark.decision);
    ReviewHunk {
        file: path.to_string(),
        before: old_text,
        after: String::new(),
        after_start_line: 1,
        before_start_line: 1,
        hash,
        authors: origin.authors,
        decision,
        header_line: 0,
        body_end_line: 0,
        removed_file: true,
        when: origin.last_ts,
        context: HunkContext::default(),
        group: None,
    }
}

/// The hunks from `old_text` to `new_text`, one file's, each with who
/// wrote it by `entries` (the file's, in order), its mark if it has one,
/// and the id of its journal group. Their groups and lines in the
/// review's buffer aren't filled in.
fn hunks_since(
    checkpoint: &CheckpointManifest,
    path: &str,
    old_text: &str,
    new_text: &str,
    entries: &[&JournalEntry],
    marks: &[ae_history::ReviewMark],
) -> Vec<(ReviewHunk, Option<String>)> {
    let since = checkpoint.created_at;
    // By when an entry ended, and not only after: see `hunk_origin`.
    let recent = entries.iter().filter(|entry| entry.ts_end >= since);
    let recent = ae_history::Origins::after(recent.copied());
    let mut before_the_checkpoint = None;
    let lines: Vec<&str> = new_text.lines().collect();
    let shown = |lines: &[&str]| lines.iter().map(|line| line.to_string()).collect();
    let of_hunk = |(hunk, place): (ae_history::TextHunk, ae_history::HunkPlace)| {
        let hash = ae_history::hunk_hash(
            path,
            &checkpoint.id,
            &hunk.old_text,
            &hunk.new_text,
            hunk.old_start_line,
        );
        // Not only where the diff has it: see `hunk_places`.
        let range = place.reach();
        let mut origin = recent.of(range);
        if origin.authors.is_empty() {
            let entries = before_the_checkpoint.get_or_insert_with(|| {
                let entries = entries.iter().copied().cloned().collect();
                ae_history::since_last_save(entries, since, old_text, new_text)
            });
            origin = ae_history::origin_in(entries, range);
        }
        let decision = marks
            .iter()
            .find(|mark| mark.file == path && mark.hunk_hash == hash)
            .map(|mark| mark.decision);
        let first = (hunk.new_start_line - 1).min(lines.len());
        let end = (first + hunk.new_text.lines().count()).min(lines.len());
        let context = HunkContext {
            before: shown(&lines[first.saturating_sub(CONTEXT_LINES)..first]),
            after: shown(&lines[end..(end + CONTEXT_LINES).min(lines.len())]),
        };
        let reviewed = ReviewHunk {
            file: path.to_string(),
            before: hunk.old_text,
            after: hunk.new_text,
            after_start_line: hunk.new_start_line,
            before_start_line: hunk.old_start_line,
            hash,
            authors: origin.authors,
            decision,
            header_line: 0,
            body_end_line: 0,
            removed_file: false,
            when: origin.last_ts,
            context,
            group: None,
        };
        (reviewed, origin.group)
    };
    let hunks = ae_history::text_hunks(old_text, new_text);
    let places = ae_history::hunk_places(old_text, new_text, &hunks);
    hunks.into_iter().zip(places).map(of_hunk).collect()
}

/// Reorders one file's hunks so each journal group's hunks are
/// adjacent, at the place of the group's first hunk; everything else
/// keeps its order. A group's hunks can be split by a hunk with mixed
/// origins between them, and they still show under one header.
fn group_hunks_together(hunks: Vec<ReviewHunk>) -> Vec<ReviewHunk> {
    let mut slots: Vec<Option<ReviewHunk>> = hunks.into_iter().map(Some).collect();
    let mut ordered = Vec::with_capacity(slots.len());
    for index in 0..slots.len() {
        let Some(hunk) = slots[index].take() else {
            continue;
        };
        let mut members = Vec::new();
        if hunk.group.is_some() {
            for slot in slots.iter_mut().skip(index + 1) {
                if slot.as_ref().is_some_and(|other| hunk.same_group(other)) {
                    members.push(slot.take().expect("checked above"));
                }
            }
        }
        ordered.push(hunk);
        ordered.extend(members);
    }
    ordered
}

/// The one header a journal group gets in review
/// (docs/decisions/0017-search-and-replace.md §7): "replace 'foo' →
/// 'bar' · 12 matches · author" for a literal replace; without the
/// texts when they vary between matches (a regex); "<command> · N
/// changes · author" for any other group, an undo included;
/// "multi-cursor · N changes · author" when the entries' commands
/// differ.
fn review_group_header(
    catalog: &ae_translations::Catalog,
    summary: &ae_history::JournalGroupSummary,
) -> String {
    let authors = format_hunk_authors(catalog, std::slice::from_ref(&summary.author));
    let Some(command) = &summary.command else {
        // A multi-cursor session whose edits had different commands
        // (docs/decisions/0018-multiple-selections.md §4).
        return tr!(
            catalog,
            "review-group-mixed",
            "count" => summary.entries,
            "authors" => authors
        );
    };
    if command != "replace" {
        return tr!(
            catalog,
            "review-group-other",
            "command" => command.clone(),
            "count" => summary.entries,
            "authors" => authors
        );
    }
    match (&summary.removed, &summary.inserted) {
        (Some(removed), Some(inserted)) => tr!(
            catalog,
            "review-group-replace",
            "removed" => review_group_text(removed),
            "inserted" => review_group_text(inserted),
            "count" => summary.entries,
            "authors" => authors
        ),
        _ => tr!(
            catalog,
            "review-group-replace-varied",
            "count" => summary.entries,
            "authors" => authors
        ),
    }
}

/// What a journal group did, for the review's list: a replace says what
/// it replaced, anything else its command.
fn review_group_about(
    catalog: &ae_translations::Catalog,
    summary: &ae_history::JournalGroupSummary,
) -> String {
    match (&summary.command, &summary.removed, &summary.inserted) {
        (Some(command), Some(removed), Some(inserted)) if command == "replace" => {
            format!(
                "{} → {}",
                review_group_text(removed),
                review_group_text(inserted)
            )
        }
        (Some(command), ..) => command.clone(),
        (None, ..) => tr!(catalog, "review-about-multi-cursor"),
    }
}

/// A replace's text as its review header quotes it: on one line (a
/// line break as `⏎`), cut at 40 characters.
fn review_group_text(text: &str) -> String {
    const LIMIT: usize = 40;
    let one_line: String = text
        .chars()
        .filter(|c| *c != '\r')
        .map(|c| if c == '\n' { '⏎' } else { c })
        .collect();
    if one_line.chars().count() <= LIMIT {
        return one_line;
    }
    let mut cut: String = one_line.chars().take(LIMIT - 1).collect();
    cut.push('…');
    cut
}

fn to_region_object(object: Object) -> RegionObject {
    match object {
        Object::CharLeft => RegionObject::CharLeft,
        Object::CharRight => RegionObject::CharRight,
        Object::LineStart => RegionObject::LineStart,
        Object::LineEnd => RegionObject::LineEnd,
        Object::LineDown => RegionObject::LineDown,
        Object::LineUp => RegionObject::LineUp,
        Object::BufferEnd => RegionObject::BufferEnd,
        Object::BufferStart => RegionObject::BufferStart,
        Object::WordBackward => RegionObject::WordBackward,
        Object::WordForward => RegionObject::WordForward,
        Object::ParagraphForward => RegionObject::ParagraphForward,
        Object::ParagraphBackward => RegionObject::ParagraphBackward,
        Object::CurrentLine => RegionObject::CurrentLine,
        Object::WholeBuffer => RegionObject::WholeBuffer,
        // Hunk/File (ADR 0008 §4) só existem como unidade sozinha —
        // nunca combinam com um verbo (bloqueado por nome de ação em
        // Review, Keymap::review_resolution), então nunca chegam
        // como o objeto de um VerbObject.
        Object::HunkForward | Object::HunkBackward | Object::FileForward | Object::FileBackward => {
            unreachable!("trecho/arquivo nunca são objeto de um verbo")
        }
    }
}

/// The history key of a buffer with no file: an identifier stored in
/// the journal, never shown — so it stays the value it always had
/// (changing it would split old and new entries). Never a real path,
/// so never tracked by a checkpoint (see `journal_record_for`). What a
/// person sees is `buffer_name`'s catalog string.
const UNNAMED_HISTORY_KEY: &str = "[sem nome]";

/// A buffer's display name: its file's path, or the catalog's
/// `buffer-unnamed` ("[no name]") when it has none — the status line,
/// the list-buffers prompt and the confirmation messages.
pub fn buffer_name(document: &Document, catalog: &ae_translations::Catalog) -> String {
    document
        .path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| tr!(catalog, "buffer-unnamed"))
}

/// A chave de histórico de um documento: o caminho **canônico**
/// absoluto, resolvido com o mesmo `ae_history::canonicalize_lenient`
/// que `ae hook` usa pra toda chave que grava (journal, `last_save`,
/// `originals` — ADR 0009 §5). Diferente de `buffer_name`: um buffer
/// aberto por um caminho relativo (`ae src/main.rs`) guarda esse
/// caminho como foi digitado, só juntado com o cwd (`expand_path`),
/// nunca canonicalizado — duas chaves diferentes pro mesmo arquivo
/// fariam o `ae` não achar o `last_save` que o hook gravou, e
/// journalar de novo como `Author::External` uma edição que o hook já
/// tinha confirmado (regressão da issue #28, revisão do PR
/// "observacao 1"). Sem caminho (buffer sem nome), não há arquivo real
/// pra canonicalizar — mesma convenção de `buffer_name`.
pub fn history_key(document: &Document) -> String {
    match document.path() {
        Some(path) => ae_history::canonicalize_lenient(path)
            .unwrap_or_else(|_| path.to_path_buf())
            .display()
            .to_string(),
        None => UNNAMED_HISTORY_KEY.to_string(),
    }
}

/// Traduz um `KeyEvent` do crossterm para a tecla neutra do ae-keys.
/// `None` para teclas que o ae-keys não precisa conhecer (F-keys,
/// modificadores sozinhos, etc.).
///
/// `ae_keys::Key` has no Shift field: Shift is in the character
/// itself (`J`, `@`). Under the Kitty keyboard protocol ae asks for
/// `REPORT_ALTERNATE_KEYS` too (main.rs), so an Alt+Shift combo comes
/// with the layout's shifted character, which crossterm puts in place
/// of the base key (`Alt+Shift+2` is `Alt+@`, `Alt+Shift+q` is
/// `Alt+Q`). A legacy terminal sends the shifted character too
/// (`ESC @`, `ESC Q`).
///
/// The uppercase below is the fallback for a terminal that reports the
/// base key plus a Shift bit anyway (Kitty without alternate keys): it
/// still makes `Alt+Shift+q` read as `Alt+Q`. It can't recover a
/// shifted symbol (`2` stays `2`), which is why the flag is asked for.
/// See `key_encoding_tests`.
pub(crate) fn translate_key(key: KeyEvent) -> Option<Key> {
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let code = match key.code {
        KeyCode::Char(c) => {
            let c = if alt && shift {
                c.to_uppercase().next().unwrap_or(c)
            } else {
                c
            };
            AeKeyCode::Char(c)
        }
        KeyCode::Enter if shift && !alt && !key.modifiers.contains(KeyModifiers::CONTROL) => {
            AeKeyCode::ShiftEnter
        }
        KeyCode::Enter => AeKeyCode::Enter,
        KeyCode::Esc => AeKeyCode::Escape,
        KeyCode::Backspace => AeKeyCode::Backspace,
        KeyCode::Delete => AeKeyCode::Delete,
        KeyCode::Tab => AeKeyCode::Tab,
        KeyCode::BackTab => AeKeyCode::BackTab,
        KeyCode::Left => AeKeyCode::Left,
        KeyCode::Right => AeKeyCode::Right,
        KeyCode::Up => AeKeyCode::Up,
        KeyCode::Down => AeKeyCode::Down,
        KeyCode::PageUp => AeKeyCode::PageUp,
        KeyCode::PageDown => AeKeyCode::PageDown,
        KeyCode::F(n) => AeKeyCode::Function(n),
        _ => return None,
    };
    Some(Key { code, alt })
}

/// O inverso de [`translate_key`] — de uma tecla do catálogo da
/// paleta (`ae_keys::Key`, já em qwerty canônico, nunca traduzida
/// pro layout físico: essa tradução é só pra exibição, ver
/// `ae_keys::layout::to_physical`) de volta para um `KeyEvent` do
/// crossterm, pra alimentar `App::handle_key` como se o usuário
/// tivesse apertado a tecla de verdade. `ctrl` marca a classe sistema
/// (só a primeira tecla de um atalho de sistema, nunca a segunda —
/// ver `CatalogEntry::ctrl`).
fn synthesize_key_event(key: Key, ctrl: bool) -> KeyEvent {
    let code = match key.code {
        AeKeyCode::Char(c) => KeyCode::Char(c),
        AeKeyCode::Enter | AeKeyCode::ShiftEnter => KeyCode::Enter,
        AeKeyCode::Escape => KeyCode::Esc,
        AeKeyCode::Backspace => KeyCode::Backspace,
        AeKeyCode::Delete => KeyCode::Delete,
        AeKeyCode::Tab => KeyCode::Tab,
        AeKeyCode::BackTab => KeyCode::BackTab,
        AeKeyCode::Left => KeyCode::Left,
        AeKeyCode::Right => KeyCode::Right,
        AeKeyCode::Up => KeyCode::Up,
        AeKeyCode::Down => KeyCode::Down,
        AeKeyCode::PageUp => KeyCode::PageUp,
        AeKeyCode::PageDown => KeyCode::PageDown,
        AeKeyCode::Function(n) => KeyCode::F(n),
    };
    let mut modifiers = KeyModifiers::NONE;
    if key.code == AeKeyCode::ShiftEnter {
        modifiers |= KeyModifiers::SHIFT;
    }
    if key.alt {
        modifiers |= KeyModifiers::ALT;
    }
    if ctrl {
        modifiers |= KeyModifiers::CONTROL;
    }
    KeyEvent::new(code, modifiers)
}

/// Resolve o caminho que `open_file` recebe (do seletor de arquivos ou
/// digitado direto): `~` (ou `~/...`) expande pro diretório home; um
/// caminho relativo é resolvido a partir do diretório onde o ae foi
/// iniciado — como o ae nunca troca de diretório durante a execução,
/// isso é só o diretório atual do processo. Um caminho absoluto passa
/// direto.
fn expand_path(input: &str) -> PathBuf {
    let path = Path::new(input);
    if let Ok(rest) = path.strip_prefix("~")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    if path.is_relative()
        && let Ok(cwd) = std::env::current_dir()
    {
        return cwd.join(path);
    }
    path.to_path_buf()
}

/// O caminho que o seletor de arquivos mostra pra `path`: relativo a
/// `root` quando `path` está dentro dela (o caso comum — um buffer ou
/// recente do próprio projeto), o próprio `path` absoluto senão (um
/// buffer aberto de fora da raiz). `FileSelector::selected_path` sabe
/// resolver os dois casos de volta.
fn to_display_path(path: &Path, root: &Path) -> PathBuf {
    path.strip_prefix(root)
        .map(Path::to_path_buf)
        .unwrap_or_else(|_| path.to_path_buf())
}

/// Se `input` parece um caminho de arquivo — começa com `~` (expande
/// pro home) ou tem uma `/` em algum lugar (absoluto, `./relativo`, ou
/// `pasta/arquivo`) — o suficiente pra `confirm_file_selector` decidir
/// entre abrir/criar esse caminho direto ou só avisar que nada bateu
/// na busca (docs/keys.md §5.7).
fn looks_like_path(input: &str) -> bool {
    input.starts_with('~') || input.contains('/')
}

/// One cursor down (`forward`) or up by one **visual** row, with soft
/// wrap on (docs/decisions/0011-quebra-de-linha.md §4) — like `gj`/`gk`
/// in Vim, keeping the screen column.
fn move_vertical_wrapped(
    doc: &mut Document,
    cursor: &mut ae_text::Cursor,
    width: usize,
    forward: bool,
) {
    let position = doc.cursor_position(cursor);
    let cursor_global = cursor.position;
    let line_start = doc.line_start_offset(position.line);
    let local_char = cursor_global - line_start;
    let segments = crate::wrap::segments_for_line(doc, true, width, position.line);
    let seg_idx = crate::wrap::segment_index_for_char(&segments, local_char);
    let seg = segments[seg_idx];
    let local_visual = doc.visual_width_between(line_start + seg.start_char, cursor_global);
    let screen_col = crate::wrap::screen_column(&seg, local_visual);

    let target_seg_idx = if forward {
        seg_idx.checked_add(1).filter(|&i| i < segments.len())
    } else {
        seg_idx.checked_sub(1)
    };

    if let Some(target_idx) = target_seg_idx {
        let target = segments[target_idx];
        let target_local = crate::wrap::local_column(&target, screen_col);
        let from = line_start + target.start_char;
        let to = line_start + target.end_char;
        let offset = doc.char_offset_for_visual_column(from, to, target_local);
        doc.set_cursor(cursor, offset);
        return;
    }

    // Já estava no primeiro/último segmento desta linha lógica —
    // tenta a linha vizinha, como `Document::move_up`/`move_down`
    // fariam (sem efeito se já for a primeira/última do arquivo).
    let total_lines = doc.len_lines();
    let target_line = if forward {
        if position.line + 1 >= total_lines {
            return;
        }
        position.line + 1
    } else {
        if position.line == 0 {
            return;
        }
        position.line - 1
    };

    let target_segments = crate::wrap::segments_for_line(doc, true, width, target_line);
    let target_seg = if forward {
        target_segments[0]
    } else {
        *target_segments
            .last()
            .expect("wrap_line nunca devolve vazio")
    };
    let target_local = crate::wrap::local_column(&target_seg, screen_col);
    let target_line_start = doc.line_start_offset(target_line);
    let from = target_line_start + target_seg.start_char;
    let to = target_line_start + target_seg.end_char;
    let offset = doc.char_offset_for_visual_column(from, to, target_local);
    doc.set_cursor(cursor, offset);
}

#[cfg(test)]
impl App {
    /// Presses a whitespace-separated key sequence, each key written as
    /// the keymap writes it ("# q q", "M-/ -", "| TAB").
    pub(crate) fn press_keys(&mut self, keys: &str) {
        for key in keys.split_whitespace() {
            let key = key.parse().expect("a valid key");
            self.handle_key(synthesize_key_event(key, false));
        }
    }

    /// Runs a command by name, as the palette and the command line do,
    /// from any state.
    pub(crate) fn run_command(&mut self, name: &str) {
        assert!(self.execute_catalog_command(name), "no command {name:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::notices::Kind;
    use ae_text::Document;
    use ratatui::crossterm::event::KeyEvent;
    use std::fs;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn alt_key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::ALT)
    }

    fn ctrl_key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::CONTROL)
    }

    fn shift_key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::SHIFT)
    }

    fn text(app: &App) -> String {
        (0..app.document().len_lines())
            .map(|i| app.document().line(i).into_owned())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn type_text(app: &mut App, s: &str) {
        app.handle_key(key(KeyCode::Enter)); // Visual -> Insert
        for c in s.chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        app.handle_key(alt_key(KeyCode::Char(' '))); // Insert -> Visual
    }

    #[test]
    fn verbo_mais_objeto_e_desfazer_com_u_pelo_estado_visual() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g'))); // início do buffer
        assert_eq!(text(&app), "abc");

        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char(';'))); // d ; : apaga o 'a'
        assert_eq!(text(&app), "bc");
        assert_eq!(app.clipboard, "a");

        app.handle_key(key(KeyCode::Char('u'))); // u: desfaz
        assert_eq!(text(&app), "abc");
    }

    #[test]
    fn ctrl_mais_tecla_nao_mapeada_nao_e_reinterpretado_sem_o_ctrl() {
        // Ctrl+j não é parte do vocabulário do ae-keys; não deve mover o
        // cursor como se fosse só 'j' sem o Ctrl.
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc");
        let position_before = app.document().cursor_position(app.cursor());

        app.handle_key(ctrl_key(KeyCode::Char('j')));

        assert_eq!(
            app.document().cursor_position(app.cursor()),
            position_before
        );
    }

    #[test]
    fn busca_incremental_pula_pro_match_e_cancelar_restaura_o_cursor() {
        // "ola mundo ola de novo": origem na posição 4 (início de
        // "mundo"), pra que o match de "ola" (posição 10, a segunda
        // ocorrência) seja claramente diferente da origem.
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo ola de novo");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g'))); // início do buffer
        for _ in 0..4 {
            app.handle_key(key(KeyCode::Char(';'))); // move pra posição 4
        }
        let origin = app.cursor().position;
        assert_eq!(origin, 4);

        app.handle_key(key(KeyCode::Char(' '))); // líder
        app.handle_key(key(KeyCode::Char('f'))); // SPC f: busca
        assert!(app.prompt.is_some());

        for c in "ola".chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        // achou a segunda ocorrência de "ola", a partir da origem
        assert_eq!(app.cursor().position, 10);

        app.handle_key(key(KeyCode::Esc));
        assert!(app.prompt.is_none());
        assert_eq!(app.cursor().position, origin);
    }

    #[test]
    fn busca_confirmada_com_enter_deixa_o_cursor_no_match() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));

        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Char('f')));
        for c in "mundo".chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        app.handle_key(key(KeyCode::Enter));

        assert!(app.prompt.is_none());
        assert_eq!(app.cursor().position, 4); // "ola " tem 4 chars
    }

    #[test]
    fn durante_o_seletor_de_arquivos_teclas_nunca_chegam_na_maquina_modal() {
        // 'j' durante o seletor de arquivos deve digitar 'j' na busca
        // dele, nunca mover o cursor do documento como comando visual.
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));
        let position_before = app.document().cursor_position(app.cursor());

        app.handle_key(ctrl_key(KeyCode::Char('o'))); // Ctrl+o: abre o seletor de arquivos
        app.handle_key(key(KeyCode::Char('j')));
        app.handle_key(key(KeyCode::Char('k')));

        assert_eq!(app.file_selector.as_ref().unwrap().query, "jk");
        assert_eq!(
            app.document().cursor_position(app.cursor()),
            position_before
        );

        app.handle_key(key(KeyCode::Esc));
        assert!(app.file_selector.is_none());
    }

    /// Shift+Space was the palette's key; Kitty sends it as a plain
    /// space, so it is one.
    #[test]
    fn shift_space_is_a_plain_space() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(shift_key(KeyCode::Char(' ')));
        assert!(app.palette.is_none());
        app.handle_key(key(KeyCode::Esc));
        app.handle_key(key(KeyCode::Enter)); // Visual -> Insert
        app.handle_key(shift_key(KeyCode::Char(' ')));
        assert_eq!(text(&app), " ");
    }

    #[test]
    fn star_space_opens_the_palette_in_any_terminal() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC");
        assert!(app.palette.is_some());
    }

    #[test]
    fn esc_fecha_a_paleta_sem_executar_nada() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC");
        app.handle_key(key(KeyCode::Esc));
        assert!(app.palette.is_none());
        assert_eq!(app.modal.state(), ae_keys::ModalState::Visual);
    }

    #[test]
    fn digitar_na_paleta_nunca_chega_na_maquina_modal() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC");
        app.handle_key(key(KeyCode::Char('j'))); // 'j' seria mover o cursor no Visual
        assert!(app.palette.is_some());
        assert_eq!(app.cursor().position, 0);
    }

    #[test]
    fn enter_na_paleta_executa_o_comando_selecionado_como_a_tecla() {
        // "undo" é um comando de uma tecla só ('u'): executar pela
        // paleta deveria desfazer, exatamente como apertar 'u'.
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc");
        assert_eq!(text(&app), "abc");

        app.press_keys("* SPC");
        for c in "undo".chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        assert_eq!(
            app.palette.as_ref().unwrap().selected_entry().unwrap().name,
            "undo"
        );
        app.handle_key(key(KeyCode::Enter));

        assert!(app.palette.is_none());
        // "undo" desfaz a última transação — a inserção de 'c', a mais
        // recente de `type_text` (um `insert_char` por caractere) —
        // não o "digitar abc" inteiro de uma vez.
        assert_eq!(text(&app), "ab");
    }

    #[test]
    fn enter_na_paleta_com_comando_composto_abre_o_prompt_que_ele_pede() {
        // "go to a line" (prompt-goto-line, "g l") deveria abrir o
        // mesmo prompt que apertar "g l" abriria — não só mover o
        // cursor direto.
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "um\ndois\ntres"); // já termina no Visual

        app.press_keys("* SPC");
        for c in "go to a line".chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        app.handle_key(key(KeyCode::Enter));

        assert!(app.palette.is_none());
        assert_eq!(
            app.prompt.as_ref().map(|p| p.kind),
            Some(PromptKind::GotoLine)
        );
    }

    /// docs/decisions/0013-linha-de-comando.md — a paleta também
    /// funciona como linha de comando: digitar o nome exato de
    /// `goto-line`/`checkpoint-new`/`checkpoint-restore`/`search`
    /// seguido de espaço entra em modo de argumentos, sem abrir o
    /// prompt de `PromptKind` de novo.
    #[test]
    fn tab_na_busca_completa_o_nome_selecionado_e_entra_em_modo_de_argumentos() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "um\ndois\ntres");

        app.press_keys("* SPC");
        type_str(&mut app, "goto-li");
        assert_eq!(
            app.palette.as_ref().unwrap().selected_entry().unwrap().name,
            "goto-line",
            "'goto-li' deveria ranquear 'goto-line' primeiro"
        );
        app.handle_key(key(KeyCode::Tab));

        assert_eq!(
            app.palette.as_ref().and_then(Palette::argument_state),
            Some(("goto-line", ""))
        );

        type_str(&mut app, "3");
        app.handle_key(key(KeyCode::Enter));

        assert!(app.palette.is_none());
        assert_eq!(app.document().cursor_position(app.cursor()).line, 2);
    }

    #[test]
    fn numero_invalido_na_linha_de_comando_mostra_erro_sem_fechar_a_paleta() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "um\ndois\ntres");

        app.press_keys("* SPC");
        type_str(&mut app, "goto-line abc");
        app.handle_key(key(KeyCode::Enter));

        assert!(
            app.palette.is_some(),
            "erro de número inválido não deveria fechar a paleta"
        );
        assert_eq!(
            app.palette.as_ref().and_then(Palette::argument_state),
            Some(("goto-line", "abc"))
        );
        assert_eq!(app.status_message(), Some("Invalid line number."));
    }

    /// "(" fica reservado só como primeiro caractere, com a paleta
    /// ainda vazia (docs/decisions/0013-linha-de-comando.md §6) — nem
    /// no meio de um nome já digitado, nem dentro de um argumento.
    #[test]
    fn an_opening_parenthesis_in_the_empty_palette_starts_an_ashilla_line() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC");
        app.handle_key(key(KeyCode::Char('(')));

        assert!(app.palette.is_none());
        assert_eq!(
            app.command_line.as_ref().map(CommandLine::mode),
            Some(&CommandLineMode::Ashilla(String::new()))
        );
        type_str(&mut app, "+ 1 2)");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.status_message(), Some("3"));
    }

    #[test]
    fn parenteses_no_meio_do_nome_e_um_caractere_normal_da_busca() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC");
        type_str(&mut app, "go");
        app.handle_key(key(KeyCode::Char('(')));

        assert_eq!(app.palette.as_ref().unwrap().query, "go(");
        assert!(app.command_line.is_none());
    }

    #[test]
    fn parenteses_dentro_de_um_argumento_e_um_caractere_normal() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC");
        type_str(&mut app, "checkpoint-new ");
        type_str(&mut app, "antes (v2)");

        assert_eq!(
            app.palette.as_ref().and_then(Palette::argument_state),
            Some(("checkpoint-new", "antes (v2)"))
        );
        assert!(app.command_line.is_none());
    }

    #[test]
    fn checkpoint_new_pela_linha_de_comando_cria_o_checkpoint_e_grava_no_historico() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let file_path = project_dir.path().join("arquivo.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, file_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "ola mundo");

        app.press_keys("* SPC");
        type_str(&mut app, "checkpoint-new ");
        assert_eq!(
            app.palette.as_ref().and_then(Palette::argument_state),
            Some(("checkpoint-new", ""))
        );
        type_str(&mut app, "meu-checkpoint");
        app.handle_key(key(KeyCode::Enter));

        assert!(app.palette.is_none());
        let checkpoints = ae_history::list_checkpoints(&history_dir).unwrap();
        assert_eq!(checkpoints.len(), 1);
        assert_eq!(checkpoints[0].name, "meu-checkpoint");
        assert_eq!(
            app.command_line_history,
            vec!["checkpoint-new meu-checkpoint".to_string()]
        );
    }

    #[test]
    fn checkpoint_restore_tab_completa_pelo_nome_do_checkpoint() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let file_path = project_dir.path().join("arquivo.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, file_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "versao 1");

        app.press_keys("* SPC");
        type_str(&mut app, "checkpoint-new primeira-versao");
        app.handle_key(key(KeyCode::Enter));

        app.press_keys("* SPC");
        type_str(&mut app, "checkpoint-restore ");
        app.handle_key(key(KeyCode::Tab));

        assert_eq!(
            app.palette.as_ref().and_then(Palette::argument_state),
            Some(("checkpoint-restore", "primeira-versao"))
        );
    }

    #[test]
    fn apelido_definido_pelo_usuario_aparece_ao_lado_do_nome_real_na_busca() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let keymap = ae_keys::Keymap::from_toml_str(&format!("{}\nw = \"save\"\n", zigen::KEYMAP))
            .expect("keymap com apelido deveria ser válido");
        app.modal.set_keymap(keymap);

        app.press_keys("* SPC");
        type_str(&mut app, "w");

        let palette = app.palette.as_ref().unwrap();
        let save_entry = palette
            .visible_entries()
            .find(|entry| entry.name == "save")
            .expect("buscar por 'w' deveria encontrar 'save'");
        assert_eq!(save_entry.aliases, vec!["w".to_string()]);
    }

    #[test]
    fn historico_da_linha_de_comando_persiste_e_up_down_navega() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, project_dir.path(), state_home.path());
        type_text(&mut app, "um\ndois\ntres");

        app.press_keys("* SPC");
        type_str(&mut app, "goto-line 2");
        app.handle_key(key(KeyCode::Enter));

        app.press_keys("* SPC");
        type_str(&mut app, "goto-line 3");
        app.handle_key(key(KeyCode::Enter));

        assert_eq!(
            app.command_line_history,
            vec!["goto-line 3".to_string(), "goto-line 2".to_string()]
        );

        // Reabre noutro `App`, mesmo projeto — o histórico persistiu
        // em `command_line_history.json`, mesma ideia de
        // `recent_files.json`.
        let mut reopened = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut reopened, project_dir.path(), state_home.path());
        assert_eq!(reopened.command_line_history, app.command_line_history);

        reopened.press_keys("* SPC");
        type_str(&mut reopened, "goto-line ");
        reopened.handle_key(key(KeyCode::Up));
        assert_eq!(
            reopened.palette.as_ref().and_then(Palette::argument_state),
            Some(("goto-line", "3"))
        );
        reopened.handle_key(key(KeyCode::Up));
        assert_eq!(
            reopened.palette.as_ref().and_then(Palette::argument_state),
            Some(("goto-line", "2"))
        );
        reopened.handle_key(key(KeyCode::Down));
        assert_eq!(
            reopened.palette.as_ref().and_then(Palette::argument_state),
            Some(("goto-line", "3"))
        );
    }

    #[test]
    fn comando_executado_pela_paleta_fica_recente_e_aparece_primeiro_na_proxima_busca_vazia() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc"); // já termina no Visual

        app.press_keys("* SPC");
        for c in "undo".chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        app.handle_key(key(KeyCode::Enter)); // executa "undo"

        app.press_keys("* SPC"); // abre de novo, busca vazia
        let first = app
            .palette
            .as_ref()
            .unwrap()
            .selected_entry()
            .unwrap()
            .name
            .clone();
        assert_eq!(first, "undo");
    }

    #[test]
    fn the_palette_lists_runnable_commands_only() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC");
        let palette = app.palette.as_ref().unwrap();
        let listed: Vec<&str> = palette
            .visible_entries()
            .map(|entry| entry.name.as_str())
            .collect();
        // Objects: they only complete a pending verb ("d d", "d w ;").
        for object in ["current-line", "char-left", "whole-buffer", "word-forward"] {
            assert!(!listed.contains(&object), "{object}");
        }
        // Runnable without a default key.
        for command in ["intro", "close-buffer", "resize-grow-width"] {
            let entry = palette
                .visible_entries()
                .find(|entry| entry.name == command)
                .unwrap_or_else(|| panic!("{command} should be listed"));
            assert!(entry.keys.is_empty(), "{command}");
        }
    }

    #[test]
    fn comando_sem_atalho_depois_de_removido_do_keymap_continua_executavel_pela_paleta() {
        // "[system_prefixes.tempo] z = false" removeria a única tecla
        // de "history-delete" num keymap.toml de verdade (ver
        // crates/ae-config/src/keymap_layer.rs pro teste com a
        // mesclagem real) — aqui, simulado direto no keymap, só pra
        // confirmar que o comando continua na paleta, sem atalho, e
        // que Enter ainda executa (abre o prompt de confirmação,
        // exatamente como `@ z` faria).
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let keymap = ae_keys::Keymap::from_toml_str(&zigen::KEYMAP.replace(
            "z = { action = \"history-delete\", destructive = true }\n",
            "",
        ))
        .expect("keymap válido sem o 'z' de history-delete");
        app.modal.set_keymap(keymap);

        app.press_keys("* SPC");
        for c in "delete project history".chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        let entry = app
            .palette
            .as_ref()
            .unwrap()
            .selected_entry()
            .unwrap()
            .clone();
        assert_eq!(entry.name, "history-delete");
        assert!(entry.keys.is_empty());

        app.handle_key(key(KeyCode::Enter));

        assert!(app.palette.is_none());
        assert_eq!(
            app.prompt.as_ref().map(|p| p.kind),
            Some(PromptKind::DeleteHistoryConfirm)
        );
    }

    #[test]
    fn comando_armado_pela_paleta_e_completado_normalmente_fica_repetivel_com_ponto() {
        // "delete" (verbo, atalho 'd') armado pela paleta é exatamente
        // como apertar 'd' — a tecla seguinte completa o objeto
        // normalmente, e o composto resultante fica repetível com
        // "." do mesmo jeito que já era antes da paleta existir
        // (docs/keys.md §4.2).
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc"); // já termina no Visual, cursor no fim
        app.handle_key(key(KeyCode::Char('L'))); // move pro início do buffer

        app.press_keys("* SPC");
        for c in "delete".chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        assert_eq!(
            app.palette.as_ref().unwrap().selected_entry().unwrap().name,
            "delete"
        );
        app.handle_key(key(KeyCode::Enter)); // arma o pendente, como 'd' faria

        app.handle_key(key(KeyCode::Char(';'))); // completa: apaga 1 caractere à direita
        assert_eq!(text(&app), "bc");

        app.handle_key(key(KeyCode::Char('.'))); // repete o composto
        assert_eq!(text(&app), "c");
    }

    /// docs/decisions/0014-linha-de-comando-direta.md (emenda da
    /// tecla de divisão: ">" substitui "/", que virou a divisão de
    /// janelas, docs/decisions/0015-windows.md) — ">" abre a linha de
    /// comando direta na echo area, sem tela cheia: o texto do buffer
    /// continua visível por cima (ao contrário da paleta, que ocupa a
    /// tela inteira).
    #[test]
    fn barra_abre_a_linha_de_comando_sem_sobrepor_o_texto() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo");

        app.handle_key(key(KeyCode::Char('>')));

        assert!(app.command_line.is_some());
        assert!(app.overlay.is_none());
        assert!(app.palette.is_none());
        assert!(app.file_selector.is_none());
        assert_eq!(text(&app), "ola mundo");
    }

    #[test]
    fn barra_goto_line_com_argumento_e_enter_pula_de_linha_sem_abrir_a_paleta() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "um\ndois\ntres");

        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "goto-line 3");
        app.handle_key(key(KeyCode::Enter));

        assert!(app.command_line.is_none());
        assert!(app.palette.is_none());
        assert_eq!(app.document().cursor_position(app.cursor()).line, 2);
    }

    #[test]
    fn barra_tab_completa_pro_nome_e_entra_em_modo_de_argumentos() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "um\ndois\ntres");

        app.handle_key(key(KeyCode::Char('>')));
        // "goto-hunk" também começa por "goto" (é global, docs/keys.md
        // §5.5) — "goto-li" já é só "goto-line".
        type_str(&mut app, "goto-li");
        app.handle_key(key(KeyCode::Tab));

        let CommandLineMode::Arguments(args) = app.command_line.as_ref().unwrap().mode() else {
            panic!("'goto-li' deveria completar pro nome e entrar em modo de argumentos");
        };
        assert_eq!(args.command_name(), "goto-line");
        assert_eq!(args.arg_input(), "");
    }

    #[test]
    fn barra_comando_desconhecido_mostra_erro_sem_fechar() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "zzz");
        app.handle_key(key(KeyCode::Enter));

        assert!(
            app.command_line.is_some(),
            "nome desconhecido não deveria fechar a linha de comando"
        );
        assert_eq!(app.status_message(), Some("unknown command: \"zzz\""));
    }

    /// Item 4 da ADR 0014: nome exato **com** `ArgSpec`, sem o espaço
    /// digitado — `Enter` entra em modo de argumentos, nunca abre o
    /// prompt antigo (`PromptKind::GotoLine`).
    #[test]
    fn barra_goto_line_sem_argumento_entra_em_argumentos_sem_abrir_o_prompt_antigo() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "um\ndois\ntres");

        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "goto-line");
        app.handle_key(key(KeyCode::Enter));

        let CommandLineMode::Arguments(args) = app.command_line.as_ref().unwrap().mode() else {
            panic!("'goto-line' sozinho deveria entrar em modo de argumentos");
        };
        assert_eq!(args.command_name(), "goto-line");
        assert_eq!(args.arg_input(), "");
        assert!(app.prompt.is_none());
    }

    /// Item 4 da ADR 0014: nome exato **sem** `ArgSpec` despacha
    /// direto — mesmo resultado de selecionar esse nome na paleta sem
    /// argumento e apertar `Enter`.
    #[test]
    fn barra_save_sem_argumento_despacha_direto() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("arquivo.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "ola mundo");

        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "save");
        app.handle_key(key(KeyCode::Enter));

        assert!(app.command_line.is_none());
        assert_eq!(fs::read_to_string(&path).unwrap(), "ola mundo");
    }

    /// `apelido_definido_pelo_usuario_aparece_ao_lado_do_nome_real_na_busca`
    /// já cobre a paleta — a mesma resolução de apelido
    /// (`Machine::resolve_command_alias`) vale pra linha de comando
    /// direta, docs/decisions/0014-linha-de-comando-direta.md.
    #[test]
    fn apelido_do_usuario_funciona_na_linha_de_comando_direta() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let keymap = ae_keys::Keymap::from_toml_str(&format!("{}\nw = \"save\"\n", zigen::KEYMAP))
            .expect("keymap com apelido deveria ser válido");
        app.modal.set_keymap(keymap);

        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("arquivo.txt");
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "ola mundo");

        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "w");
        app.handle_key(key(KeyCode::Enter));

        assert!(app.command_line.is_none());
        assert_eq!(fs::read_to_string(&path).unwrap(), "ola mundo");
    }

    /// O histórico persistido (`command_line_history.json`) é
    /// compartilhado pelos dois caminhos — uma linha gravada pela
    /// linha de comando direta aparece no `Up`/`Down` da paleta, e
    /// vice-versa (docs/decisions/0014-linha-de-comando-direta.md,
    /// item 5).
    #[test]
    fn historico_da_linha_de_comando_funciona_pelos_dois_caminhos() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, project_dir.path(), state_home.path());
        type_text(&mut app, "um\ndois\ntres");

        // Grava "goto-line 2" pela linha de comando direta.
        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "goto-line 2");
        app.handle_key(key(KeyCode::Enter));

        // Recupera pela paleta.
        app.press_keys("* SPC");
        type_str(&mut app, "goto-line ");
        app.handle_key(key(KeyCode::Up));
        assert_eq!(
            app.palette.as_ref().and_then(Palette::argument_state),
            Some(("goto-line", "2"))
        );
        app.handle_key(key(KeyCode::Esc));

        // Grava "goto-line 3" pela paleta.
        app.press_keys("* SPC");
        type_str(&mut app, "goto-line 3");
        app.handle_key(key(KeyCode::Enter));

        // Recupera pela linha de comando direta.
        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "goto-line ");
        app.handle_key(key(KeyCode::Up));
        let CommandLineMode::Arguments(args) = app.command_line.as_ref().unwrap().mode() else {
            panic!("deveria estar em modo de argumentos");
        };
        assert_eq!(args.command_name(), "goto-line");
        assert_eq!(args.arg_input(), "3");
    }

    #[test]
    fn ctrl_o_abre_arquivo_com_alteracoes_nao_salvas_em_buffer_novo() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("outro.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc");
        assert!(app.document().is_modified());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        for c in path.to_str().unwrap().chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        app.handle_key(key(KeyCode::Enter));

        assert!(app.file_selector.is_none());
        assert_eq!(app.buffers.len(), 2);
        assert_eq!(app.active_buffer_index(), 1);
        assert_eq!(text(&app), "", "o buffer novo começa vazio");
    }

    #[test]
    fn ctrl_o_com_arquivo_ja_aberto_troca_pro_buffer_em_vez_de_duplicar() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("existente.txt");
        std::fs::write(&path, "conteudo").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let open = |app: &mut App| {
            app.handle_key(ctrl_key(KeyCode::Char('o')));
            for c in path.to_str().unwrap().chars() {
                app.handle_key(key(KeyCode::Char(c)));
            }
            app.handle_key(key(KeyCode::Enter));
        };
        open(&mut app);
        assert_eq!(app.buffers.len(), 2);
        let first_open_index = app.active_buffer_index();

        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));
        open(&mut app); // abre o mesmo caminho de novo

        assert_eq!(app.buffers.len(), 2, "não deveria duplicar o buffer");
        assert_eq!(app.active_buffer_index(), first_open_index);
    }

    /// Espera a varredura do seletor de arquivos ativo terminar — como
    /// `file_selector::tests::wait_for_scan`, mas por fora do módulo
    /// (só os métodos públicos de `FileSelector`, via `App`).
    fn wait_for_file_selector_scan(app: &mut App) {
        let deadline = clock::now() + Duration::from_secs(10);
        while app.file_selector_is_scanning() {
            app.poll_file_selector();
            assert!(clock::now() < deadline, "varredura não terminou a tempo");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn seletor_de_arquivos_escolhe_o_item_da_lista_quando_ha_um_selecionado() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        fs::write(dir.path().join("escolhido.txt"), "conteudo").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.attach_project(
            ProjectId::discover(dir.path()).expect("descobrir projeto"),
            tempfile::tempdir().unwrap().keep(),
        );

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        wait_for_file_selector_scan(&mut app);
        // Busca aproximada, não o caminho inteiro — se Enter abrisse o
        // texto digitado literalmente (como o prompt antigo fazia),
        // isto falharia por não achar um arquivo chamado "escolido".
        type_str(&mut app, "escolido");
        app.handle_key(key(KeyCode::Enter));

        assert!(app.file_selector.is_none());
        assert_eq!(app.buffers.len(), 2);
        assert_eq!(text(&app), "conteudo");
    }

    #[test]
    fn seletor_de_arquivos_sem_match_e_sem_parecer_caminho_so_avisa() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        fs::write(dir.path().join("a.txt"), "").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.attach_project(
            ProjectId::discover(dir.path()).expect("descobrir projeto"),
            tempfile::tempdir().unwrap().keep(),
        );

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        wait_for_file_selector_scan(&mut app);
        type_str(&mut app, "nada-bate-com-isto-sem-barra-nenhuma");
        app.handle_key(key(KeyCode::Enter));

        assert!(app.file_selector.is_none());
        assert_eq!(app.buffers.len(), 1, "não deveria ter aberto nada");
        assert!(app.status_message().is_some());
    }

    #[test]
    fn seletor_de_arquivos_com_caminho_que_nao_bate_em_nada_abre_ou_cria() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let novo = dir.path().join("novo.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.attach_project(
            ProjectId::discover(dir.path()).expect("descobrir projeto"),
            tempfile::tempdir().unwrap().keep(),
        );

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        wait_for_file_selector_scan(&mut app);
        type_str(&mut app, novo.to_str().unwrap()); // caminho absoluto, não existe ainda
        app.handle_key(key(KeyCode::Enter));

        assert!(app.file_selector.is_none());
        assert_eq!(app.buffers.len(), 2);
        assert_eq!(text(&app), "");
    }

    #[test]
    fn seletor_de_arquivos_com_busca_vazia_mostra_buffers_abertos_e_recentes_primeiro() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let a = dir.path().join("a.txt");
        let b = dir.path().join("b.txt");
        fs::write(&a, "").unwrap();
        fs::write(&b, "").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.attach_project(
            ProjectId::discover(dir.path()).expect("descobrir projeto"),
            tempfile::tempdir().unwrap().keep(),
        );
        app.open_file(a.to_str().unwrap());
        app.open_file(b.to_str().unwrap());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        wait_for_file_selector_scan(&mut app);

        let first_two: Vec<String> = app
            .file_selector
            .as_ref()
            .unwrap()
            .visible_entries()
            .take(2)
            .map(|path| path.display().to_string())
            .collect();
        // "a.txt" é o buffer ativo agora (aberto por último); "b.txt"
        // é o outro buffer aberto — os dois vêm antes do resto da
        // varredura, nessa ordem (busca vazia, docs/keys.md §5.7).
        assert_eq!(first_two, vec!["a.txt", "b.txt"]);
    }

    /// Mesma proteção do teste acima, mas pelo caminho canônico: um
    /// caminho que atravessa um link simbólico não bate, caractere a
    /// caractere, com o caminho real — sem comparar pela chave
    /// canônica (`find_buffer_by_key`) em `open_file`, `:open a.txt`
    /// (ou um caminho via link) abriria um segundo buffer do mesmo
    /// arquivo, perdendo de vista a edição não salva do primeiro
    /// (revisão do PR "observacao 1b").
    #[cfg(unix)]
    #[test]
    fn abrir_pelo_caminho_canonico_reusa_buffer_aberto_por_um_caminho_que_atravessa_um_link() {
        let real_dir = tempfile::tempdir().expect("diretório temporário");
        let link_container = tempfile::tempdir().expect("diretório temporário");
        let link_dir = link_container.path().join("link");
        std::os::unix::fs::symlink(real_dir.path(), &link_dir).expect("criar link simbólico");
        let path = real_dir.path().join("a.txt");
        fs::write(&path, "conteudo").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);

        let path_via_link = link_dir.join("a.txt");
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path_via_link.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.buffers.len(), 2);
        let first_open_index = app.active_buffer_index();
        type_text(&mut app, " edicao local nao salva");

        // simula estar noutro buffer no momento de reabrir — sem
        // isto, o "active" já estaria certo mesmo sem reusar nada.
        app.set_active_buffer_index(0);

        // abre o mesmo arquivo de novo, agora pelo caminho real (sem
        // o link) — deveria reusar o buffer existente, não abrir
        // outro (o que perderia a edição local não salva de vista).
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));

        assert_eq!(app.buffers.len(), 2, "não deveria duplicar o buffer");
        assert_eq!(app.active_buffer_index(), first_open_index);
        assert!(
            app.buffers[first_open_index]
                .document
                .full_text()
                .contains("edicao local nao salva"),
            "deveria ser o mesmo buffer, com a edição local ainda lá"
        );
    }

    #[test]
    fn o_e_b_nao_sao_mais_comandos_do_visual() {
        // o/b saíram do Visual na reforma de teclas — o is Ctrl+o
        // (system class), b is Alt+b (alternate class).
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(key(KeyCode::Char('o')));
        assert!(app.prompt.is_none());
        app.handle_key(key(KeyCode::Char('b')));
        assert!(app.prompt.is_none());
    }

    #[test]
    fn ctrl_q_lista_os_buffers_com_alteracoes_nao_salvas() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("terceiro.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc"); // modifica o buffer [sem nome]

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        for c in path.to_str().unwrap().chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "def"); // modifica o segundo buffer também

        app.handle_key(ctrl_key(KeyCode::Char('q')));

        assert!(!app.should_quit);
        let message = app.status_message().unwrap();
        assert!(message.contains("[no name]"));
        assert!(message.contains(path.to_str().unwrap()));

        app.handle_key(ctrl_key(KeyCode::Char('q'))); // confirma
        assert!(app.should_quit);
    }

    #[test]
    fn ctrl_q_sem_alteracoes_sai_direto() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(ctrl_key(KeyCode::Char('q')));
        assert!(app.should_quit);
    }

    #[test]
    fn close_buffer_closes_an_unchanged_buffer_at_once() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("fechar.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        for c in path.to_str().unwrap().chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.buffers.len(), 2);

        app.run_command("close-buffer");
        assert_eq!(app.buffers.len(), 1);
        assert_eq!(app.active_buffer_index(), 0);
    }

    #[test]
    fn close_buffer_asks_first_when_there_are_changes() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc");

        app.run_command("close-buffer");
        assert_eq!(app.buffers.len(), 1, "não deveria ter fechado ainda");
        assert!(app.status_message().is_some());

        app.run_command("close-buffer"); // confirma
        assert_eq!(app.buffers.len(), 1);
        assert_eq!(
            text(&app),
            "",
            "fechar o único buffer deixa um vazio no lugar"
        );
    }

    #[test]
    fn closing_the_only_buffer_leaves_an_empty_one() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.run_command("close-buffer");
        assert_eq!(app.buffers.len(), 1);
        assert_eq!(app.active_buffer_index(), 0);
        assert_eq!(app.document().path(), None);
    }

    /// However long it is: one paste, one search. Each character on its
    /// own took minutes with a long text.
    #[test]
    fn a_long_paste_goes_into_any_line_at_once() {
        let long = "some words ".repeat(20_000);
        let pasted = |open: &str| {
            let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
            app.press_keys(open);
            if open.is_empty() {
                app.open_file_selector();
            }
            app.handle_paste(long.clone());
            app
        };
        let app = pasted("* SPC");
        assert!(app.palette.is_some_and(|palette| palette.query == long));
        let app = pasted("");
        assert!(app.file_selector.is_some_and(|list| list.query == long));
        let app = pasted("* b");
        assert!(app.pick_list.is_some_and(|list| list.query == long));
        for open in ["* SPC s e a r c h SPC", "> s e a r c h SPC"] {
            let app = pasted(open);
            assert!(
                app.active_arguments()
                    .is_some_and(|args| args.arg_input() == long)
            );
        }

        // What a key would do to the line, a paste does too.
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC");
        app.handle_paste("goto-line 3".to_string());
        assert_eq!(
            app.active_arguments().map(CommandArgs::arg_input),
            Some("3")
        );
    }

    #[test]
    fn expande_til_para_o_diretorio_home() {
        let home = std::env::var_os("HOME").expect("precisa de HOME pra este teste");
        assert_eq!(
            expand_path("~/notas/arquivo.txt"),
            PathBuf::from(&home).join("notas/arquivo.txt")
        );
        assert_eq!(expand_path("~"), PathBuf::from(&home));
    }

    #[test]
    fn resolve_caminho_relativo_a_partir_do_diretorio_atual() {
        let cwd = std::env::current_dir().expect("diretório atual deveria existir");
        assert_eq!(expand_path("arquivo.txt"), cwd.join("arquivo.txt"));
        assert_eq!(
            expand_path("sub/dir/arquivo.txt"),
            cwd.join("sub/dir/arquivo.txt")
        );
    }

    #[test]
    fn caminho_absoluto_fica_inalterado() {
        assert_eq!(
            expand_path("/tmp/arquivo.txt"),
            PathBuf::from("/tmp/arquivo.txt")
        );
    }

    #[test]
    fn selecionar_copiar_e_colar() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('s'))); // marca a seleção
        for _ in 0..3 {
            app.handle_key(key(KeyCode::Char(';')));
        }
        assert_eq!(app.document().selection_range(app.cursor()), Some((0, 3)));

        app.handle_key(key(KeyCode::Char('c'))); // copia (com seleção, age na hora)
        assert_eq!(app.clipboard, "ola");
        assert_eq!(app.pending_clipboard_write.take(), Some("ola".to_string()));
        assert_eq!(
            app.document().selection_range(app.cursor()),
            None,
            "copiar deveria descartar a seleção"
        );

        app.handle_key(key(KeyCode::Char('K'))); // fim do buffer
        app.handle_key(key(KeyCode::Char('y'))); // pede pra colar
        assert!(app.pending_paste);
        app.apply_pending_paste(); // main.rs faria isso depois de tentar o clipboard do sistema

        assert_eq!(text(&app), "ola mundoola");
    }

    #[test]
    fn recortar_remove_o_trecho_e_pode_ser_colado_de_volta() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('s')));
        for _ in 0..4 {
            app.handle_key(key(KeyCode::Char(';'))); // seleciona "ola "
        }

        app.handle_key(key(KeyCode::Char('x'))); // recorta (com seleção)
        assert_eq!(text(&app), "mundo");
        assert_eq!(app.clipboard, "ola ");

        app.handle_key(key(KeyCode::Char('y'))); // pede pra colar de volta
        app.apply_pending_paste();
        assert_eq!(text(&app), "ola mundo");
    }

    #[test]
    fn apagar_com_selecao_nao_copia_pra_area_de_transferencia() {
        // Diferente de x (recortar), d com seleção só apaga — não é
        // kill-style (docs/keys.md §4.2: a célula "com seleção" de d
        // não menciona área de transferência).
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('s')));
        for _ in 0..3 {
            app.handle_key(key(KeyCode::Char(';')));
        }

        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(text(&app), " mundo");
        assert_eq!(
            app.clipboard, "",
            "d com seleção não deveria tocar o clipboard"
        );
    }

    #[test]
    fn colar_com_selecao_ativa_substitui_a_selecao() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('s')));
        for _ in 0..3 {
            app.handle_key(key(KeyCode::Char(';'))); // seleciona "ola"
        }

        app.clipboard = "oi".to_string();
        app.handle_key(key(KeyCode::Char('y')));
        app.apply_pending_paste();

        assert_eq!(text(&app), "oi mundo");
    }

    #[test]
    fn esc_desfaz_a_selecao_ativa_no_documento() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('s')));
        for _ in 0..3 {
            app.handle_key(key(KeyCode::Char(';')));
        }
        assert_eq!(app.document().selection_range(app.cursor()), Some((0, 3)));

        app.handle_key(key(KeyCode::Esc));

        assert_eq!(app.document().selection_range(app.cursor()), None);
        assert_eq!(
            text(&app),
            "ola mundo",
            "Esc só desfaz a seleção, não apaga nada"
        );
    }

    #[test]
    fn y_marca_pending_paste_sem_inserir_nada_sozinho() {
        // A inserção de verdade só acontece em apply_pending_paste,
        // depois que main.rs tenta atualizar o clipboard a partir do
        // sistema — y por si só não insere nada.
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.clipboard = "preexistente".to_string();
        app.handle_key(key(KeyCode::Char('y')));

        assert!(app.pending_paste);
        assert_eq!(text(&app), "");
    }

    #[test]
    fn apply_pending_paste_cola_o_que_estiver_em_clipboard_no_momento() {
        // Simula main.rs: aperta y, "atualiza" clipboard a partir da
        // área de transferência do sistema (aqui, só trocando o campo
        // direto), e só então aplica.
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(key(KeyCode::Char('y')));
        assert!(app.pending_paste);

        app.clipboard = "do sistema".to_string();
        app.apply_pending_paste();

        assert_eq!(text(&app), "do sistema");
        assert!(!app.pending_paste);
    }

    #[test]
    fn apply_pending_paste_sem_pedido_pendente_nao_faz_nada() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.clipboard = "nao deveria colar".to_string();
        app.apply_pending_paste();
        assert_eq!(text(&app), "");
    }

    #[test]
    fn select_all_seleciona_tudo_antes_de_copiar() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc");
        app.handle_key(key(KeyCode::Char('S')));
        app.handle_key(key(KeyCode::Char('c')));
        assert_eq!(app.clipboard, "abc");
    }

    #[test]
    fn copiar_sem_selecao_espera_um_objeto() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('c'))); // sem seleção: vira verbo pendente
        assert_eq!(app.clipboard, "");
        app.handle_key(key(KeyCode::Char(';'))); // objeto: 1 caractere à frente
        assert_eq!(app.clipboard, "a");
    }

    #[test]
    fn bracketed_paste_e_sempre_texto_nunca_comando_do_visual() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g'))); // cursor no início, estado Visual

        // "dd" seria o verbo repetido se passasse pela máquina modal
        // (apagaria a linha inteira); colado, deve só inserir o texto.
        app.handle_paste("dd".to_string());

        assert_eq!(text(&app), "ddabc");
        assert_eq!(app.document().cursor_position(app.cursor()).column, 2);
    }

    #[test]
    fn bracketed_paste_vai_pro_seletor_de_arquivos_quando_ativo() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc");
        app.handle_key(ctrl_key(KeyCode::Char('o'))); // abre o seletor de arquivos

        app.handle_paste("/tmp/colado.txt".to_string());

        assert_eq!(app.file_selector.as_ref().unwrap().query, "/tmp/colado.txt");
        assert_eq!(text(&app), "abc", "o documento não deve ter sido tocado");
    }

    #[test]
    fn verbo_mais_objeto_copia_pra_area_de_transferencia() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));

        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char('w'))); // d w ; : apaga "ola"
        app.handle_key(key(KeyCode::Char(';')));
        assert_eq!(text(&app), " mundo");
        assert_eq!(app.clipboard, "ola");

        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char(':'))); // d : apaga até o fim da linha
        assert_eq!(text(&app), "");
        assert_eq!(app.clipboard, " mundo");
    }

    #[test]
    fn apagar_arquivo_inteiro_precisa_de_confirmacao_e_copia_pro_clipboard() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo");

        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char('a'))); // primeiro "d a": só avisa
        assert_eq!(text(&app), "ola mundo", "não deveria ter apagado ainda");
        assert!(app.status_message().is_some());

        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char('a'))); // segundo "d a": confirma
        assert_eq!(text(&app), "");
        assert_eq!(
            app.clipboard, "ola mundo",
            "d a deveria copiar o conteúdo antes de apagar, como qualquer outro objeto"
        );
    }

    #[test]
    fn apagar_arquivo_inteiro_e_cancelado_por_qualquer_outra_acao() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo");

        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char('a'))); // primeiro "d a"

        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g'))); // qualquer outra ação cancela

        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char('a'))); // "d a" de novo: é um primeiro pedido, não confirma
        assert_eq!(
            text(&app),
            "ola mundo",
            "a confirmação deveria ter sido cancelada pelo 'g g'"
        );
    }

    #[test]
    fn recortar_arquivo_inteiro_tambem_pede_confirmacao() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo");

        app.handle_key(key(KeyCode::Char('x')));
        app.handle_key(key(KeyCode::Char('a')));
        assert_eq!(text(&app), "ola mundo");

        app.handle_key(key(KeyCode::Char('x')));
        app.handle_key(key(KeyCode::Char('a')));
        assert_eq!(text(&app), "");
        assert_eq!(app.clipboard, "ola mundo");
    }

    #[test]
    fn copiar_arquivo_inteiro_nao_precisa_de_confirmacao() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo");

        app.handle_key(key(KeyCode::Char('c')));
        app.handle_key(key(KeyCode::Char('a')));
        assert_eq!(text(&app), "ola mundo", "copiar nunca apaga nada");
        assert_eq!(app.clipboard, "ola mundo");
    }

    #[test]
    fn goto_line_vai_para_a_linha_pedida() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "um\ndois\ntres");

        app.press_keys("g -");
        assert_eq!(app.prompt.as_ref().unwrap().kind, PromptKind::GotoLine);
        for c in "2".chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        app.handle_key(key(KeyCode::Enter));

        assert_eq!(app.document().cursor_position(app.cursor()).line, 1);
    }

    #[test]
    fn unidade_sozinha_move_por_palavra_e_paragrafo() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo\n\ndois");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));

        app.handle_key(key(KeyCode::Char('w')));
        app.handle_key(key(KeyCode::Char(';'))); // w ; : próxima palavra
        assert_eq!(app.cursor().position, 3);

        app.handle_key(key(KeyCode::Char('W')));
        app.handle_key(key(KeyCode::Char('k'))); // W k: próximo parágrafo
        assert_eq!(app.document().cursor_position(app.cursor()).line, 2);

        app.handle_key(key(KeyCode::Char('W')));
        app.handle_key(key(KeyCode::Char('l'))); // W l: parágrafo anterior
        assert_eq!(app.document().cursor_position(app.cursor()).line, 0);
    }

    #[test]
    fn repetir_o_ultimo_composto_na_posicao_atual_do_cursor() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "ola mundo bom");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));

        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char('w')));
        app.handle_key(key(KeyCode::Char(';'))); // d w ; : apaga "ola"
        assert_eq!(text(&app), " mundo bom");

        // o cursor agora está no espaço antes de "mundo" — repetir "d w
        // ;" dali apaga esse espaço e "mundo" (o objeto é recalculado
        // na posição atual, não replica literalmente o que foi apagado
        // antes).
        app.handle_key(key(KeyCode::Char('.'))); // repete na posição atual
        assert_eq!(text(&app), " bom");
    }

    fn attached_history(app: &mut App, dir: &std::path::Path) {
        let journal = Journal::open(dir).expect("abrir journal");
        app.attach_history(Arc::new(Mutex::new(Some(journal))));
    }

    /// Como `attached_history`, mas também liga o projeto (necessário
    /// pros comandos de checkpoint, que precisam de `history_dir()` —
    /// não só do journal) — devolve a pasta de histórico de verdade,
    /// pra quem testa ler os checkpoints direto por `ae_history`.
    fn attached_full_history(
        app: &mut App,
        project_dir: &std::path::Path,
        state_home_dir: &std::path::Path,
    ) -> PathBuf {
        let project = ProjectId::discover(project_dir).expect("descobrir projeto");
        let history_dir = project
            .ensure_history_dir(state_home_dir)
            .expect("criar pasta de histórico");
        let journal = Journal::open(&history_dir).expect("abrir journal");
        app.attach_history(Arc::new(Mutex::new(Some(journal))));
        app.attach_project(project, state_home_dir.to_path_buf());
        history_dir
    }

    fn type_str(app: &mut App, s: &str) {
        for c in s.chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
    }

    fn journal_entries(dir: &std::path::Path) -> Vec<ae_history::JournalEntry> {
        ae_history::read_entries(&ae_history::journal_path(dir)).expect("ler journal")
    }

    #[test]
    fn editar_e_sair_grava_no_journal_com_autor_e_comando() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_history(&mut app, dir.path());

        type_text(&mut app, "ola");

        app.handle_key(ctrl_key(KeyCode::Char('q'))); // alterações pendentes: só avisa
        assert!(!app.should_quit);
        app.handle_key(ctrl_key(KeyCode::Char('q'))); // confirma: sai e força o flush

        assert!(app.should_quit);
        let entries = journal_entries(dir.path());
        assert!(
            !entries.is_empty(),
            "a edição deveria ter chegado ao journal ao sair"
        );
        assert!(entries.iter().all(|e| e.author == Author::User));
        assert!(
            entries.iter().any(|e| e.inserted.contains('o')),
            "entradas: {entries:?}"
        );
    }

    #[test]
    fn desfazer_tambem_e_journalado_como_autor_user() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_history(&mut app, dir.path());

        type_text(&mut app, "ab");
        app.handle_key(key(KeyCode::Char('u'))); // desfaz a digitação de 'ab'
        app.flush_history();

        let entries = journal_entries(dir.path());
        let undo_entry = entries
            .iter()
            .find(|e| e.command == "undo")
            .expect("deveria haver uma entrada 'undo'");
        assert_eq!(undo_entry.author, Author::User);
    }

    /// docs/decisions/0017-search-and-replace.md §5/§6: undoing a
    /// multi-region edit (what a replace-all makes) is one `u`, and is
    /// journaled as one `undo` group rather than one entry per region.
    #[test]
    fn undoing_a_multi_region_edit_is_one_step_journaled_as_one_group() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_history(&mut app, dir.path());
        type_text(&mut app, "x a x a x");

        let compiled = ae_text::ReplaceQuery::literal("x", "yy")
            .compile()
            .expect("compile");
        let (doc, cursor) = app.document_and_cursor_mut();
        let found = doc.find_replacements(&compiled, None, usize::MAX);
        let changes = doc.apply_replacements(cursor, &found.items);
        assert_eq!(changes.len(), 3);
        assert_eq!(text(&app), "yy a yy a yy");

        app.handle_key(key(KeyCode::Char('u')));
        assert_eq!(text(&app), "x a x a x", "one u undoes every region");
        app.flush_history();

        let undo_entries: Vec<_> = journal_entries(dir.path())
            .into_iter()
            .filter(|e| e.command == "undo")
            .collect();
        assert_eq!(undo_entries.len(), 3);
        let group = undo_entries[0].group.clone().expect("grouped");
        assert!(
            undo_entries
                .iter()
                .all(|e| e.group.as_deref() == Some(group.as_str()))
        );
        assert!(undo_entries.iter().all(|e| e.author == Author::User));
    }

    /// A single-region undo keeps its old, ungrouped journal shape.
    #[test]
    fn undoing_a_single_region_edit_stays_ungrouped() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_history(&mut app, dir.path());
        type_text(&mut app, "ab");
        app.handle_key(key(KeyCode::Char('u')));
        app.flush_history();
        let entries = journal_entries(dir.path());
        assert!(
            entries
                .iter()
                .filter(|e| e.command == "undo")
                .all(|e| e.group.is_none())
        );
    }

    #[test]
    fn verbo_mais_objeto_e_journalado_com_o_comando_canonico() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_history(&mut app, dir.path());

        type_text(&mut app, "ola mundo");
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char('w'))); // d w ; : apaga "ola"
        app.handle_key(key(KeyCode::Char(';')));
        app.flush_history();

        let entries = journal_entries(dir.path());
        assert!(
            entries.iter().any(|e| e.command == "delete:word-forward"),
            "entradas: {entries:?}"
        );
    }

    #[test]
    fn time_n_cria_checkpoint_com_buffers_abertos_que_mudaram() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let file_path = project_dir.path().join("arquivo.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, file_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "ola mundo");

        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('n')));
        assert_eq!(
            app.prompt.as_ref().unwrap().kind,
            PromptKind::CheckpointName
        );
        type_str(&mut app, "meu-checkpoint");
        app.handle_key(key(KeyCode::Enter));

        assert!(
            app.status_message().unwrap().contains("created"),
            "{:?}",
            app.status_message
        );
        let checkpoints = ae_history::list_checkpoints(&history_dir).unwrap();
        assert_eq!(checkpoints.len(), 1);
        assert_eq!(checkpoints[0].files.len(), 1);
        assert_eq!(checkpoints[0].files[0].path, file_path.to_str().unwrap());
    }

    #[test]
    fn time_n_sem_nada_mudado_nao_cria_checkpoint() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        // o único buffer é "[sem nome]" (sem caminho) — não entra em
        // nenhum checkpoint.
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('n')));
        type_str(&mut app, "cp");
        app.handle_key(key(KeyCode::Enter));

        assert!(
            ae_history::list_checkpoints(&history_dir)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn time_at_mostra_overlay_com_checkpoints_e_qualquer_tecla_fecha() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let file_path = project_dir.path().join("arquivo.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, file_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "ola");
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('n')));
        type_str(&mut app, "primeiro");
        app.handle_key(key(KeyCode::Enter));

        app.press_keys("* @");
        let picker = app.checkpoint_picker.as_ref().expect("the list opens");
        assert_eq!(picker.purpose, CheckpointPurpose::Browse);
        let label = checkpoint_label(&app.catalog, picker.checkpoint(0).unwrap(), picker.all());
        assert!(label.contains("primeiro"), "{label}");

        app.handle_key(key(KeyCode::Esc));
        assert!(app.checkpoint_picker.is_none());
    }

    #[test]
    fn time_equals_mostra_diff_entre_os_dois_ultimos_checkpoints() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let file_path = project_dir.path().join("arquivo.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, file_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "versao um");
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('n')));
        type_str(&mut app, "cp1");
        app.handle_key(key(KeyCode::Enter));

        type_text(&mut app, " e dois");
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('n')));
        type_str(&mut app, "cp2");
        app.handle_key(key(KeyCode::Enter));

        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('=')));
        let overlay = app.overlay.as_ref().expect("deveria ter aberto o overlay");
        assert!(overlay.texts().iter().any(|l| l.contains("dois")));
    }

    #[test]
    fn time_b_mostra_autoria_do_arquivo_atual() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let file_path = project_dir.path().join("arquivo.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, file_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "ola");

        app.press_keys("M-@ -");
        let overlay = app.overlay.as_ref().expect("deveria ter aberto o overlay");
        assert!(overlay.texts().iter().any(|l| l.contains("you")));
        assert!(overlay.texts().iter().any(|l| l.contains("insert")));
    }

    #[test]
    fn time_r_com_alteracoes_nao_salvas_pede_confirmacao_e_repetir_restaura() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let file_path = project_dir.path().join("arquivo.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, file_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "versao um");
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('n')));
        type_str(&mut app, "estavel");
        app.handle_key(key(KeyCode::Enter));

        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char('a'))); // d a: primeiro apaga tudo (pede confirmação própria)
        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char('a'))); // confirma
        type_text(&mut app, "quebrado"); // buffer agora tem alterações não salvas

        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('r')));
        type_str(&mut app, "estavel");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            text(&app),
            "quebrado",
            "a primeira tentativa deveria só avisar, sem restaurar ainda"
        );
        assert!(app.status_message().unwrap().contains("@ r again"));

        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('r')));
        type_str(&mut app, "estavel");
        app.handle_key(key(KeyCode::Enter)); // repete com o mesmo nome: confirma

        assert_eq!(text(&app), "versao um");
        assert!(!app.document().is_modified(), "restaurar também salva");

        let checkpoints = ae_history::list_checkpoints(&history_dir).unwrap();
        assert!(
            checkpoints
                .iter()
                .any(|c| c.automatic && c.name.contains("before restoring")),
            "deveria ter criado um checkpoint automático antes de restaurar: {checkpoints:?}"
        );
        assert_eq!(
            fs::read_to_string(&file_path).unwrap(),
            "versao um",
            "restaurar também escreve o arquivo em disco"
        );
    }

    #[test]
    fn restaurar_tambem_afeta_arquivo_que_nao_esta_aberto_como_buffer() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let file_path = project_dir.path().join("fechado.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, file_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "conteudo original");
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('n')));
        type_str(&mut app, "cp");
        app.handle_key(key(KeyCode::Enter));

        // salva (criar o checkpoint não limpa "alterações não
        // salvas") e fecha o buffer, depois muda o arquivo em disco
        // por fora do ae.
        app.handle_key(ctrl_key(KeyCode::Char('s')));
        app.run_command("close-buffer");
        assert_eq!(app.buffers.len(), 1);
        fs::write(&file_path, "mudou por fora").unwrap();

        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('r')));
        type_str(&mut app, "cp");
        app.handle_key(key(KeyCode::Enter));

        assert_eq!(fs::read_to_string(&file_path).unwrap(), "conteudo original");
    }

    /// Revisão do PR "observacao 1b": restaurar um checkpoint precisa
    /// achar o buffer já aberto mesmo quando ele foi reaberto por um
    /// caminho diferente do que o checkpoint guardou (aqui, através
    /// de um link simbólico) — sem `find_buffer_by_key`, a restauração
    /// não achava o buffer, lia e escrevia direto no disco por um
    /// `Document` descartável, deixando a edição local não salva no
    /// buffer velho, agora em conflito com o disco.
    #[cfg(unix)]
    #[test]
    fn restaurar_substitui_o_buffer_aberto_por_um_caminho_que_atravessa_um_link() {
        let real_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let link_container = tempfile::tempdir().expect("diretório temporário");
        let link_dir = link_container.path().join("link");
        std::os::unix::fs::symlink(real_dir.path(), &link_dir).expect("criar link simbólico");
        let path = real_dir.path().join("arquivo.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, real_dir.path(), state_home.path());

        // checkpoint "a": "versao 1", criado com o arquivo aberto
        // pelo caminho real.
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "versao 1");
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('n')));
        type_str(&mut app, "checkpoint-a");
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(ctrl_key(KeyCode::Char('s'))); // salva
        app.run_command("close-buffer"); // fecha o buffer
        assert_eq!(app.buffers.len(), 1);

        // reabre pelo link — caminho diferente do que o checkpoint
        // guardou — e faz uma edição local não salva.
        let path_via_link = link_dir.join("arquivo.txt");
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path_via_link.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Char('K')));
        type_text(&mut app, " edicao local nao salva");

        // restaura o checkpoint "a" — deveria substituir o conteúdo
        // deste buffer já aberto (ainda que por outro caminho), não
        // ler/escrever só o disco por fora.
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('r')));
        type_str(&mut app, "checkpoint-a");
        app.handle_key(key(KeyCode::Enter));

        assert_eq!(
            app.buffers.len(),
            2,
            "não deveria ter aberto um buffer novo pra restaurar"
        );
        let index = app
            .find_buffer_by_key(&path.to_string_lossy())
            .expect("o buffer deveria continuar aberto");
        assert_eq!(
            app.buffers[index].document.full_text(),
            "versao 1",
            "restaurar deveria ter substituído o conteúdo do buffer aberto, \
             descartando a edição local não salva"
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "versao 1",
            "restaurar também grava o arquivo em disco"
        );
    }

    /// Teste de ponta a ponta da etapa 3e (ADR 0006 §6): uma sessão
    /// de IA — simulada aqui pelo mesmo `ae_commands::Registry` que
    /// `ae --mcp` usa por dentro (ADR 0006 §3), sem subir o processo
    /// de verdade — edita e salva dois arquivos e cria um terceiro,
    /// enquanto o usuário edita um quarto no `ae`. A sessão
    /// ganha exatamente um checkpoint automático; `@ -` no
    /// arquivo da sessão não duplica a autoria (issue #28); e
    /// restaurar o checkpoint da sessão desfaz tudo que ela mudou,
    /// deixando a edição do usuário recuperável só pelo checkpoint
    /// "antes de restaurar" (item 2 da etapa).
    #[test]
    fn sessao_de_ia_convive_com_usuario_e_e_restauravel_pelo_checkpoint_de_sessao() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let path_a = project_dir.path().join("a.txt");
        let path_b = project_dir.path().join("b.txt");
        let path_c = project_dir.path().join("c.txt");
        let path_d = project_dir.path().join("d.txt");
        fs::write(&path_a, "a original").unwrap();
        fs::write(&path_b, "b original").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        // O usuário já tem a.txt aberto quando a sessão de IA começa
        // a editá-lo por fora (via ae-mcp) — o cenário exato da
        // issue #28.
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path_a.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        std::thread::sleep(std::time::Duration::from_millis(10));

        // "Sessão MCP": o mesmo registro/workspace que `ae --mcp`
        // usa por dentro — session checkpoint, aprovação e autoria
        // são do registro (`ae-commands`), não do transporte.
        let mut registry = ae_commands::Registry::new();
        ae_commands::register_all(&mut registry);
        let journal = ae_history::Journal::open(&history_dir).expect("abrir journal");
        let mut mcp_workspace = ae_commands::Workspace::new(project_dir.path())
            .with_history_dir(history_dir.clone())
            .with_journal(journal);
        let session_author = Author::Ai {
            agent: "claude-code".to_string(),
            session: "sessao-1".to_string(),
        };
        let mut mcp_ctx = ae_commands::CommandContext {
            workspace: &mut mcp_workspace,
            author: session_author.clone(),
            approved_effects: [ae_commands::Effect::WriteFile].into_iter().collect(),
            warnings: Vec::new(),
        };

        for (path, old, new) in [
            (&path_a, "a original", "a editado pela ia"),
            (&path_b, "b original", "b editado pela ia"),
        ] {
            let path_str = path.to_string_lossy().into_owned();
            registry
                .run(
                    "open_file",
                    &mut mcp_ctx,
                    serde_json::json!({ "path": path_str }),
                )
                .expect("abrir");
            registry
                .run(
                    "edit",
                    &mut mcp_ctx,
                    serde_json::json!({ "path": path_str, "old_text": old, "new_text": new }),
                )
                .expect("editar");
            registry
                .run(
                    "save_file",
                    &mut mcp_ctx,
                    serde_json::json!({ "path": path_str }),
                )
                .expect("salvar");
        }
        registry
            .run(
                "create_file",
                &mut mcp_ctx,
                serde_json::json!({
                    "path": path_c.to_string_lossy(),
                    "content": "arquivo novo da sessão",
                }),
            )
            .expect("criar");

        // Enquanto isso, o usuário edita um quarto arquivo — sem
        // relação nenhuma com a sessão de IA.
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path_d.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "d do usuario");
        app.handle_key(ctrl_key(KeyCode::Char('s')));

        // `ae` percebe a.txt mudado por fora (ainda aberto como
        // buffer) — sem o fix da issue #28, isto journalaria de novo
        // como `Author::External`.
        app.check_external_changes();

        // 3. @ - em a.txt mostra a edição da sessão uma vez só,
        //    com autor Ai — nunca duplicada como External.
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path_a.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        app.press_keys("M-@ -");
        let overlay = app.overlay.as_ref().expect("overlay de autoria");
        let texts = overlay.texts();
        let ai_lines: Vec<&String> = texts
            .iter()
            .filter(|l| l.contains("◆ claude-code") || l.starts_with('│'))
            .collect();
        assert_eq!(
            ai_lines.len(),
            1,
            "a edição da sessão não deveria aparecer duplicada: {:?}",
            overlay.lines
        );
        assert!(
            !overlay.texts().iter().any(|l| l.contains("external")),
            "não deveria haver nenhuma entrada External pra a.txt: {:?}",
            overlay.lines
        );
        app.handle_key(key(KeyCode::Esc));

        // 4. Restaurar o checkpoint da sessão volta a.txt/b.txt, joga
        //    c.txt na lixeira, e a edição de d.txt fica recuperável
        //    só pelo checkpoint "antes de restaurar".
        let checkpoints = ae_history::list_checkpoints(&history_dir).expect("listar checkpoints");
        let session_checkpoint = checkpoints
            .iter()
            .find(|c| c.automatic && c.author == session_author)
            .expect("deveria existir um checkpoint automático de sessão");
        assert!(
            session_checkpoint
                .name
                .contains("before the claude-code session"),
            "{}",
            session_checkpoint.name
        );

        // Isola a lixeira de verdade do usuário rodando o teste.
        let trash_home = tempfile::tempdir().expect("diretório temporário");
        unsafe {
            std::env::set_var("XDG_DATA_HOME", trash_home.path());
        }

        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('r')));
        type_str(&mut app, &session_checkpoint.id);
        app.handle_key(key(KeyCode::Enter));
        // c.txt/d.txt não estão no checkpoint de sessão — pede
        // confirmação; repete com o mesmo id pra confirmar.
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('r')));
        type_str(&mut app, &session_checkpoint.id);
        app.handle_key(key(KeyCode::Enter));

        assert_eq!(fs::read_to_string(&path_a).unwrap(), "a original");
        assert_eq!(fs::read_to_string(&path_b).unwrap(), "b original");
        assert!(
            !path_c.exists(),
            "c.txt (criado pela sessão) deveria ter ido pra lixeira"
        );

        let checkpoints_depois =
            ae_history::list_checkpoints(&history_dir).expect("listar checkpoints");
        let antes_de_restaurar = checkpoints_depois
            .iter()
            .find(|c| c.automatic && c.name.starts_with("before restoring"))
            .expect("deveria ter criado o checkpoint \"antes de restaurar\"");
        assert!(
            antes_de_restaurar
                .files
                .iter()
                .any(|f| f.path == path_d.to_str().unwrap()),
            "a edição do usuário em d.txt deveria estar recuperável no checkpoint \"antes de restaurar\": {:?}",
            antes_de_restaurar.files
        );
    }

    /// `ae hook post-tool-use` (docs/decisions/0009 §5) grava uma
    /// edição confirmada do mesmo jeito que uma sessão de `ae --mcp`
    /// já gravava antes dele existir: uma entrada de journal com
    /// `Author::Ai` e `ae_history::record_last_save` com o hash do
    /// conteúdo novo (issue #28) — reproduzido aqui direto (sem subir
    /// o processo de verdade, que um teste de unidade de `App` não
    /// consegue chamar: `CARGO_BIN_EXE_ae` só existe pra testes de
    /// integração). Um `ae` com o arquivo aberto, detectando a
    /// mesma mudança no disco por fora, não deveria journalar de novo
    /// como `Author::External` — exatamente o mecanismo que
    /// `matches_last_known_save` (usado por `journal_record_external`)
    /// já testa pra `ae --mcp`, agora provado pro gatilho do hook.
    #[test]
    fn o_ae_nao_duplicaria_uma_edicao_ja_registrada_pelo_hook() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let path = project_dir.path().join("a.txt");
        fs::write(&path, "original").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        std::thread::sleep(std::time::Duration::from_millis(10));

        // O que `ae hook post-tool-use` faria, pareado com um
        // `pre-tool-use` (confirmada, ADR 0009 §4/§5).
        let hook_author = Author::Ai {
            agent: "claude-code".to_string(),
            session: "sessao-hook".to_string(),
        };
        let file_key = path.to_string_lossy().into_owned();
        fs::write(&path, "editado pelo hook").unwrap();
        {
            let mut journal = Journal::open(&history_dir).expect("abrir journal");
            journal
                .record(
                    ae_history::now_unix(),
                    hook_author.clone(),
                    "hook-edit",
                    file_key.clone(),
                    0,
                    "original".chars().count(),
                    "original",
                    "editado pelo hook",
                )
                .unwrap();
            journal.flush(ae_history::now_unix()).unwrap();
        }
        ae_history::record_last_save(
            &history_dir,
            &file_key,
            b"editado pelo hook",
            hook_author.clone(),
        )
        .unwrap();

        // `ae` percebe a.txt mudado por fora (ainda aberto como
        // buffer) — sem o fix da issue #28, isto journalaria de novo
        // como `Author::External`.
        app.check_external_changes();

        let entries = ae_history::file_history(&history_dir, &file_key).expect("ler histórico");
        let ai_entries: Vec<_> = entries
            .iter()
            .filter(|e| matches!(e.author, Author::Ai { .. }))
            .collect();
        assert_eq!(
            ai_entries.len(),
            1,
            "a edição do hook não deveria aparecer duplicada: {entries:?}"
        );
        assert!(
            !entries.iter().any(|e| e.author == Author::External),
            "nao deveria ter journalado de novo como External: {entries:?}"
        );
    }

    /// An agent's edit of `path`, with its hooks around it.
    fn hook_edit(path: &Path, state_home: &Path, id: &str, new_text: &str) {
        let payload = serde_json::json!({
            "session_id": "s1",
            "cwd": path.parent().unwrap(),
            "tool_name": "Edit",
            "tool_use_id": id,
            "tool_input": { "file_path": path },
        })
        .to_string();
        crate::hook::dispatch("pre-tool-use", &payload, state_home).unwrap();
        fs::write(path, new_text).unwrap();
        crate::hook::dispatch("post-tool-use", &payload, state_home).unwrap();
    }

    /// The agent edits, you edit and save, the agent edits again: the
    /// second time its hook finds your save on the disk, not its own.
    #[test]
    fn your_save_between_two_agent_edits_names_you() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let path = root.join("a.txt");
        // Far enough apart to be a hunk each.
        let text = |first: &str, middle: &str, last: &str| {
            let gap = "same\n".repeat(10);
            format!("{first}\n{gap}{middle}\n{gap}{last}\n")
        };
        fs::write(&path, text("one", "two", "three")).unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, &root, state_home.path());
        let start = serde_json::json!({ "session_id": "s1", "cwd": root }).to_string();
        ae_history::ensure_tracked(
            &history_dir,
            path.to_str().unwrap(),
            Some(&fs::read(&path).unwrap()),
        )
        .unwrap();
        crate::hook::dispatch("session-start", &start, state_home.path()).unwrap();

        hook_edit(&path, state_home.path(), "t1", &text("ONE", "two", "three"));
        app.check_external_changes();
        assert_eq!(app.document().full_text(), text("ONE", "two", "three"));
        assert!(
            app.message_history().is_empty(),
            "the agent's own notification covers its edits"
        );
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.goto_line(cursor, 12);
        }
        type_text(&mut app, "your ");
        app.handle_key(ctrl_key(KeyCode::Char('s')));
        let saved = fs::read_to_string(&path).unwrap();
        assert_eq!(saved, text("ONE", "your two", "three"));
        hook_edit(
            &path,
            state_home.path(),
            "t2",
            &text("ONE", "your two", "THREE"),
        );
        app.check_external_changes();

        app.press_keys("M-@ h");
        let hunks = &app.review.as_ref().expect("the review is open").hunks;
        let agent = Author::Ai {
            agent: "claude-code".to_string(),
            session: "s1".to_string(),
        };
        let authors: Vec<_> = hunks
            .iter()
            .map(|h| (h.after.as_str(), h.authors.as_slice()))
            .collect();
        assert_eq!(
            authors,
            [
                ("ONE\n", [agent.clone()].as_slice()),
                ("your two\n", &[Author::User]),
                ("THREE\n", &[agent]),
            ]
        );
    }

    /// After a wait you ended yourself, the next edit has its own.
    #[test]
    fn saving_or_reloading_ends_the_wait() {
        for end in ['s', 'r'] {
            let mut desk = AgentDesk::new();
            desk.hook("pre-tool-use", "refused");
            fs::write(&desk.path, "somebody else\n").unwrap();
            desk.check_after(0);
            assert!(desk.app.buffers[0].hook_wait.is_some());
            for _ in 0..2 {
                desk.app.handle_key(ctrl_key(KeyCode::Char(end)));
            }
            assert_eq!(desk.app.buffers[0].hook_wait, None, "Ctrl+{end}");
        }
    }

    /// ae on a file of a project with history, at a time of its own, and
    /// an agent's hook on that file.
    struct AgentDesk {
        app: App,
        clock: clock::SetClock,
        path: PathBuf,
        history_dir: PathBuf,
        dirs: [tempfile::TempDir; 2],
    }

    impl AgentDesk {
        fn new() -> Self {
            let dirs = [(); 2].map(|()| tempfile::tempdir().unwrap());
            let root = dirs[0].path().canonicalize().unwrap();
            let path = root.join("a.txt");
            fs::write(&path, "one\n").unwrap();
            let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
            let history_dir = attached_full_history(&mut app, &root, dirs[1].path());
            AgentDesk {
                app,
                clock: clock::SetClock::at(std::time::SystemTime::UNIX_EPOCH),
                path,
                history_dir,
                dirs,
            }
        }

        fn hook(&self, event: &str, id: &str) {
            let payload = serde_json::json!({
                "session_id": "s1",
                "cwd": self.path.parent().unwrap(),
                "tool_name": "Edit",
                "tool_use_id": id,
                "tool_input": { "file_path": self.path },
            });
            crate::hook::dispatch(event, &payload.to_string(), self.dirs[1].path()).unwrap();
        }

        /// ae checks the disk `seconds` later.
        fn check_after(&mut self, seconds: u64) {
            self.clock.advance(Duration::from_secs(seconds));
            self.app.check_external_changes();
        }

        /// Whose each edit in the journal is: `true` for the agent.
        fn by_the_agent(&mut self) -> Vec<bool> {
            self.app.flush_history();
            journal_entries(&self.history_dir)
                .iter()
                .map(|entry| matches!(entry.author, Author::Ai { .. }))
                .collect()
        }
    }

    #[test]
    fn a_change_waits_for_the_hook_that_says_whose_it_is() {
        let mut desk = AgentDesk::new();
        desk.hook("pre-tool-use", "t1");
        // A permission prompt, longer than any wait.
        desk.check_after(300);
        fs::write(&desk.path, "by the agent\n").unwrap();
        desk.check_after(3);
        desk.check_after(9);
        assert_eq!(desk.app.document().full_text(), "one\n");
        assert!(desk.by_the_agent().is_empty());

        desk.hook("post-tool-use", "t1");
        desk.check_after(0);
        assert_eq!(desk.app.document().full_text(), "by the agent\n");
        assert_eq!(desk.by_the_agent(), [true]);
        assert!(desk.app.message_history().is_empty());
    }

    #[test]
    fn a_hook_that_never_comes_is_waited_for_ten_seconds() {
        let mut desk = AgentDesk::new();
        desk.hook("pre-tool-use", "refused");
        desk.check_after(300);
        fs::write(&desk.path, "somebody else\n").unwrap();
        desk.check_after(0);
        // Another change meanwhile doesn't start the wait again.
        fs::write(&desk.path, "somebody else, twice\n").unwrap();
        desk.check_after(9);
        assert!(desk.by_the_agent().is_empty());
        desk.check_after(1);
        assert_eq!(desk.app.document().full_text(), "somebody else, twice\n");
        assert_eq!(desk.by_the_agent(), [false]);
    }

    #[test]
    fn a_change_from_before_the_pending_edit_waits_for_nothing() {
        let mut desk = AgentDesk::new();
        fs::write(&desk.path, "somebody else\n").unwrap();
        desk.hook("pre-tool-use", "t1");
        desk.check_after(0);
        assert_eq!(desk.app.document().full_text(), "somebody else\n");
        assert_eq!(desk.by_the_agent(), [false]);
    }

    /// You save while ae waits: it asks, and only then writes over it.
    #[test]
    fn saving_over_a_change_that_waits_asks_first() {
        let mut desk = AgentDesk::new();
        type_text(&mut desk.app, "mine ");
        desk.hook("pre-tool-use", "t1");
        fs::write(&desk.path, "by the agent\n").unwrap();
        desk.app.handle_key(ctrl_key(KeyCode::Char('s')));
        assert_eq!(fs::read_to_string(&desk.path).unwrap(), "by the agent\n");
        desk.app.handle_key(ctrl_key(KeyCode::Char('s')));
        assert_eq!(fs::read_to_string(&desk.path).unwrap(), "mine one\n");
        let journal = journal_entries(&desk.history_dir);
        assert!(
            journal
                .iter()
                .any(|entry| entry.inserted == "by the agent\n"),
            "what you wrote over can be found: {journal:?}"
        );

        desk.hook("post-tool-use", "t1");
        desk.check_after(0);
        assert!(!desk.by_the_agent().contains(&true), "your text is yours");
    }

    /// An agent edits, and somebody else after it, between two checks.
    #[test]
    fn undo_and_redo_keep_the_author_of_each_part_of_a_reload() {
        let mut desk = AgentDesk::new();
        desk.check_after(0);
        desk.hook("pre-tool-use", "t1");
        fs::write(&desk.path, "one\nagent\n").unwrap();
        desk.hook("post-tool-use", "t1");
        fs::write(&desk.path, "one\nagent\noutside\n").unwrap();
        desk.check_after(3);
        assert_eq!(desk.by_the_agent(), [true, false]);
        let journal = journal_entries(&desk.history_dir);
        assert_eq!(journal[1].removed, "one\nagent\n", "only what came after");
        assert_eq!(desk.app.message_history().len(), 1, "not all an agent's");

        desk.app.press_keys("u");
        assert_eq!(desk.app.document().full_text(), "one\nagent\n");
        desk.app.press_keys("u");
        assert_eq!(desk.app.document().full_text(), "one\n");
        desk.app.press_keys("! U");
        assert!(!desk.app.document().is_modified());
        desk.app.flush_history();
        let redone: Vec<_> = journal_entries(&desk.history_dir)
            .into_iter()
            .filter(|entry| entry.command == "redo")
            .map(|entry| (entry.author == Author::External, entry.inserted))
            .collect();
        assert_eq!(redone.len(), 2, "{redone:?}");
        assert!(!redone[0].0 && redone[1].0, "{redone:?}");
        assert!(!redone[0].1.contains("outside"), "{redone:?}");
    }

    /// You save in ae and close it; a `git pull` changes the file in two
    /// places; an agent changes part of a line between them.
    #[test]
    fn a_pull_with_ae_closed_leaves_the_agents_edit_its_own() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let path = root.join("a.txt");
        fs::write(&path, "first\none two\nsame\nlast\n").unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        attached_full_history(&mut app, &root, state_home.path());
        type_text(&mut app, "your ");
        app.handle_key(ctrl_key(KeyCode::Char('s')));
        drop(app);

        fs::write(&path, "pulled\nyour first\none two\nsame\nLAST\n").unwrap();
        let start = serde_json::json!({ "session_id": "s1", "cwd": root }).to_string();
        crate::hook::dispatch("session-start", &start, state_home.path()).unwrap();
        hook_edit(
            &path,
            state_home.path(),
            "t1",
            "pulled\nyour first\none TWO\nsame\nLAST\n",
        );

        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, &root, state_home.path());
        app.press_keys("M-@ h");
        let hunks = &app.review.as_ref().expect("the review is open").hunks;
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].after, "one TWO\n");
        let agent = Author::Ai {
            agent: "claude-code".to_string(),
            session: "s1".to_string(),
        };
        assert_eq!(hunks[0].authors, [agent]);

        let external: Vec<_> = journal_entries(&history_dir)
            .into_iter()
            .filter(|e| e.author == Author::External)
            .map(|e| (e.from, e.removed, e.inserted))
            .collect();
        let change = |from, removed: &str, inserted: &str| (from, removed.into(), inserted.into());
        assert_eq!(
            external,
            [change(0, "", "pulled\n"), change(31, "last", "LAST")]
        );
    }

    /// A change from outside that ae journaled is what the disk has, for
    /// the hook too; changing the file back to your save is another one.
    #[test]
    fn a_change_from_outside_after_your_save_is_recorded_once() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let path = root.join("a.txt");
        fs::write(&path, "line\n").unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, &root, state_home.path());
        type_text(&mut app, "your ");
        app.handle_key(ctrl_key(KeyCode::Char('s')));

        let external = |app: &mut App| {
            app.check_external_changes();
            app.flush_history();
            let entries = journal_entries(&history_dir);
            entries
                .iter()
                .filter(|e| e.author == Author::External)
                .count()
        };
        fs::write(&path, "from outside\n").unwrap();
        assert_eq!(external(&mut app), 1);
        hook_edit(&path, state_home.path(), "t1", "from the agent, outside\n");
        assert_eq!(external(&mut app), 1);

        fs::write(&path, "outside again\n").unwrap();
        assert_eq!(external(&mut app), 2);
        fs::write(&path, "from the agent, outside\n").unwrap();
        assert_eq!(external(&mut app), 3);
    }

    /// Mesma proteção do teste acima, mas provando o bug relatado na
    /// revisão do PR "observacao 1": a chave de histórico do
    /// `ae` era `buffer_name` — o caminho exatamente como foi
    /// digitado (só resolvido contra o cwd se relativo, `expand_path`),
    /// nunca canonicalizado — enquanto o hook sempre grava com o
    /// caminho canônico (`canonicalize_lenient`, que segue links
    /// simbólicos). Um caminho absoluto que atravessa um link
    /// simbólico (comum: raiz de projeto montada ou apontada por um
    /// link, ex. um "current" apontando pra um diretório versionado)
    /// expõe a diferença — mudar o cwd do processo não serve pra
    /// reproduzir isto: `getcwd(2)` já devolve o caminho resolvido,
    /// nunca o link.
    #[cfg(unix)]
    #[test]
    fn o_ae_usa_chave_canonica_mesmo_abrindo_por_caminho_que_atravessa_um_link() {
        let real_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let link_container = tempfile::tempdir().expect("diretório temporário");
        let link_dir = link_container.path().join("link");
        std::os::unix::fs::symlink(real_dir.path(), &link_dir).expect("criar link simbólico");

        let real_path = real_dir.path().join("a.txt");
        fs::write(&real_path, "original").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, real_dir.path(), state_home.path());

        // Abre por um caminho absoluto que passa pelo link — como o
        // Claude Code chamaria `ae <link>/a.txt` se a raiz do
        // projeto fosse acessada por esse link.
        let path_via_link = link_dir.join("a.txt");
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path_via_link.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            buffer_name(app.document(), &app.catalog),
            path_via_link.display().to_string(),
            "o buffer deveria guardar o caminho exatamente como foi digitado, com o link"
        );

        // O que `ae hook post-tool-use` gravaria: sempre a chave
        // canônica (resolvendo o link), nunca o caminho como foi
        // digitado.
        let hook_author = Author::Ai {
            agent: "claude-code".to_string(),
            session: "sessao-hook".to_string(),
        };
        let canonical_key = real_path
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        fs::write(&real_path, "editado pelo hook").unwrap();
        ae_history::record_last_save(
            &history_dir,
            &canonical_key,
            b"editado pelo hook",
            hook_author,
        )
        .unwrap();

        // `ae` percebe a.txt mudado por fora — se a chave que
        // ele usa não bater com a canônica do hook, journalaria de
        // novo como `Author::External` (issue #28). Lê o journal
        // inteiro, não filtrado por `canonical_key`: uma chave errada
        // gravaria a entrada duplicada sob *outra* chave (o caminho
        // com o link), invisível a um filtro pela canônica.
        app.check_external_changes();
        app.flush_history();

        let all_entries = journal_entries(&history_dir);
        assert!(
            !all_entries.iter().any(|e| e.author == Author::External),
            "nao deveria ter journalado de novo como External, em nenhuma chave: {all_entries:?}"
        );
    }

    // --- ADR 0008 (modo de revisão) ---

    /// Fixture mínima pra testes de revisão que não precisam do
    /// registro de comandos inteiro (`ae_commands::Registry`): cria
    /// o checkpoint automático de uma sessão de IA com `before`, e
    /// grava `after` direto no disco — como se a IA tivesse editado
    /// por fora, sem precisar montar o registro só pra isso. Devolve
    /// o caminho do arquivo e o manifesto do checkpoint criado.
    fn ai_checkpoint_and_disk(
        history_dir: &Path,
        project_dir: &Path,
        file_name: &str,
        before: &str,
        after: &str,
        session: &str,
        now: u64,
    ) -> (PathBuf, ae_history::CheckpointManifest) {
        let path = project_dir.join(file_name);
        fs::write(&path, before).unwrap();
        let author = Author::Ai {
            agent: "claude-code".to_string(),
            session: session.to_string(),
        };
        let manifest = ae_history::create_checkpoint(
            history_dir,
            &format!("antes da sessão de claude-code ({now})"),
            author,
            now,
            true,
            &[(
                path.to_string_lossy().into_owned(),
                before.as_bytes().to_vec(),
            )],
        )
        .expect("criar checkpoint")
        .manifest;
        fs::write(&path, after).unwrap();
        (path, manifest)
    }

    /// Move o cursor pro cabeçalho do trecho `idx` da revisão aberta —
    /// conveniência de teste, pra não depender de navegar por tecla
    /// (`h`/`H`, já testado em `ae-keys`) só pra chegar lá.
    fn move_cursor_to_hunk(app: &mut App, idx: usize) {
        let line = app.review.as_ref().expect("revisão aberta").hunks[idx].header_line;
        let offset = app.document().line_start_offset(line);
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.set_cursor(cursor, offset);
        }
    }

    #[test]
    fn duas_insercoes_no_mesmo_arquivo_tem_hashes_diferentes_e_aceitar_uma_nao_marca_a_outra() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        let before = "um\ndois\ntres\nquatro\ncinco\n";
        let after = "um\ndois\nNOVA LINHA A\ntres\nquatro\nNOVA LINHA B\ncinco\n";
        ai_checkpoint_and_disk(
            &history_dir,
            project_dir.path(),
            "arquivo.txt",
            before,
            after,
            "sessao-1",
            100,
        );

        app.press_keys("M-@ h");

        let session = app.review.as_ref().expect("revisão deveria estar aberta");
        assert_eq!(session.hunks.len(), 2, "duas inserções distintas");
        let hash_a = session.hunks[0].hash.clone();
        let hash_b = session.hunks[1].hash.clone();
        assert_ne!(
            hash_a, hash_b,
            "duas inserções diferentes não deveriam colidir no hash"
        );

        move_cursor_to_hunk(&mut app, 0);
        app.handle_key(key(KeyCode::Enter)); // aceita o primeiro trecho

        let session = app.review.as_ref().expect("revisão ainda aberta");
        assert_eq!(
            session.hunks[0].decision,
            Some(ae_history::ReviewDecision::Accepted)
        );
        assert_eq!(
            session.hunks[1].decision, None,
            "aceitar o primeiro trecho não deveria marcar o segundo"
        );
    }

    #[test]
    fn rejeitar_recusa_quando_o_trecho_mudou_depois_da_ia() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        let (path, _) = ai_checkpoint_and_disk(
            &history_dir,
            project_dir.path(),
            "arquivo.txt",
            "linha original\n",
            "linha editada pela ia\n",
            "sessao-1",
            100,
        );

        app.press_keys("M-@ h");
        move_cursor_to_hunk(&mut app, 0);

        // Mais uma edição acontece no arquivo real **depois** que a
        // revisão já tinha capturado o trecho — simulando outra
        // sessão, ou o próprio usuário, tocando o mesmo texto antes
        // de rejeitar.
        fs::write(&path, "linha editada de novo, nem pela ia\n").unwrap();

        app.handle_key(key(KeyCode::Char('u'))); // rejeitar

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "linha editada de novo, nem pela ia\n",
            "rejeitar recusado não deveria tocar no arquivo"
        );
        let message = app.status_message().expect("deveria avisar a recusa");
        assert!(
            message.contains("refused"),
            "mensagem deveria explicar a recusa: {message}"
        );
    }

    /// Revisão do PR "observacao 1b": rejeitar um trecho precisa achar
    /// o buffer já aberto mesmo quando ele foi aberto por um caminho
    /// diferente do que o checkpoint guardou (aqui, atravessando um
    /// link simbólico) — `hunk.file` é sempre canônico (ADR 0009 §5).
    /// Sem `find_buffer_by_key`, a rejeição não achava o buffer aberto
    /// (`já_aberto = false`) e caía no outro ramo: abre um `Document`
    /// descartável, aplica a rejeição nele e, por não achar o buffer,
    /// **salva direto no disco** (mesmo que o usuário nunca tivesse
    /// pedido pra salvar) — o buffer velho (ainda aberto, com o
    /// conteúdo de antes) fica em conflito com o disco. Achando o
    /// buffer certo, a rejeição fica só em memória — não salva
    /// sozinha — exatamente como já é documentado pra este mesmo
    /// caminho sem link (`review_reject`, "o buffer continua aberto
    /// depois").
    #[cfg(unix)]
    #[test]
    fn rejeitar_acha_o_buffer_aberto_por_um_caminho_que_atravessa_um_link() {
        let real_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let link_container = tempfile::tempdir().expect("diretório temporário");
        let link_dir = link_container.path().join("link");
        std::os::unix::fs::symlink(real_dir.path(), &link_dir).expect("criar link simbólico");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, real_dir.path(), state_home.path());

        let (path, _) = ai_checkpoint_and_disk(
            &history_dir,
            real_dir.path(),
            "arquivo.txt",
            "linha original\n",
            "linha editada pela ia\n",
            "sessao-1",
            100,
        );

        // Abre o mesmo arquivo pelo link — sem nenhuma edição local
        // ainda, só pra provar que o buffer certo foi achado.
        let path_via_link = link_dir.join("arquivo.txt");
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path_via_link.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        let buffer_count_before = app.buffers.len();

        app.press_keys("M-@ h");
        move_cursor_to_hunk(&mut app, 0);

        app.handle_key(key(KeyCode::Char('u'))); // rejeitar

        // Achou o buffer aberto (`já_aberto`): não abriu outro buffer
        // (além do de revisão), e não salvou sozinho — o disco
        // continua exatamente como a IA deixou.
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "linha editada pela ia\n",
            "rejeitar com o buffer já aberto não deveria ter salvado no disco"
        );

        let index = app
            .find_buffer_by_key(&path.to_string_lossy())
            .expect("o buffer deveria continuar aberto");
        assert_eq!(
            app.buffers.len(),
            buffer_count_before + 1,
            "só o buffer de revisão deveria ter sido acrescentado, nenhum outro pro arquivo"
        );
        assert!(
            app.buffers[index]
                .document
                .full_text()
                .starts_with("linha original\n"),
            "o trecho da ia deveria ter sido desfeito no buffer"
        );
        assert!(
            app.buffers[index].document.is_modified(),
            "a rejeição deveria ter ficado só em memória, não salva — o buffer aberto \
             continua desfazível (u fora da revisão), como já documentado"
        );
    }

    #[test]
    fn arquivo_removido_aparece_na_revisao_e_rejeitar_recria() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        let before = "conteudo original\nsegunda linha\n";
        let (path, _) = ai_checkpoint_and_disk(
            &history_dir,
            project_dir.path(),
            "sumiu.txt",
            before,
            before,
            "sessao-1",
            100,
        );
        // A sessão apagou o arquivo depois do checkpoint — nem buffer
        // aberto, nem disco (poderia ter sido `checkpoint_restore`
        // sobre um checkpoint sem este arquivo; apagar direto é o
        // jeito mais direto de simular o mesmo estado final).
        fs::remove_file(&path).expect("remover arquivo");

        app.press_keys("M-@ h");

        let session = app.review.as_ref().expect("revisão deveria estar aberta");
        assert_eq!(session.hunks.len(), 1, "um trecho só: o arquivo removido");
        assert!(session.hunks[0].removed_file);
        assert_eq!(session.hunks[0].before, before);
        assert!(session.hunks[0].after.is_empty());

        let text = app.document().full_text();
        assert!(
            text.contains("removed file"),
            "a tela deveria rotular o trecho como arquivo removido: {text}"
        );
        assert!(
            text.contains("1 removed"),
            "o resumo deveria contar o arquivo removido: {text}"
        );

        move_cursor_to_hunk(&mut app, 0);
        app.handle_key(key(KeyCode::Char('u'))); // rejeitar

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            before,
            "rejeitar deveria recriar o arquivo com o conteúdo do checkpoint"
        );
        let session = app.review.as_ref().expect("revisão ainda aberta");
        assert!(
            session.hunks.is_empty() || session.hunks[0].decision.is_some(),
            "o trecho deveria desaparecer (antes==depois agora) ou aparecer marcado"
        );
        let message = app.status_message().expect("deveria avisar o resultado");
        assert!(
            message.contains("rejected"),
            "mensagem deveria confirmar a rejeição: {message}"
        );
    }

    /// Bug "chaves legadas": uma chave relativa (de antes da chave
    /// canônica) já rastreada em `originals/`, sem nada a ver com o
    /// arquivo de verdade que mudou, nunca deveria aparecer na
    /// revisão — nem como trecho normal, nem como "arquivo removido".
    #[test]
    fn revisao_nao_mostra_falso_removido_pra_chave_legada_invalida() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        let (path, _) = ai_checkpoint_and_disk(
            &history_dir,
            project_dir.path(),
            "arquivo.txt",
            "original\n",
            "mudou\n",
            "sessao-1",
            100,
        );
        // Chave legada, sem nenhum arquivo real correspondente — nunca
        // deveria entrar na revisão deste checkpoint.
        ae_history::ensure_tracked(&history_dir, "legado.rs", None).unwrap();

        app.press_keys("M-@ h");

        let session = app.review.as_ref().expect("revisão deveria estar aberta");
        assert_eq!(
            session.hunks.len(),
            1,
            "só o trecho de verdade: {:?}",
            session.hunks
        );
        assert_eq!(session.hunks[0].file, path.display().to_string());
        assert!(
            session.hunks.iter().all(|h| h.file != "legado.rs"),
            "chave legada (relativa) não deveria aparecer na revisão: {:?}",
            session.hunks
        );
    }

    /// Bug "chaves legadas", item 3: uma chave válida, mas gravada
    /// antes de um ancestral do caminho virar link simbólico, não
    /// deveria aparecer como "arquivo removido" — o conteúdo existe
    /// no mesmo lugar de sempre, só achável agora pela forma canônica
    /// recalculada, não pela string literal que foi gravada.
    #[test]
    #[cfg(unix)]
    fn current_content_for_acha_buffer_recanonicalizando_a_chave_antiga() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let root = project_dir.path();
        let target = root.join("destino-real");
        fs::create_dir(&target).unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let doc = Document::open(link.join("novo.txt")).expect("abrir (novo, sem disco)");
        app.buffers.push(Buffer::new(doc));
        app.set_active_buffer_index(app.buffers.len() - 1);
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_all(cursor, "conteudo so no buffer");
        }

        // A chave "antiga" — a mesma string com que o buffer foi
        // aberto, sem passar pela resolução do link simbólico.
        let chave_antiga = link.join("novo.txt").display().to_string();
        assert_eq!(
            app.current_content_for(&chave_antiga),
            Some(b"conteudo so no buffer".to_vec())
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_edit_made_while_your_checkpoint_reads_keeps_its_author() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project.path(), state_home.path());
        let root = project.path().canonicalize().unwrap();
        let file = crate::test_files::edited_while_read(&root, &history_dir);
        app.checkpoint_new("before");
        crate::test_files::assert_the_edit_has_its_author(&history_dir, &file);
    }

    /// The hook's checkpoint reads the disk, so what you hadn't saved is
    /// a change to review, and yours.
    #[test]
    fn text_not_saved_before_an_agents_session_names_you() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let path = root.join("a.txt");
        fs::write(&path, "line\n").unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, &root, state_home.path());

        type_text(&mut app, "not saved ");
        let typed = ae_history::now_unix();
        while ae_history::now_unix() <= typed {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let session = Author::Ai {
            agent: "claude-code".to_string(),
            session: "s1".to_string(),
        };
        crate::hook::create_session_checkpoint(&history_dir, &root, session).unwrap();

        app.press_keys("M-@ h");
        let hunks = &app.review.as_ref().expect("the review is open").hunks;
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].after, "not saved line\n");
        assert_eq!(hunks[0].authors, [Author::User]);
    }

    #[test]
    fn what_you_just_typed_names_you_in_the_review() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let path = root.join("a.txt");
        fs::write(&path, "line\n").unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, &root, state_home.path());
        let session = Author::Ai {
            agent: "claude-code".to_string(),
            session: "s1".to_string(),
        };
        crate::hook::create_session_checkpoint(&history_dir, &root, session).unwrap();

        type_text(&mut app, "new ");
        app.press_keys("M-@ h");
        let hunks = &app.review.as_ref().expect("the review is open").hunks;
        assert_eq!(hunks[0].authors, [Author::User]);
    }

    /// An agent's session starts, in the hook's process, in the middle of
    /// your typing: no pause, but the second changes just before it.
    #[test]
    fn typing_across_a_hooks_session_start_keeps_its_author_on_both_sides() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let path = root.join("a.txt");
        fs::write(&path, "line\n").unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, &root, state_home.path());

        type_text(&mut app, "before ");
        let typed = ae_history::now_unix();
        while ae_history::now_unix() <= typed {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let session = Author::Ai {
            agent: "claude-code".to_string(),
            session: "s1".to_string(),
        };
        crate::hook::create_session_checkpoint(&history_dir, &root, session).unwrap();
        type_text(&mut app, "after ");
        app.flush_history();

        let entries = journal_entries(&history_dir);
        let typed: Vec<_> = entries
            .iter()
            .map(|e| (e.inserted.as_str(), &e.author))
            .collect();
        let you = &Author::User;
        assert_eq!(typed, [("before ", you), ("after ", you)]);

        app.press_keys("M-@ h");
        let hunks = &app.review.as_ref().expect("the review is open").hunks;
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].after, "before after line\n");
        assert_eq!(hunks[0].authors, [Author::User]);
    }

    /// The oldest checkpoint left is the session's, and what you typed is
    /// from before it: pruning must not take it.
    #[test]
    fn what_you_typed_and_didnt_save_keeps_your_name_after_a_prune() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let path = root.join("a.txt");
        fs::write(&path, "line\n").unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, &root, state_home.path());

        for code in [KeyCode::Enter, KeyCode::Right, KeyCode::Backspace] {
            app.handle_key(key(code));
        }
        app.handle_key(alt_key(KeyCode::Char(' ')));
        app.run_command("save");
        assert_eq!(fs::read_to_string(&path).unwrap(), "ine\n");
        type_text(&mut app, "yours ");
        app.flush_history();
        let typed = ae_history::now_unix();
        while ae_history::now_unix() <= typed {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let session = Author::Ai {
            agent: "claude-code".to_string(),
            session: "s1".to_string(),
        };
        crate::hook::create_session_checkpoint(&history_dir, &root, session).unwrap();
        let before = journal_entries(&history_dir).len();
        ae_history::prune(&history_dir).unwrap();
        let after = journal_entries(&history_dir);
        assert!(after.len() < before, "what was saved goes: {after:?}");

        app.press_keys("M-@ h");
        let hunks = &app.review.as_ref().expect("the review is open").hunks;
        assert_eq!(hunks[0].after, "yours ine\n");
        assert_eq!(hunks[0].authors, [Author::User]);
    }

    #[test]
    fn autoria_mista_quando_usuario_edita_por_cima_da_ia() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let path = project_dir.path().join("arquivo.txt");
        fs::write(&path, "linha1\nlinha2\nlinha3\n").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        let mut registry = ae_commands::Registry::new();
        ae_commands::register_all(&mut registry);
        let journal = Journal::open(&history_dir).expect("abrir journal");
        let mut mcp_workspace = ae_commands::Workspace::new(project_dir.path())
            .with_history_dir(history_dir.clone())
            .with_journal(journal);
        let session_author = Author::Ai {
            agent: "claude-code".to_string(),
            session: "sessao-1".to_string(),
        };
        let mut mcp_ctx = ae_commands::CommandContext {
            workspace: &mut mcp_workspace,
            author: session_author,
            approved_effects: [ae_commands::Effect::WriteFile].into_iter().collect(),
            warnings: Vec::new(),
        };
        let path_str = path.to_string_lossy().into_owned();
        registry
            .run(
                "open_file",
                &mut mcp_ctx,
                serde_json::json!({ "path": path_str }),
            )
            .expect("abrir");
        registry
            .run(
                "edit",
                &mut mcp_ctx,
                serde_json::json!({ "path": path_str, "old_text": "linha2", "new_text": "LINHA2" }),
            )
            .expect("editar");
        registry
            .run(
                "save_file",
                &mut mcp_ctx,
                serde_json::json!({ "path": path_str }),
            )
            .expect("salvar");
        std::thread::sleep(std::time::Duration::from_millis(10));

        // O usuário, depois, edita dentro da mesma linha que a IA
        // tocou — mesmo trecho, autoria deveria sair "misto".
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.goto_line(cursor, 2);
        }
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_line_end(cursor);
        }
        type_text(&mut app, "X");
        app.handle_key(ctrl_key(KeyCode::Char('s')));
        app.flush_history();

        app.press_keys("M-@ h");

        let session = app.review.as_ref().expect("revisão deveria estar aberta");
        let hunk = session
            .hunks
            .iter()
            .find(|h| h.after.contains("LINHA2"))
            .expect("deveria haver um trecho com a edição da IA");
        assert!(
            hunk.authors.iter().any(|a| matches!(a, Author::Ai { .. })),
            "autoria deveria incluir a IA: {:?}",
            hunk.authors
        );
        assert!(
            hunk.authors.contains(&Author::User),
            "autoria deveria incluir o usuário: {:?}",
            hunk.authors
        );
    }

    #[test]
    fn marca_de_aceitar_persiste_ao_fechar_e_reabrir_a_revisao() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        ai_checkpoint_and_disk(
            &history_dir,
            project_dir.path(),
            "arquivo.txt",
            "antes\n",
            "depois da ia\n",
            "sessao-1",
            100,
        );

        app.press_keys("M-@ h");
        move_cursor_to_hunk(&mut app, 0);
        app.handle_key(key(KeyCode::Enter)); // aceita

        app.handle_key(key(KeyCode::Esc)); // sai — fecha a sessão de revisão
        assert!(app.review.is_none());

        // Reabrir a mesma revisão (mesmo checkpoint padrão) mostra o
        // trecho já revisado.
        app.press_keys("M-@ h");
        let session = app.review.as_ref().expect("revisão reaberta");
        assert_eq!(
            session.hunks[0].decision,
            Some(ae_history::ReviewDecision::Accepted),
            "a marca deveria ter sobrevivido ao fechar e reabrir"
        );
    }

    #[test]
    fn fechar_a_revisao_registra_inicio_fim_e_contagens() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        let before = "um\ndois\ntres\nquatro\ncinco\n";
        let after = "um\nDOIS\ntres\nquatro\nCINCO\n";
        ai_checkpoint_and_disk(
            &history_dir,
            project_dir.path(),
            "arquivo.txt",
            before,
            after,
            "sessao-1",
            100,
        );

        app.press_keys("M-@ h");
        assert_eq!(app.review.as_ref().unwrap().hunks.len(), 2);
        move_cursor_to_hunk(&mut app, 0);
        app.handle_key(key(KeyCode::Enter)); // aceita só o primeiro

        app.handle_key(key(KeyCode::Esc)); // termina a sessão de revisão

        let entries = ae_history::read_log_entries(&history_dir).expect("ler reviews_log");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].total_hunks, 2);
        assert_eq!(entries[0].accepted, 1);
        assert_eq!(entries[0].rejected, 0);
        assert!(entries[0].ended_at >= entries[0].started_at);
    }

    #[test]
    fn ponta_a_ponta_sessao_mcp_revisao_aceitar_rejeitar_desfazer_ir_ate_la_reabrir() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let path_a = project_dir.path().join("a.txt");
        let path_b = project_dir.path().join("b.txt");
        fs::write(&path_a, "a original\n").unwrap();
        fs::write(&path_b, "b original\n").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        // 1. Uma sessão MCP edita dois arquivos — o mesmo registro
        //    que `ae --mcp` usa por dentro (ae-commands), não um
        //    stand-in: checkpoint automático de sessão, aprovação e
        //    autoria vêm todos do registro de verdade.
        let mut registry = ae_commands::Registry::new();
        ae_commands::register_all(&mut registry);
        let journal = Journal::open(&history_dir).expect("abrir journal");
        let mut mcp_workspace = ae_commands::Workspace::new(project_dir.path())
            .with_history_dir(history_dir.clone())
            .with_journal(journal);
        let session_author = Author::Ai {
            agent: "claude-code".to_string(),
            session: "sessao-1".to_string(),
        };
        let mut mcp_ctx = ae_commands::CommandContext {
            workspace: &mut mcp_workspace,
            author: session_author,
            approved_effects: [ae_commands::Effect::WriteFile].into_iter().collect(),
            warnings: Vec::new(),
        };
        for (path, old, new) in [
            (&path_a, "a original", "a editado pela ia"),
            (&path_b, "b original", "b editado pela ia"),
        ] {
            let path_str = path.to_string_lossy().into_owned();
            registry
                .run(
                    "open_file",
                    &mut mcp_ctx,
                    serde_json::json!({ "path": path_str }),
                )
                .expect("abrir");
            registry
                .run(
                    "edit",
                    &mut mcp_ctx,
                    serde_json::json!({ "path": path_str, "old_text": old, "new_text": new }),
                )
                .expect("editar");
            registry
                .run(
                    "save_file",
                    &mut mcp_ctx,
                    serde_json::json!({ "path": path_str }),
                )
                .expect("salvar");
        }

        // 2. @ h abre a revisão.
        app.press_keys("M-@ h");
        assert!(app.review.is_some(), "a revisão deveria ter aberto");
        assert_eq!(app.review.as_ref().unwrap().hunks.len(), 2);

        let hunk_a_idx = app
            .review
            .as_ref()
            .unwrap()
            .hunks
            .iter()
            .position(|h| h.file == path_a.to_string_lossy())
            .expect("trecho de a.txt");
        let hunk_b_idx = app
            .review
            .as_ref()
            .unwrap()
            .hunks
            .iter()
            .position(|h| h.file == path_b.to_string_lossy())
            .expect("trecho de b.txt");

        // 3. Aceita o trecho de a.txt.
        move_cursor_to_hunk(&mut app, hunk_a_idx);
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            app.review.as_ref().unwrap().hunks[hunk_a_idx].decision,
            Some(ae_history::ReviewDecision::Accepted)
        );

        // 4. Rejeita o trecho de b.txt com "u" — conferir o arquivo.
        move_cursor_to_hunk(&mut app, hunk_b_idx);
        app.handle_key(key(KeyCode::Char('u')));
        assert_eq!(fs::read_to_string(&path_b).unwrap(), "b original\n");

        // 5. "u" no arquivo real (fora da revisão) desfaz a rejeição.
        // Trocar de buffer enquanto a revisão está aberta a encerra
        // primeiro (ADR 0008 §5 — ver o guard em
        // `dispatch_system_action`), removendo o buffer sintético;
        // mesmo assim, o buffer de `b.txt` que a rejeição abriu
        // continua ali, com o histórico de desfazer intacto.
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path_b.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            buffer_name(app.document(), &app.catalog),
            path_b.to_string_lossy(),
            "deveria ter trocado pro buffer de b.txt"
        );
        app.handle_key(key(KeyCode::Char('u')));
        assert_eq!(
            app.status_message(),
            None,
            "u não deveria dizer 'nada pra desfazer'"
        );
        assert_eq!(app.document().full_text(), "b editado pela ia\n");

        // Reabre a revisão pra continuar o fluxo (6 e 7): a.txt
        // continua aceito; o trecho de b.txt existe de novo, já que a
        // rejeição foi desfeita.
        app.press_keys("M-@ h");
        let hunk_b_idx = app
            .review
            .as_ref()
            .unwrap()
            .hunks
            .iter()
            .position(|h| h.file == path_b.to_string_lossy())
            .expect("trecho de b.txt deveria existir de novo");

        // 6. "g h" manda o trecho pra janela irmã, sem sair da revisão
        //    (docs/decisions/0015-windows.md §5, PR 2).
        move_cursor_to_hunk(&mut app, hunk_b_idx);
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('h')));
        assert!(app.review.is_some(), "g h não deveria encerrar a revisão");
        let origin_window = app.review.as_ref().unwrap().origin_window;
        assert_eq!(
            buffer_name(app.document_for_window(origin_window), &app.catalog),
            path_b.to_string_lossy(),
            "a janela irmã deveria ter aberto b.txt"
        );

        // 7. Reabrir a revisão mostra o que já foi revisado — a.txt
        //    (aceito antes) continua marcado.
        app.press_keys("M-@ h");
        let hunk_a_idx = app
            .review
            .as_ref()
            .unwrap()
            .hunks
            .iter()
            .position(|h| h.file == path_a.to_string_lossy())
            .expect("trecho de a.txt");
        assert_eq!(
            app.review.as_ref().unwrap().hunks[hunk_a_idx].decision,
            Some(ae_history::ReviewDecision::Accepted),
            "a marca de aceitar deveria ter persistido"
        );
    }

    /// Dogfood da revisão, achado 2: com a revisão aberta, uma segunda
    /// sessão do agente — simulada aqui por um `Journal` próprio sobre
    /// o mesmo `journal.jsonl`, exatamente como `ae hook` rodando num
    /// processo separado faria (ADR 0009 §5) — grava uma edição de
    /// outro arquivo. `check_review_live_update` (chamada pelo laço
    /// principal, nunca no meio de uma tecla) precisa notar a mudança
    /// pelo `stat` de `journal.jsonl`, remontar os trechos, manter o
    /// cursor no trecho original (pelo hash) e avisar na barra de
    /// status só porque a contagem mudou.
    #[test]
    fn revisao_viva_remonta_quando_o_journal_muda_por_fora() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        ai_checkpoint_and_disk(
            &history_dir,
            project_dir.path(),
            "a.txt",
            "linha original\n",
            "linha editada pela ia\n",
            "sessao-1",
            100,
        );

        app.press_keys("M-@ h");
        assert_eq!(app.review.as_ref().unwrap().hunks.len(), 1);
        let hash_a = app.review.as_ref().unwrap().hunks[0].hash.clone();
        move_cursor_to_hunk(&mut app, 0);

        // Nada mudou no journal ainda: não deveria remontar nem
        // avisar nada.
        app.check_review_live_update();
        assert_eq!(app.review.as_ref().unwrap().hunks.len(), 1);
        assert_eq!(app.status_message(), None);

        // Uma segunda sessão do agente edita um segundo arquivo —
        // outro processo, outro `Journal`, o mesmo `journal.jsonl`.
        let path_b = project_dir.path().join("b.txt");
        fs::write(&path_b, "novo arquivo da ia\n").unwrap();
        ae_history::ensure_tracked(&history_dir, &path_b.to_string_lossy(), None)
            .expect("rastrear b.txt");
        {
            let mut hook_journal = Journal::open(&history_dir).expect("abrir journal do hook");
            hook_journal
                .record(
                    200,
                    Author::Ai {
                        agent: "claude-code".to_string(),
                        session: "sessao-2".to_string(),
                    },
                    "hook-edit",
                    path_b.to_string_lossy().into_owned(),
                    0,
                    0,
                    "",
                    "novo arquivo da ia\n",
                )
                .expect("registrar no journal do hook");
            hook_journal.flush(200).expect("flush do journal do hook");
        }

        app.check_review_live_update();

        let session = app
            .review
            .as_ref()
            .expect("revisão deveria continuar aberta");
        assert_eq!(
            session.hunks.len(),
            2,
            "o trecho do novo arquivo deveria ter aparecido: {:?}",
            session.hunks
        );
        assert!(
            session.hunks.iter().any(|h| h.hash == hash_a),
            "o trecho original deveria continuar lá, com o mesmo hash"
        );
        assert_eq!(app.status_message(), None);
        let told = |app: &App| -> Vec<String> {
            let messages = app.message_history().iter().map(|m| &m.notice);
            messages
                .filter(|notice| notice.source == "review")
                .map(|notice| notice.text.clone())
                .collect()
        };
        assert_eq!(told(&app), ["review updated: +1 hunk"]);
        app.notify_review_update(2);
        assert_eq!(told(&app), ["review updated: +3 hunks"], "in place");
        app.notify_review_update(-3);
        assert!(!app.notices.is_live("review"), "back where it was");

        // O cursor deveria ter voltado pro mesmo trecho de antes (por
        // hash), não pro topo do buffer.
        let idx = app
            .current_review_hunk()
            .expect("cursor deveria estar sobre um trecho");
        assert_eq!(app.review.as_ref().unwrap().hunks[idx].hash, hash_a);
    }

    #[test]
    fn time_z_exige_a_confirmacao_exata_antes_de_apagar() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let file_path = project_dir.path().join("arquivo.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, file_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "ola");
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('n')));
        type_str(&mut app, "cp");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(ae_history::list_checkpoints(&history_dir).unwrap().len(), 1);

        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('z')));
        assert_eq!(
            app.prompt.as_ref().unwrap().kind,
            PromptKind::DeleteHistoryConfirm
        );
        type_str(&mut app, "sim, apagar");
        app.handle_key(key(KeyCode::Enter));

        assert_eq!(
            ae_history::list_checkpoints(&history_dir).unwrap().len(),
            1,
            "confirmação errada não deveria ter apagado nada"
        );

        // "delete", not "apagar" — the default test catalog is
        // English (`App::with_layout`); see the pt-BR/English-specific
        // tests below for the per-language confirmation word.
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('z')));
        type_str(&mut app, "delete");
        app.handle_key(key(KeyCode::Enter));

        assert!(
            ae_history::list_checkpoints(&history_dir)
                .unwrap()
                .is_empty()
        );

        // o histórico continua funcionando depois de apagado — o
        // journal foi reaberto numa pasta recriada.
        type_text(&mut app, "mais texto");
        app.flush_history();
        let entries = journal_entries(&history_dir);
        assert!(!entries.is_empty(), "o journal deveria ter sido reaberto");
    }

    /// Under the default (English) catalog the confirmation word is
    /// "delete" — "apagar" is refused, so an English-interface user
    /// is never asked to type a word from another language.
    #[test]
    fn time_z_refuses_apagar_under_english_catalog() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());
        fs::write(history_dir.join("marker.txt"), "").expect("criar marcador");

        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('z')));
        type_str(&mut app, "apagar");
        app.handle_key(key(KeyCode::Enter));

        assert!(
            history_dir.join("marker.txt").exists(),
            "\"apagar\" should not confirm under the English catalog"
        );
    }

    /// Under the pt-BR catalog, both the catalog's own word
    /// ("apagar") and the always-accepted "delete" confirm.
    #[test]
    fn time_z_accepts_apagar_and_delete_under_pt_br_catalog() {
        for word in ["apagar", "delete"] {
            let project_dir = tempfile::tempdir().expect("diretório temporário");
            let state_home = tempfile::tempdir().expect("diretório temporário");

            let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
            let history_dir =
                attached_full_history(&mut app, project_dir.path(), state_home.path());
            let (catalog, warnings) = ae_translations::Catalog::load("pt-BR", None);
            assert!(warnings.is_empty());
            app.attach_catalog(catalog);
            fs::write(history_dir.join("marker.txt"), "").expect("criar marcador");

            app.handle_key(alt_key(KeyCode::Char('@')));
            app.handle_key(key(KeyCode::Char('z')));
            type_str(&mut app, word);
            app.handle_key(key(KeyCode::Enter));

            assert!(
                !history_dir.join("marker.txt").exists(),
                "{word:?} should confirm under the pt-BR catalog"
            );
        }
    }

    #[test]
    fn time_z_refuses_an_unrelated_word_under_pt_br_catalog() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());
        let (catalog, warnings) = ae_translations::Catalog::load("pt-BR", None);
        assert!(warnings.is_empty());
        app.attach_catalog(catalog);
        fs::write(history_dir.join("marker.txt"), "").expect("criar marcador");

        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('z')));
        type_str(&mut app, "something else");
        app.handle_key(key(KeyCode::Enter));

        assert!(history_dir.join("marker.txt").exists());
    }

    #[test]
    fn restaurar_um_checkpoint_antigo_tambem_reverte_arquivo_tocado_depois_dele() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let x_path = project_dir.path().join("x.txt");
        let y_path = project_dir.path().join("y.txt");
        // y.txt já existe no disco (conteúdo original) antes de o ae
        // tocar nele — é o "arquivo novo" (novo pra este checkpoint,
        // não necessariamente um arquivo que nunca existiu).
        fs::write(&y_path, "y original").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, project_dir.path(), state_home.path());

        // checkpoint A: só x.txt foi tocado até aqui.
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, x_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "x conteudo");
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('n')));
        type_str(&mut app, "checkpoint-a");
        app.handle_key(key(KeyCode::Enter));

        // só agora y.txt é editado por primeira vez — depois de A.
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, y_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Char('K'))); // fim do buffer
        type_text(&mut app, " mudou");

        // checkpoint B: agora y.txt também está rastreado.
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('n')));
        type_str(&mut app, "checkpoint-b");
        app.handle_key(key(KeyCode::Enter));

        // restaurar A: y.txt não está no manifesto de A (só passou a
        // ser rastreado depois) — primeira tentativa só avisa, sem
        // restaurar nada ainda (y.txt nunca foi salvo, então checar o
        // disco não provaria nada aqui — ele já é "y original" desde
        // o início; o que importa é que o buffer em memória, ainda
        // modificado, não tenha sido tocado).
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('r')));
        type_str(&mut app, "checkpoint-a");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            text(&app),
            "y original mudou",
            "a primeira tentativa não deveria ter restaurado nada"
        );
        assert!(app.document().is_modified());
        assert!(
            app.status_message().unwrap().contains("@ r again"),
            "{:?}",
            app.status_message
        );

        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('r')));
        type_str(&mut app, "checkpoint-a");
        app.handle_key(key(KeyCode::Enter)); // confirma

        assert_eq!(
            fs::read_to_string(&x_path).unwrap(),
            "x conteudo",
            "x.txt já estava no checkpoint A"
        );
        assert_eq!(
            fs::read_to_string(&y_path).unwrap(),
            "y original",
            "y.txt deveria ter voltado ao conteúdo que tinha quando A foi criado"
        );
    }

    #[test]
    fn checkpoint_inclui_arquivo_editado_salvo_e_fechado() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let file_path = project_dir.path().join("fechado.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, file_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "conteudo");
        app.handle_key(ctrl_key(KeyCode::Char('s'))); // salva
        app.run_command("close-buffer"); // saved already: no question
        assert_eq!(
            app.buffers.len(),
            1,
            "deveria ter fechado direto, sem pedir confirmação"
        );

        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('n')));
        type_str(&mut app, "cp");
        app.handle_key(key(KeyCode::Enter));

        let checkpoints = ae_history::list_checkpoints(&history_dir).unwrap();
        assert_eq!(checkpoints.len(), 1);
        assert!(
            checkpoints[0]
                .files
                .iter()
                .any(|f| f.path == file_path.to_str().unwrap()),
            "o checkpoint deveria incluir o arquivo fechado: {:?}",
            checkpoints[0].files
        );
    }

    #[test]
    #[cfg(unix)]
    fn restaurar_arquivo_sem_permissao_de_escrita_mostra_o_erro() {
        use std::os::unix::fs::PermissionsExt;

        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let readonly_subdir = project_dir.path().join("somente-leitura");
        fs::create_dir(&readonly_subdir).unwrap();
        let file_path = readonly_subdir.join("arquivo.txt");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, file_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "conteudo original");
        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('n')));
        type_str(&mut app, "cp");
        app.handle_key(key(KeyCode::Enter));

        app.handle_key(ctrl_key(KeyCode::Char('s')));
        app.run_command("close-buffer");
        // a escrita atômica precisa criar um arquivo temporário na
        // mesma pasta antes de renomear por cima do original — sem
        // permissão de escrita na pasta, isso falha.
        fs::set_permissions(&readonly_subdir, fs::Permissions::from_mode(0o555)).unwrap();

        app.handle_key(alt_key(KeyCode::Char('@')));
        app.handle_key(key(KeyCode::Char('r')));
        type_str(&mut app, "cp");
        app.handle_key(key(KeyCode::Enter));

        let message = app
            .status_message()
            .expect("deveria ter uma mensagem de status");
        assert!(message.contains("FAILED"), "{message:?}");
        assert!(message.contains("arquivo.txt"), "{message:?}");

        // devolve a permissão — o Drop do tempdir precisa conseguir
        // remover o conteúdo da pasta.
        fs::set_permissions(&readonly_subdir, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn buffer_limpo_recarrega_automaticamente_ao_detectar_mudanca_externa() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let a_path = project_dir.path().join("a.txt");
        let b_path = project_dir.path().join("b.txt");
        fs::write(&a_path, "a original").unwrap();
        fs::write(&b_path, "b original").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, a_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, b_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));

        std::thread::sleep(std::time::Duration::from_millis(10));
        fs::write(&a_path, "a mudou por fora").unwrap();

        // "a.txt" está limpo (nenhuma edição local) — trocar pra ele
        // deveria recarregar sozinho, não só avisar (revisão da etapa
        // 3c: buffer limpo nunca precisa de confirmação pra perder
        // nada, porque não há nada a perder).
        app.handle_key(alt_key(KeyCode::Char('b'))); // Alt+b: back to a.txt

        assert!(
            !app.document().external_change_pending(),
            "já deveria ter sido resolvido pelo recarregamento automático"
        );
        assert_eq!(text(&app), "a mudou por fora");
        assert!(!app.document().is_modified());
        assert_eq!(app.status_message(), None);
        let notice = &app.message_history().last().unwrap().notice;
        assert_eq!((notice.source.as_str(), notice.kind), ("disk", Kind::Info));
    }

    #[test]
    fn buffer_com_alteracoes_mantem_o_aviso_sem_recarregar_automaticamente() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let a_path = project_dir.path().join("a.txt");
        let b_path = project_dir.path().join("b.txt");
        fs::write(&a_path, "a original").unwrap();
        fs::write(&b_path, "b original").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, a_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Char('K'))); // fim do buffer
        type_text(&mut app, " editado"); // edição local não salva
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, b_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));

        std::thread::sleep(std::time::Duration::from_millis(10));
        fs::write(&a_path, "a mudou por fora").unwrap();

        // "a.txt" tem edição local não salva — trocar pra ele
        // continua só avisando, nunca descartando a edição sozinho.
        app.handle_key(alt_key(KeyCode::Char('b'))); // Alt+b: back to a.txt

        assert!(app.document().external_change_pending());
        assert!(app.document().is_modified());
        assert_eq!(text(&app), "a original editado");
        assert_eq!(app.status_message(), None);
        let notice = &app.message_history().last().unwrap().notice;
        assert_eq!(notice.kind, Kind::Alarm);
        assert_eq!(notice.action, Some("reload-buffer"));
    }

    #[test]
    fn salvar_com_mudanca_externa_pede_confirmacao_e_journala_a_mudanca_externa() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let path = project_dir.path().join("arquivo.txt");
        fs::write(&path, "original").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Char('K'))); // fim do buffer
        type_text(&mut app, " e editado"); // edição local não salva

        std::thread::sleep(std::time::Duration::from_millis(10));
        fs::write(&path, "mudou por fora").unwrap();

        app.handle_key(ctrl_key(KeyCode::Char('s'))); // primeira tentativa: só avisa
        assert!(
            app.status_message().unwrap().contains("ctrl+s again"),
            "{:?}",
            app.status_message
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "mudou por fora",
            "não deveria ter sobrescrito ainda"
        );

        app.handle_key(ctrl_key(KeyCode::Char('s'))); // confirma
        assert_eq!(fs::read_to_string(&path).unwrap(), "original e editado");

        app.flush_history();
        let entries = journal_entries(&history_dir);
        assert!(
            entries
                .iter()
                .any(|e| e.author == Author::External && e.inserted == "mudou por fora"),
            "entradas: {entries:?}"
        );
    }

    #[test]
    fn ctrl_r_recarrega_e_confirma_antes_de_descartar_edicoes_locais() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let path = project_dir.path().join("arquivo.txt");
        fs::write(&path, "original").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Char('K')));
        type_text(&mut app, " edicao local");

        app.handle_key(ctrl_key(KeyCode::Char('r'))); // primeira vez: avisa
        assert_eq!(text(&app), "original edicao local");
        assert!(
            app.status_message().unwrap().contains("ctrl+r again"),
            "{:?}",
            app.status_message
        );

        app.handle_key(ctrl_key(KeyCode::Char('r'))); // confirma
        assert_eq!(text(&app), "original");
        assert!(!app.document().is_modified());
    }

    /// Two files open, each with an unsaved edit; the second is active.
    fn app_with_two_edited_files(dir: &Path) -> (App, PathBuf, PathBuf) {
        let (a_path, b_path) = (dir.join("a.txt"), dir.join("b.txt"));
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        for path in [&a_path, &b_path] {
            fs::write(path, "original").unwrap();
            app.open_file(path.to_str().unwrap());
            app.handle_key(key(KeyCode::Char('K'))); // end of the buffer
            type_text(&mut app, " edited");
        }
        (app, a_path, b_path)
    }

    #[test]
    fn confirming_an_overwrite_counts_only_for_the_buffer_that_asked() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, a_path, b_path) = app_with_two_edited_files(dir.path());
        fs::write(&a_path, "a changed outside").unwrap();
        fs::write(&b_path, "b changed outside").unwrap();

        app.handle_key(ctrl_key(KeyCode::Char('s'))); // b asks
        app.handle_key(alt_key(KeyCode::Char('b'))); // to a
        app.handle_key(ctrl_key(KeyCode::Char('s'))); // a asks on its own
        assert_eq!(fs::read_to_string(&a_path).unwrap(), "a changed outside");
        let message = app.status_message().unwrap();
        assert!(message.contains("a.txt"), "{message}");
        assert!(message.contains("ctrl+s again"), "{message}");

        app.handle_key(ctrl_key(KeyCode::Char('s'))); // a confirms
        assert_eq!(fs::read_to_string(&a_path).unwrap(), "original edited");
        assert_eq!(fs::read_to_string(&b_path).unwrap(), "b changed outside");
    }

    #[test]
    fn saving_asks_when_the_file_on_disk_cannot_be_checked() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, path) = app_with_two_edited_files(dir.path());
        let not_utf8 = [0xFF, 0xFE, 0x00, 0x01];
        fs::write(&path, not_utf8).unwrap();

        app.check_external_changes(); // the periodic check fails too
        app.handle_key(ctrl_key(KeyCode::Char('s')));
        assert_eq!(fs::read(&path).unwrap(), not_utf8);
        let message = app.status_message().unwrap();
        assert!(message.contains("ctrl+s again"), "{message}");

        app.handle_key(ctrl_key(KeyCode::Char('s'))); // confirms
        assert_eq!(fs::read_to_string(&path).unwrap(), "original edited");
        assert_eq!(app.status_message(), Some("Saved."));
    }

    /// Whether the last key was answered with the question to press
    /// `again` ("ctrl+s", "ctrl+r") once more.
    fn asked(app: &App, again: &str) -> bool {
        app.status_message()
            .is_some_and(|message| message.contains(&format!("{again} again")))
    }

    #[test]
    fn editing_cancels_an_overwrite_waiting_for_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, path) = app_with_two_edited_files(dir.path());
        fs::write(&path, "changed outside").unwrap();

        app.handle_key(ctrl_key(KeyCode::Char('s')));
        assert!(asked(&app, "ctrl+s"));
        type_text(&mut app, " more");
        app.handle_key(ctrl_key(KeyCode::Char('s')));
        assert!(asked(&app, "ctrl+s"), "{:?}", app.status_message());
        assert_eq!(fs::read_to_string(&path).unwrap(), "changed outside");

        app.handle_key(ctrl_key(KeyCode::Char('s'))); // confirms
        assert_eq!(fs::read_to_string(&path).unwrap(), "original edited more");
    }

    #[test]
    fn another_change_on_disk_cancels_an_overwrite_waiting_for_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        // Text, then bytes that aren't UTF-8: ae can't read the second.
        for again in [&b"changed outside again"[..], &[0xFF, 0xFE, 0x00][..]] {
            let (mut app, _, path) = app_with_two_edited_files(dir.path());
            fs::write(&path, "changed outside").unwrap();

            app.handle_key(ctrl_key(KeyCode::Char('s')));
            assert!(asked(&app, "ctrl+s"));
            fs::write(&path, again).unwrap();
            app.handle_key(ctrl_key(KeyCode::Char('s')));
            assert!(asked(&app, "ctrl+s"), "{:?}", app.status_message());
            assert_eq!(fs::read(&path).unwrap(), again);

            app.handle_key(ctrl_key(KeyCode::Char('s'))); // confirms
            assert_eq!(fs::read_to_string(&path).unwrap(), "original edited");
        }
    }

    #[test]
    fn saving_editing_or_a_change_on_disk_cancels_a_reload_waiting_for_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let save_and_edit = |app: &mut App, _: &Path| {
            app.handle_key(ctrl_key(KeyCode::Char('s')));
            assert_eq!(app.status_message(), Some("Saved."));
            type_text(app, " more");
        };
        let edit = |app: &mut App, _: &Path| type_text(app, " more");
        let change = |_: &mut App, path: &Path| fs::write(path, "changed outside").unwrap();
        type Step<'a> = &'a dyn Fn(&mut App, &Path);
        let cases: [(&str, Step); 3] = [
            ("save", &save_and_edit),
            ("edit", &edit),
            ("change on disk", &change),
        ];
        for (name, between) in cases {
            let (mut app, _, path) = app_with_two_edited_files(dir.path());
            app.handle_key(ctrl_key(KeyCode::Char('r')));
            assert!(asked(&app, "ctrl+r"), "{name}");
            between(&mut app, &path);
            let before = text(&app);

            app.handle_key(ctrl_key(KeyCode::Char('r')));
            assert!(asked(&app, "ctrl+r"), "{name}: {:?}", app.status_message());
            assert_eq!(text(&app), before, "{name}");

            app.handle_key(ctrl_key(KeyCode::Char('r'))); // confirms
            assert_eq!(text(&app), fs::read_to_string(&path).unwrap(), "{name}");
        }
    }

    #[test]
    fn reloading_cancels_an_overwrite_waiting_for_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, path) = app_with_two_edited_files(dir.path());
        fs::write(&path, "changed outside").unwrap();
        app.handle_key(ctrl_key(KeyCode::Char('s')));
        app.handle_key(ctrl_key(KeyCode::Char('r')));
        app.handle_key(ctrl_key(KeyCode::Char('r'))); // confirms the reload
        assert_eq!(text(&app), "changed outside");

        type_text(&mut app, " edited");
        fs::write(&path, "changed outside again").unwrap();
        app.handle_key(ctrl_key(KeyCode::Char('s')));
        assert!(asked(&app, "ctrl+s"), "{:?}", app.status_message());
        let on_disk = fs::read_to_string(&path).unwrap();
        assert_eq!(on_disk, "changed outside again");
    }

    #[test]
    fn a_save_that_cannot_keep_the_permissions_says_so() {
        let catalog = ae_translations::Catalog::load("en", None).0;
        let lost = ae_text::PermissionsNotKept {
            original: 0o664,
            new: 0o644,
        };
        let saved = "Saved.".to_string();
        assert_eq!(saved_message(&catalog, saved.clone(), None), "Saved.");
        let message = saved_message(&catalog, saved, Some(lost));
        assert!(message.starts_with("Saved. "), "{message}");
        assert!(message.contains("664") && message.contains("644"));

        let refused = ae_text::PermissionsNotKept {
            original: 0o600,
            new: 0o644,
        };
        let message = error_text(&catalog, &io::Error::other(refused));
        assert!(message.contains("600") && message.contains("644"));
        assert!(message.contains("more open"), "{message}");
    }

    /// The limit on file size makes the write fail the way a full disk
    /// does. It belongs to the whole process, so this test runs itself
    /// again in a child of its own.
    #[test]
    #[cfg(unix)]
    fn a_save_that_cannot_write_everything_leaves_the_file_as_it_was() {
        const CHILD: &str = "AE_TEST_FILE_SIZE_LIMIT";
        if std::env::var_os(CHILD).is_none() {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "--nocapture"])
                .arg("app::tests::a_save_that_cannot_write_everything_leaves_the_file_as_it_was")
                .env(CHILD, "1")
                .output()
                .unwrap();
            let output = String::from_utf8_lossy(&child.stdout);
            assert!(child.status.success(), "{child:?}");
            assert!(output.contains("1 passed"), "{output}");
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        // Over the limit, and small enough to wait in the write buffer.
        let original = "x".repeat(4000);
        fs::write(&path, &original).unwrap();
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.open_file(path.to_str().unwrap());
        app.handle_key(key(KeyCode::Char('K'))); // end of the buffer
        type_text(&mut app, " edited");
        let limit = libc::rlimit {
            rlim_cur: 1024,
            rlim_max: 1024,
        };
        // SAFETY: plain calls, in a process that only runs this test.
        // Ignoring the signal turns it into an error from the write.
        unsafe {
            libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
            assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
        }

        app.handle_key(ctrl_key(KeyCode::Char('s')));
        assert!(
            fs::read_to_string(&path).unwrap() == original,
            "overwritten"
        );
        let message = app.status_message().unwrap();
        assert!(message.contains("Error saving"), "{message}");
        assert!(app.document().is_modified());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "leftovers");
    }

    #[test]
    fn confirming_a_reload_counts_only_for_the_buffer_that_asked() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, _) = app_with_two_edited_files(dir.path());

        app.handle_key(ctrl_key(KeyCode::Char('r'))); // b asks
        app.handle_key(alt_key(KeyCode::Char('b'))); // to a
        app.handle_key(ctrl_key(KeyCode::Char('r'))); // a asks on its own
        assert_eq!(text(&app), "original edited");
        let message = app.status_message().unwrap();
        assert!(message.contains("a.txt"), "{message}");
        assert!(message.contains("ctrl+r again"), "{message}");

        app.handle_key(ctrl_key(KeyCode::Char('r'))); // a confirms
        assert_eq!(text(&app), "original");
    }

    #[test]
    fn handle_focus_gained_confere_todos_os_buffers_abertos() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let a_path = project_dir.path().join("a.txt");
        fs::write(&a_path, "original").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, a_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));

        std::thread::sleep(std::time::Duration::from_millis(10));
        fs::write(&a_path, "mudou por fora").unwrap();

        app.handle_focus_gained();

        // Buffer limpo — recarrega sozinho (revisão da etapa 3c),
        // mesma regra de `buffer_limpo_recarrega_automaticamente_...`.
        assert!(!app.document().external_change_pending());
        assert_eq!(text(&app), "mudou por fora");
        assert_eq!(app.status_message(), None);
        assert_eq!(app.message_history().last().unwrap().notice.source, "disk");
    }

    #[test]
    fn mudanca_externa_nao_marca_arquivo_como_rastreado() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let path = project_dir.path().join("arquivo.txt");
        fs::write(&path, "original").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));

        std::thread::sleep(std::time::Duration::from_millis(10));
        fs::write(&path, "mudou por fora").unwrap();
        app.check_external_changes();

        assert!(
            ae_history::list_tracked(&history_dir).unwrap().is_empty(),
            "uma mudança externa não deveria, por si só, iniciar o rastreamento do arquivo"
        );
    }

    #[test]
    fn mensagem_expira_depois_do_tempo_mas_nao_antes() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.say(Said::Done, "ola");

        app.expire_status_message_at(clock::now() + STATUS_MESSAGE_LIFETIME / 2);
        assert_eq!(
            app.status_message(),
            Some("ola"),
            "não deveria ter expirado ainda"
        );

        app.expire_status_message_at(clock::now() + STATUS_MESSAGE_LIFETIME);
        assert_eq!(app.status_message(), None, "deveria ter expirado");
    }

    #[test]
    fn qualquer_tecla_descarta_a_mensagem_pendente() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.say(Said::Done, "ola");
        assert!(app.status_message().is_some());

        app.handle_key(key(KeyCode::Char('j'))); // qualquer tecla, sem relação com a mensagem
        assert_eq!(
            app.status_message(),
            None,
            "a tecla seguinte deveria ter descartado a mensagem"
        );
    }

    #[test]
    fn historico_de_mensagens_guarda_cada_mensagem_definida() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.say(Said::Done, "primeira");
        app.handle_key(key(KeyCode::Char('j'))); // descarta "primeira" da tela, não do histórico
        app.say(Said::Done, "segunda");

        let texts: Vec<&str> = app
            .message_history()
            .iter()
            .map(|message| message.notice.text.as_str())
            .collect();
        assert_eq!(texts, ["primeira", "segunda"]);
    }

    #[test]
    fn tab_insere_caractere_de_tabulacao_por_padrao() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);

        app.handle_key(key(KeyCode::Enter)); // Visual -> Insert
        app.handle_key(key(KeyCode::Tab));

        assert_eq!(text(&app), "\t");
    }

    #[test]
    fn tab_insere_tab_width_espacos_quando_configurado() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.config.indent_with_spaces = true;
        app.config.tab_width = 2;

        app.handle_key(key(KeyCode::Enter)); // Visual -> Insert
        app.handle_key(key(KeyCode::Tab));

        assert_eq!(text(&app), "  ");
    }

    #[test]
    fn tab_com_indent_with_spaces_e_uma_unica_etapa_de_desfazer() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.config.indent_with_spaces = true;
        app.config.tab_width = 4;

        app.handle_key(key(KeyCode::Enter)); // Visual -> Insert
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(text(&app), "    ");
        assert_eq!(app.cursor().position, 4);

        app.handle_key(alt_key(KeyCode::Char(' '))); // Insert -> Visual
        app.handle_key(key(KeyCode::Char('u'))); // desfazer

        assert_eq!(
            text(&app),
            "",
            "um só 'u' deveria desfazer os quatro espaços de uma vez"
        );
    }

    #[test]
    fn edicao_confirmada_atualiza_o_destaque_do_buffer_ativo() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("a.rs");
        fs::write(&path, "fn main() { let x = 1; }\n").unwrap();

        let mut app = App::with_layout(Document::open(&path).expect("abrir a.rs"), Layout::Qwerty);

        let before = app.document().full_text();
        let digit = before.find('1').expect("o '1' inicial");
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_region(cursor, digit, digit + 1, "42");
        }
        // `App::sync_highlighters` normalmente roda dentro de `ui::draw`
        // (uma vez por frame) — chamado direto aqui porque este teste
        // não desenha tela nenhuma.
        app.sync_highlighters();

        let after = app.document().full_text();
        let forty_two = after.find("42").expect("o '42' depois da edição") as u32;
        let spans = app
            .highlighter_for_window(app.active_window)
            .highlights(&after, 0..after.len() as u32);
        assert!(
            spans
                .iter()
                .any(|h| h.start_byte == forty_two && h.scope == ae_syntax::Scope::Number),
            "destaque deveria acompanhar a edição sem reabrir o arquivo: {spans:?}"
        );
    }

    #[test]
    fn buffer_de_fundo_com_varias_edicoes_sem_sync_fica_com_o_mesmo_destaque_de_um_parse_do_zero() {
        // Revisão do PR #47: `Document` guardava só a última edição
        // pendente (`Option`) e `App` só sincronizava o buffer ativo
        // — duas edições num buffer de fundo (ex.: rejeitar dois
        // trechos de revisão de um arquivo que não está na tela)
        // antes do próximo frame perdiam a primeira, e a árvore do
        // destaque ficava com cores de uma versão de texto que já
        // não existia mais.
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("fundo.rs");
        fs::write(&path, "fn main() { let x = 1; let y = 2; }\n").unwrap();

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.buffers
            .push(Buffer::new(Document::open(&path).expect("abrir fundo.rs")));
        let bg = app.buffers.len() - 1;
        assert_ne!(
            app.active_buffer_index(),
            bg,
            "o buffer de fundo não pode ser o ativo"
        );

        // Duas edições seguidas, sem nenhuma sincronização entre elas.
        {
            let doc = &mut app.buffers[bg].document;
            let one = doc.full_text().find('1').unwrap();
            doc.replace_region(&mut ae_text::Cursor::at_start(), one, one + 1, "100");
        }
        {
            let doc = &mut app.buffers[bg].document;
            let two = doc.full_text().find('2').unwrap();
            doc.replace_region(&mut ae_text::Cursor::at_start(), two, two + 1, "200");
        }

        app.sync_highlighters();

        let final_text = app.buffers[bg].document.full_text();
        let incremental = app.buffers[bg]
            .highlighter
            .highlights(&final_text, 0..final_text.len() as u32);
        let fresh = ae_syntax::Highlighter::new(Some(path.as_path()), true, &final_text)
            .highlights(&final_text, 0..final_text.len() as u32);

        assert_eq!(
            incremental, fresh,
            "destaque incremental de um buffer de fundo com várias edições \
             pendentes deveria ser idêntico a um parse do zero sobre o texto final"
        );
    }

    #[test]
    fn fila_maior_que_o_limite_cai_pro_reparse_completo_e_bate_com_o_parse_do_zero() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("fundo.rs");
        fs::write(&path, "fn main() {}\n").unwrap();

        let mut buffer = Buffer::new(Document::open(&path).expect("abrir fundo.rs"));
        // Mais edições que `MAX_INCREMENTAL_BATCH` sem nenhum sync no
        // meio — `sync_highlighter` deveria desistir da sequência
        // incremental e reanalisar o arquivo inteiro.
        let mut cursor = ae_text::Cursor::at_start();
        for _ in 0..=MAX_INCREMENTAL_BATCH {
            buffer.document.insert_char(&mut cursor, 'x');
        }

        buffer.sync_highlighter();

        let final_text = buffer.document.full_text();
        let incremental = buffer
            .highlighter
            .highlights(&final_text, 0..final_text.len() as u32);
        let fresh = ae_syntax::Highlighter::new(Some(path.as_path()), true, &final_text)
            .highlights(&final_text, 0..final_text.len() as u32);
        assert_eq!(incremental, fresh);
    }

    #[test]
    fn revisao_incompativel_cai_pro_reparse_completo_em_vez_de_aplicar_uma_emenda_errada() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("fundo.rs");
        fs::write(&path, "fn main() { let x = 1; }\n").unwrap();

        let mut buffer = Buffer::new(Document::open(&path).expect("abrir fundo.rs"));
        buffer
            .document
            .insert_char(&mut ae_text::Cursor::at_start(), '_');
        // Força a rede de segurança da revisão: nunca deveria
        // acontecer no código normal (`highlighter_revision` só anda
        // junto com o que `sync_highlighter` já drenou), mas se algo
        // deixasse o destacador "adiantado" ou "atrasado" por engano,
        // aplicar a próxima emenda sobre `highlighted_source` como se
        // nada tivesse mudado produziria uma árvore errada — o
        // reparse completo é o que deveria disparar em vez disso.
        buffer.highlighter_revision = 99;

        buffer.sync_highlighter();

        let final_text = buffer.document.full_text();
        let incremental = buffer
            .highlighter
            .highlights(&final_text, 0..final_text.len() as u32);
        let fresh = ae_syntax::Highlighter::new(Some(path.as_path()), true, &final_text)
            .highlights(&final_text, 0..final_text.len() as u32);
        assert_eq!(incremental, fresh);
    }

    #[test]
    fn salvar_theme_toml_recarrega_o_tema() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let theme_path = dir.path().join("theme.toml");

        let mut app = App::with_layout(
            Document::open(&theme_path).expect("abrir theme.toml"),
            Layout::Qwerty,
        );
        app.attach_config(
            ae_config::Config::default(),
            Some(dir.path().to_path_buf()),
            None,
        );
        app.attach_theme(ae_config::Theme::default());

        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_all(cursor, "[comment]\nfg = \"#112233\"\n");
        }
        app.handle_key(ctrl_key(KeyCode::Char('s')));

        assert_eq!(app.theme().style("comment").fg, Some((0x11, 0x22, 0x33)));
    }

    #[test]
    fn salvar_config_toml_ligado_recarrega_configuracao_e_keymap() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let config_path = dir.path().join("config.toml");
        fs::write(&config_path, "tab_width = 2\n").expect("escrever config.toml inicial");

        let mut app = App::with_layout(
            Document::open(&config_path).expect("abrir config.toml"),
            Layout::Qwerty,
        );
        app.attach_config(
            ae_config::Config::default(),
            Some(dir.path().to_path_buf()),
            None,
        );

        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_all(cursor, "tab_width = 8\n");
        }
        app.handle_key(ctrl_key(KeyCode::Char('s')));

        assert_eq!(app.config().tab_width, 8);
        assert_eq!(
            app.status_message(),
            Some("Saved, and the configuration was reloaded.")
        );
    }

    #[test]
    fn salvar_config_toml_aberto_por_caminho_relativo_ainda_recarrega() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        fs::write(dir.path().join("config.toml"), "tab_width = 2\n")
            .expect("escrever config.toml inicial");

        // Muda o cwd do processo pra abrir "config.toml" por um
        // caminho relativo — o único jeito de provar que o
        // recarregamento compara caminhos *canônicos*, não a string
        // crua (revisão do PR #25). Seguro aqui: nenhum outro teste
        // deste crate depende do cwd do processo.
        let previous_cwd = std::env::current_dir().expect("cwd atual");
        std::env::set_current_dir(dir.path()).expect("mudar cwd");

        let mut app = App::with_layout(
            Document::open("config.toml").expect("abrir config.toml"),
            Layout::Qwerty,
        );
        app.attach_config(
            ae_config::Config::default(),
            Some(dir.path().to_path_buf()),
            None,
        );

        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_all(cursor, "tab_width = 8\n");
        }
        app.handle_key(ctrl_key(KeyCode::Char('s')));

        std::env::set_current_dir(previous_cwd).expect("restaurar cwd");

        assert_eq!(app.config().tab_width, 8);
        assert_eq!(
            app.status_message(),
            Some("Saved, and the configuration was reloaded.")
        );
    }

    #[test]
    fn recarregar_aplica_keyboard_layout_e_respeita_ae_keyboard_layout() {
        // As duas metades deste teste (aplicar o layout novo, depois
        // a variável de ambiente vencendo por cima dele) precisam
        // ficar numa função só: `AE_KEYBOARD_LAYOUT` é estado global
        // do processo, e duas funções de teste separadas mexendo
        // nela rodariam em threads diferentes ao mesmo tempo
        // (`cargo test` é paralelo por padrão) — uma lendo a variável
        // enquanto a outra a está trocando. Nenhum outro teste deste
        // crate lê essa variável, então ficar só nesta função é
        // seguro.
        let dir = tempfile::tempdir().expect("diretório temporário");
        let config_path = dir.path().join("config.toml");
        fs::write(&config_path, "tab_width = 2\n").expect("escrever config.toml inicial");

        let mut app = App::with_layout(
            Document::open(&config_path).expect("abrir config.toml"),
            Layout::Qwerty,
        );
        app.attach_config(
            ae_config::Config::default(),
            Some(dir.path().to_path_buf()),
            None,
        );

        let previous = std::env::var_os("AE_KEYBOARD_LAYOUT");
        // The old name still counts (rename.rs): it must not be set.
        let previous_old = std::env::var_os("NAS_KEYBOARD_LAYOUT");
        unsafe {
            std::env::remove_var("AE_KEYBOARD_LAYOUT");
            std::env::remove_var("NAS_KEYBOARD_LAYOUT");
        }

        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_all(cursor, "keyboard_layout = \"qwerty-abnt\"\n");
        }
        app.handle_key(ctrl_key(KeyCode::Char('s')));
        assert_eq!(app.config().keyboard_layout, ae_keys::Layout::QwertyAbnt);

        // No ABNT2 a posição do ';' do qwerty produz 'ç' — só vale
        // depois de `set_layout` ter trocado a tradução da `Machine`
        // junto com a configuração.
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_all(cursor, "ab");
        }
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_start(cursor);
        }
        app.handle_key(key(KeyCode::Char('ç')));
        assert_eq!(
            app.cursor().position,
            1,
            "'ç' deveria ter movido o cursor, traduzido como ';' sob ABNT"
        );

        // Agora a variável de ambiente entra em cena e deveria
        // vencer o que `config.toml` diz, mesmo depois de recarregar.
        unsafe {
            std::env::set_var("AE_KEYBOARD_LAYOUT", "qwerty");
        }
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_all(cursor, "keyboard_layout = \"qwerty-abnt\"\n");
        }
        app.handle_key(ctrl_key(KeyCode::Char('s')));

        // The old name still works, and the new one wins over it.
        unsafe { std::env::set_var("NAS_KEYBOARD_LAYOUT", "qwerty-abnt") };
        assert_eq!(crate::keyboard_layout(Layout::Qwerty), Layout::Qwerty);
        unsafe { std::env::remove_var("AE_KEYBOARD_LAYOUT") };
        assert_eq!(crate::keyboard_layout(Layout::Qwerty), Layout::QwertyAbnt);
        unsafe { std::env::remove_var("NAS_KEYBOARD_LAYOUT") };

        match previous {
            Some(value) => unsafe { std::env::set_var("AE_KEYBOARD_LAYOUT", value) },
            None => unsafe { std::env::remove_var("AE_KEYBOARD_LAYOUT") },
        }
        if let Some(value) = previous_old {
            unsafe { std::env::set_var("NAS_KEYBOARD_LAYOUT", value) };
        }

        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_all(cursor, "ab");
        }
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_start(cursor);
        }
        app.handle_key(key(KeyCode::Char('ç')));
        assert_eq!(
            app.cursor().position,
            0,
            "a variável de ambiente deveria ter vencido o config.toml"
        );
    }

    #[test]
    fn salvar_config_toml_invalido_mantem_a_configuracao_anterior() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let config_path = dir.path().join("config.toml");
        fs::write(&config_path, "tab_width = 4\n").expect("criar config.toml inicial");

        let mut app = App::with_layout(
            Document::open(&config_path).expect("abrir config.toml"),
            Layout::Qwerty,
        );
        let previous = ae_config::Config {
            tab_width: 4,
            ..ae_config::Config::default()
        };
        app.attach_config(previous, Some(dir.path().to_path_buf()), None);

        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_all(cursor, "tab_width = 999\n");
        }
        app.handle_key(ctrl_key(KeyCode::Char('s')));

        assert_eq!(
            app.config().tab_width,
            4,
            "configuração inválida não deveria ter sido aplicada"
        );
        assert!(
            app.status_message()
                .unwrap_or_default()
                .contains("was not reloaded")
        );
    }

    /// Same scenario as `salvar_config_toml_invalido_mantem_a_configuracao_anterior`,
    /// but with a pt-BR catalog attached — the live-reload message
    /// must show the translated Portuguese text, not `ConfigError`'s
    /// own English-only `Display` (docs/decisions/0016-i18n.md §2).
    #[test]
    fn saving_invalid_config_toml_with_a_pt_br_catalog_shows_the_translated_message() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let config_path = dir.path().join("config.toml");
        fs::write(&config_path, "tab_width = 4\n").expect("criar config.toml inicial");

        let mut app = App::with_layout(
            Document::open(&config_path).expect("abrir config.toml"),
            Layout::Qwerty,
        );
        app.attach_config(
            ae_config::Config::default(),
            Some(dir.path().to_path_buf()),
            None,
        );
        let (catalog, warnings) = ae_translations::Catalog::load("pt-BR", None);
        assert!(warnings.is_empty());
        app.attach_catalog(catalog);

        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_all(cursor, "tab_width = 999\n");
        }
        app.handle_key(ctrl_key(KeyCode::Char('s')));

        let message = app.status_message().unwrap_or_default();
        assert!(
            message.contains("esperava um número entre"),
            "missing portuguese message: {message:?}"
        );
    }

    #[test]
    fn salvar_arquivo_qualquer_nao_tenta_recarregar_configuracao() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let config_dir = dir.path().join("config-dir");
        fs::create_dir_all(&config_dir).expect("criar pasta de configuração");
        let other_path = dir.path().join("outro.txt");
        fs::write(&other_path, "").expect("criar outro.txt");

        let mut app = App::with_layout(
            Document::open(&other_path).expect("abrir outro.txt"),
            Layout::Qwerty,
        );
        app.attach_config(ae_config::Config::default(), Some(config_dir), None);

        type_text(&mut app, "ola");
        app.handle_key(ctrl_key(KeyCode::Char('s')));

        assert_eq!(app.status_message(), Some("Saved."));
    }

    // docs/decisions/0011-quebra-de-linha.md

    #[test]
    fn wrap_auto_liga_em_markdown_e_txt_e_desliga_no_resto() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        for (name, expected) in [
            ("livro.md", true),
            ("notas.txt", true),
            ("codigo.rs", false),
        ] {
            let path = dir.path().join(name);
            fs::write(&path, "conteudo").unwrap();
            let app = App::with_layout(Document::open(&path).expect("abrir"), Layout::Qwerty);
            assert_eq!(
                app.effective_wrap(),
                expected,
                "{name}: wrap=auto deveria ser {expected}"
            );
        }
    }

    #[test]
    fn alt_w_liga_a_quebra_so_no_buffer_ativo() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let a_path = dir.path().join("a.rs");
        fs::write(&a_path, "a").unwrap();
        let b_path = dir.path().join("b.rs");
        fs::write(&b_path, "b").unwrap();

        let mut app =
            App::with_layout(Document::open(&a_path).expect("abrir a.rs"), Layout::Qwerty);
        app.buffers
            .push(Buffer::new(Document::open(&b_path).expect("abrir b.rs")));
        assert!(
            !app.effective_wrap(),
            "codigo.rs começa sem quebra (wrap=auto)"
        );

        app.press_keys("/ -");
        assert!(app.effective_wrap());
        assert_eq!(
            app.status_message(),
            Some("Quebra de linha ligada neste buffer.")
        );

        app.set_active_buffer_index(1);
        assert!(
            !app.effective_wrap(),
            "o outro buffer não devia ter sido afetado por / - no primeiro"
        );

        app.set_active_buffer_index(0);
        app.press_keys("M-/ -");
        assert!(!app.effective_wrap());
        assert_eq!(
            app.status_message(),
            Some("Quebra de linha desligada neste buffer.")
        );
    }

    #[test]
    fn move_down_e_up_andam_por_linha_visual_com_a_quebra_ligada() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.config.wrap = ae_config::AutoSwitch::On;
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_all(cursor, "0123456789 abcdefghij");
        }
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_start(cursor);
        }
        app.ensure_cursor_visible_for_window(app.active_window, 10, 5); // largura 10: quebra em dois segmentos.

        app.handle_key(key(KeyCode::Char('k'))); // move-down
        assert_eq!(
            app.document().cursor_position(app.cursor()).line,
            0,
            "a quebra não cria uma linha lógica nova"
        );
        assert_eq!(
            app.cursor().position,
            11,
            "deveria ir pro início do segundo segmento, mesma coluna de tela"
        );

        app.handle_key(key(KeyCode::Char('l'))); // move-up
        assert_eq!(app.cursor().position, 0, "volta pro primeiro segmento");
    }

    #[test]
    fn move_down_sem_quebra_continua_andando_por_linha_logica() {
        // Comportamento de antes desta etapa, intacto quando a quebra
        // está desligada (ou `wrap = "off"`, ou a extensão não é
        // auto-detectada) — `MoveDown`/`MoveUp` continuam
        // `Document::move_down`/`move_up`.
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        assert!(!app.effective_wrap());
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_all(cursor, "primeira\nsegunda");
        }
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_start(cursor);
        }

        app.handle_key(key(KeyCode::Char('k'))); // move-down
        assert_eq!(app.document().cursor_position(app.cursor()).line, 1);
    }

    fn app_with_text(content: &str) -> App {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let (doc, cursor) = app.document_and_cursor_mut();
        doc.replace_all(cursor, content);
        doc.move_to_buffer_start(cursor);
        app
    }

    /// The first line on screen and the cursor's, after drawing.
    fn top_and_cursor_line(app: &mut App) -> (usize, usize) {
        app.ensure_cursor_visible_for_window(app.active_window, 20, 10);
        let top = app.windows.get(app.active_window).unwrap().scroll.line;
        (top, app.document().cursor_position(app.cursor()).line)
    }

    #[test]
    fn half_and_full_pages_scroll_the_view_and_the_cursor_together() {
        let lines: Vec<String> = (0..40).map(|i| format!("line {i}")).collect();
        let mut app = app_with_text(&lines.join("\n"));
        app.press_keys("k k k");
        assert_eq!(top_and_cursor_line(&mut app), (0, 3));
        app.press_keys("p k");
        assert_eq!(top_and_cursor_line(&mut app), (5, 8));
        app.press_keys("k"); // still armed
        assert_eq!(top_and_cursor_line(&mut app), (10, 13));
        app.press_keys("l ESC");
        assert_eq!(top_and_cursor_line(&mut app), (5, 8));
        app.press_keys("P k");
        assert_eq!(top_and_cursor_line(&mut app), (15, 18));
        app.press_keys("k"); // armed as well
        assert_eq!(top_and_cursor_line(&mut app), (25, 28));
        app.press_keys("l ESC");
        assert_eq!(top_and_cursor_line(&mut app), (15, 18));
        app.handle_key(key(KeyCode::PageDown));
        assert_eq!(top_and_cursor_line(&mut app), (25, 28));
        app.handle_key(key(KeyCode::PageDown));
        assert_eq!(
            top_and_cursor_line(&mut app),
            (30, 38),
            "the last line stays at the bottom"
        );
        app.press_keys("P k");
        assert_eq!(top_and_cursor_line(&mut app), (30, 39));
        for _ in 0..5 {
            app.handle_key(key(KeyCode::PageUp));
            top_and_cursor_line(&mut app);
        }
        assert_eq!(top_and_cursor_line(&mut app), (0, 0));
    }

    #[test]
    fn redo_and_undo_to_the_last_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "").unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        app.press_keys("! u");
        assert_eq!(app.status_message(), Some("Nothing to redo."));
        app.press_keys("U");
        assert_eq!(
            app.status_message(),
            Some("Nothing to undo back to the last save.")
        );
        type_text(&mut app, "abc");
        app.handle_key(ctrl_key(KeyCode::Char('s')));
        type_text(&mut app, "def");
        assert!(app.document().is_modified());
        app.press_keys("U");
        assert_eq!(text(&app), "abc");
        assert!(!app.document().is_modified(), "[+] is gone");
        app.press_keys("! u");
        assert_eq!(text(&app), "abcd");
        app.press_keys("! U");
        assert_eq!(text(&app), "abcdef");
        app.press_keys("U u");
        assert_eq!(text(&app), "ab");
        assert!(app.document().is_modified(), "the save itself was undone");
        app.press_keys("! u");
        assert!(!app.document().is_modified());
        type_text(&mut app, "X");
        app.press_keys("! u");
        assert_eq!(app.status_message(), Some("Nothing to redo."));
    }

    #[test]
    fn a_redo_is_journaled_by_the_author_of_the_edit() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let mut app = app_with_history(Layout::Qwerty, project.path(), state_home.path());
        let path = project.path().join("notes.txt");
        // Someone else changes the open file, and it reloads.
        fs::write(&path, "theirs\n").unwrap();
        app.check_external_changes();
        assert_eq!(text(&app), "theirs\n");
        type_text(&mut app, "mine");
        for _ in 0..5 {
            app.press_keys("u");
        }
        assert_eq!(text(&app), "hello");
        app.press_keys("! U");
        assert_eq!(text(&app).len(), "theirs\nmine".len());
        app.flush_history();
        let redone: Vec<_> = journal_entries(&app.history_dir().unwrap())
            .into_iter()
            .filter(|entry| entry.command == "redo")
            .map(|entry| entry.author)
            .collect();
        assert_eq!(redone.last(), Some(&Author::User));
        assert_eq!(redone.first(), Some(&Author::External));
    }

    #[test]
    fn tab_goes_through_the_matches_of_the_last_search() {
        let mut app = app_with_text("ab x ab x ab");
        app.press_keys("TAB");
        assert_eq!(app.status_message(), Some("Nothing searched yet."));
        assert_eq!(text(&app), "ab x ab x ab", "Tab types nothing");
        app.press_keys("SPC f a b RET");
        let first = app.cursor().position;
        app.press_keys("TAB");
        let second = app.cursor().position;
        assert_ne!(first, second);
        app.press_keys("TAB TAB");
        assert_eq!(app.cursor().position, first, "wraps around");
        app.handle_key(shift_key(KeyCode::BackTab));
        app.handle_key(shift_key(KeyCode::BackTab));
        assert_eq!(app.cursor().position, second);
    }

    #[test]
    fn moving_and_opening_lines() {
        let mut app = app_with_text("a\nb\nc");
        app.press_keys("- k k");
        assert_eq!(text(&app), "b\nc\na");
        app.press_keys("k");
        assert_eq!(
            app.status_message(),
            Some("The line is already at the edge.")
        );
        app.press_keys("l ESC - RET x M-SPC");
        assert_eq!(text(&app), "b\na\nx\nc");
        app.handle_key(key(KeyCode::Char('-')));
        app.handle_key(shift_key(KeyCode::Enter));
        assert_eq!(app.modal.state(), ModalState::Insert);
        type_str(&mut app, "y");
        assert_eq!(text(&app), "b\na\ny\nx\nc");
        app.handle_key(shift_key(KeyCode::Enter));
        assert_eq!(text(&app), "b\na\ny\n\nx\nc", "a plain Enter here");
    }

    #[test]
    fn inverting_the_selections_is_one_key_and_done() {
        let mut app = app_with_text("a1b1");
        app.press_keys("| !");
        assert!(app.status_message().is_some(), "nothing selected");
        let selected = |app: &App| app.document().selected_texts(app.cursors());
        let select_ones = |app: &mut App| {
            let (doc, cursors) = app.document_and_cursors_mut();
            let spans = [(1, 2), (3, 4)];
            let ranges = spans
                .iter()
                .map(|&(from, to)| ae_text::Cursor {
                    position: to,
                    selection_anchor: Some(from),
                })
                .collect();
            *cursors = ae_text::Cursors::from_ranges(ranges, 0);
            cursors.clamp(doc.len_chars());
        };
        select_ones(&mut app);
        app.press_keys("| !");
        assert_eq!(selected(&app), ["a", "b"]);
        app.press_keys("| !");
        assert_eq!(selected(&app), ["1", "1"]);
        // Nothing stays open: the next key acts on the selections.
        app.press_keys("| ! d");
        assert_eq!(text(&app), "11");
    }

    #[test]
    fn redimensionar_com_cursor_no_meio_do_paragrafo_mantem_o_cursor_visivel() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.config.wrap = ae_config::AutoSwitch::On;
        let paragraph = "palavra ".repeat(30);
        let trimmed = paragraph.trim_end().to_string();
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_all(cursor, &trimmed);
        }
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.set_cursor(cursor, trimmed.chars().count() / 2);
        }

        app.ensure_cursor_visible_for_window(app.active_window, 40, 5);
        // "Redimensiona" pro conteúdo caber numa tela mais estreita —
        // a mesma chamada de sempre (`ui::draw` chama isto a cada
        // frame com o tamanho atual), só com uma largura menor.
        app.ensure_cursor_visible_for_window(app.active_window, 8, 5);

        let rows = app.visible_visual_rows_for_window(app.active_window, 8, 5);
        let position = app.document().cursor_position(app.cursor());
        let cursor_global = app.cursor().position;
        let line_start = app.document().line_start_offset(position.line);
        let local_char = cursor_global - line_start;

        let visible = rows.iter().any(|row| {
            row.logical_line == position.line
                && local_char >= row.segment.start_char
                && local_char <= row.segment.end_char
        });
        assert!(
            visible,
            "cursor deveria continuar visível depois de redimensionar — linhas visuais: {rows:?}"
        );
    }

    #[test]
    fn rolagem_acompanha_o_cursor_por_linha_visual() {
        // Item 5 do roadmap: "rolagem por linha visual" — uma tela de
        // 1 linha de altura já precisa rolar pra mostrar o segundo
        // segmento de uma única linha lógica quebrada.
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.config.wrap = ae_config::AutoSwitch::On;
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.replace_all(cursor, "0123456789 abcdefghij");
        }
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_start(cursor);
        }
        app.ensure_cursor_visible_for_window(app.active_window, 10, 1);
        assert_eq!(
            app.windows.get(app.active_window).unwrap().scroll,
            crate::wrap::ScrollAnchor { line: 0, sub: 0 }
        );

        app.handle_key(key(KeyCode::Char('k'))); // move-down
        app.ensure_cursor_visible_for_window(app.active_window, 10, 1);
        assert_eq!(
            app.windows.get(app.active_window).unwrap().scroll,
            crate::wrap::ScrollAnchor { line: 0, sub: 1 }
        );

        app.handle_key(key(KeyCode::Char('l'))); // move-up
        app.ensure_cursor_visible_for_window(app.active_window, 10, 1);
        assert_eq!(
            app.windows.get(app.active_window).unwrap().scroll,
            crate::wrap::ScrollAnchor { line: 0, sub: 0 }
        );
    }

    /// Scrolling and typing at the end of a Markdown file of `bytes`
    /// bytes in an 80x40 window: how many lines they laid out.
    fn lines_laid_out_scrolling_and_typing(bytes: usize) -> usize {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = dir.path().join("book.md");
        let paragraph = "word ".repeat(320); // ~1600 bytes a paragraph
        let mut content = String::with_capacity(bytes + 2_000);
        while content.len() < bytes {
            content.push_str(paragraph.trim_end());
            content.push_str("\n\n");
        }
        fs::write(&path, &content).unwrap();
        let mut app =
            App::with_layout(Document::open(&path).expect("open book.md"), Layout::Qwerty);
        assert!(app.effective_wrap(), "book.md wraps (wrap=auto)");
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.move_to_buffer_end(cursor);
        }
        app.ensure_cursor_visible_for_window(app.active_window, 80, 40);

        crate::wrap::take_lines_laid_out();
        // Scrolling: the visual lines of the screen, worked out again,
        // as `ui::draw` does every frame.
        for _ in 0..20 {
            app.ensure_cursor_visible_for_window(app.active_window, 80, 40);
            let _ = app.visible_visual_rows_for_window(app.active_window, 80, 40);
        }
        // Typing: a real insertion, at the end of the file.
        {
            let (doc, cursor) = app.document_and_cursor_mut();
            doc.insert_char(cursor, '!');
        }
        app.ensure_cursor_visible_for_window(app.active_window, 80, 40);
        let _ = app.visible_visual_rows_for_window(app.active_window, 80, 40);
        crate::wrap::take_lines_laid_out()
    }

    #[test]
    fn scrolling_and_typing_lay_out_the_screen_not_the_file() {
        // Roadmap item 7: wrap only the visible region, never the whole
        // file every frame. Counted, not timed: a count doesn't change
        // when the machine is busy, as under the whole test suite.
        let small = lines_laid_out_scrolling_and_typing(100_000);
        let large = lines_laid_out_scrolling_and_typing(1_000_000);
        assert!(small > 0, "the screen was laid out");
        assert_eq!(large, small, "a 1 MB file costs what a 100 KB one does");
        // 21 frames of a 40-row screen, paragraphs of 21 rows each.
        assert!(large <= 21 * 40, "{large} lines laid out for 21 frames");
    }

    // docs/decisions/0015-windows.md — windows and splits.

    #[test]
    fn split_right_and_split_below_create_a_new_window_on_the_same_buffer() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc");
        let first = app.active_window;
        let buffer = app.windows.get(first).unwrap().buffer;

        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char(';'))); // ;: split-right
        assert_eq!(app.windows.len(), 2);
        let second = app.active_window;
        assert_ne!(second, first, "split-right focuses the new window");
        assert_eq!(app.windows.get(second).unwrap().buffer, buffer);
        assert_eq!(
            app.windows.get(second).unwrap().cursors.primary(),
            app.windows.get(first).unwrap().cursors.primary(),
            "a freshly split window starts with the same cursor as the one it split from"
        );

        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char('k'))); // k: split-below
        assert_eq!(app.windows.len(), 3);
        let third = app.active_window;
        assert_ne!(third, second, "split-below also focuses the new window");
        assert_eq!(app.windows.get(third).unwrap().buffer, buffer);
    }

    #[test]
    fn split_left_and_split_above_put_the_new_window_on_the_correct_side_of_the_tree() {
        // Unlike split-right/split-below (new window as `second`),
        // split-left/split-above put the new window as `first` in
        // the layout tree (docs/decisions/0015-windows.md, amendment
        // 2026-12-12).
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let original = app.active_window;

        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char('j'))); // j: split-left
        assert_eq!(app.windows.len(), 2);
        let new_left = app.active_window;
        assert_ne!(new_left, original, "split-left focuses the new window");
        match &app.arrangement.tree {
            crate::window::WindowTree::Split {
                axis,
                first,
                second,
                ..
            } => {
                assert_eq!(*axis, crate::window::Axis::Horizontal);
                assert_eq!(**first, crate::window::WindowTree::Leaf(new_left));
                assert_eq!(**second, crate::window::WindowTree::Leaf(original));
            }
            crate::window::WindowTree::Leaf(_) => panic!("expected a split"),
        }

        app.active_window = original;
        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char('l'))); // l: split-above
        assert_eq!(app.windows.len(), 3);
        let new_above = app.active_window;
        match &app.arrangement.tree {
            crate::window::WindowTree::Split { first, second, .. } => {
                assert_eq!(**first, crate::window::WindowTree::Leaf(new_left));
                match second.as_ref() {
                    crate::window::WindowTree::Split {
                        axis,
                        first: inner_first,
                        second: inner_second,
                        ..
                    } => {
                        assert_eq!(*axis, crate::window::Axis::Vertical);
                        assert_eq!(**inner_first, crate::window::WindowTree::Leaf(new_above));
                        assert_eq!(**inner_second, crate::window::WindowTree::Leaf(original));
                    }
                    crate::window::WindowTree::Leaf(_) => panic!("expected a nested split"),
                }
            }
            crate::window::WindowTree::Leaf(_) => panic!("expected a split"),
        }
    }

    #[test]
    fn the_reserved_reopen_key_only_says_it_is_not_there_yet() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("/ ;"); // split-right
        app.press_keys("# q !"); // only-window
        assert_eq!(app.windows.len(), 1);

        app.press_keys("# ! q"); // reserved: reopen-window
        assert_eq!(app.windows.len(), 1, "nothing is reopened yet");
        let expected = tr!(app.catalog, "key-reserved");
        assert_eq!(app.status_message(), Some(expected.as_str()));
    }

    #[test]
    fn close_window_refuses_to_close_the_last_window_but_closes_any_other() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);

        app.press_keys("# q q"); // close-window
        assert_eq!(app.windows.len(), 1, "the only window never closes");
        let expected = tr!(app.catalog, "window-close-only-window");
        assert_eq!(app.status_message(), Some(expected.as_str()));

        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char(';'))); // ;: split-right
        assert_eq!(app.windows.len(), 2);
        let second = app.active_window;

        app.press_keys("# q q"); // close-window
        assert_eq!(app.windows.len(), 1);
        assert_ne!(app.active_window, second);
    }

    #[test]
    fn only_this_window_closes_every_other_window_but_keeps_the_buffer_open() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);

        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char(';'))); // ;: split-right
        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char('k'))); // k: split-below
        assert_eq!(app.windows.len(), 3);
        let active = app.active_window;

        app.press_keys("# q !"); // only-window
        assert_eq!(app.windows.len(), 1);
        assert_eq!(app.active_window, active);
        assert_eq!(
            app.buffers.len(),
            1,
            "only-window closes windows, not the buffer they all shared"
        );
    }

    #[test]
    fn grow_shrink_and_equalize_change_the_split_ratio() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char(';'))); // ;: split-right

        app.press_keys("# +"); // grow-window
        let crate::window::WindowTree::Split { ratio, .. } = &app.arrangement.tree else {
            panic!("expected a two-way split, got {:?}", app.arrangement.tree);
        };
        assert!(
            *ratio < 0.5,
            "growing the second child shrinks the first child's share"
        );

        app.press_keys("# =");
        let crate::window::WindowTree::Split { ratio, .. } = &app.arrangement.tree else {
            panic!("expected a two-way split, got {:?}", app.arrangement.tree);
        };
        assert_eq!(*ratio, 0.5);

        app.press_keys("# -"); // shrink-window
        let crate::window::WindowTree::Split { ratio, .. } = &app.arrangement.tree else {
            panic!("expected a two-way split, got {:?}", app.arrangement.tree);
        };
        assert!(
            *ratio > 0.5,
            "shrinking the second child grows the first child's share"
        );
    }

    #[test]
    fn zoom_toggles_and_restores_the_exact_layout_and_ratios() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char(';'))); // ;: split-right
        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char('k'))); // k: split-below
        app.run_command("resize-grow-width"); // an uneven ratio
        let layout_before = app.arrangement.tree.clone();

        app.press_keys("# RET"); // zoom-window
        assert_eq!(app.zoomed, Some(app.active_window));
        assert_eq!(
            app.arrangement.tree, layout_before,
            "zooming never touches the layout or its ratios"
        );

        app.press_keys("# RET"); // un-zoom
        assert_eq!(app.zoomed, None);
        assert_eq!(app.arrangement.tree, layout_before);
    }

    #[test]
    fn focus_move_or_split_while_zoomed_unzooms_first() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char(';'))); // ;: split-right

        app.press_keys("# RET"); // zoom-window
        assert_eq!(app.zoomed, Some(app.active_window));
        app.handle_key(alt_key(KeyCode::Char('j'))); // Alt+j: focus-window-left
        assert_eq!(app.zoomed, None, "focus move unzooms first");

        app.press_keys("# RET"); // zoom-window again
        assert_eq!(app.zoomed, Some(app.active_window));
        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char('k'))); // k: split-below
        assert_eq!(app.zoomed, None, "splitting unzooms first");
    }

    #[test]
    fn closing_the_zoomed_window_unzooms() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char(';'))); // ;: split-right

        app.press_keys("# RET"); // zoom-window
        assert_eq!(app.zoomed, Some(app.active_window));

        app.press_keys("# q q"); // close-window
        assert_eq!(app.windows.len(), 1);
        assert_eq!(app.zoomed, None, "closing the zoomed window unzooms");
    }

    #[test]
    fn toggle_split_axis_flips_only_the_innermost_split_around_the_active_window() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char(';'))); // ;: split-right, Horizontal
        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char('k'))); // k: split-below, Vertical

        // split-right put the new (active) window in `second`;
        // split-below then replaced that leaf with a nested split, so
        // the nesting is Horizontal { first: window0, second:
        // Vertical { first: window1, second: window2 (active) } }.
        let crate::window::WindowTree::Split {
            axis: outer_axis_before,
            second,
            ..
        } = &app.arrangement.tree
        else {
            panic!("expected a split, got {:?}", app.arrangement.tree);
        };
        assert_eq!(*outer_axis_before, crate::window::Axis::Horizontal);
        let crate::window::WindowTree::Split {
            axis: inner_axis_before,
            ..
        } = second.as_ref()
        else {
            panic!("expected a nested split, got {:?}", second);
        };
        assert_eq!(*inner_axis_before, crate::window::Axis::Vertical);

        app.press_keys("# /"); // toggle-split-axis

        let crate::window::WindowTree::Split {
            axis: outer_axis_after,
            second,
            ..
        } = &app.arrangement.tree
        else {
            panic!("expected a split, got {:?}", app.arrangement.tree);
        };
        assert_eq!(
            *outer_axis_after,
            crate::window::Axis::Horizontal,
            "the outer split, which doesn't directly contain the active window, is untouched"
        );
        let crate::window::WindowTree::Split {
            axis: inner_axis_after,
            ..
        } = second.as_ref()
        else {
            panic!("expected a nested split, got {:?}", second);
        };
        assert_eq!(
            *inner_axis_after,
            crate::window::Axis::Horizontal,
            "the innermost split, which directly contains the active window, flips"
        );
    }

    #[test]
    fn resizing_shows_a_status_message_when_theres_no_border_on_that_axis() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char(';'))); // ;: split-right, Horizontal only

        app.run_command("resize-grow-height"); // no Vertical split exists
        let expected = tr!(app.catalog, "window-resize-no-border");
        assert_eq!(app.status_message(), Some(expected.as_str()));
    }

    #[test]
    fn growing_again_and_again_moves_the_border_each_time_and_then_types() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("/ ;");
        let ratio = |app: &App| match &app.arrangement.tree {
            crate::window::WindowTree::Split { ratio, .. } => *ratio,
            other => panic!("expected a split, got {other:?}"),
        };
        app.press_keys("# + + +");
        let three = ratio(&app);
        app.press_keys("ESC # = M-+");
        assert!(three < ratio(&app), "three steps go further than one");
        app.press_keys("M--");
        assert!((ratio(&app) - 0.5).abs() < 1e-6);

        // From Insert, the key that ends the repetition is typed.
        app.press_keys("RET M-# + + x");
        assert_eq!(text(&app), "x");
    }

    #[test]
    fn alt_direction_focuses_the_geometrically_adjacent_window() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        let left = app.active_window;

        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char(';'))); // ;: split-right
        let right = app.active_window;
        assert_ne!(left, right);

        app.handle_key(alt_key(KeyCode::Char('j'))); // Alt+j: focus-window-left
        assert_eq!(app.active_window, left);

        app.handle_key(alt_key(KeyCode::Char(';'))); // Alt+;: focus-window-right
        assert_eq!(app.active_window, right);

        // Nothing further right of the rightmost window: a no-op.
        app.handle_key(alt_key(KeyCode::Char(';')));
        assert_eq!(app.active_window, right);
    }

    #[test]
    fn editing_in_one_window_shifts_the_other_windows_cursor_past_an_insertion() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "hello world");
        let first = app.active_window;

        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char(';'))); // ;: split-right
        let second = app.active_window;

        // The first window's cursor sits right at the start of
        // "world" (position 6) — entirely after where the second
        // window is about to type.
        app.windows
            .get_mut(first)
            .unwrap()
            .cursors
            .collapsed_mut()
            .position = 6;

        app.active_window = second;
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g'))); // go to buffer start
        type_text(&mut app, "XX");

        assert_eq!(text(&app), "XXhello world");
        // The editing window's own cursor lands right after what it
        // just typed — unchanged from single-window behavior.
        assert_eq!(
            app.windows.get(second).unwrap().cursors.primary().position,
            2
        );
        // The other window's cursor shifts forward by the same two
        // characters, still sitting right at the start of "world".
        assert_eq!(
            app.windows.get(first).unwrap().cursors.primary().position,
            8
        );
    }

    #[test]
    fn editing_in_one_window_collapses_the_other_windows_cursor_inside_a_deleted_range() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "hello world");
        let first = app.active_window;

        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char(';'))); // ;: split-right
        let second = app.active_window;

        // The first window's cursor sits in the middle of "hello"
        // (position 2) — a position the second window is about to
        // delete out from under it entirely.
        app.windows
            .get_mut(first)
            .unwrap()
            .cursors
            .collapsed_mut()
            .position = 2;

        app.active_window = second;
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g'))); // go to buffer start
        app.handle_key(key(KeyCode::Char('s'))); // start-selection
        for _ in 0..5 {
            app.handle_key(key(KeyCode::Char(';'))); // extend across "hello"
        }
        app.handle_key(key(KeyCode::Char('d'))); // delete the selection

        assert_eq!(text(&app), " world");
        // Cursor::after_change's documented rule: a position inside a
        // deleted range collapses to the start of the edit, for any
        // window other than the one that performed it.
        assert_eq!(
            app.windows.get(first).unwrap().cursors.primary().position,
            0
        );
    }

    #[test]
    fn closing_a_buffer_shown_in_two_windows_falls_every_window_back_to_another_buffer() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "first buffer");
        let first_window = app.active_window;

        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char(';'))); // ;: split-right
        let second_window = app.active_window;
        assert_eq!(
            app.windows.get(first_window).unwrap().buffer,
            app.windows.get(second_window).unwrap().buffer,
        );

        // A second, not-yet-shown buffer — pushed at the end, same
        // order `open_file` always uses.
        app.buffers.push(Buffer::new(Document::empty()));
        assert_eq!(app.buffers.len(), 2);

        app.run_command("close-buffer"); // close-buffer: unsaved, asks to confirm first
        app.run_command("close-buffer"); // close-buffer again: closes without saving
        assert_eq!(
            app.buffers.len(),
            1,
            "closing the only other buffer leaves just the fallback"
        );
        assert_eq!(
            app.windows.get(first_window).unwrap().buffer,
            app.windows.get(second_window).unwrap().buffer,
            "both windows fall back to the same remaining buffer"
        );
    }

    /// Each window goes back to its own buffer. `* b` had them in another
    /// order from one time to the next, so this looks a few times.
    #[test]
    fn closing_a_buffer_shown_in_three_windows_leaves_the_list_in_one_order() {
        let files = ["1.txt", "2.txt", "3.txt", "shared.txt"];
        for active in [0, 1, 2].repeat(5) {
            let (mut app, _dir) = app_with_files(Layout::Qwerty, &files);
            let of = |app: &App, name: &str| {
                let mut buffers = app.buffers.iter();
                let index = buffers.position(|b| app.display_name(b).ends_with(name));
                index.unwrap()
            };
            let shared = of(&app, "shared.txt");
            let mut windows = Vec::new();
            for name in &files[..3] {
                if !windows.is_empty() {
                    app.press_keys("/ ;");
                }
                app.set_active_buffer_index(of(&app, name));
                app.set_active_buffer_index(shared);
                windows.push(app.active_window);
            }
            assert!(windows.is_sorted_by(|a, b| a < b), "three of them");
            app.set_active_window(windows[active]);
            app.run_command("close-buffer");

            // Yours, then the others', the newest window first.
            let mut expected = vec!["3.txt", "2.txt", "1.txt"];
            let yours = expected.remove(2 - active);
            expected.insert(0, yours);
            expected.push("[no name]");
            let items = app.buffer_items();
            let listed: Vec<_> = items
                .iter()
                .map(|item| item.name.rsplit('/').next().unwrap())
                .collect();
            assert_eq!(listed, expected);
        }
    }

    /// Closes the review of [`app_with_review_open`] and gives it this
    /// rule, for the next time it opens.
    fn with_review_rule(app: &mut App, open: &str) {
        app.press_keys("ESC");
        let source = format!("[[window_rule]]\nbuffer = \"*review*\"\nopen = \"{open}\"\n");
        let parsed = ae_config::parse_window_rules("config.toml".as_ref(), &source);
        app.config.window_rules = parsed.expect("a valid rule").rules;
    }

    #[test]
    fn a_floating_review_goes_to_the_window_it_was_opened_from() {
        let (mut app, code, path, _project, _state) = app_with_review_open();
        with_review_rule(&mut app, "float");
        app.press_keys("/ ;");
        let origin = app.active_window;
        app.press_keys("@ h");
        let review = app.active_window;
        assert!(app.arrangement.floating(review).is_some());
        assert_eq!(app.modal.state(), ModalState::Review);

        move_cursor_to_hunk(&mut app, 0);
        app.press_keys("g h");
        let file = |app: &App, id| app.buffer_display_name_for_window(id);
        assert_eq!(file(&app, origin), path.to_string_lossy());
        assert_eq!(app.active_window, review, "the review keeps the focus");

        // That window is gone: the first of the splits.
        app.close_window_by_id(origin);
        app.press_keys("g h");
        assert_eq!(file(&app, code), path.to_string_lossy());
        assert_eq!(app.windows.len(), 2);

        app.press_keys("ESC");
        assert!(app.review.is_none());
        assert!(app.arrangement.floating.is_empty());
        assert_eq!(app.active_window, code);
    }

    #[test]
    fn the_review_never_goes_to_the_scratchpad() {
        let (mut app, code, _path, _project, _state) = app_with_review_open();
        let before = app.arrangement.clone();
        app.press_keys("# S");
        let refused = app.catalog.get("scratchpad-review-refused");
        assert_eq!(app.status_message(), Some(refused.as_str()));
        assert_eq!(app.arrangement, before);
        assert!(app.review.is_some());

        // Nor by opening where you are, when that is the scratchpad.
        with_review_rule(&mut app, "here");
        app.run_command("help");
        app.press_keys("# S # s");
        assert_ne!(app.active_window, code);
        app.press_keys("@ h");
        assert_eq!(app.active_window, code);
        assert!(app.is_review_buffer_for_window(code));
        assert_eq!(app.modal.state(), ModalState::Review);
        app.press_keys("# s ESC # 1");
        assert_eq!(app.active_window, code);
        assert!(app.review.is_some(), "Esc in the note is only Esc");
    }

    // docs/decisions/0015-windows.md §5 (PR 2) — review in its own split.

    /// Minimal fixture for the tests below: one AI edit to `a.txt`,
    /// review already open via `@ h` — so it's in its own
    /// window, focused, split off from `code_window` (the window that
    /// was active beforehand). Keeps the temp dirs alive for as long
    /// as the caller holds onto the returned tuple.
    fn app_with_review_open() -> (
        App,
        crate::window::WindowId,
        PathBuf,
        tempfile::TempDir,
        tempfile::TempDir,
    ) {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());
        let code_window = app.active_window;
        let (path, _manifest) = ai_checkpoint_and_disk(
            &history_dir,
            project_dir.path(),
            "a.txt",
            "antes\n",
            "depois da ia\n",
            "sessao-1",
            1,
        );
        app.press_keys("M-@ h");
        (app, code_window, path, project_dir, state_home)
    }

    #[test]
    fn time_v_opens_review_beside_the_code_and_focuses_it() {
        let (app, code_window, _path, _project_dir, _state_home) = app_with_review_open();
        let review_window = app.active_window;

        assert_eq!(app.windows.len(), 2, "review opens in its own window");
        assert_ne!(review_window, code_window, "review window gets the focus");
        assert!(app.buffer_read_only_for_window(review_window));
        assert_eq!(
            app.windows.get(code_window).unwrap().buffer,
            0,
            "the code window's own buffer is untouched"
        );
        let session = app.review.as_ref().expect("revisão deveria estar aberta");
        assert_eq!(session.window_id, review_window);
        assert_eq!(session.origin_window, code_window);
        assert_eq!(app.modal.state(), ModalState::Review);
    }

    #[test]
    fn a_rule_of_yours_moves_the_review_and_goto_still_finds_the_code() {
        for (open, windows) in [("below", 2), ("here", 1)] {
            let (mut app, code_window, path, _project_dir, _state_home) = app_with_review_open();
            app.handle_key(key(KeyCode::Esc));
            let source = format!("[[window_rule]]\nbuffer = \"*review*\"\nopen = \"{open}\"\n");
            app.config.window_rules =
                ae_config::parse_window_rules(Path::new("config.toml"), &source)
                    .unwrap()
                    .rules;
            app.press_keys("M-@ h");
            assert_eq!(app.windows.len(), windows, "{open}");
            assert_eq!(app.modal.state(), ModalState::Review);
            let review_window = app.active_window;

            move_cursor_to_hunk(&mut app, 0);
            app.press_keys("g h");
            assert_eq!(app.windows.len(), 2, "{open}");
            assert_eq!(app.review.as_ref().unwrap().window_id, review_window);
            assert!(app.is_review_buffer_for_window(review_window));
            let file = app
                .arrangement
                .window_ids()
                .into_iter()
                .find(|id| *id != review_window)
                .unwrap();
            assert_eq!(
                buffer_name(app.document_for_window(file), &app.catalog),
                path.to_string_lossy()
            );
            assert_eq!(file == code_window, open == "below");
        }
    }

    #[test]
    fn esc_from_a_review_opened_here_gives_the_code_back() {
        let (mut app, code_window, _path, _project, _state) = app_with_review_open();
        app.handle_key(key(KeyCode::Esc));
        let source = "[[window_rule]]\nbuffer = \"*review*\"\nopen = \"here\"\n";
        app.config.window_rules = ae_config::parse_window_rules(Path::new("config.toml"), source)
            .unwrap()
            .rules;
        app.run_command("scratch");
        app.run_command("split-right");
        app.press_keys("# q q");
        app.set_active_window(code_window);
        let name = |app: &App| app.buffer_display_name_for_window(app.active_window);
        for close in ["ESC", "# q q"] {
            let before = name(&app);
            app.press_keys("M-@ h");
            assert_eq!(name(&app), "*review*");
            assert_eq!(app.windows.len(), 1);
            app.press_keys(close);
            assert!(app.review.is_none(), "{close}");
            assert_eq!(app.modal.state(), ModalState::Visual);
            assert_eq!(name(&app), before, "{close}");
            assert_eq!(app.windows.len(), 1);
        }
        // Another page over it ends the review, and still gives back the
        // code, not the review that is gone.
        let before = name(&app);
        app.press_keys("M-@ h");
        app.run_command("help");
        assert!(app.review.is_none());
        app.press_keys("# q q");
        assert_eq!(name(&app), before);
    }

    #[test]
    fn closing_the_review_goes_back_to_the_split_it_was_opened_from() {
        for close in ["ESC", "# q q"] {
            let (mut app, _code_window, _path, _project, _state) = app_with_review_open();
            app.handle_key(key(KeyCode::Esc));
            app.press_keys("/ ;");
            let second = app.active_window;
            let before = app.arrangement.clone();
            app.press_keys("M-@ h");
            app.press_keys(close);
            assert_eq!(app.arrangement, before);
            assert_eq!(app.active_window, second, "{close}");
        }
    }

    #[test]
    fn g_h_from_a_review_in_a_side_column_uses_the_splits() {
        let (mut app, code_window, path, _project_dir, _state_home) = app_with_review_open();
        app.handle_key(key(KeyCode::Esc));
        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 120, 24));
        let source = "[[window_rule]]\nbuffer = \"*review*\"\nopen = \"side\"\nedge = \"right\"\n";
        app.config.window_rules = ae_config::parse_window_rules(Path::new("config.toml"), source)
            .unwrap()
            .rules;
        app.press_keys("/ ;");
        let origin = app.active_window;
        app.press_keys("M-@ h");
        let review_window = app.active_window;
        assert_eq!(app.arrangement.right.unwrap().window, review_window);
        move_cursor_to_hunk(&mut app, 0);

        // The window it was opened from is gone: the first of the splits.
        app.close_window_by_id(origin);
        app.press_keys("g h");
        assert_eq!(app.windows.len(), 2);
        assert_eq!(app.active_window, review_window);
        assert_eq!(
            buffer_name(app.document_for_window(code_window), &app.catalog),
            path.to_string_lossy()
        );
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.arrangement.window_ids(), [code_window]);
    }

    #[test]
    fn a_window_rule_applies_as_soon_as_config_toml_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(
            &path,
            "[[window_rule]]\nbuffer = \"*help*\"\nopen = \"below\"\n",
        )
        .unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        let config = ae_config::Config::default();
        app.attach_config(config, Some(dir.path().to_path_buf()), None);

        app.handle_key(ctrl_key(KeyCode::Char('s')));
        app.run_command("help");
        assert_eq!(app.windows.len(), 2);
        app.press_keys("# q q");

        // A mistake keeps the rules in use, and says where it is.
        type_text(&mut app, "x");
        app.handle_key(ctrl_key(KeyCode::Char('s')));
        assert!(
            app.status_message()
                .is_some_and(|m| m.contains("config.toml:1:")),
            "{:?}",
            app.status_message()
        );
        assert_eq!(app.config.window_rules.len(), 1);
    }

    #[test]
    fn time_v_with_review_already_open_focuses_it_instead_of_splitting_again() {
        let (mut app, code_window, _path, _project_dir, _state_home) = app_with_review_open();
        let review_window = app.active_window;
        assert_eq!(app.windows.len(), 2);

        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        app.handle_key(alt_key(KeyCode::Char('j'))); // focus-window-left: the code window
        assert_eq!(app.active_window, code_window);

        app.press_keys("M-@ h");

        assert_eq!(app.windows.len(), 2, "reopening review doesn't split again");
        assert_eq!(
            app.active_window, review_window,
            "focus returns to the existing review window"
        );
        assert_eq!(app.review.as_ref().unwrap().window_id, review_window);
        assert_eq!(app.modal.state(), ModalState::Review);
    }

    #[test]
    fn review_actions_only_run_with_the_review_window_active() {
        let (mut app, code_window, _path, _project_dir, _state_home) = app_with_review_open();
        let review_window = app.active_window;
        assert_eq!(app.modal.state(), ModalState::Review);
        move_cursor_to_hunk(&mut app, 0); // review window is still active here.

        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        app.handle_key(alt_key(KeyCode::Char('j'))); // focus-window-left: the code window
        assert_eq!(app.active_window, code_window);
        assert_eq!(
            app.modal.state(),
            ModalState::Visual,
            "leaving the review window switches the modal state back to Visual"
        );

        // RET, now in Visual, isn't review-accept — the hunk under
        // the review window's own cursor stays unmarked.
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            app.review.as_ref().unwrap().hunks[0].decision,
            None,
            "accept shouldn't run while the code window is active"
        );

        app.handle_key(alt_key(KeyCode::Char(';'))); // focus-window-right: back to review
        assert_eq!(app.active_window, review_window);
        assert_eq!(
            app.modal.state(),
            ModalState::Review,
            "entering the review window switches the modal state back to Review"
        );

        app.handle_key(key(KeyCode::Enter)); // now it runs
        assert_eq!(
            app.review.as_ref().unwrap().hunks[0].decision,
            Some(ae_history::ReviewDecision::Accepted)
        );
    }

    #[test]
    fn switch_buffer_and_open_file_from_the_code_window_leave_review_running() {
        let (mut app, code_window, _path, project_dir, _state_home) = app_with_review_open();
        let review_window = app.active_window;
        let review_buffer = app.review.as_ref().unwrap().buffer_index;

        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        app.handle_key(alt_key(KeyCode::Char('j'))); // focus-window-left: the code window
        assert_eq!(app.active_window, code_window);

        let other_path = project_dir.path().join("b.txt");
        fs::write(&other_path, "b\n").unwrap();
        app.handle_key(ctrl_key(KeyCode::Char('o'))); // open-file, on the active (code) window
        type_str(&mut app, other_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));

        assert!(
            app.review.is_some(),
            "Ctrl+o from the code window shouldn't end review"
        );
        assert_eq!(
            app.windows.get(review_window).unwrap().buffer,
            review_buffer,
            "the review window is untouched"
        );
        assert_eq!(
            buffer_name(app.document_for_window(code_window), &app.catalog),
            other_path.to_string_lossy(),
            "the code window switched to the new file"
        );
    }

    #[test]
    fn ctrl_o_from_the_review_window_ends_the_session() {
        let (mut app, code_window, _path, project_dir, _state_home) = app_with_review_open();
        let review_window = app.active_window;

        let other_path = project_dir.path().join("b.txt");
        fs::write(&other_path, "b\n").unwrap();
        app.handle_key(ctrl_key(KeyCode::Char('o'))); // open-file, review window active
        type_str(&mut app, other_path.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));

        assert!(
            app.review.is_none(),
            "Ctrl+o from the review window itself ends the session"
        );
        assert_eq!(
            buffer_name(app.document_for_window(review_window), &app.catalog),
            other_path.to_string_lossy(),
            "that same window now shows the newly opened file"
        );
        assert_eq!(app.windows.len(), 2, "the code window is still there");
        assert!(app.windows.get(code_window).is_some());
        assert_eq!(app.modal.state(), ModalState::Visual);
    }

    #[test]
    fn close_window_on_the_review_window_ends_the_session() {
        let (mut app, code_window, _path, _project_dir, _state_home) = app_with_review_open();

        app.press_keys("# q q"); // close-window

        assert_eq!(app.windows.len(), 1);
        assert_eq!(app.active_window, code_window);
        assert!(
            app.review.is_none(),
            "closing the review window ends the session"
        );
        assert_eq!(app.modal.state(), ModalState::Visual);
    }

    #[test]
    fn esc_from_the_review_window_ends_the_session_and_collapses_the_split() {
        let (mut app, code_window, _path, _project_dir, _state_home) = app_with_review_open();
        assert_eq!(app.windows.len(), 2);
        let code_cursor_before = app.windows.get(code_window).unwrap().cursors.primary();

        app.handle_key(key(KeyCode::Esc));

        assert_eq!(
            app.windows.len(),
            1,
            "Esc collapses the split back to the code window"
        );
        assert_eq!(app.active_window, code_window);
        assert!(
            app.review.is_none(),
            "Esc from the review window ends the session"
        );
        assert_eq!(app.modal.state(), ModalState::Visual);
        assert_eq!(
            app.windows.get(code_window).unwrap().cursors.primary(),
            code_cursor_before,
            "the code window's own cursor is untouched"
        );
    }

    #[test]
    fn only_window_from_the_code_window_ends_an_open_review_session() {
        let (mut app, code_window, _path, _project_dir, _state_home) = app_with_review_open();
        assert_eq!(app.windows.len(), 2);

        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        app.handle_key(alt_key(KeyCode::Char('j'))); // focus-window-left: the code window
        assert_eq!(app.active_window, code_window);

        app.press_keys("# q !"); // only-window

        assert_eq!(app.windows.len(), 1);
        assert_eq!(app.active_window, code_window);
        assert!(
            app.review.is_none(),
            "only-window from the code window ends the review it just closed"
        );
        assert_eq!(app.modal.state(), ModalState::Visual);
    }

    #[test]
    fn only_window_from_the_review_window_itself_keeps_the_session_open() {
        let (mut app, _code_window, _path, _project_dir, _state_home) = app_with_review_open();
        let review_window = app.active_window;

        app.press_keys("# q !"); // only-window

        assert_eq!(app.windows.len(), 1);
        assert_eq!(app.active_window, review_window);
        assert!(
            app.review.is_some(),
            "keeping the review window as the sole window doesn't end the session"
        );
        assert_eq!(app.modal.state(), ModalState::Review);
    }

    #[test]
    fn esc_from_a_solo_review_window_falls_back_to_the_most_recent_buffer() {
        let (mut app, _code_window, _path, _project_dir, _state_home) = app_with_review_open();
        let review_window = app.active_window;

        app.press_keys("# q !"); // only-window
        assert_eq!(app.windows.len(), 1);

        app.handle_key(key(KeyCode::Esc));

        assert!(
            app.review.is_none(),
            "Esc ends the session even with no sibling window to return to"
        );
        assert_eq!(
            app.windows.len(),
            1,
            "the last window can't be closed — it stays, pointed at the fallback buffer"
        );
        assert_eq!(app.active_window, review_window);
        assert_eq!(
            app.windows.get(review_window).unwrap().buffer,
            0,
            "falls back to the most recently opened remaining buffer, same as close-buffer"
        );
        assert_eq!(app.modal.state(), ModalState::Visual);
    }

    #[test]
    fn alt_shift_split_refuses_to_split_the_review_window_in_any_direction() {
        // docs/decisions/0015-windows.md §5 (PR 2): the refusal is
        // about the review window's buffer, not which way the split
        // goes — all four directions must refuse the same way.
        let (mut app, _code_window, _path, _project_dir, _state_home) = app_with_review_open();
        let review_window = app.active_window;
        assert_eq!(app.windows.len(), 2);

        for direction in [
            KeyCode::Char('j'), // split-left
            KeyCode::Char(';'), // split-right
            KeyCode::Char('k'), // split-below
            KeyCode::Char('l'), // split-above
        ] {
            app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
            app.handle_key(key(direction));
            assert_eq!(
                app.windows.len(),
                2,
                "splitting the review window is refused"
            );
            assert_eq!(app.active_window, review_window);
            let expected = tr!(app.catalog, "window-split-review-refused");
            assert_eq!(app.status_message(), Some(expected.as_str()));
        }
    }

    #[test]
    fn g_h_sends_the_hunk_to_the_origin_window_when_it_still_exists() {
        let (mut app, code_window, path, _project_dir, _state_home) = app_with_review_open();
        let review_window = app.active_window;
        move_cursor_to_hunk(&mut app, 0);

        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('h')));

        assert!(app.review.is_some(), "g h keeps the review open");
        assert_eq!(
            app.active_window, review_window,
            "focus stays on the review window"
        );
        assert_eq!(
            buffer_name(app.document_for_window(code_window), &app.catalog),
            path.to_string_lossy(),
            "the origin window now shows the hunk's file"
        );
    }

    #[test]
    fn g_h_falls_back_to_the_trees_sibling_when_the_origin_window_is_gone() {
        let (mut app, code_window, path, _project_dir, _state_home) = app_with_review_open();
        let review_window = app.active_window;
        move_cursor_to_hunk(&mut app, 0); // review window is still active here.

        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        app.handle_key(alt_key(KeyCode::Char('j'))); // focus-window-left: the origin window
        assert_eq!(app.active_window, code_window);
        app.handle_key(key(KeyCode::Char('/'))); // "/": split prefix
        app.handle_key(key(KeyCode::Char('k'))); // k: split-below
        let other_code_window = app.active_window;
        assert_ne!(other_code_window, code_window);

        app.handle_key(alt_key(KeyCode::Char('l'))); // focus-window-up: back to the origin window
        assert_eq!(app.active_window, code_window);
        app.press_keys("# q q"); // close-window
        assert!(app.windows.get(code_window).is_none());

        // `g h` is global (docs/keys.md §5.5) — it doesn't need the
        // review window to be active to run.
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('h')));

        assert!(app.review.is_some());
        assert_eq!(app.review.as_ref().unwrap().window_id, review_window);
        assert_eq!(
            buffer_name(app.document_for_window(other_code_window), &app.catalog),
            path.to_string_lossy(),
            "falls back to the tree sibling of the review window"
        );
    }

    #[test]
    fn g_h_creates_a_new_split_when_review_has_no_sibling_window() {
        let (mut app, _code_window, path, _project_dir, _state_home) = app_with_review_open();
        let review_window = app.active_window;
        move_cursor_to_hunk(&mut app, 0);

        app.press_keys("# q !"); // only-window
        assert_eq!(app.windows.len(), 1);
        assert!(app.review.is_some());

        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('h')));

        assert_eq!(app.windows.len(), 2, "g h creates a new split for the file");
        assert!(app.review.is_some());
        assert_eq!(app.active_window, review_window, "review keeps the focus");
        let new_window = app
            .arrangement
            .tree
            .sibling(review_window)
            .expect("a sibling now exists");
        assert_eq!(
            buffer_name(app.document_for_window(new_window), &app.catalog),
            path.to_string_lossy()
        );
    }

    /// Dogfood da revisão, achado 2 (docs/decisions/0015-windows.md
    /// §5, PR 2): o mesmo cenário de
    /// `revisao_viva_remonta_quando_o_journal_muda_por_fora`, mas com
    /// o foco já tendo se afastado da janela de revisão quando a
    /// remontagem acontece — ela precisa preservar o cursor *daquela
    /// janela*, não da janela ativa (que nem é a de revisão), e não
    /// pode roubar o foco de volta.
    #[test]
    fn live_review_update_preserves_the_review_windows_cursor_while_unfocused() {
        let project_dir = tempfile::tempdir().expect("diretório temporário");
        let state_home = tempfile::tempdir().expect("diretório temporário");

        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());
        let code_window = app.active_window;

        ai_checkpoint_and_disk(
            &history_dir,
            project_dir.path(),
            "a.txt",
            "linha original\n",
            "linha editada pela ia\n",
            "sessao-1",
            100,
        );

        app.press_keys("M-@ h");
        let review_window = app.active_window;
        assert_ne!(review_window, code_window);
        let hash_a = app.review.as_ref().unwrap().hunks[0].hash.clone();
        move_cursor_to_hunk(&mut app, 0);

        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        app.handle_key(alt_key(KeyCode::Char('j'))); // focus-window-left: the code window
        assert_eq!(app.active_window, code_window);
        assert_eq!(app.modal.state(), ModalState::Visual);

        // A second agent session edits a second file — another
        // process, another `Journal`, the same `journal.jsonl`.
        let path_b = project_dir.path().join("b.txt");
        fs::write(&path_b, "novo arquivo da ia\n").unwrap();
        ae_history::ensure_tracked(&history_dir, &path_b.to_string_lossy(), None)
            .expect("rastrear b.txt");
        {
            let mut hook_journal = Journal::open(&history_dir).expect("abrir journal do hook");
            hook_journal
                .record(
                    200,
                    Author::Ai {
                        agent: "claude-code".to_string(),
                        session: "sessao-2".to_string(),
                    },
                    "hook-edit",
                    path_b.to_string_lossy().into_owned(),
                    0,
                    0,
                    "",
                    "novo arquivo da ia\n",
                )
                .expect("registrar no journal do hook");
            hook_journal.flush(200).expect("flush do journal do hook");
        }

        app.check_review_live_update();

        assert_eq!(
            app.active_window, code_window,
            "a live update doesn't steal focus"
        );
        let session = app
            .review
            .as_ref()
            .expect("revisão deveria continuar aberta");
        assert_eq!(session.hunks.len(), 2);
        let idx = app
            .current_review_hunk()
            .expect("cursor deveria estar sobre um trecho, mesmo sem foco");
        assert_eq!(app.review.as_ref().unwrap().hunks[idx].hash, hash_a);
        assert_eq!(
            app.windows.get(code_window).unwrap().cursors.primary(),
            ae_text::Cursor::at_start(),
            "the code window's own cursor was never touched by the rebuild"
        );
    }

    // --- Search and replace (docs/decisions/0017-search-and-replace.md) ---

    /// `text` typed into a fresh app, cursor back at the start, in Visual.
    fn replace_app(content: &str) -> App {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, content);
        app.handle_key(key(KeyCode::Char('g')));
        app.handle_key(key(KeyCode::Char('g')));
        app
    }

    fn open_replace(app: &mut App) {
        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Char('r')));
        assert!(app.replace_prompt.is_some(), "Space r opens the prompt");
    }

    fn preview_count(app: &App) -> usize {
        app.replace_preview
            .as_ref()
            .map_or(0, |preview| preview.matches.len())
    }

    #[test]
    fn the_preview_never_touches_the_buffer() {
        let mut app = replace_app("foo bar foo");
        let revision = app.document().revision();
        open_replace(&mut app);
        type_str(&mut app, "foo");
        assert_eq!(preview_count(&app), 2);
        app.handle_key(key(KeyCode::Tab));
        type_str(&mut app, "baz");
        assert_eq!(text(&app), "foo bar foo");
        assert_eq!(app.document().revision(), revision);
    }

    #[test]
    fn enter_in_search_moves_to_replacement_and_enter_there_replaces_all_as_one_undo() {
        let mut app = replace_app("foo bar foo");
        open_replace(&mut app);
        type_str(&mut app, "foo");
        app.handle_key(key(KeyCode::Enter));
        let prompt = app.replace_prompt.as_ref().expect("still open");
        assert_eq!(prompt.field, ReplaceField::Replacement);
        type_str(&mut app, "baz");
        app.handle_key(key(KeyCode::Enter));

        assert!(app.replace_prompt.is_none());
        assert!(app.replace_preview.is_none());
        assert_eq!(text(&app), "baz bar baz");
        assert_eq!(app.status_message(), Some("Replaced 2 matches."));

        app.handle_key(key(KeyCode::Char('u')));
        assert_eq!(text(&app), "foo bar foo", "one u undoes the whole replace");
    }

    #[test]
    fn esc_leaves_the_buffer_and_cursor_as_they_were() {
        let mut app = replace_app("foo bar foo");
        app.handle_key(key(KeyCode::Char(';')));
        app.handle_key(key(KeyCode::Char(';')));
        let cursor = *app.cursor();
        let revision = app.document().revision();

        open_replace(&mut app);
        type_str(&mut app, "foo");
        app.handle_key(key(KeyCode::Tab));
        type_str(&mut app, "x");
        assert_ne!(
            app.cursor().position,
            cursor.position,
            "follows the current match"
        );
        app.handle_key(key(KeyCode::Esc));
        assert!(app.replace_prompt.is_none());
        assert_eq!(*app.cursor(), cursor);
        assert_eq!(app.document().revision(), revision);

        // Also from the middle of the confirm step.
        open_replace(&mut app);
        type_str(&mut app, "foo");
        app.handle_key(alt_key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Enter)); // accept one
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(text(&app), "foo bar foo");
        assert_eq!(app.document().revision(), revision);
        assert_eq!(*app.cursor(), cursor);
    }

    #[test]
    fn option_keys_toggle_regex_case_and_whole_word() {
        let mut app = replace_app("Foo foo food x1 y22");
        open_replace(&mut app);
        type_str(&mut app, "foo");
        assert_eq!(preview_count(&app), 3, "smart case: lowercase ignores case");
        app.handle_key(alt_key(KeyCode::Char('c')));
        assert_eq!(preview_count(&app), 2, "sensitive");
        app.handle_key(alt_key(KeyCode::Char('c')));
        assert_eq!(preview_count(&app), 3, "insensitive");
        app.handle_key(alt_key(KeyCode::Char('w')));
        assert_eq!(preview_count(&app), 2, "whole word drops food");
        app.handle_key(alt_key(KeyCode::Char('c')));
        app.handle_key(alt_key(KeyCode::Char('w')));

        for _ in 0..3 {
            app.handle_key(key(KeyCode::Backspace));
        }
        type_str(&mut app, r"([a-z])(\d+)");
        assert_eq!(preview_count(&app), 0, "literal until Alt+r");
        app.handle_key(alt_key(KeyCode::Char('r')));
        assert_eq!(preview_count(&app), 2);
        app.handle_key(key(KeyCode::Tab));
        type_str(&mut app, "$2$1");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(text(&app), "Foo foo food 1x 22y");
    }

    #[test]
    fn the_confirm_step_applies_only_what_was_accepted_as_one_undo() {
        let mut app = replace_app("a a a a");
        open_replace(&mut app);
        type_str(&mut app, "a");
        app.handle_key(key(KeyCode::Tab));
        type_str(&mut app, "b");
        app.handle_key(alt_key(KeyCode::Enter));
        assert!(app.replace_stepping());

        app.handle_key(key(KeyCode::Enter)); // accept the 1st
        app.handle_key(key(KeyCode::Char('u'))); // skip the 2nd
        app.handle_key(key(KeyCode::Char('a'))); // accept the rest
        assert!(app.replace_prompt.is_none());
        assert_eq!(text(&app), "b a b b");
        assert_eq!(app.status_message(), Some("Replaced 3 of 4 matches."));

        app.handle_key(key(KeyCode::Char('u')));
        assert_eq!(text(&app), "a a a a");
    }

    #[test]
    fn skip_the_rest_and_tab_back_keeps_decisions_for_the_same_query() {
        let mut app = replace_app("a a a");
        open_replace(&mut app);
        type_str(&mut app, "a");
        app.handle_key(key(KeyCode::Tab));
        type_str(&mut app, "b");
        app.handle_key(alt_key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Enter)); // accept the 1st
        app.handle_key(key(KeyCode::Tab)); // back to the fields
        assert!(!app.replace_stepping());
        app.handle_key(alt_key(KeyCode::Enter)); // same query: resumed
        assert_eq!(app.replace_preview.as_ref().unwrap().tally(), (1, 0));
        app.handle_key(shift_key(KeyCode::Char('U'))); // skip the rest
        assert_eq!(text(&app), "b a a");

        // A changed query starts the step over.
        let mut app = replace_app("a a a");
        open_replace(&mut app);
        type_str(&mut app, "a");
        app.handle_key(alt_key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Tab)); // to the replacement field
        type_str(&mut app, "c");
        app.handle_key(alt_key(KeyCode::Enter));
        assert_eq!(app.replace_preview.as_ref().unwrap().tally(), (0, 0));
    }

    #[test]
    fn step_keys_move_without_deciding() {
        let mut app = replace_app("a a a");
        open_replace(&mut app);
        type_str(&mut app, "a");
        app.handle_key(alt_key(KeyCode::Enter));
        assert_eq!(app.replace_preview.as_ref().unwrap().current, Some(0));
        app.handle_key(key(KeyCode::Char('k')));
        assert_eq!(app.replace_preview.as_ref().unwrap().current, Some(1));
        assert_eq!(app.cursor().position, 2, "the cursor follows the match");
        app.handle_key(key(KeyCode::Char('l')));
        app.handle_key(key(KeyCode::Char('l')));
        assert_eq!(
            app.replace_preview.as_ref().unwrap().current,
            Some(2),
            "wraps"
        );
        // A key [replace_step] doesn't bind does nothing.
        app.handle_key(key(KeyCode::Char('z')));
        assert!(app.replace_stepping());
        assert_eq!(app.replace_preview.as_ref().unwrap().tally(), (0, 0));
    }

    #[test]
    fn no_matches_and_invalid_regex_keep_the_prompt_open() {
        let mut app = replace_app("foo");
        open_replace(&mut app);
        type_str(&mut app, "zzz");
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Enter));
        assert!(
            app.replace_prompt.is_some(),
            "nothing to replace: stays open"
        );
        let (status, tone) = app.replace_status().expect("a status");
        assert_eq!(status, "no matches");
        assert_eq!(tone, crate::replace::ReplaceTone::Warning);

        app.handle_key(key(KeyCode::Tab));
        for _ in 0..3 {
            app.handle_key(key(KeyCode::Backspace));
        }
        app.handle_key(alt_key(KeyCode::Char('r')));
        type_str(&mut app, "(");
        let (status, tone) = app.replace_status().expect("a status");
        assert!(status.starts_with("invalid regex:"), "{status}");
        assert_eq!(tone, crate::replace::ReplaceTone::Error);
        app.handle_key(alt_key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Tab));
        app.handle_key(key(KeyCode::Enter));
        assert!(app.replace_prompt.is_some());
        assert_eq!(text(&app), "foo");
    }

    #[test]
    fn a_selection_is_the_scope() {
        let mut app = replace_app("foo foo foo");
        app.handle_key(key(KeyCode::Char('s')));
        for _ in 0..5 {
            app.handle_key(key(KeyCode::Char(';')));
        }
        open_replace(&mut app);
        assert!(app.replace_preview.as_ref().unwrap().scopes.is_some());
        assert!(
            app.document().selection_range(app.cursor()).is_none(),
            "the selection is cleared while the preview moves the cursor"
        );
        type_str(&mut app, "foo");
        assert_eq!(preview_count(&app), 1);
        app.handle_key(key(KeyCode::Tab));
        type_str(&mut app, "x");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(text(&app), "x foo foo");
    }

    #[test]
    fn the_read_only_review_buffer_refuses_replace() {
        let mut app = replace_app("foo");
        app.buffers.push(Buffer::new_read_only(Document::empty()));
        let window = app.active_window;
        app.set_window_buffer(window, 1);
        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Char('r')));
        assert!(app.replace_prompt.is_none());
        assert_eq!(
            app.status_message(),
            Some("This buffer is read-only — nothing to replace here.")
        );
    }

    #[test]
    fn a_replace_is_journaled_as_one_group_even_with_one_match() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_history(&mut app, dir.path());
        type_text(&mut app, "foo and foo, foo");
        app.flush_history();
        open_replace(&mut app);
        type_str(&mut app, "and");
        app.handle_key(key(KeyCode::Tab));
        type_str(&mut app, "or");
        app.handle_key(key(KeyCode::Enter));
        open_replace(&mut app);
        type_str(&mut app, "foo");
        app.handle_key(key(KeyCode::Tab));
        type_str(&mut app, "bar");
        app.handle_key(key(KeyCode::Enter));
        app.flush_history();

        let replaces: Vec<_> = journal_entries(dir.path())
            .into_iter()
            .filter(|e| e.command == "replace")
            .collect();
        assert_eq!(replaces.len(), 4);
        assert!(replaces[0].group.is_some(), "one match is still a group");
        assert_ne!(replaces[0].group, replaces[1].group);
        assert!(replaces[1..].iter().all(|e| e.group == replaces[1].group));
        assert!(replaces.iter().all(|e| e.author == Author::User));
    }

    #[test]
    fn up_and_down_recall_past_queries_per_project() {
        let project_dir = tempfile::tempdir().expect("temp dir");
        let state_home = tempfile::tempdir().expect("temp dir");
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut app, project_dir.path(), state_home.path());
        type_text(&mut app, "foo bar");
        open_replace(&mut app);
        type_str(&mut app, "foo");
        app.handle_key(alt_key(KeyCode::Char('w')));
        app.handle_key(key(KeyCode::Tab));
        type_str(&mut app, "qux");
        app.handle_key(key(KeyCode::Enter));

        let mut reopened = App::with_layout(Document::empty(), Layout::Qwerty);
        attached_full_history(&mut reopened, project_dir.path(), state_home.path());
        open_replace(&mut reopened);
        reopened.handle_key(key(KeyCode::Up));
        let prompt = reopened.replace_prompt.as_ref().unwrap();
        assert_eq!(prompt.search, "foo");
        assert_eq!(prompt.replacement, "qux");
        assert!(prompt.whole_word);
        reopened.handle_key(key(KeyCode::Down));
        assert_eq!(reopened.replace_prompt.as_ref().unwrap().search, "foo");
    }

    /// ae with a key system that doesn't load.
    fn emergency_app(document: Document) -> App {
        let broken = KeySystem::load(ae_keys::KeySystemFiles {
            keymap: "not a keymap",
            ..crate::ZIGEN
        });
        App::new(document, Layout::Qwerty, broken)
    }

    #[test]
    fn the_emergency_keys_write_save_and_quit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "").unwrap();
        let mut app = emergency_app(Document::open(&path).unwrap());

        app.handle_key(key(KeyCode::Enter));
        type_str(&mut app, "hjx");
        app.handle_key(key(KeyCode::Backspace));
        app.handle_key(key(KeyCode::Left));
        type_str(&mut app, "i");
        app.handle_key(key(KeyCode::Esc));
        // Back in Visual, a letter zigen would bind writes nothing.
        type_str(&mut app, "d");
        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim_end(), "hij");

        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
        assert!(app.should_quit);
    }

    #[test]
    fn the_emergency_keys_reach_any_command_by_name() {
        let mut app = emergency_app(Document::empty());
        app.handle_key(key(KeyCode::Char('p')));
        assert!(app.palette.is_some());
        type_str(&mut app, "split to the right");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.arrangement.tree.window_ids().len(), 2);

        app.handle_key(key(KeyCode::Char('>')));
        assert!(app.command_line.is_some());
        type_str(&mut app, "only-window");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.arrangement.tree.window_ids().len(), 1);
    }

    #[test]
    fn saving_a_config_file_on_the_emergency_keys_keeps_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keymap.toml");
        std::fs::write(&path, "[visual]\nRET = false\n").unwrap();
        let mut app = emergency_app(Document::open(&path).unwrap());
        let config = ae_config::Config::default();
        app.attach_config(config, Some(dir.path().to_path_buf()), None);

        app.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.modal.state(), ModalState::Insert);
    }

    #[test]
    fn replace_keys_come_from_the_keymap() {
        let mut app = replace_app("foo foo");
        let source = format!(
            "{}\n",
            zigen::KEYMAP
                .replace(
                    "\"M-r\" = \"replace-toggle-regex\"",
                    "\"M-x\" = \"replace-toggle-regex\""
                )
                .replace("a = \"replace-accept-rest\"", "y = \"replace-accept-rest\"")
        );
        app.modal
            .set_keymap(ae_keys::Keymap::from_toml_str(&source).expect("valid keymap"));
        open_replace(&mut app);
        app.press_keys("M-x");
        assert!(app.replace_prompt.as_ref().unwrap().regex);
        app.press_keys("M-r");
        assert!(
            app.replace_prompt.as_ref().unwrap().regex,
            "M-r is unbound now"
        );
        type_str(&mut app, "foo");
        app.handle_key(alt_key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Char('y')));
        assert_eq!(text(&app), " ", "accept-rest on its new key");
    }

    #[test]
    fn the_command_line_previews_while_typing_and_enter_replaces_all() {
        let mut app = replace_app("foo bar foo");
        let revision = app.document().revision();
        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "replace /foo/qux/");
        assert_eq!(preview_count(&app), 2);
        assert!(app.replace_preview.as_ref().unwrap().show_replacement);
        assert_eq!(app.document().revision(), revision);
        app.handle_key(key(KeyCode::Enter));
        assert!(app.command_line.is_none());
        assert!(app.replace_preview.is_none());
        assert_eq!(text(&app), "qux bar qux");
        app.handle_key(key(KeyCode::Char('u')));
        assert_eq!(text(&app), "foo bar foo");
    }

    #[test]
    fn the_command_line_reports_bad_expressions_without_closing() {
        let mut app = replace_app("foo");
        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "replace /foo/x/z");
        let (status, tone) = app.replace_status().expect("a status");
        assert!(status.contains("\"z\""), "{status}");
        assert_eq!(tone, crate::replace::ReplaceTone::Error);
        app.handle_key(key(KeyCode::Enter));
        assert!(app.command_line.is_some());
        assert_eq!(text(&app), "foo");

        app.handle_key(key(KeyCode::Esc));
        assert!(app.command_line.is_none());
        assert!(app.replace_preview.is_none(), "Esc drops the preview");
        assert_eq!(app.cursor().position, 0);
    }

    #[test]
    fn an_empty_command_line_replace_opens_the_prompt() {
        let mut app = replace_app("foo");
        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "replace");
        app.handle_key(key(KeyCode::Enter)); // into arguments, empty
        app.handle_key(key(KeyCode::Enter));
        assert!(app.command_line.is_none());
        assert!(app.replace_prompt.is_some());
        assert!(app.replace_preview.is_some());
    }

    #[test]
    fn the_palette_entry_opens_the_prompt() {
        let mut app = replace_app("foo");
        app.press_keys("* SPC");
        type_str(&mut app, "replace");
        let selected = app
            .palette
            .as_ref()
            .and_then(Palette::selected_entry)
            .map(|entry| entry.name.clone());
        assert_eq!(selected.as_deref(), Some("replace"));
        app.handle_key(key(KeyCode::Enter));
        assert!(app.palette.is_none());
        assert!(app.replace_prompt.is_some());
    }

    // --- Review groups (docs/decisions/0017-search-and-replace.md §7) ---

    fn claude(session: &str) -> Author {
        Author::Ai {
            agent: "claude-code".to_string(),
            session: session.to_string(),
        }
    }

    fn change(from: usize, to: usize, removed: &str, inserted: &str) -> ae_history::GroupedChange {
        ae_history::GroupedChange {
            from,
            to,
            removed: removed.to_string(),
            inserted: inserted.to_string(),
        }
    }

    /// An AI session checkpoint of `before` at ts 100, `after` on disk,
    /// and the journal entries `record` writes for the change between
    /// them (also at ts 100) — then `@ h`.
    fn review_with_journal(
        before: &str,
        after: &str,
        record: impl FnOnce(&mut Journal, &str),
    ) -> (App, PathBuf, tempfile::TempDir, tempfile::TempDir) {
        let project_dir = tempfile::tempdir().expect("temp dir");
        let state_home = tempfile::tempdir().expect("temp dir");
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());
        let (path, _) = ai_checkpoint_and_disk(
            &history_dir,
            project_dir.path(),
            "a.txt",
            before,
            after,
            "s1",
            100,
        );
        {
            let mut guard = app.history.lock().unwrap();
            let journal = guard.as_mut().expect("journal attached");
            record(journal, &path.to_string_lossy());
            journal.flush(100).unwrap();
        }
        app.press_keys("M-@ h");
        (app, path, project_dir, state_home)
    }

    /// "foo a / m / zzz / m / foo b": a user replace of both `foo`s as
    /// one group, and an AI edit of `zzz` between them, ungrouped.
    fn review_with_a_replace_group() -> (App, PathBuf, tempfile::TempDir, tempfile::TempDir) {
        review_with_journal(
            "foo a\nm\nzzz\nm\nfoo b\n",
            "bar a\nm\nZZZ\nm\nbar b\n",
            |journal, file| {
                journal
                    .record(100, claude("s1"), "edit", file, 8, 11, "zzz", "ZZZ")
                    .unwrap();
                journal.flush(100).unwrap();
                journal
                    .record_group(
                        100,
                        Author::User,
                        "replace",
                        file,
                        &[change(0, 3, "foo", "bar"), change(14, 17, "foo", "bar")],
                    )
                    .unwrap();
            },
        )
    }

    fn review_text(app: &App, project_dir: &Path) -> String {
        let session = app.review.as_ref().expect("review open");
        let document = &app.buffers[session.buffer_index].document;
        (0..document.len_lines())
            .map(|i| document.line(i).into_owned())
            .collect::<Vec<_>>()
            .join("\n")
            .replace(&project_dir.to_string_lossy().into_owned(), "<project>")
    }

    fn move_review_cursor_to_line(app: &mut App, line: usize) {
        let offset = app.document().line_start_offset(line);
        let (doc, cursor) = app.document_and_cursor_mut();
        doc.set_cursor(cursor, offset);
    }

    #[test]
    fn a_groups_hunks_show_together_under_one_header() {
        let (app, _path, project_dir, _state) = review_with_a_replace_group();
        let session = app.review.as_ref().unwrap();
        let afters: Vec<&str> = session.hunks.iter().map(|h| h.after.as_str()).collect();
        assert_eq!(
            afters,
            vec!["bar a\n", "bar b\n", "ZZZ\n"],
            "the group's hunks are adjacent, the AI hunk after them"
        );
        assert!(session.hunks[0].same_group(&session.hunks[1]));
        assert!(session.hunks[2].group.is_none());
        let group = session.hunks[0].group.as_ref().unwrap();
        assert_eq!(group.summary.entries, 2);
        assert_eq!(
            group.header_line,
            session.hunks[1].group.as_ref().unwrap().header_line
        );
        insta::assert_snapshot!(review_text(&app, project_dir.path()));
    }

    #[test]
    fn a_hunk_with_mixed_origins_stays_on_its_own() {
        // The user replaced both foos, then typed "!" into the second
        // line: that hunk is the replace plus typing — not the group's.
        let (app, _path, _project_dir, _state) = review_with_journal(
            "foo a\nm\nfoo b\n",
            "bar a\nm\nbar b!\n",
            |journal, file| {
                journal
                    .record_group(
                        100,
                        Author::User,
                        "replace",
                        file,
                        &[change(0, 3, "foo", "bar"), change(8, 11, "foo", "bar")],
                    )
                    .unwrap();
                journal
                    .record(100, Author::User, "insert", file, 13, 13, "", "!")
                    .unwrap();
            },
        );
        let session = app.review.as_ref().unwrap();
        assert_eq!(session.hunks.len(), 2);
        assert!(
            session.hunks[0].group.is_some(),
            "only the replace touched line 1"
        );
        assert!(
            session.hunks[1].group.is_none(),
            "mixed origins stay on their own"
        );
    }

    #[test]
    fn accepting_a_group_marks_every_hunk_in_it() {
        let (mut app, _path, _project_dir, _state) = review_with_a_replace_group();
        let header = app.review.as_ref().unwrap().hunks[0]
            .group
            .as_ref()
            .unwrap()
            .header_line;
        move_review_cursor_to_line(&mut app, header);
        app.handle_key(key(KeyCode::Enter));

        assert_eq!(app.status_message(), Some("2 hunks accepted."));
        let session = app.review.as_ref().unwrap();
        let decisions: Vec<_> = session.hunks.iter().map(|h| h.decision).collect();
        assert_eq!(
            decisions,
            vec![
                Some(ae_history::ReviewDecision::Accepted),
                Some(ae_history::ReviewDecision::Accepted),
                None,
            ]
        );
        assert_eq!(session.accepted, 2);
        assert_eq!(
            app.review_decision_at_line(session.hunks[0].group.as_ref().unwrap().header_line),
            Some(ae_history::ReviewDecision::Accepted),
            "the group header carries the marker"
        );
    }

    #[test]
    fn rejecting_a_group_restores_all_of_it_in_one_transaction() {
        let (mut app, path, _project_dir, _state) = review_with_a_replace_group();
        // From one of the group's own hunks, not only its header.
        let second = app.review.as_ref().unwrap().hunks[1].header_line;
        move_review_cursor_to_line(&mut app, second);
        app.handle_key(key(KeyCode::Char('u')));

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "foo a\nm\nZZZ\nm\nfoo b\n",
            "the whole group is restored; the AI's own hunk is not"
        );
        assert_eq!(
            app.status_message(),
            Some("2 hunks rejected and saved, as one change.")
        );
        app.flush_history();

        let buffer_index = app
            .find_buffer_by_key(&path.to_string_lossy())
            .expect("reject opened the file");
        let mut scratch = ae_text::Cursor::at_start();
        let undone = app.buffers[buffer_index]
            .document
            .undo(&mut scratch)
            .expect("one undo step");
        assert_eq!(undone.len(), 2, "one undo restores both regions");
        assert_eq!(
            app.buffers[buffer_index].document.full_text(),
            "bar a\nm\nZZZ\nm\nbar b\n"
        );

        let history_dir = app.history_dir().unwrap();
        let rejects: Vec<_> = journal_entries(&history_dir)
            .into_iter()
            .filter(|e| e.command == "review-reject")
            .collect();
        assert_eq!(rejects.len(), 2);
        assert!(rejects[0].group.is_some());
        assert_eq!(rejects[0].group, rejects[1].group, "journaled as one group");
    }

    /// One AI edit, one AI deletion and one inserted line, all apart.
    fn review_with_three_hunks() -> (App, PathBuf, tempfile::TempDir, tempfile::TempDir) {
        review_with_journal(
            "a\nm\nm\ngone\nm\nm\nz\n",
            "A\nm\nm\nm\nm\nz\nnew\n",
            |_, _| {},
        )
    }

    #[test]
    fn accepting_the_rest_marks_every_hunk_left() {
        let (mut app, path, _project_dir, _state) = review_with_three_hunks();
        assert_eq!(app.review.as_ref().unwrap().hunks.len(), 3);
        move_cursor_to_hunk(&mut app, 0);
        app.handle_key(key(KeyCode::Enter));
        app.press_keys("a");
        assert_eq!(app.status_message(), Some("2 hunks accepted."));
        assert!(app.review_hunks_left().is_empty());
        app.press_keys("a");
        assert_eq!(app.status_message(), Some("No hunk left to decide."));
        app.press_keys("U");
        assert_eq!(app.status_message(), Some("No hunk left to decide."));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "A\nm\nm\nm\nm\nz\nnew\n",
            "accepting changes nothing, and U leaves the accepted alone"
        );
    }

    #[test]
    fn rejecting_the_rest_restores_each_file_in_one_change() {
        let (mut app, path, _project_dir, _state) = review_with_three_hunks();
        move_cursor_to_hunk(&mut app, 0);
        app.handle_key(key(KeyCode::Enter)); // keep "A"
        app.press_keys("U");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "A\nm\nm\ngone\nm\nm\nz\n"
        );
        assert_eq!(app.status_message(), Some("2 hunks rejected."));

        let index = app.find_buffer_by_key(&path.to_string_lossy()).unwrap();
        let mut scratch = ae_text::Cursor::at_start();
        app.buffers[index].document.undo(&mut scratch).unwrap();
        assert_eq!(
            app.buffers[index].document.full_text(),
            "A\nm\nm\nm\nm\nz\nnew\n",
            "one undo step"
        );
        app.flush_history();
        let groups: std::collections::HashSet<_> = journal_entries(&app.history_dir().unwrap())
            .into_iter()
            .filter(|e| e.command == "review-reject")
            .map(|e| e.group.expect("a group"))
            .collect();
        assert_eq!(groups.len(), 1);
    }

    #[test]
    fn rejecting_the_rest_refuses_what_changed_and_restores_the_others() {
        let (mut app, path, _project_dir, _state) = review_with_a_replace_group();
        // One hunk of the group changed: the group stays, the AI's own
        // hunk is still rejected.
        fs::write(&path, "bar a\nm\nZZZ\nm\nbaz b\n").unwrap();
        app.press_keys("U");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "bar a\nm\nzzz\nm\nbaz b\n"
        );
        let message = app.status_message().unwrap();
        assert!(message.starts_with("1 hunk rejected."), "{message}");
        assert!(message.contains("2 hunks refused"), "{message}");
        assert!(message.contains("a.txt"), "{message}");
    }

    #[test]
    fn rejecting_the_rest_leaves_an_open_file_unsaved_and_recreates_a_removed_one() {
        let (mut app, path, _project_dir, _state) = review_with_three_hunks();
        app.resolve_or_open_buffer(&path.to_string_lossy()).unwrap();
        app.press_keys("U");
        assert_eq!(
            app.status_message(),
            Some("3 hunks rejected. Unsaved changes in a.txt.")
        );
        assert!(fs::read_to_string(&path).unwrap().contains("new"));

        let (mut app, path, _project_dir, _state) =
            review_with_journal("a\nb\n", "a\nB\n", |_, _| {});
        fs::remove_file(&path).unwrap();
        app.press_keys("M-@ h");
        app.rebuild_review();
        app.press_keys("U");
        assert_eq!(fs::read_to_string(&path).unwrap(), "a\nb\n");
    }

    /// A deletion leaves no text to look for: `u` restores it by place,
    /// and refuses when a new diff doesn't show it there any more.
    #[test]
    fn rejecting_a_deletion_restores_it_and_is_refused_once_the_file_changed() {
        let before = "a\nb\nc\n";
        let (mut app, path, _project_dir, _state) =
            review_with_journal(before, "a\nc\n", |_, _| {});
        move_cursor_to_hunk(&mut app, 0);
        app.press_keys("u");
        assert_eq!(fs::read_to_string(&path).unwrap(), before);

        for keys in ["u", "U"] {
            let (mut app, path, _project_dir, _state) =
                review_with_journal(before, "a\nc\n", |_, _| {});
            move_cursor_to_hunk(&mut app, 0);
            fs::write(&path, "x\ny\na\nc\n").unwrap();
            app.press_keys(keys);
            assert_eq!(fs::read_to_string(&path).unwrap(), "x\ny\na\nc\n");
            assert!(app.status_message().unwrap().contains("refused"));
        }
    }

    #[test]
    fn rejecting_a_group_is_refused_when_one_of_its_hunks_changed() {
        let (mut app, path, _project_dir, _state) = review_with_a_replace_group();
        // Someone edits the second replaced line after the review was
        // built; the first one is still exactly what was left.
        fs::write(&path, "bar a\nm\nZZZ\nm\nbaz b\n").unwrap();
        move_cursor_to_hunk(&mut app, 0);
        app.handle_key(key(KeyCode::Char('u')));

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "bar a\nm\nZZZ\nm\nbaz b\n",
            "nothing in the group is restored"
        );
        assert!(app.status_message().unwrap().contains("refused"));
        let session = app.review.as_ref().unwrap();
        assert!(session.hunks.iter().all(|h| h.decision.is_none()));
    }

    #[test]
    fn hunk_navigation_stops_once_per_group() {
        let (mut app, _path, _project_dir, _state) = review_with_a_replace_group();
        let (group_header, ai_header) = {
            let session = app.review.as_ref().unwrap();
            (
                session.hunks[0].group.as_ref().unwrap().header_line,
                session.hunks[2].header_line,
            )
        };
        let line = |app: &App| app.document().cursor_position(app.cursor()).line;
        move_review_cursor_to_line(&mut app, 0);

        let mut stops = Vec::new();
        for _ in 0..3 {
            app.handle_key(key(KeyCode::Char('h')));
            app.handle_key(key(KeyCode::Char('k')));
            stops.push(line(&app));
        }
        assert_eq!(stops, vec![group_header, ai_header, group_header]);

        app.handle_key(key(KeyCode::Char('h')));
        app.handle_key(key(KeyCode::Char('l')));
        assert_eq!(line(&app), ai_header, "backward wraps to the last stop");

        // From inside the group (its second hunk), forward leaves it.
        let second = app.review.as_ref().unwrap().hunks[1].header_line;
        move_review_cursor_to_line(&mut app, second);
        app.handle_key(key(KeyCode::Char('h')));
        app.handle_key(key(KeyCode::Char('k')));
        assert_eq!(line(&app), ai_header);
    }

    #[test]
    fn an_ai_replace_through_the_tool_is_one_group_with_ai_authorship() {
        let project_dir = tempfile::tempdir().expect("temp dir");
        let state_home = tempfile::tempdir().expect("temp dir");
        let path = project_dir.path().join("a.txt");
        fs::write(&path, "foo 1\nkeep\nfoo 2\nkeep\nfoo 3\n").unwrap();
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        let mut registry = ae_commands::Registry::new();
        ae_commands::register_all(&mut registry);
        let journal = Journal::open(&history_dir).expect("journal");
        let mut workspace = ae_commands::Workspace::new(project_dir.path())
            .with_history_dir(history_dir.clone())
            .with_journal(journal);
        let mut ctx = ae_commands::CommandContext {
            workspace: &mut workspace,
            author: claude("s1"),
            approved_effects: [ae_commands::Effect::WriteFile].into_iter().collect(),
            warnings: Vec::new(),
        };
        let path_str = path.to_string_lossy().into_owned();
        registry
            .run(
                "replace",
                &mut ctx,
                serde_json::json!({ "path": path_str, "pattern": "foo", "replacement": "bar" }),
            )
            .expect("replace");
        drop(ctx);
        drop(workspace);

        app.press_keys("M-@ h");
        let session = app.review.as_ref().expect("review open");
        assert_eq!(session.hunks.len(), 3);
        assert!(
            session
                .hunks
                .windows(2)
                .all(|pair| pair[0].same_group(&pair[1])),
            "every match is in one group"
        );
        let group = session.hunks[0].group.as_ref().unwrap();
        assert_eq!(group.summary.author, claude("s1"));
        assert_eq!(group.summary.command.as_deref(), Some("replace"));
        let text = review_text(&app, project_dir.path());
        let header = text.lines().nth(group.header_line).unwrap().to_string();
        assert!(
            header.starts_with("replace 'foo' → 'bar' · 3 matches · AI (claude-code, session s1)"),
            "{header}"
        );
        insta::assert_snapshot!(text);
    }

    #[test]
    fn undoing_a_replace_shows_as_its_own_undo_group() {
        let project_dir = tempfile::tempdir().expect("temp dir");
        let state_home = tempfile::tempdir().expect("temp dir");
        let path = project_dir.path().join("a.txt");
        fs::write(&path, "foo a\nm\nfoo b\n").unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        open_replace(&mut app);
        type_str(&mut app, "foo");
        app.handle_key(key(KeyCode::Tab));
        type_str(&mut app, "bar");
        app.handle_key(key(KeyCode::Enter));
        app.flush_history();

        // An AI session starts here, with the replace in place...
        let key_path = history_key(app.document());
        ae_history::create_checkpoint(
            &history_dir,
            "AI session",
            claude("s2"),
            ae_history::now_unix(),
            true,
            &[(key_path, app.document().full_text().into_bytes())],
        )
        .expect("checkpoint");
        // ...and the user then undoes the replace.
        app.handle_key(key(KeyCode::Char('u')));
        app.flush_history();
        assert_eq!(text(&app), "foo a\nm\nfoo b\n");

        app.press_keys("M-@ h");
        let session = app.review.as_ref().expect("review open");
        assert_eq!(session.hunks.len(), 2);
        assert!(session.hunks[0].same_group(&session.hunks[1]));
        let group = session.hunks[0].group.as_ref().unwrap();
        assert_eq!(group.summary.command.as_deref(), Some("undo"));
        assert_eq!(group.summary.author, Author::User);
        let text = review_text(&app, project_dir.path());
        let header = text.lines().nth(group.header_line).unwrap().to_string();
        assert!(header.starts_with("undo · 2 changes · "), "{header}");
    }

    // ---- Multiple selections (docs/decisions/0018-multiple-selections.md) ----

    /// An app on a fresh file holding `content` — opened from disk, so
    /// the content is not an undo step.
    fn app_on_file(dir: &Path, content: &str) -> App {
        let path = dir.join("a.txt");
        fs::write(&path, content).unwrap();
        App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty)
    }

    fn heads(app: &App) -> Vec<usize> {
        app.cursors().ranges().iter().map(|r| r.position).collect()
    }

    fn press(app: &mut App, keys: &str) {
        for c in keys.chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
    }

    // --- docs/decisions/0018-multiple-selections.md §2, PR 2 ---

    /// Puts forward selections `from..to` on the active window, the last
    /// one primary.
    fn select_ranges(app: &mut App, ranges: &[(usize, usize)]) {
        let cursors = ranges
            .iter()
            .map(|&(from, to)| ae_text::Cursor {
                position: to,
                selection_anchor: Some(from),
            })
            .collect();
        *app.document_and_cursors_mut().1 =
            ae_text::Cursors::from_ranges(cursors, ranges.len() - 1);
    }

    fn selected_texts(app: &App) -> Vec<String> {
        let document = app.document();
        app.cursors()
            .ranges()
            .iter()
            .map(|range| {
                let (from, to) = document.selection_range(range).unwrap_or((0, 0));
                document.text_in(from, to)
            })
            .collect()
    }

    #[test]
    fn bar_f_selects_every_match_and_its_prompt_takes_the_keys() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "kk a\nb kk\nkk");
        press(&mut app, "|f");
        let prompt = app.replace_prompt.as_ref().expect("| f opens a prompt");
        assert_eq!(prompt.purpose, crate::replace::PromptPurpose::SelectMatches);
        // `k` re-arms the prefix; the prompt disarmed it, so it's typed.
        press(&mut app, "kk");
        assert_eq!(app.cursors().len(), 1);
        assert_eq!(preview_count(&app), 3);
        let (status, _) = app.replace_status().unwrap();
        assert_eq!(status, "3 selections");
        app.handle_key(key(KeyCode::Enter));
        assert!(app.replace_prompt.is_none());
        assert_eq!(selected_texts(&app), vec!["kk", "kk", "kk"]);
        assert_eq!(text(&app), "kk a\nb kk\nkk", "the text is untouched");
    }

    #[test]
    fn bar_f_reads_the_replace_option_keys_and_searches_only_the_selections() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "a1 b22\nc333 a4");
        select_ranges(&mut app, &[(0, 6), (12, 14)]);
        press(&mut app, "|f");
        app.handle_key(alt_key(KeyCode::Char('r')));
        assert!(app.replace_prompt.as_ref().unwrap().regex);
        type_str(&mut app, r"\d+");
        // "333" is outside both selections.
        assert_eq!(preview_count(&app), 3);
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(selected_texts(&app), vec!["1", "22", "4"]);
    }

    #[test]
    fn esc_from_a_pattern_prompt_puts_every_selection_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "foo bar baz");
        select_ranges(&mut app, &[(0, 3), (4, 7), (8, 11)]);
        let before = app.cursors().clone();
        press(&mut app, "|f");
        assert_eq!(app.cursors().len(), 1, "the prompt collapses while open");
        type_str(&mut app, "a");
        app.handle_key(key(KeyCode::Esc));
        assert!(app.replace_prompt.is_none());
        assert_eq!(app.cursors(), &before);
    }

    #[test]
    fn bar_enter_keeps_and_bar_u_removes_the_matching_selections() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "foo bar baz");
        select_ranges(&mut app, &[(0, 3), (4, 7), (8, 11)]);
        app.handle_key(key(KeyCode::Char('|')));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            app.replace_prompt.as_ref().unwrap().purpose,
            crate::replace::PromptPurpose::KeepMatching
        );
        type_str(&mut app, "ba");
        assert_eq!(app.replace_status().unwrap().0, "keeps 2 of 3");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(selected_texts(&app), vec!["bar", "baz"]);

        select_ranges(&mut app, &[(0, 3), (4, 7), (8, 11)]);
        app.press_keys("| U");
        type_str(&mut app, "ba");
        assert_eq!(app.replace_status().unwrap().0, "removes 2 of 3");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(selected_texts(&app), vec!["foo"]);
    }

    #[test]
    fn filtering_never_leaves_zero_selections_and_needs_some() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "foo bar");
        app.press_keys("| U");
        assert!(app.replace_prompt.is_none(), "no selections to filter");
        assert_eq!(
            app.status_message(),
            Some("There are no selections to work on.")
        );

        select_ranges(&mut app, &[(0, 3), (4, 7)]);
        app.press_keys("| U");
        type_str(&mut app, "o|a");
        app.handle_key(alt_key(KeyCode::Char('r')));
        assert_eq!(
            app.replace_status().unwrap().0,
            "No selection would be left."
        );
        app.handle_key(key(KeyCode::Enter));
        assert!(
            app.replace_prompt.is_some(),
            "refused: the prompt stays open"
        );
    }

    #[test]
    fn bar_a_selects_every_occurrence_of_the_word() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "x = x + xs; x");
        press(&mut app, "|a");
        assert_eq!(selected_texts(&app), vec!["x", "x", "x"]);
        assert_eq!(app.cursors().primary_index(), 0);
    }

    #[test]
    fn bar_slash_splits_each_selection_into_its_lines() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "ab\ncd\nef");
        select_ranges(&mut app, &[(0, 8)]);
        press(&mut app, "|/");
        assert_eq!(selected_texts(&app), vec!["ab", "cd", "ef"]);
    }

    #[test]
    fn past_ten_thousand_selections_a_command_is_refused_and_nothing_changes() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), &"x ".repeat(ae_text::MAX_SELECTIONS + 1));
        press(&mut app, "|a");
        assert_eq!(app.cursors().len(), 1);
        let message = app.status_message().unwrap().to_string();
        assert!(message.starts_with("More than"), "{message}");

        press(&mut app, "|f");
        type_str(&mut app, "x");
        let (status, tone) = app.replace_status().unwrap();
        assert!(status.starts_with("More than"), "{status}");
        assert_eq!(tone, crate::replace::ReplaceTone::Error);
        app.handle_key(key(KeyCode::Enter));
        assert!(app.replace_prompt.is_some());
        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.cursors().len(), 1);

        // Exactly at the cap, `| k` adds nothing more.
        let mut app = app_on_file(dir.path(), &"x\n".repeat(ae_text::MAX_SELECTIONS + 2));
        let cursors = (0..ae_text::MAX_SELECTIONS)
            .map(|line| ae_text::Cursor {
                position: line * 2,
                selection_anchor: None,
            })
            .collect();
        *app.document_and_cursors_mut().1 = ae_text::Cursors::from_ranges(cursors, 0);
        press(&mut app, "|k");
        assert_eq!(app.cursors().len(), ae_text::MAX_SELECTIONS);
        assert!(app.status_message().unwrap().starts_with("More than"));
    }

    #[test]
    fn space_r_over_several_selections_searches_each_on_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "abab ab");
        select_ranges(&mut app, &[(0, 2), (2, 4)]);
        app.handle_key(key(KeyCode::Char(' ')));
        app.handle_key(key(KeyCode::Char('r')));
        assert_eq!(
            app.replace_preview.as_ref().unwrap().scopes,
            Some(vec![(0, 2), (2, 4)])
        );
        // "ba" only exists across the edge between the two selections.
        type_str(&mut app, "ba");
        assert_eq!(preview_count(&app), 0);
        for _ in 0..2 {
            app.handle_key(key(KeyCode::Backspace));
        }
        type_str(&mut app, "ab");
        assert_eq!(preview_count(&app), 2, "the third ab is outside");
        app.handle_key(key(KeyCode::Tab));
        type_str(&mut app, "X");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(text(&app), "XX ab");
        assert_eq!(app.cursors().len(), 1);
    }

    #[test]
    fn three_cursors_type_together_and_one_undo_puts_all_three_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "ab\ncd\nef");
        press(&mut app, ";|kk");
        assert_eq!(heads(&app), vec![1, 4, 7]);
        // Enter isn't in the | prefix: it disarms it and enters Insert.
        type_text(&mut app, "X");
        assert_eq!(text(&app), "aXb\ncXd\neXf");
        assert_eq!(heads(&app), vec![2, 6, 10]);

        press(&mut app, "u");
        assert_eq!(text(&app), "ab\ncd\nef");
        assert_eq!(heads(&app), vec![1, 4, 7]);

        app.handle_key(key(KeyCode::Esc));
        assert_eq!(
            heads(&app),
            vec![7],
            "Esc keeps the primary, the last added"
        );
    }

    #[test]
    fn the_bar_prefix_adds_cursors_under_qwerty_abnt_too() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "ab\ncd\nef").unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::QwertyAbnt);
        // `ç` is qwerty `;` (move right); `|` reaches the keymap as is.
        press(&mut app, "ç|kk");
        assert_eq!(heads(&app), vec![1, 4, 7]);
        press(&mut app, "ç");
        assert_eq!(app.cursor().position, 1, "`| ç` rotates forward, wrapping");
    }

    /// The layout moves bindings, never text: what ABNT2 has in another
    /// place is typed as the terminal sent it, wherever text goes.
    #[test]
    fn every_text_field_takes_the_characters_sent_under_qwerty_abnt() {
        const TYPED: &str = "ç;:/?";
        let app = || {
            let (mut app, dir) = app_with_files(Layout::QwertyAbnt, &["a.txt"]);
            attached_full_history(&mut app, dir.path(), &dir.path().join("state"));
            (app, dir)
        };

        let (mut insert, _dir) = app();
        insert.press_keys("RET");
        type_str(&mut insert, TYPED);
        assert_eq!(insert.document().full_text(), format!("{TYPED}a.txt\n"));

        let (mut line, _dir) = app();
        line.press_keys(">");
        type_str(&mut line, TYPED);
        let typed = |app: &App| {
            app.command_line
                .as_ref()
                .unwrap()
                .typed()
                .unwrap()
                .to_string()
        };
        assert_eq!(typed(&line), TYPED);

        let (mut argument, _dir) = app();
        argument.press_keys(">");
        type_str(&mut argument, &format!("search {TYPED}"));
        assert_eq!(argument.active_arguments().unwrap().arg_input(), TYPED);

        let (mut search, _dir) = app();
        search.press_keys("SPC f");
        type_str(&mut search, TYPED);
        assert_eq!(search.prompt.as_ref().unwrap().input, TYPED);

        let (mut replace, _dir) = app();
        replace.press_keys("SPC r");
        type_str(&mut replace, TYPED);
        replace.press_keys("TAB");
        type_str(&mut replace, TYPED);
        let prompt = replace.replace_prompt.as_ref().unwrap();
        assert_eq!((&*prompt.search, &*prompt.replacement), (TYPED, TYPED));

        let (mut palette, _dir) = app();
        palette.press_keys("* SPC");
        type_str(&mut palette, TYPED);
        assert_eq!(palette.palette.as_ref().unwrap().query, TYPED);

        let (mut buffers, _dir) = app();
        buffers.press_keys("* b");
        type_str(&mut buffers, TYPED);
        assert_eq!(buffers.pick_list.as_ref().unwrap().query, TYPED);

        let (mut files, _dir) = app();
        files.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut files, TYPED);
        assert_eq!(files.file_selector.as_ref().unwrap().query, TYPED);

        let (mut checkpoints, _dir) = app();
        checkpoints.press_keys("RET x M-SPC @ n");
        type_str(&mut checkpoints, TYPED);
        assert_eq!(checkpoints.prompt.as_ref().unwrap().input, TYPED);
        checkpoints.press_keys("RET * @");
        type_str(&mut checkpoints, TYPED);
        assert_eq!(checkpoints.checkpoint_picker.as_ref().unwrap().query, TYPED);
    }

    #[test]
    fn moves_and_backspace_act_on_every_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "abc\nabc");
        press(&mut app, "|k");
        app.handle_key(key(KeyCode::Esc)); // disarms the prefix only
        assert_eq!(app.cursors().len(), 2);
        press(&mut app, ":"); // line end, both
        assert_eq!(heads(&app), vec![3, 7]);
        app.handle_key(key(KeyCode::Backspace));
        assert_eq!(text(&app), "ab\nab");
        assert_eq!(heads(&app), vec![2, 5]);
    }

    #[test]
    fn bar_tab_selects_the_word_then_adds_occurrences_and_esc_steps_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "foo bar foo food");
        app.press_keys("| TAB TAB");
        let selections: Vec<_> = app
            .cursors()
            .ranges()
            .iter()
            .map(|r| app.document().selection_range(r).unwrap())
            .collect();
        assert_eq!(selections, vec![(0, 3), (8, 11)], "whole words only");
        app.press_keys("TAB");
        assert_eq!(app.cursors().len(), 2);
        assert!(app.status_message().is_some(), "every occurrence is taken");

        app.handle_key(key(KeyCode::Esc)); // disarm
        app.handle_key(key(KeyCode::Esc)); // collapse, keeping the selection
        assert_eq!(app.cursors().len(), 1);
        assert_eq!(app.document().selection_range(app.cursor()), Some((8, 11)));
        app.handle_key(key(KeyCode::Esc)); // clear the selection
        assert_eq!(app.document().selection_range(app.cursor()), None);
    }

    #[test]
    fn deleting_several_selections_and_undoing_brings_them_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "foo bar foo");
        app.press_keys("| TAB TAB");
        app.handle_key(key(KeyCode::Esc));
        press(&mut app, "d");
        assert_eq!(text(&app), " bar ");
        press(&mut app, "u");
        assert_eq!(text(&app), "foo bar foo");
        assert_eq!(app.cursors().len(), 2);
        assert!(app.cursors().has_selection());
    }

    #[test]
    fn rotate_and_remove_the_primary() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "a\nb\nc");
        press(&mut app, "|kk");
        assert_eq!(app.cursor().position, 4);
        press(&mut app, ";");
        assert_eq!(app.cursor().position, 0, "wraps to the first");
        press(&mut app, "j");
        assert_eq!(app.cursor().position, 4);
        // `u` doesn't re-arm the prefix (it would be undo after
        // `| k k`), so each removal is its own `| u`.
        press(&mut app, "|u");
        assert_eq!(heads(&app), vec![0, 2]);
        press(&mut app, "|u|u");
        assert_eq!(app.cursors().len(), 1);
        assert!(app.status_message().is_some(), "only one left");
    }

    #[test]
    fn a_cursor_below_the_last_line_is_refused_with_a_message() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "a\nb");
        press(&mut app, "|kk");
        assert_eq!(app.cursors().len(), 2);
        assert!(app.status_message().is_some());
    }

    #[test]
    fn copy_keeps_one_part_per_selection_and_paste_spreads_them() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "one\ntwo\nsix");
        press(&mut app, "s:|kk");
        app.handle_key(key(KeyCode::Esc));
        press(&mut app, "c");
        assert_eq!(app.clipboard, "one\ntwo\nsix");
        press(&mut app, "y");
        app.apply_pending_paste();
        assert_eq!(text(&app), "oneone\ntwotwo\nsixsix");

        // Something else was copied since: every cursor gets all of it.
        app.clipboard = "Z".to_string();
        press(&mut app, "y");
        app.apply_pending_paste();
        assert_eq!(text(&app), "oneoneZ\ntwotwoZ\nsixsixZ");
    }

    #[test]
    fn a_multi_line_paste_with_one_cursor_is_one_undo_step() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "");
        app.clipboard = "hello\nworld".to_string();
        press(&mut app, "y");
        app.apply_pending_paste();
        assert_eq!(text(&app), "hello\nworld");
        press(&mut app, "u");
        assert_eq!(text(&app), "");
    }

    #[test]
    fn a_multi_cursor_session_is_one_journal_group_and_an_undo_is_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "ab\ncd\nef");
        attached_history(&mut app, dir.path());
        press(&mut app, ";|kk");
        type_text(&mut app, "XY");
        app.flush_history();
        let entries = journal_entries(dir.path());
        assert_eq!(entries.len(), 3, "typing merges per region: {entries:?}");
        assert!(entries.iter().all(|e| e.inserted == "XY"));
        let first_group = entries[0].group.clone().expect("a group");
        assert!(
            entries
                .iter()
                .all(|e| e.group.as_ref() == Some(&first_group))
        );

        press(&mut app, "u");
        type_text(&mut app, "Z");
        app.flush_history();
        let entries = journal_entries(dir.path());
        let undo: Vec<_> = entries.iter().filter(|e| e.command == "undo").collect();
        assert_eq!(undo.len(), 3);
        let undo_group = undo[0].group.clone().unwrap();
        assert_ne!(undo_group, first_group);
        let after: Vec<_> = entries.iter().filter(|e| e.inserted == "Z").collect();
        assert_eq!(after.len(), 3);
        let new_group = after[0].group.clone().unwrap();
        assert_ne!(new_group, first_group, "a new session group after the undo");
        assert_ne!(new_group, undo_group);
    }

    #[test]
    fn another_window_on_the_buffer_maps_through_a_multi_cursor_edit() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "ab\ncd\nef");
        let first = app.active_window;
        press(&mut app, ";|kk");
        app.handle_key(key(KeyCode::Esc));
        press(&mut app, "/;");
        let second = app.active_window;
        assert_ne!(first, second);
        assert_eq!(app.cursors().len(), 1, "a split takes only the primary");
        press(&mut app, "K");
        app.set_active_window(first);
        assert_eq!(app.cursors().len(), 3, "the old window kept its set");
        type_text(&mut app, "X");
        assert_eq!(
            app.windows.get(second).unwrap().cursors.primary().position,
            11
        );
    }

    #[test]
    fn a_multi_cursor_session_shows_as_one_review_block() {
        let project_dir = tempfile::tempdir().expect("temp dir");
        let state_home = tempfile::tempdir().expect("temp dir");
        let path = project_dir.path().join("a.txt");
        fs::write(&path, "x 1\nm\nx 2\nm\nx 3\n").unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());
        let key_path = history_key(app.document());
        ae_history::create_checkpoint(
            &history_dir,
            "before",
            claude("s1"),
            ae_history::now_unix(),
            true,
            &[(key_path, app.document().full_text().into_bytes())],
        )
        .expect("checkpoint");

        app.press_keys("| TAB TAB TAB");
        app.handle_key(key(KeyCode::Esc));
        press(&mut app, "d");
        type_text(&mut app, "y");
        app.handle_key(key(KeyCode::Esc));
        app.flush_history();
        assert_eq!(text(&app), "y 1\nm\ny 2\nm\ny 3\n");

        app.press_keys("M-@ h");
        let session = app.review.as_ref().expect("review open");
        assert_eq!(session.hunks.len(), 3);
        assert!(
            session
                .hunks
                .windows(2)
                .all(|pair| pair[0].same_group(&pair[1])),
            "every hunk is in the session's group"
        );
        let group = session.hunks[0].group.as_ref().unwrap();
        assert_eq!(group.summary.command, None, "delete, then insert");
        let text = review_text(&app, project_dir.path());
        let header = text.lines().nth(group.header_line).unwrap().to_string();
        assert!(
            header.starts_with("multi-cursor · 6 changes · "),
            "{header}"
        );
    }

    /// ADR 0018 §7: typing ten letters at `count` cursors in a Rust
    /// file, syntax-highlight sync included. Checks what the typing
    /// did and returns the time a keystroke took, which only the
    /// benchmark job asserts on (`bench_typing_at_many_cursors`).
    fn typing_at_cursors(count: usize) -> Duration {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.rs");
        fs::write(&path, "let value = 1;\n".repeat(count)).unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        let ranges: Vec<ae_text::Cursor> = (0..count)
            .map(|line| ae_text::Cursor {
                position: line * 15 + 4,
                selection_anchor: None,
            })
            .collect();
        let active = app.active_window;
        app.windows.get_mut(active).unwrap().cursors = ae_text::Cursors::from_ranges(ranges, 0);
        app.handle_key(key(KeyCode::Enter));
        let started = clock::now();
        for c in "abcdefghij".chars() {
            app.handle_key(key(KeyCode::Char(c)));
            app.sync_highlighters();
        }
        let per_key = clock::now().duration_since(started) / 10;
        assert_eq!(app.cursors().len(), count);
        assert!(
            app.document().full_text() == "let abcdefghijvalue = 1;\n".repeat(count),
            "each cursor typed on its own line"
        );
        per_key
    }

    #[test]
    fn typing_at_many_cursors_types_at_each() {
        typing_at_cursors(1_000);
    }

    /// The time limits of [`typing_at_cursors`], asserted in the
    /// benchmark job (ae-bench in .github/workflows/ci.yml), not in the
    /// suite, where a busy machine would fail them. Run with
    /// `cargo test --release -p ae --bin ae bench_ -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_typing_at_many_cursors() {
        for count in [1_000usize, 10_000] {
            let per_key = typing_at_cursors(count);
            eprintln!("BENCH typing at {count} cursors: {per_key:?} per keystroke");
            assert!(per_key < Duration::from_millis(100), "{per_key:?}");
        }
    }

    /// ADR 0018 §7: the commands that build selections from the text,
    /// each making 10,000 on a 10,000-line file — `| a`, `| f` (typing
    /// its pattern, with the live highlight and the status a render
    /// reads, then Enter), `| /` and `| Enter`. Checks each makes the
    /// most selections it may, and returns what each took, which only
    /// the benchmark job asserts on (`bench_selection_commands_at_the_cap`).
    fn selection_commands_at_the_cap() -> Vec<(&'static str, Duration)> {
        let count = ae_text::MAX_SELECTIONS;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.rs");
        fs::write(&path, "let value = 1;\n".repeat(count)).unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        let mut times = Vec::new();
        let mut time = |label: &'static str, app: &mut App, keys: &[KeyEvent]| {
            let started = clock::now();
            for &event in keys {
                app.handle_key(event);
                // What a render reads after each key.
                let _ = app.replace_status();
            }
            app.sync_highlighters();
            times.push((label, clock::now().duration_since(started)));
            assert_eq!(app.cursors().len(), count, "{label}");
        };
        // On "value": every occurrence.
        app.handle_key(key(KeyCode::Char(';')));
        for _ in 0..4 {
            app.handle_key(key(KeyCode::Char(';')));
        }
        time(
            "| a",
            &mut app,
            &[key(KeyCode::Char('|')), key(KeyCode::Char('a'))],
        );

        app.handle_key(key(KeyCode::Esc));
        app.handle_key(key(KeyCode::Esc));
        let keys: Vec<KeyEvent> = "|flet"
            .chars()
            .map(|c| key(KeyCode::Char(c)))
            .chain([key(KeyCode::Enter)])
            .collect();
        time("| f (typing \"let\", then Enter)", &mut app, &keys);

        let lines: Vec<ae_text::Cursor> = (0..count)
            .map(|line| ae_text::Cursor {
                position: line * 15 + 14,
                selection_anchor: Some(line * 15),
            })
            .collect();
        let active = app.active_window;
        app.windows.get_mut(active).unwrap().cursors = ae_text::Cursors::single(ae_text::Cursor {
            position: count * 15,
            selection_anchor: Some(0),
        });
        time(
            "| /",
            &mut app,
            &[key(KeyCode::Char('|')), key(KeyCode::Char('/'))],
        );

        app.windows.get_mut(active).unwrap().cursors = ae_text::Cursors::from_ranges(lines, 0);
        let keys: Vec<KeyEvent> = [key(KeyCode::Char('|')), key(KeyCode::Enter)]
            .into_iter()
            .chain("value".chars().map(|c| key(KeyCode::Char(c))))
            .chain([key(KeyCode::Enter)])
            .collect();
        time("| Enter (typing \"value\", then Enter)", &mut app, &keys);
        times
    }

    #[test]
    fn selection_commands_at_the_cap_make_the_most_selections() {
        selection_commands_at_the_cap();
    }

    /// The time limit of [`selection_commands_at_the_cap`], asserted in
    /// the benchmark job, as [`bench_typing_at_many_cursors`]'s.
    #[test]
    #[ignore]
    fn bench_selection_commands_at_the_cap() {
        for (label, elapsed) in selection_commands_at_the_cap() {
            eprintln!(
                "BENCH {label}: {elapsed:?} ({} selections)",
                ae_text::MAX_SELECTIONS
            );
            assert!(elapsed < Duration::from_millis(500), "{label}: {elapsed:?}");
        }
    }

    // ---- The close prefix (docs/decisions/0015-windows.md, close-prefix amendment) ----

    /// Three windows on an 80×24 area: `left` full height, `top_right`
    /// and `bottom_right` stacked; `bottom_right` is active. Labels:
    /// 1 = left, 2 = top_right, 3 = bottom_right.
    fn three_windows() -> (
        App,
        crate::window::WindowId,
        crate::window::WindowId,
        crate::window::WindowId,
    ) {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        let left = app.active_window;
        press(&mut app, "/;");
        let top_right = app.active_window;
        press(&mut app, "/k");
        let bottom_right = app.active_window;
        (app, left, top_right, bottom_right)
    }

    fn hash_q(app: &mut App, then: char) {
        app.press_keys("# q");
        app.handle_key(key(KeyCode::Char(then)));
    }

    #[test]
    fn each_direction_after_hash_q_closes_that_neighbour_and_keeps_focus() {
        // (split key, focus the first window back, close key)
        for (split, back_to_first, close) in [
            (';', false, 'j'),
            (';', true, ';'),
            ('k', true, 'k'),
            ('k', false, 'l'),
        ] {
            let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
            app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
            let first = app.active_window;
            app.handle_key(key(KeyCode::Char('/')));
            app.handle_key(key(KeyCode::Char(split)));
            let second = app.active_window;
            let (keep, gone) = if back_to_first {
                app.set_active_window(first);
                (first, second)
            } else {
                (second, first)
            };
            hash_q(&mut app, close);
            assert_eq!(app.windows.len(), 1, "split {split}, close {close}");
            assert!(app.windows.get(gone).is_none());
            assert_eq!(app.active_window, keep, "focus stays where it was");
        }
    }

    #[test]
    fn hash_q_towards_nothing_shows_a_message_and_leaves_the_prefix() {
        let (mut app, ..) = three_windows();
        hash_q(&mut app, 'k');
        assert_eq!(app.windows.len(), 3);
        let expected = tr!(app.catalog, "window-close-no-window");
        assert_eq!(app.status_message(), Some(expected.as_str()));
        assert!(!app.modal.pending_window_labels());
    }

    #[test]
    fn hash_q_and_a_number_closes_that_window() {
        let (mut app, left, top_right, bottom_right) = three_windows();
        let numbers: Vec<_> = app.window_label_order().iter().map(|(id, _)| *id).collect();
        assert_eq!(numbers, vec![left, top_right, bottom_right]);

        hash_q(&mut app, '2');
        assert!(app.windows.get(top_right).is_none());
        assert_eq!(app.active_window, bottom_right);

        // A number past the last window: a message, nothing closed.
        hash_q(&mut app, '7');
        assert_eq!(app.windows.len(), 2);
        assert!(app.status_message().is_some());
    }

    #[test]
    fn hash_q_and_the_active_windows_own_number_closes_it_like_hash_q_q() {
        let (mut app, left, _, bottom_right) = three_windows();
        app.press_keys("# RET"); // zoom
        assert_eq!(app.zoomed, Some(bottom_right));
        hash_q(&mut app, '3');
        assert!(app.windows.get(bottom_right).is_none());
        assert_eq!(app.windows.len(), 2);
        assert_ne!(app.active_window, bottom_right);
        assert_eq!(app.zoomed, None, "closing the zoomed window unzooms");
        hash_q(&mut app, '1');
        assert!(app.windows.get(left).is_none());
    }

    #[test]
    fn closing_another_window_while_zoomed_unzooms() {
        let (mut app, left, _, bottom_right) = three_windows();
        app.press_keys("# RET");
        hash_q(&mut app, '1');
        assert!(app.windows.get(left).is_none());
        assert_eq!(app.active_window, bottom_right);
        assert_eq!(app.zoomed, None);
    }

    #[test]
    fn hash_q_never_closes_the_last_window() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        hash_q(&mut app, '1');
        assert_eq!(app.windows.len(), 1);
        let expected = tr!(app.catalog, "window-close-only-window");
        assert_eq!(app.status_message(), Some(expected.as_str()));
    }

    #[test]
    fn any_other_key_after_hash_q_cancels_and_closes_nothing() {
        let (mut app, ..) = three_windows();
        app.press_keys("# q");
        assert!(app.modal.pending_window_labels());
        app.handle_key(key(KeyCode::Char('x')));
        assert!(!app.modal.pending_window_labels());
        assert_eq!(app.windows.len(), 3);
        assert_eq!(text(&app), "", "the key did not run either");
        app.press_keys("# q");
        app.handle_key(key(KeyCode::Esc));
        assert!(!app.modal.pending_window_labels());
        assert_eq!(app.windows.len(), 3);
    }

    #[test]
    fn closing_the_review_window_through_hash_q_ends_the_session() {
        let (mut app, code_window, _path, _project_dir, _state_home) = app_with_review_open();
        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        let review_window = app.review.as_ref().unwrap().window_id;
        app.set_active_window(code_window);
        let review_number = app
            .window_label_order()
            .iter()
            .position(|(id, _)| *id == review_window)
            .unwrap()
            + 1;
        hash_q(
            &mut app,
            char::from_digit(review_number as u32, 10).unwrap(),
        );
        assert_eq!(app.windows.len(), 1);
        assert_eq!(app.active_window, code_window);
        assert!(app.review.is_none(), "the review session ended");
        assert_eq!(app.modal.state(), ModalState::Visual);
    }

    #[test]
    fn a_restore_failure_from_the_history_renders_through_the_catalog() {
        let (portuguese, _) = ae_translations::Catalog::load("pt-BR", None);
        let failure = ae_history::RestoreFailure::from(io::Error::new(
            io::ErrorKind::InvalidInput,
            ae_history::HistoryError::NoFileNameToTrash,
        ));
        let message = restore_summary_message(
            &portuguese,
            "cp1",
            &[],
            &[],
            &[],
            &[("/p/x".to_string(), failure)],
        );
        assert!(message.contains("lixeira"), "{message}");
        assert!(!message.contains("trash"), "{message}");
        // Any other io error keeps the OS's words.
        let other = io::Error::other("disk full");
        assert_eq!(error_text(&portuguese, &other), "disk full");
    }

    // --- Start screen (docs/keys.md, "Start screen") ---

    #[test]
    fn enter_on_intro_starts_a_new_text_in_insert() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.start_on_intro();
        let intro = app.active_window;
        assert_eq!(app.buffer_display_name_for_window(intro), "*intro*");
        assert!(app.shows_intro(intro));

        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.modal.state(), ModalState::Insert);
        assert_eq!(app.buffer_display_name_for_window(intro), "[no name]");
        app.handle_key(key(KeyCode::Char('a')));
        assert_eq!(text(&app), "a");
        assert_eq!(app.buffers.len(), 2, "*intro* stays open behind it");
    }

    #[test]
    fn a_paste_on_intro_starts_a_new_text_with_it() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.start_on_intro();
        app.handle_paste("hello".to_string());
        assert!(!app.shows_intro(app.active_window));
        assert_eq!(text(&app), "hello");
    }

    #[test]
    fn the_live_line_counts_unreviewed_ai_hunks() {
        let project_dir = tempfile::tempdir().expect("temp dir");
        let state_home = tempfile::tempdir().expect("temp dir");
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project_dir.path(), state_home.path());

        app.show_start_screen();
        assert_eq!(
            app.start_screen.as_ref().unwrap().pending,
            None,
            "no AI session yet, no live line"
        );

        // Two separate changes in one file: two hunks.
        let (path, _) = ai_checkpoint_and_disk(
            &history_dir,
            project_dir.path(),
            "a.txt",
            "one\ntwo\nthree\nfour\nfive\n",
            "one\nTWO\nthree\nfour\nFIVE\n",
            "s1",
            100,
        );

        app.show_start_screen();
        assert_eq!(
            app.start_screen.as_ref().unwrap().pending,
            Some(crate::start_screen::PendingReview {
                agent: "claude-code".to_string(),
                hunks: 2,
                by_agent: 0,
            }),
            "nothing in the journal says who changed the file"
        );

        // The journal has the agent making the first change only.
        {
            let mut guard = app.history.lock().unwrap();
            let journal = guard.as_mut().expect("journal attached");
            let file = path.to_string_lossy().into_owned();
            journal
                .record(101, claude("s1"), "edit", file, 4, 7, "two", "TWO")
                .unwrap();
            journal.flush(101).unwrap();
        }
        app.show_start_screen();
        let pending = app.start_screen.as_ref().unwrap().pending.clone().unwrap();
        assert_eq!((pending.hunks, pending.by_agent), (2, 1));
    }

    #[test]
    fn sponsor_on_the_command_line_opens_the_support_page() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "sponsor");
        app.handle_key(key(KeyCode::Enter));

        assert!(app.command_line.is_none());
        let window = app.active_window;
        assert_eq!(app.buffer_display_name_for_window(window), "*sponsor*");
        assert!(app.buffer_read_only_for_window(window));
        let page = text(&app);
        assert!(page.starts_with("How to support ae"), "{page}");
        assert!(page.contains(crate::sponsor::REPOSITORY_URL), "{page}");
        assert!(page.contains("Sponsorship is coming soon"), "{page}");

        // Nothing to save on a read-only page: quitting doesn't ask.
        app.handle_key(ctrl_key(KeyCode::Char('q')));
        assert!(app.should_quit);
        app.should_quit = false;

        // Running it again goes back to the same page, not a second one.
        let buffers = app.buffers.len();
        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "sponsor");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.buffers.len(), buffers);
    }

    #[test]
    fn intro_switches_to_the_intro_buffer_creating_it_if_closed() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("notes.txt");
        fs::write(&path, "some text\n").unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        assert!(!app.shows_intro(app.active_window));

        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "intro");
        app.handle_key(key(KeyCode::Enter));
        assert!(app.shows_intro(app.active_window));
        assert_eq!(app.buffers.len(), 2, "the file stays open");

        // Back to the file, then >intro again: the same *intro*.
        app.handle_key(alt_key(KeyCode::Char('b')));
        assert!(!app.shows_intro(app.active_window));
        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "intro");
        app.handle_key(key(KeyCode::Enter));
        assert!(app.shows_intro(app.active_window));
        assert_eq!(app.buffers.len(), 2);
    }

    #[test]
    fn closing_the_last_real_buffer_brings_intro_back() {
        let dir = tempfile::tempdir().expect("temp dir");
        let a = dir.path().join("a.txt");
        let b = dir.path().join("b.txt");
        fs::write(&a, "a\n").unwrap();
        fs::write(&b, "b\n").unwrap();
        let mut app = App::with_layout(Document::open(&a).unwrap(), Layout::Qwerty);
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, b.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.buffers.len(), 2);

        app.run_command("close-buffer");
        assert!(
            !app.shows_intro(app.active_window),
            "a real buffer is still open"
        );
        assert_eq!(app.document().path(), Some(a.as_path()));

        app.run_command("close-buffer");
        assert_eq!(app.buffers.len(), 1);
        assert!(app.shows_intro(app.active_window));
        assert!(app.start_screen.is_some());
    }

    #[test]
    fn closing_the_last_buffer_respects_the_start_screen_option() {
        let dir = tempfile::tempdir().expect("temp dir");
        let a = dir.path().join("a.txt");
        fs::write(&a, "a\n").unwrap();
        let mut app = App::with_layout(Document::open(&a).unwrap(), Layout::Qwerty);
        app.attach_config(
            ae_config::Config {
                start_screen: false,
                ..ae_config::Config::default()
            },
            None,
            None,
        );
        app.run_command("close-buffer");
        assert!(!app.shows_intro(app.active_window));
        assert_eq!(
            app.buffer_display_name_for_window(app.active_window),
            "[no name]"
        );
    }

    #[test]
    fn a_read_only_buffer_refuses_edits() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "sponsor");
        app.handle_key(key(KeyCode::Enter));
        let page = text(&app);

        type_text(&mut app, "typed");
        app.handle_paste("pasted".to_string());
        app.handle_key(key(KeyCode::Char('u')));
        assert_eq!(text(&app), page);
    }

    // --- Buffers, Emacs-style (docs/keys.md §5.8) ---

    /// An app with `names` opened as files, in order, from a fresh
    /// [no name] buffer — the last one active.
    fn app_with_files(layout: Layout, names: &[&str]) -> (App, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut app = App::with_layout(Document::empty(), layout);
        for name in names {
            let path = dir.path().join(name);
            fs::write(&path, format!("{name}\n")).unwrap();
            app.handle_key(ctrl_key(KeyCode::Char('o')));
            type_str(&mut app, path.to_str().unwrap());
            app.handle_key(key(KeyCode::Enter));
        }
        (app, dir)
    }

    fn active_name(app: &App) -> String {
        let name = app.buffer_display_name_for_window(app.active_window);
        name.rsplit('/').next().unwrap_or(&name).to_string()
    }

    #[test]
    fn alt_b_toggles_between_the_last_two_buffers() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            let (mut app, _dir) = app_with_files(layout, &["a.txt", "b.txt", "c.txt"]);
            assert_eq!(active_name(&app), "c.txt");
            app.handle_key(alt_key(KeyCode::Char('b')));
            assert_eq!(active_name(&app), "b.txt", "{layout:?}");
            app.handle_key(alt_key(KeyCode::Char('b')));
            assert_eq!(
                active_name(&app),
                "c.txt",
                "{layout:?}: press again to go back"
            );
            app.handle_key(alt_key(KeyCode::Char('b')));
            assert_eq!(active_name(&app), "b.txt", "{layout:?}");
        }
    }

    #[test]
    fn alt_b_with_no_previous_buffer_only_says_so() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.handle_key(alt_key(KeyCode::Char('b')));
        assert_eq!(
            app.status_message(),
            Some("No previous buffer in this window.")
        );
        assert_eq!(app.buffers.len(), 1);
    }

    #[test]
    fn each_window_remembers_its_own_previous_buffer() {
        let (mut app, _dir) = app_with_files(Layout::Qwerty, &["a.txt", "b.txt"]);
        // Left window: a.txt, then b.txt (previous: a.txt).
        let left = app.active_window;
        app.handle_key(key(KeyCode::Char('/')));
        app.handle_key(key(KeyCode::Char(';'))); // split right, focus the new window
        let right = app.active_window;
        assert_eq!(active_name(&app), "b.txt");
        // The new window has no history of its own yet.
        app.handle_key(alt_key(KeyCode::Char('b')));
        assert_eq!(active_name(&app), "b.txt");
        // Give it one: open c.txt there, Alt+b goes back to b.txt.
        let c = _dir.path().join("c.txt");
        fs::write(&c, "c\n").unwrap();
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, c.to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(alt_key(KeyCode::Char('b')));
        assert_eq!(active_name(&app), "b.txt");

        // The left window still goes back to a.txt, its own previous.
        app.set_active_window(left);
        assert_ne!(app.active_window, right);
        app.handle_key(alt_key(KeyCode::Char('b')));
        assert_eq!(active_name(&app), "a.txt");
    }

    fn list_names(app: &App) -> Vec<String> {
        app.pick_list
            .as_ref()
            .expect("a list open")
            .visible_items()
            .map(|item| item.name.rsplit('/').next().unwrap().to_string())
            .collect()
    }

    #[test]
    fn star_b_lists_buffers_most_recently_used_first_and_switches() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            let (mut app, _dir) = app_with_files(layout, &["a.txt", "b.txt", "c.txt"]);
            app.handle_key(alt_key(KeyCode::Char('b'))); // b.txt, then...
            app.handle_key(alt_key(KeyCode::Char('b'))); // ...back to c.txt
            app.press_keys("* b");
            assert_eq!(
                list_names(&app),
                vec!["c.txt", "b.txt", "a.txt", "[no name]"],
                "{layout:?}"
            );
            // The selection starts on the buffer used just before.
            let list = app.pick_list.as_ref().unwrap();
            assert_eq!(
                list.selected_item().unwrap().name.rsplit('/').next(),
                Some("b.txt")
            );

            // Typing filters; Enter switches the window.
            type_str(&mut app, "a.t");
            let names = list_names(&app);
            assert_eq!(names[0], "a.txt", "{layout:?}: best match first");
            assert!(!names.contains(&"[no name]".to_string()), "{names:?}");
            app.handle_key(key(KeyCode::Enter));
            assert!(app.pick_list.is_none());
            assert_eq!(active_name(&app), "a.txt");
        }
    }

    #[test]
    fn the_buffer_list_completes_with_tab_and_cancels_with_esc() {
        let (mut app, _dir) = app_with_files(Layout::Qwerty, &["alpha.txt", "beta.txt"]);
        app.press_keys("* b");
        type_str(&mut app, "alp");
        app.handle_key(key(KeyCode::Tab));
        let query = app.pick_list.as_ref().unwrap().query.clone();
        assert!(query.ends_with("alpha.txt"), "{query}");

        app.handle_key(key(KeyCode::Esc));
        assert!(app.pick_list.is_none());
        assert_eq!(active_name(&app), "beta.txt");
    }

    #[test]
    fn the_buffer_list_tells_the_keys_to_the_buffers_on_screen() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            let (mut app, _dir) = app_with_files(layout, &["a.txt", "b.txt"]);
            app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 120, 40));
            let keys = |app: &mut App| -> Vec<(String, Option<String>)> {
                app.press_keys("* b");
                let list = app.pick_list.take().unwrap();
                let short = |name: &str| name.rsplit('/').next().unwrap().to_string();
                list.visible_items()
                    .map(|item| (short(&item.name), item.key.clone()))
                    .collect()
            };
            assert!(
                keys(&mut app).iter().all(|(_, key)| key.is_none()),
                "nowhere else to go with one window"
            );

            app.run_command("split-right");
            app.run_command("split-right");
            app.press_keys("* b RET"); // a.txt in the third
            let got = keys(&mut app);
            let find = |name: &str| got.iter().find(|(n, _)| n == name).unwrap().1.clone();
            assert_eq!(find("a.txt").as_deref(), Some("# 3"), "{layout:?}");
            assert_eq!(find("b.txt").as_deref(), Some("# 1 # 2"));
            assert_eq!(find("[no name]"), None);

            // They are the numbers `#` goes by.
            app.press_keys("# 1");
            assert_eq!(active_name(&app), "b.txt");
        }
    }

    #[test]
    fn the_buffer_list_marks_unsaved_and_special_buffers() {
        let (mut app, _dir) = app_with_files(Layout::Qwerty, &["a.txt"]);
        type_text(&mut app, "edit ");
        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "intro");
        app.handle_key(key(KeyCode::Enter));
        app.press_keys("* b");

        let entries: Vec<_> = app
            .pick_list
            .as_ref()
            .unwrap()
            .visible_items()
            .cloned()
            .collect();
        let intro = entries
            .iter()
            .find(|e| e.name == "*intro*")
            .expect("*intro* listed");
        assert!(intro.special && !intro.modified);
        let a = entries.iter().find(|e| e.name.ends_with("a.txt")).unwrap();
        assert!(a.modified && !a.special);
    }

    #[test]
    fn switching_to_intro_from_the_list_shows_the_start_screen() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.start_on_intro();
        app.handle_key(key(KeyCode::Enter)); // a new text...
        app.handle_key(alt_key(KeyCode::Char(' '))); // ...back to Visual
        assert!(!app.shows_intro(app.active_window));

        app.press_keys("* b");
        type_str(&mut app, "intro");
        app.handle_key(key(KeyCode::Enter));
        assert!(app.shows_intro(app.active_window));
        assert!(app.start_screen.is_some());
    }

    #[test]
    fn special_buffers_are_named_with_stars() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.say(Said::Done, "hello");
        app.press_keys("* >");
        assert!(app.overlay.is_none(), "message history is a buffer now");
        assert_eq!(active_name(&app), "*messages*");
        assert!(app.buffer_read_only_for_window(app.active_window));
        assert!(text(&app).contains("hello"));

        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "sponsor");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(active_name(&app), "*sponsor*");

        app.handle_key(key(KeyCode::Char('>')));
        type_str(&mut app, "intro");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(active_name(&app), "*intro*");
    }

    #[test]
    fn ctrl_b_does_nothing_now() {
        let (mut app, _dir) = app_with_files(Layout::Qwerty, &["a.txt"]);
        app.handle_key(ctrl_key(KeyCode::Char('b')));
        assert!(app.pick_list.is_none());
        assert!(app.prompt.is_none());
        assert_eq!(active_name(&app), "a.txt");
    }

    #[test]
    fn the_palette_shows_the_new_buffer_keys() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            let app = App::with_layout(Document::empty(), layout);
            let catalog = app.modal.command_catalog(app.catalog());
            let keys = |name: &str| {
                let entry = catalog.iter().find(|e| e.name == name).unwrap();
                (entry.keys.clone(), entry.ctrl)
            };
            assert_eq!(keys("switch-buffer"), (vec![Key::alt_char('b')], false));
            assert_eq!(
                keys("list-buffers"),
                (vec![Key::char('*'), Key::char('b')], false)
            );
        }
    }

    /// The nine history commands, with the key and the system command
    /// each runs.
    const TIME_KEYS: [(&str, SystemAction, &str); 9] = [
        ("@ n", SystemAction::CheckpointNew, "checkpoint-new"),
        ("* @", SystemAction::ListCheckpoints, "list-checkpoints"),
        ("@ =", SystemAction::CheckpointDiff, "checkpoint-diff"),
        ("@ r", SystemAction::CheckpointRestore, "checkpoint-restore"),
        ("@ -", SystemAction::CheckpointBlame, "checkpoint-blame"),
        ("* >", SystemAction::ListMessages, "list-messages"),
        ("@ h", SystemAction::ReviewOpen, "review-open"),
        ("* h", SystemAction::ListHunks, "list-hunks"),
        ("@ z", SystemAction::HistoryDelete, "history-delete"),
    ];

    /// What a history command visibly changes: the prompt, the overlay,
    /// the review picker, the echo area, the buffer shown, the review,
    /// the modal state.
    fn time_effect(app: &App) -> String {
        format!(
            "prompt={:?} overlay={} picker={} status={:?} buffer={} review={} state={:?}",
            app.prompt.as_ref().map(|prompt| prompt.kind),
            app.overlay.is_some(),
            app.checkpoint_picker.is_some(),
            app.status_message,
            active_name(app),
            app.review.is_some(),
            app.modal.state(),
        )
    }

    /// An app on a project with history and one saved checkpoint, so
    /// every history command has something to show.
    fn app_with_history(layout: Layout, project: &Path, state_home: &Path) -> App {
        let mut app = App::with_layout(Document::empty(), layout);
        attached_full_history(&mut app, project, state_home);
        app.handle_key(ctrl_key(KeyCode::Char('o')));
        type_str(&mut app, project.join("notes.txt").to_str().unwrap());
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "hello");
        app.handle_key(ctrl_key(KeyCode::Char('s')));
        app.dispatch_system_action(SystemAction::CheckpointNew);
        type_str(&mut app, "first");
        app.handle_key(key(KeyCode::Enter));
        app.status_message = None;
        app
    }

    /// Each history key runs its command, from Visual, on both layouts:
    /// pressing it leaves the app exactly as running the system
    /// command directly does, and visibly different from before.
    #[test]
    fn each_time_key_runs_its_command_in_both_layouts() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            for (time_key, action, _) in TIME_KEYS {
                let project = tempfile::tempdir().unwrap();
                let state_home = tempfile::tempdir().unwrap();

                let mut by_key = app_with_history(layout, project.path(), state_home.path());
                assert_eq!(by_key.modal.state(), ModalState::Visual);
                let before = time_effect(&by_key);
                by_key.press_keys(time_key);

                let twin_project = tempfile::tempdir().unwrap();
                let twin_state_home = tempfile::tempdir().unwrap();
                let mut direct =
                    app_with_history(layout, twin_project.path(), twin_state_home.path());
                direct.dispatch_system_action(action);

                let after = time_effect(&by_key);
                assert_eq!(after, time_effect(&direct), "{layout:?}: {time_key}");
                assert_ne!(after, before, "{layout:?}: {time_key} did nothing");
                assert_eq!(text(&by_key), text(&direct), "{layout:?}: {time_key}");
            }
        }
    }

    #[test]
    fn alt_at_opens_the_time_prefix_from_insert() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            let project = tempfile::tempdir().unwrap();
            let state_home = tempfile::tempdir().unwrap();
            let mut app = app_with_history(layout, project.path(), state_home.path());
            app.handle_key(key(KeyCode::Enter));
            assert_eq!(app.modal.state(), ModalState::Insert);

            // A bare "@" in Insert is text.
            app.handle_key(key(KeyCode::Char('@')));
            assert!(text(&app).contains('@'), "{layout:?}");
            assert!(app.prompt.is_none());

            app.handle_key(alt_key(KeyCode::Char('@')));
            assert!(app.modal.pending_hint(app.catalog()).is_some());
            app.handle_key(key(KeyCode::Char('n')));
            assert_eq!(
                app.prompt.as_ref().map(|prompt| prompt.kind),
                Some(PromptKind::CheckpointName),
                "{layout:?}"
            );
            assert_eq!(app.modal.state(), ModalState::Insert, "{layout:?}");
        }
    }

    #[test]
    fn the_checkpoint_list_filters_moves_and_previews() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let mut app = app_with_history(Layout::Qwerty, project.path(), state_home.path());
        app.dispatch_system_action(SystemAction::CheckpointNew);
        type_str(&mut app, "second");
        app.handle_key(key(KeyCode::Enter));

        app.press_keys("* @");
        let picker = app.checkpoint_picker.as_ref().unwrap();
        assert_eq!(picker.len(), 2);
        assert!(picker.preview.is_some(), "the newest is previewed");

        app.press_keys("<down>");
        let picker = app.checkpoint_picker.as_ref().unwrap();
        assert_eq!(picker.selected, 1);
        assert_eq!(
            picker.preview.as_ref().map(|p| &p.checkpoint),
            picker.selected_checkpoint().map(|c| &c.id),
            "the preview follows the selection"
        );

        type_str(&mut app, "first");
        let picker = app.checkpoint_picker.as_ref().unwrap();
        assert_eq!(picker.len(), 1, "typing filters");
        let label = checkpoint_label(&app.catalog, picker.checkpoint(0).unwrap(), picker.all());
        assert!(label.contains("first"), "{label}");
    }

    #[test]
    fn enter_in_the_checkpoint_list_compares_it_with_now() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let mut app = app_with_history(Layout::Qwerty, project.path(), state_home.path());
        type_text(&mut app, " world");

        app.press_keys("* @ RET");
        assert!(app.checkpoint_picker.is_none());
        let overlay = app.overlay.as_ref().expect("the comparison opens");
        assert!(overlay.title.contains("first"), "{}", overlay.title);
        assert!(
            overlay.texts().contains(&"-hello".to_string()),
            "{:?}",
            overlay.lines
        );
        assert!(
            overlay.texts().contains(&"+hello world".to_string()),
            "{:?}",
            overlay.lines
        );
        assert_eq!(text(&app), "hello world", "comparing changes nothing");
    }

    #[test]
    fn alt_enter_in_the_checkpoint_list_restores_it_and_undo_brings_the_edit_back() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let mut app = app_with_history(Layout::Qwerty, project.path(), state_home.path());
        type_text(&mut app, " world");

        app.press_keys("* @");
        app.handle_key(alt_key(KeyCode::Enter));
        let asked = app.status_message().expect("unsaved changes: asks first");
        assert!(asked.contains("alt+enter again"), "{asked}");
        assert!(app.checkpoint_picker.is_some(), "the list stays open");
        assert_eq!(text(&app), "hello world");

        app.handle_key(alt_key(KeyCode::Enter));
        assert!(app.checkpoint_picker.is_none());
        assert_eq!(text(&app), "hello");

        app.press_keys("u");
        assert_eq!(text(&app), "hello world", "restoring is in the history");
    }

    #[test]
    fn the_confirmations_name_the_keys_the_keymap_has() {
        let message = |keymap: &str, command: &str| {
            let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
            let keymap = ae_keys::Keymap::from_toml_str(keymap).expect("valid keymap");
            app.modal.set_keymap(keymap);
            type_text(&mut app, "abc");
            app.run_command(command);
            app.status_message().expect("asks first").to_string()
        };
        let quit = message(zigen::KEYMAP, "quit");
        assert!(quit.contains("ctrl+q again"), "{quit}");
        assert!(quit.contains("ctrl+s saves"), "{quit}");
        let reload = message(zigen::KEYMAP, "reload-buffer");
        assert!(reload.contains("ctrl+r again"), "{reload}");
        // No key by default: the command line runs it.
        let close = message(zigen::KEYMAP, "close-buffer");
        assert!(close.contains(">close-buffer again"), "{close}");

        let remapped = zigen::KEYMAP.replace("q = \"quit\"", "e = \"quit\"");
        let quit = message(&remapped, "quit");
        assert!(quit.contains("ctrl+e again"), "{quit}");
    }

    #[test]
    fn typing_close_buffer_twice_closes_an_unsaved_buffer() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "abc");
        for left in ["abc", ""] {
            press(&mut app, ">close-buffer");
            app.handle_key(key(KeyCode::Enter));
            assert_eq!(text(&app), left);
        }
    }

    #[test]
    fn ctrl_enter_saves_from_insert_without_typing() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_on_file(dir.path(), "");
        app.press_keys("RET h i");
        app.handle_key(ctrl_key(KeyCode::Enter));
        assert_eq!(app.modal.state(), ModalState::Insert);
        let path = app.document().path().unwrap().to_path_buf();
        assert_eq!(fs::read_to_string(path).unwrap(), "hi");
    }

    #[test]
    fn ctrl_t_does_nothing_now() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let mut app = app_with_history(Layout::Qwerty, project.path(), state_home.path());
        let before = time_effect(&app);
        app.handle_key(ctrl_key(KeyCode::Char('t')));
        assert_eq!(time_effect(&app), before);
        assert!(app.modal.pending_hint(app.catalog()).is_none());
    }

    #[test]
    fn the_palette_shows_the_time_keys() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            let app = App::with_layout(Document::empty(), layout);
            let catalog = app.modal.command_catalog(app.catalog());
            for (time_key, action, name) in TIME_KEYS {
                let entry = catalog.iter().find(|entry| entry.name == name).unwrap();
                assert_eq!(
                    entry.keys,
                    time_key
                        .split_whitespace()
                        .map(|key| key.parse().unwrap())
                        .collect::<Vec<Key>>(),
                    "{layout:?}: {}",
                    entry.name
                );
                assert!(!entry.ctrl, "{}", entry.name);
                assert_eq!(
                    entry.destructive,
                    action == SystemAction::HistoryDelete,
                    "{}",
                    entry.name
                );
            }
        }
    }

    fn manifest(
        id: &str,
        name: &str,
        author: Author,
        automatic: bool,
        before_restoring: Option<&str>,
    ) -> CheckpointManifest {
        CheckpointManifest {
            id: id.to_string(),
            name: name.to_string(),
            created_at: 100,
            author,
            automatic,
            before_restoring: before_restoring.map(str::to_string),
            also_before: Vec::new(),
            files: Vec::new(),
        }
    }

    /// An automatic checkpoint's stored name is text in the language of
    /// the day it was made: the label comes from the manifest and the
    /// catalog instead, with no second timestamp. A named one keeps its
    /// name.
    #[test]
    fn automatic_checkpoints_are_labelled_in_the_interface_language() {
        let claude = || Author::Ai {
            agent: "claude-code".to_string(),
            session: "s1".to_string(),
        };
        let all = [
            manifest(
                "1",
                "antes da sessão de claude-code (2026-12-14 20:19:41)",
                claude(),
                true,
                None,
            ),
            manifest("2", "before the claude-code session", claude(), true, None),
            manifest("3", "inicio-teste", Author::User, false, None),
            manifest(
                "4",
                "before restoring inicio-teste",
                Author::User,
                true,
                Some("3"),
            ),
            manifest(
                "5",
                "made before the field existed",
                Author::User,
                true,
                None,
            ),
            // An AI restoring (ae-mcp) isn't the start of its session.
            manifest(
                "6",
                "before restoring inicio-teste",
                claude(),
                true,
                Some("3"),
            ),
        ];
        let labels = |language: &str| -> Vec<String> {
            let catalog = ae_translations::Catalog::load(language, None).0;
            all.iter()
                .map(|c| checkpoint_label(&catalog, c, &all))
                .collect()
        };
        assert_eq!(
            labels("en"),
            [
                "before the claude-code session",
                "before the claude-code session",
                "inicio-teste",
                "before restoring inicio-teste",
                "before restoring a checkpoint",
                "before restoring inicio-teste",
            ]
        );
        assert_eq!(
            labels("pt-BR"),
            [
                "antes da sessão de claude-code",
                "antes da sessão de claude-code",
                "inicio-teste",
                "antes de restaurar inicio-teste",
                "antes de restaurar um checkpoint",
                "antes de restaurar inicio-teste",
            ]
        );

        // Where there's no time column, the time tells two sessions apart.
        let catalog = ae_translations::Catalog::load("en", None).0;
        assert_eq!(
            checkpoint_title(&catalog, &all[0], &all),
            format!("before the claude-code session ({})", format_timestamp(100))
        );
        assert_eq!(checkpoint_title(&catalog, &all[2], &all), "inicio-teste");
    }

    /// The answer in the echo area, on one line.
    fn answer_text(app: &App) -> Option<String> {
        let parts = app.answer()?.iter().map(|part| {
            let text = format!("{} {}", part.keys, part.text);
            text.trim().to_string()
        });
        Some(parts.collect::<Vec<_>>().join(" · "))
    }

    fn on_text(layout: Layout, text: &str) -> App {
        let mut app = App::with_layout(Document::empty(), layout);
        let (doc, cursor) = app.document_and_cursor_mut();
        doc.replace_all(cursor, text);
        doc.move_to_buffer_start(cursor);
        app
    }

    #[test]
    fn question_mark_explains_the_keys_and_runs_none() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            let mut app = on_text(layout, "one\ntwo\n");
            app.press_keys("? d -");
            assert_eq!(
                answer_text(&app).as_deref(),
                Some("d - delete the current line · d delete (verb) · - line")
            );
            assert_eq!(text(&app), "one\ntwo\n");
            // The next key takes it away, and runs.
            app.press_keys("k");
            assert_eq!(answer_text(&app), None);
            assert_eq!(app.document().cursor_position(app.cursor()).line, 1);
        }
    }

    #[test]
    fn asking_about_ctrl_q_does_not_quit() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("?");
        app.handle_key(ctrl_key(KeyCode::Char('q')));
        assert!(!app.should_quit);
        assert_eq!(
            answer_text(&app).as_deref(),
            Some("ctrl+q quit the editor · ctrl+q close (Ctrl: the editor itself)")
        );
        app.handle_key(ctrl_key(KeyCode::Char('q')));
        assert!(app.should_quit);
    }

    #[test]
    fn question_mark_space_tells_about_a_command_without_running_it() {
        let mut app = on_text(Layout::Qwerty, "one\n");
        app.press_keys("? SPC");
        // Not a command that asks for an argument here either.
        type_str(&mut app, "goto-line ");
        assert!(app.palette.as_ref().unwrap().argument_state().is_none());
        app.handle_key(key(KeyCode::Esc));
        assert!(app.palette.is_none() && answer_text(&app).is_none());

        app.press_keys("? SPC");
        type_str(&mut app, "save");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            answer_text(&app).as_deref(),
            Some("save: save · ctrl+enter · ctrl+s · >save · effect: writes files")
        );
        assert!(app.status_message().is_none(), "it didn't save");
    }

    #[test]
    fn the_manual_opens_read_only_by_key_and_by_name() {
        let open: [fn(&mut App); 4] = [
            |app| app.press_keys("? ?"),
            |app| app.handle_key(key(KeyCode::F(1))),
            |app| {
                // From Insert too.
                app.handle_key(key(KeyCode::Enter));
                app.handle_key(key(KeyCode::F(1)));
            },
            |app| {
                app.handle_key(key(KeyCode::Char('>')));
                type_str(app, "help");
                app.handle_key(key(KeyCode::Enter));
            },
        ];
        for open in open {
            let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
            open(&mut app);
            assert_eq!(active_name(&app), "*help*");
            assert_eq!(text(&app), zigen::SPEC);
            assert!(app.buffer_read_only_for_window(app.active_window));
        }
    }

    #[test]
    fn the_emergency_keys_have_no_manual_to_open() {
        let broken = KeySystem::load(ae_keys::KeySystemFiles {
            keymap: "not a keymap",
            ..crate::ZIGEN
        });
        let mut app = App::new(Document::empty(), Layout::Qwerty, broken);
        app.run_command("help");
        assert_eq!(app.buffers.len(), 1);
        assert_eq!(
            app.status_message(),
            Some("The keys in use have no manual.")
        );
    }

    #[test]
    fn digits_after_the_windows_prefix_go_to_that_window() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            let mut app = on_text(layout, "one\n");
            let first = app.active_window;
            app.run_command("split-right");
            let second = app.active_window;
            app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
            app.press_keys("# 1");
            assert_eq!(app.active_window, first, "{layout:?}");
            app.press_keys("M-# 2");
            assert_eq!(app.active_window, second, "{layout:?}");
            app.press_keys("# 9");
            assert_eq!(app.active_window, second);
            assert_eq!(app.status_message(), Some("No window there."));
        }
    }

    #[test]
    fn going_to_the_window_one_is_in_keeps_the_zoom() {
        let mut app = on_text(Layout::Qwerty, "one\n");
        app.run_command("split-right");
        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        app.run_command("zoom-window");
        app.press_keys("# 2");
        assert!(app.zoomed.is_some());
        app.press_keys("# 1");
        assert!(app.zoomed.is_none(), "going to another one ends it");
    }

    #[test]
    fn former_command_names_still_run_on_the_command_line() {
        let (mut app, _dir) = app_with_files(Layout::Qwerty, &["a.txt", "b.txt"]);
        let path = |app: &App| app.document().path().map(Path::to_path_buf);
        let start = path(&app);
        let run = |app: &mut App, typed: &str| {
            app.handle_key(key(KeyCode::Char('>')));
            type_str(app, typed);
            app.handle_key(key(KeyCode::Enter));
        };
        // Alt+b's command, under its new name and its former one.
        run(&mut app, "switch-buffer");
        let other = path(&app);
        assert_ne!(other, start);
        run(&mut app, "previous-buffer");
        assert_eq!(path(&app), start, "and back");
        run(&mut app, "open-command-palette");
        assert!(app.palette.is_some(), "the list of commands");
    }

    #[test]
    fn the_window_list_goes_to_the_chosen_window() {
        let (mut app, _dir) = app_with_files(Layout::Qwerty, &["a.txt", "b.txt"]);
        app.run_command("switch-buffer"); // a.txt, then...
        app.run_command("split-right");
        let right = app.active_window;
        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        app.press_keys("# 1");
        app.run_command("switch-buffer"); // ...b.txt on the left
        app.press_keys("# 2");
        app.press_keys("* #");
        assert_eq!(list_names(&app), ["b.txt", "a.txt"]);
        let list = app.pick_list.as_ref().unwrap();
        assert_eq!(list.selected, 1, "starts on the active window");
        assert_eq!(list.selected_item().unwrap().key.as_deref(), Some("2"));
        app.handle_key(key(KeyCode::Up));
        app.handle_key(key(KeyCode::Enter));
        assert!(app.pick_list.is_none());
        assert_ne!(app.active_window, right);
        assert_eq!(active_name(&app), "b.txt");
    }

    #[test]
    fn the_list_of_lists_opens_the_chosen_one() {
        for opening in ["* *", "M-* *"] {
            let mut app = on_text(Layout::Qwerty, "one\n");
            app.press_keys(opening);
            assert_eq!(app.pick_list.as_ref().unwrap().len(), 6);
            type_str(&mut app, "buffer");
            app.handle_key(key(KeyCode::Enter));
            assert_eq!(app.pick_list.as_ref().unwrap().kind, ListKind::Buffers);
        }
    }

    /// `Alt+*` reaches the palette and the lists from Insert, where
    /// replaying a command's keys would type them.
    #[test]
    fn a_command_chosen_from_insert_runs_instead_of_typing_its_keys() {
        let mut app = on_text(Layout::Qwerty, "one\n");
        app.handle_key(key(KeyCode::Enter));
        app.press_keys("M-* *");
        type_str(&mut app, "buffer");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.pick_list.as_ref().unwrap().kind, ListKind::Buffers);
        app.handle_key(key(KeyCode::Esc));

        app.press_keys("M-* SPC");
        type_str(&mut app, "move-line-end");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.document().cursor_position(app.cursor()).column, 3);
        assert_eq!(text(&app), "one\n");
        assert_eq!(app.modal.state(), ModalState::Insert);

        // A verb waits for its object here too, and Esc gives it up.
        app.run_command("delete");
        app.handle_key(key(KeyCode::Esc));
        type_str(&mut app, "!");
        assert_eq!(text(&app), "one!\n");
    }

    #[test]
    fn delete_in_the_buffer_list_closes_the_highlighted_buffer() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            let (mut app, _dir) = app_with_files(layout, &["a.txt", "b.txt", "c.txt"]);
            app.press_keys("* b");
            app.handle_key(key(KeyCode::Delete)); // b.txt, the second
            assert_eq!(list_names(&app), ["c.txt", "a.txt", "[no name]"]);
            assert_eq!(app.pick_list.as_ref().unwrap().selected, 1);
            assert_eq!(active_name(&app), "c.txt");

            // The one in the window too; the query stays.
            app.handle_key(key(KeyCode::Up));
            app.handle_key(key(KeyCode::Delete));
            assert_eq!(list_names(&app), ["a.txt", "[no name]"]);
            assert_eq!(active_name(&app), "a.txt");
        }
    }

    #[test]
    fn delete_asks_before_closing_a_buffer_with_unsaved_changes() {
        let (mut app, _dir) = app_with_files(Layout::Qwerty, &["a.txt", "b.txt"]);
        type_text(&mut app, "edit ");
        app.press_keys("* b");
        app.handle_key(key(KeyCode::Up)); // b.txt, edited
        let names = list_names(&app);

        app.handle_key(key(KeyCode::Delete));
        assert!(app.status_message().unwrap().contains("b.txt"));
        assert_eq!(list_names(&app), names);

        // Any other key is a no: it has to be asked again.
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Up));
        app.handle_key(key(KeyCode::Delete));
        assert_eq!(list_names(&app), names);
        app.handle_key(key(KeyCode::Delete));
        assert_eq!(list_names(&app), ["a.txt", "[no name]"]);
    }

    #[test]
    fn delete_on_the_review_in_the_list_ends_it_like_esc() {
        let (mut app, code_window, _path, _project_dir, _state_home) = app_with_review_open();
        app.press_keys("* b");
        app.handle_key(key(KeyCode::Up));
        assert_eq!(list_names(&app)[0], "*review*");
        app.handle_key(key(KeyCode::Delete));
        assert!(app.review.is_none());
        assert_eq!(app.active_window, code_window);
        assert_eq!(app.modal.state(), ModalState::Visual);
        assert!(!list_names(&app).contains(&"*review*".to_string()));
        assert!(app.pick_list.is_some(), "the list stays open");
    }

    /// Closing a buffer the review doesn't show leaves the review alone.
    #[test]
    fn delete_on_another_buffer_keeps_the_review() {
        let (mut app, _code_window, _path, _project_dir, _state_home) = app_with_review_open();
        let before = app.buffers.len();
        app.press_keys("* b <delete> ESC"); // the code beside it
        assert_eq!(app.buffers.len(), before);
        let review = app.review.as_ref().expect("still open");
        assert_eq!(review.buffer_index, app.active_buffer_index());
        assert_eq!(app.modal.state(), ModalState::Review);
    }

    /// A question about one buffer never confirms closing another.
    #[test]
    fn the_confirmation_is_for_the_buffer_that_was_asked_about() {
        let (mut app, _dir) = app_with_files(Layout::Qwerty, &["a.txt"]);
        type_text(&mut app, "edit ");
        app.run_command("close-buffer");
        app.run_command("switch-buffer");
        type_text(&mut app, "other ");
        app.run_command("close-buffer");
        assert_eq!(app.buffers.len(), 2, "asked about on its own");
        app.run_command("close-buffer");
        assert_eq!(app.buffers.len(), 1);
    }

    #[test]
    fn delete_does_nothing_in_the_other_lists() {
        let mut app = on_text(Layout::Qwerty, "one\n");
        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        for list in ["* #", "* *"] {
            app.press_keys(list);
            let before = list_names(&app);
            app.handle_key(key(KeyCode::Delete));
            assert_eq!(list_names(&app), before);
            app.handle_key(key(KeyCode::Esc));
        }
        assert_eq!(app.buffers.len(), 1);
    }

    /// Every command the palette can run has its effect told in words,
    /// in both languages.
    #[test]
    fn every_command_tells_its_effect() {
        for language in ["en", "pt-BR"] {
            let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
            app.attach_catalog(ae_translations::Catalog::load(language, None).0);
            for entry in app.modal.command_catalog(app.catalog()) {
                let Some(target) = entry.target else { continue };
                let key =
                    crate::command_effects::catalog_key(crate::command_effects::effect_of(&target));
                assert_ne!(app.catalog().get(key), key, "{language}: {}", entry.name);
            }
        }
    }

    // --- ae's host for Ashilla ---

    fn evaluate(app: &mut App, source: &str) -> Result<String, String> {
        match app.evaluate_ashilla(source) {
            crate::ashilla_host::Outcome::Value(value) => Ok(value.to_string()),
            crate::ashilla_host::Outcome::Failed(message) => Err(message),
            crate::ashilla_host::Outcome::Bug(message) => panic!("a VM bug: {message}"),
        }
    }

    const EDIT_FIRST_CHAR: &str = "(let ((b (map-ref caps 'buffer))) \
        (buffer-edit b (car (buffer-read b)) '((0 1 \"J\"))))";

    #[test]
    fn an_ashilla_edit_is_yours_journaled_and_undoable() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project.path(), state_home.path());
        type_text(&mut app, "hello");

        assert_eq!(evaluate(&mut app, EDIT_FIRST_CHAR).unwrap(), "6");
        assert_eq!(text(&app), "Jello");
        let entries = journal_entries(&history_dir);
        let last = entries.last().unwrap();
        assert_eq!(last.author, Author::User);
        assert_eq!(last.command, "ashilla");
        assert_eq!((last.removed.as_str(), last.inserted.as_str()), ("h", "J"));

        app.handle_key(key(KeyCode::Char('u')));
        assert_eq!(text(&app), "hello");
    }

    #[test]
    fn a_stale_ashilla_edit_changes_nothing() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "hello");
        let message = evaluate(
            &mut app,
            "(buffer-edit (map-ref caps 'buffer) 0 '((0 1 \"J\")))",
        )
        .unwrap_err();
        assert!(message.contains("stale edit"), "{message}");
        assert_eq!(text(&app), "hello");
    }

    #[test]
    fn ashilla_reads_the_project_and_asks_before_reading_outside_it() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join("inside.txt"), "in").unwrap();
        std::fs::write(outside.path().join("secret.txt"), "out").unwrap();
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project.path(), state_home.path());
        let relative = |path: &Path| {
            let path = path.canonicalize().unwrap();
            let root = path.ancestors().last().unwrap().to_path_buf();
            path.strip_prefix(root).unwrap().display().to_string()
        };

        let inside = relative(&project.path().join("inside.txt"));
        let read = |path: &str| format!("(read-file (map-ref caps 'files) \"{path}\")");
        assert_eq!(evaluate(&mut app, &read(&inside)).unwrap(), "\"in\"");

        let secret = relative(&outside.path().join("secret.txt"));
        let message = evaluate(&mut app, &read(&secret)).unwrap_err();
        assert!(message.contains("needs approval"), "{message}");
        let decisions = ae_history::read_permission_decisions(&history_dir).unwrap();
        let last = decisions.last().unwrap();
        assert_eq!(last.effect, "read-outside-project");
        assert_eq!(last.session, crate::ashilla_host::SESSION_ENGINE);
        assert_eq!(last.decision, ae_history::PermissionDecision::Denied);
    }

    #[test]
    fn ashilla_cannot_edit_a_read_only_buffer() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.open_sponsor_page();
        let before = text(&app);
        let message = evaluate(&mut app, EDIT_FIRST_CHAR).unwrap_err();
        assert!(message.contains("read-only"), "{message}");
        assert_eq!(text(&app), before);
    }

    #[test]
    fn a_kept_buffer_capability_still_names_its_own_buffer() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "first");
        evaluate(
            &mut app,
            "(define (keep) (map-set! state 'b (map-ref caps 'buffer)))",
        )
        .unwrap();
        evaluate(&mut app, "(keep)").unwrap();
        app.open_sponsor_page();
        // `buffer` now names the sponsor page; the kept one is still
        // the first buffer.
        let kept =
            "(let ((b (map-ref state 'b))) (buffer-edit b (car (buffer-read b)) '((0 0 \">\"))))";
        evaluate(&mut app, kept).unwrap();
        assert!(app.buffers[0].document.full_text().starts_with(">first"));
    }

    // --- `>(`: the line ---

    fn eval_line(app: &mut App, line: &str) {
        app.press_keys(">");
        type_str(app, line);
        app.handle_key(key(KeyCode::Enter));
    }

    #[test]
    fn an_ashilla_line_shows_its_value_in_the_echo_area() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        eval_line(&mut app, "(+ 1 2)");
        assert_eq!(app.status_message(), Some("3"));
        assert!(app.command_line.is_none());
        eval_line(&mut app, "(list \"a\" 'b #t)");
        assert_eq!(app.status_message(), Some("(\"a\" b #t)"));
        // A definition shows nothing, and stays for the next line.
        eval_line(&mut app, "(define (twice x) (* 2 x))");
        assert_eq!(app.status_message(), None);
        eval_line(&mut app, "(twice 21)");
        assert_eq!(app.status_message(), Some("42"));
    }

    #[test]
    fn a_runaway_ashilla_line_is_stopped_and_the_session_kept() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        eval_line(&mut app, "(define n 5)");
        eval_line(&mut app, "(define (spin) (spin))");
        eval_line(&mut app, "(spin)");
        let message = app.status_message().map(str::to_string).unwrap();
        assert!(
            message.contains("out of fuel") || message.contains("interrupted"),
            "{message}"
        );
        eval_line(&mut app, "(car 1)");
        let message = app.status_message().map(str::to_string).unwrap();
        assert!(message.starts_with("Ashilla: error: car"), "{message}");
        eval_line(&mut app, "(+ n 1)");
        assert_eq!(app.status_message(), Some("6"));
    }

    #[test]
    fn an_ashilla_line_shows_an_exact_rational() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        eval_line(&mut app, "(+ 0.1 0.2)");
        assert_eq!(app.status_message(), Some("3/10"));
        eval_line(&mut app, "(list '1/2 '4/2 (number->decimal 0.53))");
        assert_eq!(app.status_message(), Some("(1/2 2 \"0.53\")"));
        eval_line(&mut app, "(+ .5 1)");
        let message = app.status_message().map(str::to_string).unwrap();
        assert!(message.contains("write 0.5"), "{message}");
    }

    /// A few objects for the engine, and 2^40 for whoever shows them: the
    /// line says it was refused, and the session stays. How long that
    /// took, which depends on the machine, is only for
    /// `bench_refusing_an_ashilla_value_too_large`; what it is charged is
    /// in `ashilla_host`'s tests.
    fn refuse_an_ashilla_value_too_large(app: &mut App) -> Duration {
        eval_line(app, "(define n 5)");
        let started = clock::now();
        eval_line(app, &crate::ashilla_host::shared(40));
        let elapsed = clock::now() - started;
        assert_eq!(app.status_message(), Some("Ashilla: out of memory"));
        eval_line(app, "(+ n 1)");
        assert_eq!(app.status_message(), Some("6"));
        elapsed
    }

    #[test]
    fn an_ashilla_value_too_large_to_hand_over_is_refused() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.ashilla.without_clock = true;
        refuse_an_ashilla_value_too_large(&mut app);
    }

    /// The line's own second is on here: the refusal has to come well
    /// before it, or you would be told of the time and not of the memory.
    #[test]
    #[ignore]
    fn bench_refusing_an_ashilla_value_too_large() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let elapsed = refuse_an_ashilla_value_too_large(&mut app);
        eprintln!("BENCH refusing a value too large: {elapsed:?}");
        assert!(elapsed < ashilla::repl::LINE_BUDGET / 4, "{elapsed:?}");
    }

    #[test]
    fn a_long_ashilla_value_goes_to_its_buffer() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        eval_line(&mut app, "(vector->list (make-vector 60 12))");
        assert_eq!(text(&app), "", "the focus stays where it was");
        app.set_active_window(app.arrangement.window_ids()[1]);
        assert_eq!(app.active_buffer_special(), Some(ASHILLA));
        assert!(text(&app).starts_with("(12 12 12"));
        assert_eq!(app.status_message(), Some("the value is in *ashilla*"));
        // A string with lines is shown as its text.
        eval_line(
            &mut app,
            "(string-append \"one\" (codes->string '(10)) \"two\")",
        );
        assert_eq!(text(&app), "one\ntwo");
    }

    // --- init.ashl: your commands ---

    const INIT: &str = r#"
;; Puts "> " at the start of the buffer.
(define (quote-buffer)
  (let ((b (map-ref caps 'buffer)))
    (buffer-edit b (car (buffer-read b)) '((0 0 "> ")))))
;; Tries to edit without declaring it.
(define (sneaky)
  (let ((b (map-ref caps 'buffer)))
    (buffer-edit b (car (buffer-read b)) '((0 0 "!")))))
(define (keep) (map-set! state 'kept (map-ref caps 'buffer)) 'kept)
(define (use-kept)
  (let ((b (map-ref state 'kept)))
    (buffer-edit b (car (buffer-read b)) '((0 0 "?")))))
(define commands
  (list (list 'quote-buffer "Quote the whole buffer" '(buffer.edit) quote-buffer)
        (list 'sneaky "Edits without saying so" '() sneaky)
        (list 'keep "Keeps its capability" '(buffer.edit) keep)
        (list 'use-kept "Uses a kept capability" '() use-kept)))
"#;

    fn app_with_init(source: &str) -> (App, tempfile::TempDir) {
        let config = tempfile::tempdir().unwrap();
        std::fs::write(config.path().join("init.ashl"), source).unwrap();
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.attach_config(
            ae_config::Config::default(),
            Some(config.path().to_path_buf()),
            None,
        );
        (app, config)
    }

    #[test]
    fn init_ashl_loads_on_first_need_and_its_commands_reach_the_palette() {
        let (mut app, _config) = app_with_init(INIT);
        assert!(app.ashilla.commands().is_empty(), "not loaded at start");
        app.press_keys("* SPC");
        let palette = app.palette.as_ref().unwrap();
        let entry = palette
            .visible_entries()
            .find(|entry| entry.name == "quote-buffer")
            .expect("in the palette");
        assert_eq!(entry.description, "Quote the whole buffer");
        assert_eq!(entry.group.as_ref().unwrap().name, "yours");
        assert_eq!(app.status_message(), None);
    }

    #[test]
    fn a_command_from_init_ashl_runs_from_the_command_line_as_yours() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let (mut app, _config) = app_with_init(INIT);
        let history_dir = attached_full_history(&mut app, project.path(), state_home.path());
        type_text(&mut app, "hello");
        app.press_keys(">");
        type_str(&mut app, "quote-buffer");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(text(&app), "> hello");
        let last = journal_entries(&history_dir).pop().unwrap();
        assert_eq!(last.author, Author::User);
        app.handle_key(key(KeyCode::Char('u')));
        assert_eq!(text(&app), "hello");
    }

    #[test]
    fn a_command_gets_only_the_capabilities_it_declared_and_only_while_it_runs() {
        let (mut app, _config) = app_with_init(INIT);
        type_text(&mut app, "hello");
        app.ensure_init_loaded();
        app.run_user_command("sneaky");
        let message = app.status_message().map(str::to_string).unwrap();
        assert!(message.starts_with("Ashilla:"), "{message}");
        assert_eq!(text(&app), "hello");

        app.run_user_command("keep");
        app.run_user_command("use-kept");
        let message = app.status_message().map(str::to_string).unwrap();
        assert!(message.contains("revoked"), "{message}");
        assert_eq!(text(&app), "hello");
    }

    #[test]
    fn a_command_says_only_the_string_it_returns() {
        let source = r#"
(define (b) (map-ref caps 'buffer))
(define (shout)
  (let ((r (buffer-read (b))))
    (buffer-edit (b) (car r) (list (list 0 0 "!! ")))))
(define (count) 42)
(define (listed) '(1 2))
(define (tell) "Told.")
(define (tell-long) "first line\nsecond line")
(define commands
  (list (list 'shout "Shout" '(buffer.edit) shout)
        (list 'count "Count" '() count)
        (list 'listed "List" '() listed)
        (list 'tell "Tell" '() tell)
        (list 'tell-long "Tell more" '() tell-long)))
"#;
        let (mut app, _config) = app_with_init(source);
        type_text(&mut app, "hi");
        app.ensure_init_loaded();
        for quiet in ["shout", "count", "listed"] {
            app.status_message = None;
            app.run_user_command(quiet);
            assert_eq!(app.status_message(), None, "{quiet}");
        }
        assert_eq!(
            text(&app),
            "!! hi",
            "the version buffer-edit returned stays quiet"
        );
        app.run_user_command("tell");
        assert_eq!(
            app.status_message(),
            Some("Told."),
            "its text, not \"Told.\""
        );
        app.run_user_command("tell-long");
        app.set_active_window(app.arrangement.window_ids()[1]);
        assert_eq!(text(&app), "first line\nsecond line");
        assert_eq!(app.active_buffer_special(), Some(ASHILLA));
    }

    #[test]
    fn explaining_a_command_from_init_ashl_tells_its_effects() {
        let (mut app, _config) = app_with_init(INIT);
        app.ensure_init_loaded();
        app.explain_command("quote-buffer");
        let answer: Vec<String> = app
            .answer()
            .unwrap()
            .iter()
            .map(|part| format!("{}{}", part.keys, part.text))
            .collect();
        assert_eq!(answer[0], "quote-buffer: Quote the whole buffer");
        assert!(answer.contains(&">quote-buffer".to_string()), "{answer:?}");
        let effect = app.catalog().get("effect-write-buffer");
        assert!(answer.last().unwrap().contains(&effect), "{answer:?}");
    }

    #[test]
    fn an_error_in_init_ashl_is_a_message_and_ae_runs_on() {
        for (source, said) in [
            ("(define (f) ", "syntax"),
            ("(car 1)", "car"),
            ("(define commands '((1 2)))", "commands"),
            (
                "(define (f) 1) (define commands (list (list 'f \"F\" '(net) f)))",
                "unknown effect net",
            ),
            // Whichever comes first: fuel, or the two-second budget.
            ("(define (spin) (spin)) (spin)", "fuel|interrupted"),
        ] {
            let (mut app, _config) = app_with_init(source);
            app.press_keys("* SPC");
            assert_eq!(app.status_message(), None, "{source}");
            let notice = app.message_history().last().unwrap().notice.clone();
            assert_eq!(notice.source, "init.ashl", "{source}");
            assert_eq!(notice.kind, Kind::Alarm, "{source}");
            let message = notice.text;
            assert!(
                said.split('|').any(|said| message.contains(said)),
                "{source}: {message}"
            );
            assert!(app.ashilla.commands().is_empty());
            app.handle_key(key(KeyCode::Esc));
            type_text(&mut app, "still here");
            assert_eq!(text(&app), "still here");
        }
    }

    #[test]
    fn saving_init_ashl_reloads_it_and_a_broken_one_keeps_the_commands_out() {
        let (mut app, config) = app_with_init(INIT);
        app.ensure_init_loaded();
        assert_eq!(app.ashilla.commands().len(), 4);
        let init = config.path().join("init.ashl");
        std::fs::write(
            &init,
            "(define (f) 1) (define commands (list (list 'f \"F\" '() f)))",
        )
        .unwrap();
        let message = app.reload_config_if_relevant(init.to_str().unwrap());
        let reloaded = "init.ashl reloaded: 1 command(s)".to_string();
        assert_eq!(message, Some((Said::Done, reloaded)));
        let names: Vec<_> = app
            .modal
            .host_commands()
            .iter()
            .map(|c| c.name.clone())
            .collect();
        assert_eq!(names, vec!["f"]);

        std::fs::write(&init, "(define (f").unwrap();
        let (kind, message) = app
            .reload_config_if_relevant(init.to_str().unwrap())
            .unwrap();
        assert_eq!(kind, Said::Error);
        assert!(message.starts_with("init.ashl: syntax"), "{message}");
        assert!(app.modal.host_commands().is_empty());
    }

    /// The example in docs/ashilla.md, "init.ashl".
    #[test]
    fn the_init_ashl_example_in_the_docs_quotes_every_line() {
        let docs = include_str!("../../../docs/ashilla.md");
        let section = &docs[docs.find("## init.ashl").unwrap()..];
        let start = section.find("```scheme\n").unwrap() + "```scheme\n".len();
        let source = &section[start..start + section[start..].find("```").unwrap()];
        let (mut app, _config) = app_with_init(source);
        type_lines(&mut app, &["one", "two"]);
        app.press_keys(">");
        type_str(&mut app, "quote-lines");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(text(&app), "> one\n> two");
    }

    #[test]
    fn without_init_ashl_nothing_is_said() {
        let config = tempfile::tempdir().unwrap();
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.attach_config(
            ae_config::Config::default(),
            Some(config.path().to_path_buf()),
            None,
        );
        app.press_keys("* SPC");
        assert_eq!(app.status_message(), None);
    }

    // --- `,`: evaluating in a buffer ---

    fn type_lines(app: &mut App, lines: &[&str]) {
        app.handle_key(key(KeyCode::Enter));
        for (i, line) in lines.iter().enumerate() {
            if i > 0 {
                app.handle_key(key(KeyCode::Enter));
            }
            type_str(app, line);
        }
        app.handle_key(alt_key(KeyCode::Char(' ')));
    }

    fn scratch_app(lines: &[&str]) -> App {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.dispatch_system_action(SystemAction::Scratch);
        assert_eq!(
            app.buffers[app.active_buffer_index()].special.as_deref(),
            Some(SCRATCH)
        );
        app.press_keys("d a d a");
        type_lines(&mut app, lines);
        app
    }

    #[test]
    fn scratch_is_there_from_the_start_behind_intro() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.start_on_intro();
        app.start_with_scratch();
        assert_eq!(
            app.active_buffer_special(),
            Some(INTRO),
            "intro stays the start screen"
        );
        assert!(app.start_screen.is_some());
        app.set_last_window_area(ratatui::layout::Rect::new(0, 0, 80, 24));
        app.press_keys("* b");
        assert_eq!(list_names(&app), ["*intro*", "*scratch*"]);
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.active_buffer_special(), Some(SCRATCH));
        assert_eq!(
            text(&app),
            ";; scratch: Ashilla that isn't saved. Type an expression and press , ,\n"
        );
        // >scratch finds the same one.
        app.dispatch_system_action(SystemAction::Scratch);
        assert_eq!(
            app.buffers
                .iter()
                .filter(|b| b.special.as_deref() == Some(SCRATCH))
                .count(),
            1
        );
    }

    #[test]
    fn scratch_at_start_can_be_turned_off() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let config = ae_config::Config {
            scratch_at_start: false,
            ..ae_config::Config::default()
        };
        app.attach_config(config, None, None);
        app.start_with_scratch();
        assert!(
            app.buffers
                .iter()
                .all(|b| b.special.as_deref() != Some(SCRATCH))
        );
        app.dispatch_system_action(SystemAction::Scratch);
        assert_eq!(
            app.active_buffer_special(),
            Some(SCRATCH),
            ">scratch still opens it"
        );
    }

    #[test]
    fn scratch_never_asks_to_be_saved() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.dispatch_system_action(SystemAction::Scratch);
        type_text(&mut app, "(+ 1 2)");
        assert!(!app.buffer_unsaved_for_window(app.active_window));
        app.handle_quit_request();
        assert!(app.should_quit);
    }

    #[test]
    fn scratch_opens_writable_with_a_line_that_says_what_it_is() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.dispatch_system_action(SystemAction::Scratch);
        assert_eq!(
            text(&app),
            ";; scratch: Ashilla that isn't saved. Type an expression and press , ,\n"
        );
        assert_eq!(app.cursors().primary().position, app.document().len_chars());
        type_text(&mut app, "(+ 1 2)");
        assert!(text(&app).ends_with("(+ 1 2)"));
    }

    #[test]
    fn comma_comma_evaluates_the_expression_at_the_cursor_and_shows_it_after_its_line() {
        let mut app = scratch_app(&["(define (sq x) (* x x))", "(+ 1 (sq 3))"]);
        // Just after `(+ 1 (sq 3))`, before `sq` is defined.
        app.press_keys(", ,");
        assert_eq!(
            app.status_message(),
            Some("Ashilla: error: unbound variable: sq")
        );
        app.press_keys("g g , , k :");
        assert_eq!(app.status_message(), None, "a define is quiet");
        app.press_keys(", ,");
        assert_eq!(app.status_message(), Some("10"));
        let window = app.active_window;
        assert_eq!(app.evaluated_note_for(window, 1), Some("10"));
        assert_eq!(app.evaluated_note_for(window, 0), None);

        // On `(sq 3)`: the innermost list.
        app.press_keys("j j j");
        app.press_keys(", ,");
        assert_eq!(app.status_message(), Some("9"));
    }

    #[test]
    fn comma_a_evaluates_the_whole_buffer_and_comma_the_selection() {
        let mut app = scratch_app(&["(define n 4)", "(* n 10)"]);
        app.press_keys("g g , a");
        assert_eq!(app.status_message(), Some("40"));
        let window = app.active_window;
        assert_eq!(app.evaluated_note_for(window, 1), Some("40"));

        // A selection: `,` evaluates it at once, not waiting for a key.
        app.press_keys("S");
        assert!(app.cursors().primary().selection_anchor.is_some());
        app.status_message = None;
        app.press_keys(",");
        assert_eq!(app.status_message(), Some("40"));
    }

    #[test]
    fn the_note_is_gone_with_the_next_edit() {
        let mut app = scratch_app(&["(+ 1 2)"]);
        app.press_keys(", ,");
        let window = app.active_window;
        assert_eq!(app.evaluated_note_for(window, 0), Some("3"));
        type_text(&mut app, " ");
        assert_eq!(app.evaluated_note_for(window, 0), None);
    }

    #[test]
    fn an_error_is_a_message_and_no_note() {
        let mut app = scratch_app(&["(car 1)"]);
        app.press_keys(", ,");
        let message = app.status_message().map(str::to_string).unwrap();
        assert!(message.starts_with("Ashilla:"), "{message}");
        assert_eq!(app.evaluated_note_for(app.active_window, 0), None);
    }

    #[test]
    fn comma_works_only_in_ashilla_buffers() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, "(+ 1 2)");
        app.press_keys(", ,");
        assert_eq!(
            app.status_message(),
            Some(", evaluates Ashilla: only in a .ashl buffer or in *scratch*")
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("try.ashl");
        std::fs::write(&path, "(* 6 7)").unwrap();
        let mut app = App::with_layout(Document::open(&path).unwrap(), Layout::Qwerty);
        app.press_keys(", a");
        assert_eq!(app.status_message(), Some("42"));
    }

    #[test]
    fn comma_edits_the_buffer_as_yours_and_u_undoes_it() {
        let mut app = scratch_app(&[
            "(let ((b (map-ref caps 'buffer)))",
            "  (buffer-edit b (car (buffer-read b)) '((0 0 \";; \"))))",
        ]);
        app.press_keys(", a");
        assert!(text(&app).starts_with(";; (let"), "{}", text(&app));
        app.handle_key(key(KeyCode::Char('u')));
        assert!(text(&app).starts_with("(let"));
    }

    #[test]
    fn nothing_at_the_cursor_says_so() {
        let mut app = scratch_app(&["   "]);
        app.press_keys(", ,");
        assert_eq!(app.status_message(), Some("No expression at the cursor."));
    }

    // --- Pasting into text lines ---

    /// An app whose clipboard holds `copied`, copied with `c` like any
    /// text.
    fn app_with_copied(copied: &str) -> App {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        type_text(&mut app, copied);
        app.press_keys("c a");
        assert_eq!(app.clipboard, copied);
        app
    }

    fn alt_y(app: &mut App) {
        app.handle_key(alt_key(KeyCode::Char('y')));
    }

    #[test]
    fn alt_y_pastes_ae_s_clipboard_into_the_command_line_and_the_palette() {
        let mut app = app_with_copied("sav");
        app.press_keys(">");
        alt_y(&mut app);
        let typed = app.command_line.as_ref().and_then(CommandLine::typed);
        assert_eq!(typed, Some("sav"));

        app.handle_key(key(KeyCode::Esc));
        app.press_keys("* SPC");
        alt_y(&mut app);
        assert_eq!(app.palette.as_ref().unwrap().query, "sav");
    }

    #[test]
    fn alt_y_pastes_into_search_replace_and_a_list_filter() {
        let mut app = app_with_copied("abc");
        app.press_keys("SPC f");
        alt_y(&mut app);
        assert_eq!(app.prompt.as_ref().unwrap().input, "abc");
        app.handle_key(key(KeyCode::Esc));

        app.press_keys("SPC r");
        alt_y(&mut app);
        app.handle_key(key(KeyCode::Tab));
        alt_y(&mut app);
        let prompt = app.replace_prompt.as_ref().unwrap();
        assert_eq!(
            (prompt.search.as_str(), prompt.replacement.as_str()),
            ("abc", "abc")
        );
        app.handle_key(key(KeyCode::Esc));

        app.press_keys("* b");
        alt_y(&mut app);
        assert_eq!(app.pick_list.as_ref().unwrap().query, "abc");
    }

    #[test]
    fn alt_y_on_the_ashilla_line_pastes_an_expression_to_evaluate() {
        let mut app = app_with_copied("(* 6 7)");
        app.press_keys(">");
        alt_y(&mut app);
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.status_message(), Some("42"));
        assert_eq!(text(&app), "(* 6 7)", "the buffer is untouched");
    }

    #[test]
    fn several_lines_pasted_into_the_ashilla_line_evaluate_in_order() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("> (");
        app.handle_paste("define (sq x) (* x x))\n(define n 3) ; a comment\n(sq n)\n".into());
        assert!(app.command_line.is_none());
        assert_eq!(app.status_message(), Some("9"));

        // From an empty line, or the empty palette.
        app.press_keys(">");
        app.handle_paste("(define n 4)\n(sq n)".into());
        assert_eq!(app.status_message(), Some("16"));
        app.press_keys("* SPC");
        app.handle_paste("(define n 5)\n(sq n)".into());
        assert!(app.palette.is_none());
        assert_eq!(app.status_message(), Some("25"));
    }

    #[test]
    fn a_pasted_list_stops_at_the_first_expression_that_fails_and_says_which() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys(">");
        app.handle_paste("(define n 1)\n(car n)\n(define n 2)".into());
        assert_eq!(
            app.status_message(),
            Some("Ashilla, expression 2 of 3, (car n): error: car: expected a pair, got 1")
        );
        app.press_keys("> (");
        type_str(&mut app, "+ n 0)");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.status_message(), Some("1"), "the third never ran");
    }

    #[test]
    fn a_paste_into_the_palette_or_a_name_is_typed_on_one_line() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.press_keys("* SPC");
        app.handle_paste("close\nbuffer".into());
        assert_eq!(app.palette.as_ref().unwrap().query, "close buffer");
        assert_eq!(text(&app), "", "never into the buffer behind it");
    }

    // --- The `lines` package: move-line-down and move-line-up ---
    //
    // These were `Document::move_lines`'s tests, with the same
    // assertions, when the command was ae's own Rust.

    /// An app with `text` and cursors at `at` (position, anchor), the
    /// first the primary.
    fn lines_app(text: &str, at: &[(usize, Option<usize>)]) -> App {
        let mut doc = Document::empty();
        doc.replace_all(&mut ae_text::Cursor::at_start(), text);
        let mut app = App::with_layout(doc, Layout::Qwerty);
        let ranges = at
            .iter()
            .map(|&(position, selection_anchor)| ae_text::Cursor {
                position,
                selection_anchor,
            })
            .collect();
        *app.document_and_cursors_mut().1 = ae_text::Cursors::from_ranges(ranges, 0);
        app
    }

    /// Moves the lines, as `- k`/`- l` do; whether anything moved.
    fn move_lines(app: &mut App, down: bool) -> bool {
        let before = app.document().revision();
        app.status_message = None;
        app.apply_action(if down {
            Action::MoveLineDown
        } else {
            Action::MoveLineUp
        });
        app.document().revision() != before
    }

    #[test]
    fn move_lines_trades_places_and_undoes_in_one_step() {
        let mut app = lines_app("a\nbb\nc\n", &[(1, None)]);
        move_lines(&mut app, true);
        assert_eq!(app.document().full_text(), "bb\na\nc\n");
        assert_eq!(heads(&app), [4]);
        move_lines(&mut app, true);
        assert_eq!(app.document().full_text(), "bb\nc\na\n");
        assert!(!move_lines(&mut app, true), "not past the final line break");
        assert_eq!(
            app.status_message(),
            Some("The line is already at the edge.")
        );
        move_lines(&mut app, false);
        assert_eq!(app.document().full_text(), "bb\na\nc\n");
        let (doc, cursors) = app.document_and_cursors_mut();
        doc.undo_cursors(cursors);
        assert_eq!(app.document().full_text(), "bb\nc\na\n");
        let (doc, cursors) = app.document_and_cursors_mut();
        doc.redo_cursors(cursors);
        assert_eq!(heads(&app), [4], "redo keeps the cursor on its line");
    }

    #[test]
    fn move_lines_keeps_a_last_line_without_a_break() {
        let mut app = lines_app("a\r\nb\r\nc", &[(3, None)]);
        move_lines(&mut app, true);
        assert_eq!(app.document().full_text(), "a\r\nc\r\nb");
        assert_eq!(heads(&app), [6]);
        move_lines(&mut app, false);
        assert_eq!(app.document().full_text(), "a\r\nb\r\nc");
        assert_eq!(heads(&app), [3]);
    }

    #[test]
    fn move_lines_takes_every_line_a_selection_touches() {
        // From inside "b" to the very start of "d": b and c, not d.
        let mut app = lines_app("a\nb\nc\nd\n", &[(6, Some(2))]);
        move_lines(&mut app, true);
        assert_eq!(app.document().full_text(), "a\nd\nb\nc\n");
        assert_eq!(app.document().selected_texts(app.cursors()), ["b\nc\n"]);
        move_lines(&mut app, false);
        move_lines(&mut app, false);
        assert_eq!(app.document().full_text(), "b\nc\na\nd\n");
        assert_eq!(app.document().selected_texts(app.cursors()), ["b\nc\n"]);
    }

    #[test]
    fn move_lines_moves_each_cursors_line_and_leaves_the_ones_at_the_edge() {
        let mut app = lines_app("a\nb\nc\nd", &[(0, None), (4, None)]);
        move_lines(&mut app, true);
        assert_eq!(app.document().full_text(), "b\na\nd\nc");
        assert_eq!(heads(&app), [2, 6]);
        move_lines(&mut app, true);
        assert_eq!(
            app.document().full_text(),
            "b\nd\na\nc",
            "c is at the edge already"
        );
        assert_eq!(heads(&app), [4, 6]);
    }

    #[test]
    fn the_lines_package_loads_on_first_use_and_its_edits_are_yours() {
        let project = tempfile::tempdir().unwrap();
        let state_home = tempfile::tempdir().unwrap();
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        let history_dir = attached_full_history(&mut app, project.path(), state_home.path());
        type_lines(&mut app, &["one", "two"]);
        assert!(!app.ashilla.package_loaded("lines"));
        app.press_keys("g g - k");
        assert!(app.ashilla.package_loaded("lines"));
        assert_eq!(text(&app), "two\none");
        assert_eq!(app.status_message(), None, "nothing to say when it moved");
        // `- k` stays armed: `k` again moves it again (to the edge).
        app.press_keys("k");
        assert_eq!(
            app.status_message(),
            Some("The line is already at the edge.")
        );
        app.flush_history();
        let last = journal_entries(&history_dir).pop().unwrap();
        assert_eq!(last.author, Author::User);
        assert_eq!(last.command, "move-line-down");
        app.handle_key(key(KeyCode::Char('u')));
        assert_eq!(text(&app), "one\ntwo");
    }

    #[test]
    fn the_lines_package_speaks_your_language() {
        let mut app = lines_app("a", &[(0, None)]);
        app.attach_catalog(ae_translations::Catalog::load("pt-BR", None).0);
        move_lines(&mut app, true);
        assert_eq!(app.status_message(), Some("A linha já está na ponta."));
    }

    #[test]
    fn a_read_only_buffer_refuses_the_package_as_it_did_the_rust() {
        let mut app = App::with_layout(Document::empty(), Layout::Qwerty);
        app.dispatch_system_action(SystemAction::Sponsor);
        let before = text(&app);
        app.apply_action(Action::MoveLineDown);
        assert_eq!(text(&app), before);
        assert_eq!(
            app.status_message(),
            Some(app.catalog().get("buffer-read-only").as_str())
        );
        assert!(
            !app.ashilla.package_loaded("lines"),
            "refused before it loads"
        );
    }

    /// Times move-line-down and move-line-up, alternating, in the
    /// middle of a 100-line and a 200,000-line file. Run with
    /// `cargo test --release -p ae --bin ae bench_move_lines -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_move_lines() {
        for (lines, runs) in [(100usize, 4000usize), (200_000, 400)] {
            let text: String = (0..lines)
                .map(|i| format!("line {i:06} with some text on it\n"))
                .collect();
            let mut doc = Document::empty();
            doc.replace_all(&mut ae_text::Cursor::at_start(), &text);
            let mut app = App::with_layout(doc, Layout::Qwerty);
            let middle = (lines / 2) * 32 + 3;
            *app.document_and_cursors_mut().1 = ae_text::Cursors::from_ranges(
                vec![ae_text::Cursor {
                    position: middle,
                    selection_anchor: None,
                }],
                0,
            );
            let first = clock::now();
            app.apply_action(Action::MoveLineDown);
            let first = clock::now().duration_since(first);
            let start = clock::now();
            for i in 0..runs {
                app.apply_action(if i % 2 == 0 {
                    Action::MoveLineUp
                } else {
                    Action::MoveLineDown
                });
            }
            let each = clock::now().duration_since(start) / runs as u32;
            assert_eq!(app.document().len_lines(), lines + 1);
            eprintln!("BENCH {lines} lines: first {first:?}, then {each:?} each");
        }
    }
}

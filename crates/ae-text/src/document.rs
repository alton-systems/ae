//! Documento do editor: envolve `helix-core` (rope, transações, histórico).
//!
//! Este é o único módulo do crate que importa `helix_core` diretamente — ver
//! docs/decisions/0001-helix-como-biblioteca.md. O resto do ae (ae,
//! ae-keys) só vê os tipos definidos aqui (`Document`, `Cursor`,
//! `Position`), nunca `helix_core::Rope`, `Transaction` ou `History`.
//! (Since docs/decisions/0017-search-and-replace.md, `replace` is the
//! one other module that touches helix types — the regex engine from
//! `helix_stdx`, over a `RopeSlice` this module hands it.)

use std::borrow::Cow;
use std::fmt;
use std::fs;
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use helix_core::chars::{CharCategory, categorize_char};
use helix_core::line_ending::LineEnding;
use helix_core::{
    Assoc, Operation, Range, Rope, Selection, Tendril, Transaction, graphemes, history, line_ending,
};

use crate::cursors::Cursors;
use crate::replace::{CaseMode, CompiledQuery, ReplaceQuery, Replacement, Replacements};

/// Erro ao abrir um arquivo: além de erros de E/S comuns, um arquivo que
/// não é UTF-8 válido é recusado — nunca chega a existir um `Document` com
/// conteúdo corrompido, então salvar não tem como sobrescrever o original.
#[derive(Debug)]
pub enum OpenError {
    Io(io::Error),
    NotUtf8,
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::Io(err) => write!(f, "{err}"),
            OpenError::NotUtf8 => write!(f, "the file is not valid UTF-8"),
        }
    }
}

impl std::error::Error for OpenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            OpenError::Io(err) => Some(err),
            OpenError::NotUtf8 => None,
        }
    }
}

impl From<OpenError> for io::Error {
    fn from(err: OpenError) -> io::Error {
        match err {
            OpenError::Io(err) => err,
            OpenError::NotUtf8 => io::Error::new(io::ErrorKind::InvalidData, err.to_string()),
        }
    }
}

/// The original file's permissions couldn't be put on the file that
/// replaces it. When the new ones would let more people in, the save is
/// refused and this comes inside the `io::Error`; otherwise the file is
/// saved and [`Document::permissions_not_kept`] tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermissionsNotKept {
    /// Unix mode bits, as `chmod` takes them.
    pub original: u32,
    pub new: u32,
}

impl PermissionsNotKept {
    /// The refusal inside `err`, if that is what it carries.
    pub fn of(err: &io::Error) -> Option<&PermissionsNotKept> {
        err.get_ref()?.downcast_ref()
    }
}

impl fmt::Display for PermissionsNotKept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let PermissionsNotKept { original, new } = self;
        write!(f, "permissions not kept: {original:o} would become {new:o}")
    }
}

impl std::error::Error for PermissionsNotKept {}

/// Posição lógica do cursor no documento: linha e coluna em caracteres,
/// ambas 0-indexadas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Position {
    pub line: usize,
    pub column: usize,
}

/// A window's cursor over a `Document`: where it sits, and the other end
/// of an active selection, if any. Pulled out of `Document` so that two
/// windows can show the same buffer with independent cursors/selections
/// (docs/decisions/0015-windows.md §1) — `Document` still owns the rope
/// and every movement/editing *computation* (ADR 0001 keeps helix-core
/// isolated behind it); `Cursor` just carries the per-window state that
/// used to live as two fields directly on `Document`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cursor {
    pub position: usize,
    /// Mirrors `Document`'s old `selection_anchor` field, per-window now.
    pub selection_anchor: Option<usize>,
}

impl Cursor {
    /// A cursor at the very start of a document, with no selection.
    pub fn at_start() -> Self {
        Self::default()
    }

    /// Maps this cursor through a [`TextChange`] that happened on the
    /// `Document` it points at, so a window that did **not** perform the
    /// edit keeps pointing at the same logical place afterward (the
    /// editing window's own cursor is updated directly by whichever
    /// `Document` method performed the edit — this is only for every
    /// *other* window on the same buffer; see
    /// docs/decisions/0015-windows.md §1).
    ///
    /// Rule: a position strictly before `change.from` is unaffected. A
    /// position at or after `change.to` shifts by the same amount the
    /// text grew or shrank (`inserted.len() - removed.len()`, in
    /// characters). A position *inside* the edited range — including
    /// exactly at `change.from`, i.e. a cursor that was sitting right
    /// where someone else just inserted or deleted text — collapses to
    /// `change.from`: it did not "survive" inside the edit, so it ends up
    /// right before whatever replaced that range, consistent with how
    /// `Document::delete_region`/`replace_region` already place a
    /// *local* cursor at `from` after editing. This is deliberately
    /// different from the editing window's own cursor, which (for an
    /// insertion at its own position) moves *after* what it just typed —
    /// that forward-moving behavior comes from the direct `&mut Cursor`
    /// path in `Document::insert_char`/`insert_newline`, not from this
    /// function.
    pub fn after_change(self, change: &TextChange) -> Self {
        let inserted_chars = change.inserted.chars().count();
        let removed_chars = change.removed.chars().count();
        let map = |pos: usize| -> usize {
            if pos <= change.from {
                pos
            } else if pos >= change.to {
                pos - removed_chars + inserted_chars
            } else {
                change.from
            }
        };
        Cursor {
            position: map(self.position),
            selection_anchor: self.selection_anchor.map(map),
        }
    }
}

/// O objeto de um verbo (ver `ae_keys::Object`, docs/keys.md §4.3):
/// a região sobre a qual um verbo age, relativa ao cursor atual. Este
/// é o tipo equivalente do lado do documento — `ae-keys` não conhece
/// `Document`, então quem chama (`ae`) traduz de um pro outro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionObject {
    CharLeft,
    CharRight,
    LineStart,
    LineEnd,
    LineDown,
    LineUp,
    BufferEnd,
    BufferStart,
    WordBackward,
    WordForward,
    ParagraphForward,
    ParagraphBackward,
    CurrentLine,
    WholeBuffer,
}

/// O que uma mutação no documento mudou — posições em caracteres (no
/// documento *antes* da mudança), o texto que saiu e o que entrou.
/// Existe pra quem chama (hoje, `ae`, pra journalar no
/// `ae-history`) saber o que uma edição fez sem conhecer
/// `helix_core::Transaction` — ver docs/decisions/0001 e
/// docs/decisions/0005-historico-com-autoria.md §3.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextChange {
    pub from: usize,
    pub to: usize,
    pub removed: String,
    pub inserted: String,
}

/// The [`TextChange`]s `transaction` makes, reading the deleted text
/// from `before` (the rope *before* the transaction is applied) — the
/// only way to know what was removed, since `Operation::Delete` only
/// carries a character count.
///
/// One change per separate region the transaction touches (a run of
/// `Delete`/`Insert` with no `Retain` in between), in document order,
/// in **sequential coordinates**: each change's `from`/`to` are
/// offsets in the text as it is after every earlier change in the list
/// has been applied. That way replaying the list one change at a time
/// — journaling, syntax-highlight sync, `Cursor::after_change` for the
/// other windows — reproduces the transaction exactly, with every
/// consumer still handling one contiguous region at a time
/// (docs/decisions/0017-search-and-replace.md §5). Almost every
/// transaction is a single region; a replace-all, and its undo, are
/// the ones with many. A transaction that changes nothing yields an
/// empty list.
fn describe_transaction(before: &Rope, transaction: &Transaction) -> Vec<TextChange> {
    let mut changes = Vec::new();
    let mut old_pos = 0usize;
    // Characters added minus characters removed by the changes already
    // pushed — what turns an offset in `before` into an offset in the
    // text those changes produced.
    let mut delta = 0isize;
    let mut current: Option<TextChange> = None;

    fn close(current: &mut Option<TextChange>, changes: &mut Vec<TextChange>, delta: &mut isize) {
        if let Some(change) = current.take() {
            *delta +=
                change.inserted.chars().count() as isize - change.removed.chars().count() as isize;
            changes.push(change);
        }
    }

    for op in transaction.changes().changes() {
        match op {
            Operation::Retain(n) => {
                close(&mut current, &mut changes, &mut delta);
                old_pos += n;
            }
            Operation::Delete(n) => {
                let start = old_pos.checked_add_signed(delta).unwrap_or(0);
                let change = current.get_or_insert_with(|| TextChange {
                    from: start,
                    to: start,
                    removed: String::new(),
                    inserted: String::new(),
                });
                change
                    .removed
                    .push_str(&before.slice(old_pos..old_pos + n).to_string());
                change.to += n;
                old_pos += n;
            }
            Operation::Insert(text) => {
                let start = old_pos.checked_add_signed(delta).unwrap_or(0);
                let change = current.get_or_insert_with(|| TextChange {
                    from: start,
                    to: start,
                    removed: String::new(),
                    inserted: String::new(),
                });
                change.inserted.push_str(text);
            }
        }
    }
    close(&mut current, &mut changes, &mut delta);
    changes
}

/// Um buffer de texto editável, com desfazer. Não guarda mais cursor
/// nem seleção (ver [`Cursor`], extraído por docs/decisions/0015-
/// janelas.md §1 pra permitir mais de uma janela sobre o mesmo
/// documento): todo método que lia/mutava isso agora recebe um
/// `&Cursor`/`&mut Cursor` explícito, de quem chama.
pub struct Document {
    rope: Rope,
    history: history::History,
    path: Option<PathBuf>,
    /// The undo revision the buffer was at when last saved or loaded.
    /// "Modified" means being at any other one, so undoing or redoing
    /// back to it makes the buffer unmodified again.
    saved_revision: usize,
    line_ending: LineEnding,
    /// `mtime`/tamanho do arquivo em disco como o ae conhece por
    /// última vez (ao abrir, salvar ou recarregar) — a conferência
    /// barata de mudança externa (docs/decisions/0005 §1) compara
    /// isto contra o disco antes de ler qualquer conteúdo.
    disk_mtime: Option<SystemTime>,
    disk_len: Option<u64>,
    /// O conteúdo do arquivo como o ae conhece por última vez — não
    /// necessariamente igual a `rope` (que pode ter edições locais
    /// não salvas). É contra isto, não contra `rope`, que uma mudança
    /// externa é comparada: "mudou" significa "mudou no disco desde a
    /// última vez que o ae leu ou escreveu", independente de haver
    /// edição local pendente.
    disk_snapshot: Option<String>,
    /// Uma mudança externa foi detectada e ainda não foi resolvida —
    /// recarregada (`reload`) ou confirmada a sobrescrita (`save`
    /// chamado de propósito depois do aviso). Enquanto `true`, quem
    /// chama (`ae`) não deve salvar por cima sem perguntar.
    external_change_pending: bool,
    /// See [`Document::permissions_not_kept`].
    permissions_not_kept: Option<PermissionsNotKept>,
    /// Toda [`TextChange`] que passou por `apply()`/`undo()` desde a
    /// última `take_pending_changes()`, **em ordem** — uma fila, não
    /// um único valor: quem chama (`ae`) pode deixar passar
    /// mais de uma edição entre duas sincronizações (ex.: duas
    /// `replace_all` num buffer que não é o ativo, antes do próximo
    /// frame desenhar) e precisa de todas, não só a última, pra
    /// manter o destaque de sintaxe (`ae_syntax::Highlighter`)
    /// correto — ver docs/decisions/0010-destaque-de-sintaxe.md e a
    /// revisão do PR #47 (perda de edição com `Option` em vez de
    /// fila). `revision` é o contador de quantas edições este
    /// `Document` já sofreu — cresce 1 a cada `TextChange` empilhado
    /// aqui, nunca reiniciado por `take_pending_changes`, pra quem
    /// consome poder confirmar que não perdeu nenhuma no caminho
    /// (`revision_antes + mudanças.len() == revision_depois`). A
    /// mesma fila agora também alimenta o ajuste de cursor das
    /// janelas que não editaram (docs/decisions/0015-windows.md §1,
    /// `Cursor::after_change`) — um único percurso serve os dois
    /// consumidores.
    pending_changes: Vec<TextChange>,
    revision: u64,
}

impl Document {
    /// Um buffer vazio, sem arquivo associado.
    pub fn empty() -> Self {
        Self {
            rope: Rope::new(),
            history: history::History::default(),
            path: None,
            saved_revision: 0,
            line_ending: LineEnding::LF,
            disk_mtime: None,
            disk_len: None,
            disk_snapshot: None,
            external_change_pending: false,
            permissions_not_kept: None,
            pending_changes: Vec::new(),
            revision: 0,
        }
    }

    /// Abre o arquivo em `path`. Se o arquivo não existir ainda, retorna um
    /// buffer vazio com o caminho associado (para criar o arquivo ao
    /// salvar). Recusa arquivos que não são UTF-8 válido — nesse caso quem
    /// chama decide o que mostrar, mas nenhum `Document` chega a existir
    /// com o conteúdo inválido.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, OpenError> {
        let path = path.as_ref();
        let (rope, disk_mtime, disk_len, disk_snapshot) = match fs::File::open(path) {
            Ok(file) => {
                let rope = Rope::from_reader(BufReader::new(file)).map_err(|err| {
                    if err.kind() == io::ErrorKind::InvalidData {
                        OpenError::NotUtf8
                    } else {
                        OpenError::Io(err)
                    }
                })?;
                let metadata = fs::metadata(path).ok();
                let mtime = metadata.as_ref().and_then(|m| m.modified().ok());
                let len = metadata.map(|m| m.len());
                let snapshot = Some(rope.to_string());
                (rope, mtime, len, snapshot)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => (Rope::new(), None, None, None),
            Err(err) => return Err(OpenError::Io(err)),
        };
        let line_ending = line_ending::auto_detect_line_ending(&rope).unwrap_or(LineEnding::LF);
        tracing::info!(path = %path.display(), "documento aberto");
        Ok(Self {
            rope,
            history: history::History::default(),
            path: Some(path.to_path_buf()),
            saved_revision: 0,
            line_ending,
            disk_mtime,
            disk_len,
            disk_snapshot,
            external_change_pending: false,
            permissions_not_kept: None,
            pending_changes: Vec::new(),
            revision: 0,
        })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Whether the text differs from the last save or load.
    pub fn is_modified(&self) -> bool {
        self.history.current_revision() != self.saved_revision
    }

    /// Uma mudança externa foi detectada (por `check_external_change`)
    /// e ainda não foi resolvida — ver o campo `external_change_pending`.
    pub fn external_change_pending(&self) -> bool {
        self.external_change_pending
    }

    /// What the last save did to the file's permissions, if it couldn't
    /// keep them. They are never more open than they were: that save is
    /// refused.
    pub fn permissions_not_kept(&self) -> Option<PermissionsNotKept> {
        self.permissions_not_kept
    }

    /// The file on disk right now, as its modification time and size:
    /// two equal stamps mean nobody wrote to it in between. It says
    /// nothing about what ae last read. `None` without a file, or when
    /// it can't be looked at.
    pub fn disk_stamp(&self) -> Option<(SystemTime, u64)> {
        let metadata = fs::metadata(self.path.as_ref()?).ok()?;
        Some((metadata.modified().ok()?, metadata.len()))
    }

    /// Escreve o buffer no caminho associado, atomicamente (arquivo
    /// temporário na mesma pasta + fsync + rename por cima do original,
    /// preservando as permissões). Retorna `false` se o documento não
    /// tiver um caminho (ainda não há "salvar como"). Depois de salvar,
    /// o disco e a memória estão em sincronia — `external_change_pending`
    /// some, mesmo que estivesse pendente (salvar é como o ae resolve
    /// uma mudança externa escolhendo sobrescrever).
    pub fn save(&mut self) -> io::Result<bool> {
        let Some(path) = self.path.clone() else {
            return Ok(false);
        };
        self.permissions_not_kept = write_atomic(&path, &self.rope)?;
        self.saved_revision = self.history.current_revision();
        self.external_change_pending = false;
        if let Ok(metadata) = fs::metadata(&path) {
            self.disk_mtime = metadata.modified().ok();
            self.disk_len = Some(metadata.len());
        }
        self.disk_snapshot = Some(self.rope.to_string());
        tracing::info!(path = %path.display(), "documento salvo");
        Ok(true)
    }

    /// Confere o arquivo em disco contra o que o ae conhece —
    /// docs/decisions/0005 §1. Primeiro compara `mtime`/tamanho (um
    /// `stat`, barato); só lê o conteúdo de verdade se algum dos dois
    /// mudou (podem mudar sem o conteúdo mudar — um `touch`, por
    /// exemplo — por isso a leitura confirma antes de reportar uma
    /// mudança de verdade). `None` se não há caminho associado, ou se
    /// nada mudou. Atualiza o que o ae conhece do disco e marca
    /// `external_change_pending`, mas **não toca no buffer em
    /// memória** — quem chama decide se recarrega (`reload`).
    ///
    /// O `TextChange` devolvido trata o arquivo inteiro como a região
    /// afetada (`from: 0`, `to: <tamanho antigo>`) — uma mudança
    /// externa não tem uma transação nossa pra computar uma região
    /// exata menor, então o arquivo inteiro é a única região que se
    /// pode afirmar com certeza.
    pub fn check_external_change(&mut self) -> io::Result<Option<TextChange>> {
        let Some(path) = self.path.clone() else {
            return Ok(None);
        };

        let metadata = match fs::metadata(&path) {
            Ok(metadata) => Some(metadata),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err),
        };
        let mtime = metadata.as_ref().and_then(|m| m.modified().ok());
        let len = metadata.as_ref().map(|m| m.len());

        if mtime == self.disk_mtime && len == self.disk_len {
            return Ok(None);
        }

        let old_content = self.disk_snapshot.clone().unwrap_or_default();
        let new_content = match &metadata {
            Some(_) => fs::read_to_string(&path)?,
            None => String::new(),
        };

        self.disk_mtime = mtime;
        self.disk_len = len;
        self.disk_snapshot = metadata.as_ref().map(|_| new_content.clone());

        if new_content == old_content {
            return Ok(None);
        }

        self.external_change_pending = true;
        Ok(Some(TextChange {
            from: 0,
            to: old_content.chars().count(),
            removed: old_content,
            inserted: new_content,
        }))
    }

    /// What the file has now, if [`Self::check_external_change`] would
    /// say it changed; nothing is taken note of. Empty for a file that is
    /// gone.
    pub fn changed_on_disk(&self) -> io::Result<Option<String>> {
        let Some(path) = &self.path else {
            return Ok(None);
        };
        let metadata = match fs::metadata(path) {
            Ok(metadata) => Some(metadata),
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Err(err) => return Err(err),
        };
        let mtime = metadata.as_ref().and_then(|m| m.modified().ok());
        let len = metadata.as_ref().map(|m| m.len());
        if mtime == self.disk_mtime && len == self.disk_len {
            return Ok(None);
        }
        let content = match metadata {
            Some(_) => fs::read_to_string(path)?,
            None => String::new(),
        };
        let known = self.disk_snapshot.as_deref().unwrap_or_default();
        Ok((content != known).then_some(content))
    }

    /// Recarrega o buffer com o conteúdo atual do disco, descartando
    /// qualquer edição local não salva — a resposta a uma mudança
    /// externa detectada (ou simplesmente "sei que mudei isto fora do
    /// ae"). Sempre relê e atualiza o que o ae conhece do disco,
    /// independente de `check_external_change` já ter sido chamado.
    /// `None` se não há caminho associado, ou se o conteúdo já era
    /// igual (nesse caso só atualiza o registro interno). O buffer
    /// passa a corresponder ao disco, então fica como não-modificado
    /// — diferente de `replace_all` sozinho (usado por restaurar um
    /// checkpoint, que ainda salva depois). Quem chama é responsável
    /// por posicionar cada janela sobre este buffer com
    /// `Cursor::after_change` a partir do `TextChange` devolvido —
    /// `reload` em si não toca em nenhum cursor.
    pub fn reload(&mut self) -> io::Result<Option<TextChange>> {
        Ok(self.reload_through(&[])?.map(|(change, _)| change))
    }

    /// [`Self::reload`], going first through each text of `between`: each
    /// is an edit of its own to undo. Also the undo revision of each edit,
    /// the last being the one that leaves what is on disk.
    pub fn reload_through(
        &mut self,
        between: &[&str],
    ) -> io::Result<Option<(TextChange, Vec<usize>)>> {
        let Some(path) = self.path.clone() else {
            return Ok(None);
        };
        let content = fs::read_to_string(&path)?;
        if let Ok(metadata) = fs::metadata(&path) {
            self.disk_mtime = metadata.modified().ok();
            self.disk_len = Some(metadata.len());
        }
        self.disk_snapshot = Some(content.clone());
        self.external_change_pending = false;

        if content == self.rope {
            self.saved_revision = self.history.current_revision();
            return Ok(None);
        }
        // Goes through the normal `apply()` path (via `replace_all`), same
        // as before `Cursor` was pulled out of `Document` — a reload is
        // still undoable with `u`. `reload` has no single window of its
        // own, so it drives the edit with a throwaway `Cursor`: nothing
        // reads its position back here, and every real window watching
        // this buffer is repositioned by the caller afterward through
        // `Cursor::after_change` on the returned `TextChange`.
        let mut scratch = Cursor::at_start();
        let (to, removed) = (self.rope.len_chars(), self.rope.to_string());
        let mut revisions = Vec::new();
        for text in between.iter().copied().chain([content.as_str()]) {
            self.replace_all(&mut scratch, text);
            revisions.push(self.history.current_revision());
        }
        self.saved_revision = self.history.current_revision();
        let change = TextChange {
            from: 0,
            to,
            removed,
            inserted: content,
        };
        Ok(Some((change, revisions)))
    }

    pub fn len_lines(&self) -> usize {
        self.rope.len_lines()
    }

    /// O tamanho do buffer em caracteres — usado por quem precisa
    /// clampar uma posição (`ae`, ao reposicionar o cursor de
    /// toda janela que mostra este buffer depois de uma troca de
    /// conteúdo inteira como `reload`/`replace_all`, onde um mapeamento
    /// por `TextChange` não se aplica — ver docs/decisions/0015-
    /// windows.md §1).
    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    /// O conteúdo inteiro do buffer — para capturar um checkpoint
    /// (docs/decisions/0005 §4: "conteúdo atual dos buffers em
    /// memória, salvos ou não").
    pub fn full_text(&self) -> String {
        self.rope.to_string()
    }

    /// Toda [`TextChange`] confirmada (por `apply()`/`undo()`) desde
    /// a última chamada, **em ordem** — vazio se nada mudou. Pensado
    /// pra `ae` manter um `ae_syntax::Highlighter` por buffer
    /// em sincronia, sem reanalisar o arquivo inteiro a cada edição —
    /// ver docs/decisions/0010-destaque-de-sintaxe.md. Sempre as
    /// drena todas, mesmo que quem chame só tenha olhado um buffer
    /// que não é o ativo depois de várias edições — nunca perde a
    /// mais antiga pra guardar só a mais recente.
    pub fn take_pending_changes(&mut self) -> Vec<TextChange> {
        std::mem::take(&mut self.pending_changes)
    }

    /// Quantas edições este `Document` já sofreu (via `apply()`/
    /// `undo()`) desde que foi criado — nunca reiniciado por
    /// `take_pending_changes`. Quem consome a fila pode comparar
    /// `revision_antes + mudanças.len()` contra o valor atual pra
    /// confirmar que sincronizou tudo, nunca perdendo uma edição no
    /// meio (ver o campo `revision`).
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// O deslocamento em bytes do caractere `idx` — `ae_text`
    /// trabalha em caracteres (igual ao resto deste módulo), mas
    /// quem destaca sintaxe (Tree-sitter) precisa de bytes.
    pub fn char_to_byte(&self, idx: usize) -> usize {
        self.rope.char_to_byte(idx)
    }

    /// The character byte `byte` is in (or starts), for a byte offset
    /// at most the length.
    pub fn byte_to_char(&self, byte: usize) -> usize {
        self.rope.byte_to_char(byte)
    }

    /// Whether byte `byte` (at most the length) starts a character, or
    /// is the end.
    pub fn is_char_boundary(&self, byte: usize) -> bool {
        byte <= self.rope.len_bytes()
            && self.rope.char_to_byte(self.rope.byte_to_char(byte)) == byte
    }

    /// The line (from 0) byte `byte` is in, for a byte offset at most
    /// the length.
    pub fn byte_to_line(&self, byte: usize) -> usize {
        self.rope.byte_to_line(byte)
    }

    /// Line `line`'s bytes: where it starts, where its content ends
    /// (before its "\n" or "\r\n"), and where it ends, after its break.
    /// `line` is below `len_lines`.
    pub fn line_bytes(&self, line: usize) -> (usize, usize, usize) {
        let start = self.rope.line_to_byte(line);
        let end = self.rope.line_to_byte(line + 1);
        let mut content_end = end;
        if content_end > start && self.rope.byte(content_end - 1) == b'\n' {
            content_end -= 1;
            if content_end > start && self.rope.byte(content_end - 1) == b'\r' {
                content_end -= 1;
            }
        }
        (start, content_end, end)
    }

    /// The text between bytes `from` and `to`, which are character
    /// boundaries.
    pub fn text_in_bytes(&self, from: usize, to: usize) -> String {
        self.rope
            .slice(self.rope.byte_to_char(from)..self.rope.byte_to_char(to))
            .to_string()
    }

    /// A linha (0-indexada) que contém o caractere `idx`.
    pub fn char_to_line(&self, idx: usize) -> usize {
        self.rope.char_to_line(idx)
    }

    /// O deslocamento em bytes do início da linha `idx` (0-indexada).
    pub fn line_to_byte(&self, idx: usize) -> usize {
        self.rope.line_to_byte(idx)
    }

    /// O tamanho do buffer em bytes — o fim do intervalo que cobre o
    /// arquivo inteiro (`len_lines`/`full_text` são o equivalente em
    /// linhas/caracteres).
    pub fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    /// A largura visual (em células de terminal) do trecho entre
    /// `from` e `to` (em caracteres) — a mesma conta de
    /// `cursor_visual_column`, generalizada pra qualquer intervalo,
    /// não só "do início da linha até o cursor". Pensado pra quem
    /// quebra linha visualmente (`ae`, docs/decisions/0011-quebra-de-linha.md)
    /// achar a coluna do cursor relativa a um trecho visual
    /// específico de uma linha, não a linha inteira.
    ///
    /// Com `to < from`, devolve `0` (o laço simplesmente não roda) em
    /// vez de um resultado sem sentido — nunca um erro. É exatamente
    /// o que `ae::wrap::segment_index_for_char` usa de propósito
    /// pra um cursor sentado no espaço descartado de uma quebra (ADR
    /// 0011 §2): `to` é a posição real (antes do início do segmento
    /// que a busca escolheu), e `0` de largura é o que posiciona o
    /// cursor bem no início dele, nunca numa coluna inválida.
    pub fn visual_width_between(&self, from: usize, to: usize) -> usize {
        grapheme_width_between(&self.rope, from, to)
    }

    /// O inverso de [`Document::visual_width_between`]: o
    /// deslocamento (em caracteres) dentro de `from..to` que fica em
    /// `target_column` colunas visuais a partir de `from` — mesmo
    /// cálculo que `move_up`/`move_down` já usam pra preservar a
    /// coluna visual entre linhas, mas sobre um intervalo arbitrário
    /// em vez de presos ao início/fim de uma linha inteira, e sem
    /// mover o cursor (só devolve o deslocamento).
    pub fn char_offset_for_visual_column(
        &self,
        from: usize,
        to: usize,
        target_column: usize,
    ) -> usize {
        let mut pos = from;
        let mut width = 0;
        while pos < to {
            let next = graphemes::next_grapheme_boundary(self.rope.slice(..), pos);
            let grapheme_width = grapheme_width_between(&self.rope, pos, next);
            if width + grapheme_width > target_column {
                break;
            }
            width += grapheme_width;
            pos = next;
        }
        pos
    }

    /// Texto da linha `idx` (0-indexada), sem o terminador de linha.
    pub fn line(&self, idx: usize) -> Cow<'_, str> {
        let start = self.rope.line_to_char(idx);
        let end = line_ending::line_end_char_index(&self.rope.slice(..), idx);
        Cow::from(self.rope.slice(start..end))
    }

    /// Linha e coluna (em caracteres) de `cursor`, 0-indexadas.
    pub fn cursor_position(&self, cursor: &Cursor) -> Position {
        let line = self.rope.char_to_line(cursor.position);
        let line_start = self.rope.line_to_char(line);
        let column = grapheme_count(&self.rope, line_start, cursor.position);
        Position { line, column }
    }

    /// Coluna visual (em células de terminal) de `cursor` na linha atual —
    /// difere da coluna em caracteres quando há caracteres largos (CJK,
    /// emoji) antes do cursor.
    pub fn cursor_visual_column(&self, cursor: &Cursor) -> usize {
        let line = self.rope.char_to_line(cursor.position);
        let line_start = self.rope.line_to_char(line);
        grapheme_width_between(&self.rope, line_start, cursor.position)
    }

    pub fn move_left(&mut self, cursor: &mut Cursor) {
        cursor.position = graphemes::prev_grapheme_boundary(self.rope.slice(..), cursor.position);
    }

    pub fn move_right(&mut self, cursor: &mut Cursor) {
        cursor.position = graphemes::next_grapheme_boundary(self.rope.slice(..), cursor.position);
    }

    pub fn move_up(&mut self, cursor: &mut Cursor) {
        let line = self.rope.char_to_line(cursor.position);
        if line == 0 {
            return;
        }
        let target_column = self.cursor_visual_column(cursor);
        self.move_to_visual_column_on_line(cursor, line - 1, target_column);
    }

    pub fn move_down(&mut self, cursor: &mut Cursor) {
        let line = self.rope.char_to_line(cursor.position);
        if line + 1 >= self.rope.len_lines() {
            return;
        }
        let target_column = self.cursor_visual_column(cursor);
        self.move_to_visual_column_on_line(cursor, line + 1, target_column);
    }

    /// Vai para o início da linha atual (coluna 0), como `beginning-of-line`.
    pub fn move_to_line_start(&mut self, cursor: &mut Cursor) {
        let line = self.rope.char_to_line(cursor.position);
        cursor.position = self.rope.line_to_char(line);
    }

    /// Vai para o fim da linha atual, antes do terminador de linha, como
    /// `end-of-line`.
    pub fn move_to_line_end(&mut self, cursor: &mut Cursor) {
        let line = self.rope.char_to_line(cursor.position);
        cursor.position = line_ending::line_end_char_index(&self.rope.slice(..), line);
    }

    /// Vai para o início do buffer, como `beginning-of-buffer`.
    pub fn move_to_buffer_start(&mut self, cursor: &mut Cursor) {
        cursor.position = 0;
    }

    /// Vai para o fim do buffer, como `end-of-buffer`.
    pub fn move_to_buffer_end(&mut self, cursor: &mut Cursor) {
        cursor.position = self.rope.len_chars();
    }

    /// Move `cursor` para uma posição em caracteres, sem passar do fim
    /// do documento.
    pub fn set_cursor(&self, cursor: &mut Cursor, offset: usize) {
        cursor.position = offset.min(self.rope.len_chars());
    }

    /// Acha a primeira ocorrência de `query` a partir de `from`
    /// (inclusive), dando a volta pro início do documento se não achar
    /// antes do fim — como `isearch-forward`, mas sem parar quando a
    /// busca "sai" do documento. `None` se `query` for vazia ou não
    /// aparecer em lugar nenhum.
    pub fn find_from(&self, from: usize, query: &str) -> Option<usize> {
        let query: Vec<char> = query.chars().collect();
        if query.is_empty() {
            return None;
        }
        let len = self.rope.len_chars();
        if len == 0 {
            return None;
        }
        let from = from.min(len);
        (from..len)
            .chain(0..from)
            .find(|&pos| self.matches_at(pos, &query))
    }

    /// Marca o início de uma seleção no cursor atual — como
    /// `set-mark-command`. Mover o cursor depois disso estende a
    /// seleção; chamar de novo move a marca pro cursor atual.
    pub fn start_selection(&self, cursor: &mut Cursor) {
        cursor.selection_anchor = Some(cursor.position);
    }

    /// Seleciona o documento inteiro — como `mark-whole-buffer`.
    pub fn select_all(&mut self, cursor: &mut Cursor) {
        cursor.selection_anchor = Some(0);
        cursor.position = self.rope.len_chars();
    }

    /// Descarta a seleção ativa de `cursor`, se houver.
    pub fn clear_selection(&self, cursor: &mut Cursor) {
        cursor.selection_anchor = None;
    }

    /// Início e fim (em caracteres, start ≤ end) da seleção ativa de
    /// `cursor`, se houver uma.
    pub fn selection_range(&self, cursor: &Cursor) -> Option<(usize, usize)> {
        cursor.selection_anchor.map(|anchor| {
            if anchor <= cursor.position {
                (anchor, cursor.position)
            } else {
                (cursor.position, anchor)
            }
        })
    }

    /// O texto selecionado por `cursor`, se houver uma seleção (mesmo que
    /// vazia).
    pub fn selected_text(&self, cursor: &Cursor) -> Option<String> {
        let (start, end) = self.selection_range(cursor)?;
        Some(self.rope.slice(start..end).to_string())
    }

    /// Apaga o texto selecionado por `cursor` e descarta a seleção — como
    /// `kill-region`. Não faz nada se não houver seleção.
    pub fn delete_selection(&mut self, cursor: &mut Cursor) {
        let Some((start, end)) = self.selection_range(cursor) else {
            return;
        };
        self.delete_range(cursor, start, end);
        cursor.position = start;
        cursor.selection_anchor = None;
    }

    /// Posição absoluta (em caracteres) do início da linha `idx` — para
    /// quem renderiza a tela saber onde cada linha visível começa, ex.
    /// pra destacar a seleção.
    pub fn line_start_offset(&self, idx: usize) -> usize {
        self.rope.line_to_char(idx)
    }

    /// Vai para o início da linha `line` (1-indexada, como a maioria dos
    /// editores mostra o número de linha) — como `goto-line`. Números
    /// fora do documento vão para a primeira ou última linha.
    pub fn goto_line(&mut self, cursor: &mut Cursor, line: usize) {
        let target = line.saturating_sub(1).min(self.rope.len_lines() - 1);
        cursor.position = self.rope.line_to_char(target);
    }

    /// Vai para o próximo limite de palavra — como `forward-word`.
    pub fn move_word_forward(&mut self, cursor: &mut Cursor) {
        cursor.position = self.next_word_boundary(cursor.position);
    }

    /// Vai para o limite de palavra anterior — como `backward-word`.
    pub fn move_word_backward(&mut self, cursor: &mut Cursor) {
        cursor.position = self.prev_word_boundary(cursor.position);
    }

    /// Vai para o início do próximo parágrafo (a primeira linha não
    /// vazia depois de uma linha vazia) — como `forward-paragraph`.
    pub fn move_paragraph_forward(&mut self, cursor: &mut Cursor) {
        cursor.position = self.adjacent_paragraph_boundary(cursor, true);
    }

    /// Vai para o início do parágrafo anterior — como `backward-paragraph`.
    pub fn move_paragraph_backward(&mut self, cursor: &mut Cursor) {
        cursor.position = self.adjacent_paragraph_boundary(cursor, false);
    }

    /// A região (início, fim — início ≤ fim, em caracteres) que `object`
    /// descreve a partir de `cursor` — docs/keys.md §4.3. Pura: não
    /// move o cursor nem altera o documento, então serve tanto pra
    /// apagar/recortar (via [`Document::delete_region`]) quanto pra
    /// copiar (via [`Document::text_in`], sem apagar nada).
    pub fn region_for(&self, cursor: &Cursor, object: RegionObject) -> (usize, usize) {
        let pos = cursor.position;
        match object {
            RegionObject::CharLeft => (
                graphemes::prev_grapheme_boundary(self.rope.slice(..), pos),
                pos,
            ),
            RegionObject::CharRight => (
                pos,
                graphemes::next_grapheme_boundary(self.rope.slice(..), pos),
            ),
            RegionObject::LineStart => (self.rope.line_to_char(self.current_line(cursor)), pos),
            RegionObject::LineEnd => (
                pos,
                line_ending::line_end_char_index(&self.rope.slice(..), self.current_line(cursor)),
            ),
            RegionObject::WordBackward => (self.prev_word_boundary(pos), pos),
            RegionObject::WordForward => (pos, self.next_word_boundary(pos)),
            RegionObject::LineDown => {
                self.line_region(self.current_line(cursor), self.current_line(cursor) + 1)
            }
            RegionObject::LineUp => self.line_region(
                self.current_line(cursor).saturating_sub(1),
                self.current_line(cursor),
            ),
            RegionObject::BufferEnd => {
                self.line_region(self.current_line(cursor), self.rope.len_lines() - 1)
            }
            RegionObject::BufferStart => self.line_region(0, self.current_line(cursor)),
            RegionObject::ParagraphForward => {
                let target = self
                    .rope
                    .char_to_line(self.adjacent_paragraph_boundary(cursor, true));
                self.line_region(self.current_line(cursor), target)
            }
            RegionObject::ParagraphBackward => {
                let target = self
                    .rope
                    .char_to_line(self.adjacent_paragraph_boundary(cursor, false));
                self.line_region(target, self.current_line(cursor))
            }
            RegionObject::CurrentLine => {
                self.line_region(self.current_line(cursor), self.current_line(cursor))
            }
            RegionObject::WholeBuffer => (0, self.rope.len_chars()),
        }
    }

    /// O texto entre `from` e `to` (em caracteres), sem alterar o
    /// documento nem nenhum cursor — para copiar uma região.
    pub fn text_in(&self, from: usize, to: usize) -> String {
        self.rope.slice(from..to).to_string()
    }

    /// Apaga o texto entre `from` e `to` (em caracteres) e devolve o
    /// que foi apagado, para quem chama copiar pra área de
    /// transferência — para apagar ou recortar uma região. `cursor`
    /// vai para `from`.
    pub fn delete_region(&mut self, cursor: &mut Cursor, from: usize, to: usize) -> String {
        let text = self.rope.slice(from..to).to_string();
        self.delete_range(cursor, from, to);
        cursor.position = from;
        text
    }

    fn current_line(&self, cursor: &Cursor) -> usize {
        self.rope.char_to_line(cursor.position)
    }

    /// Linhas inteiras de `line_a` até `line_b` (em qualquer ordem),
    /// inclusive, com a quebra de linha de cada uma — exceto a última,
    /// se for a última linha do documento (sem quebra final).
    fn line_region(&self, line_a: usize, line_b: usize) -> (usize, usize) {
        let (lo, hi) = if line_a <= line_b {
            (line_a, line_b)
        } else {
            (line_b, line_a)
        };
        let start = self.rope.line_to_char(lo);
        let end = if hi + 1 < self.rope.len_lines() {
            self.rope.line_to_char(hi + 1)
        } else {
            self.rope.len_chars()
        };
        (start, end)
    }

    fn next_word_boundary(&self, from: usize) -> usize {
        let len = self.rope.len_chars();
        let mut pos = from;
        while pos < len && categorize_char(self.rope.char(pos)) != CharCategory::Word {
            pos += 1;
        }
        while pos < len && categorize_char(self.rope.char(pos)) == CharCategory::Word {
            pos += 1;
        }
        pos
    }

    fn prev_word_boundary(&self, from: usize) -> usize {
        let mut pos = from;
        while pos > 0 && categorize_char(self.rope.char(pos - 1)) != CharCategory::Word {
            pos -= 1;
        }
        while pos > 0 && categorize_char(self.rope.char(pos - 1)) == CharCategory::Word {
            pos -= 1;
        }
        pos
    }

    fn is_line_blank(&self, line: usize) -> bool {
        self.rope.line_to_char(line) == line_ending::line_end_char_index(&self.rope.slice(..), line)
    }

    /// Posição do início do parágrafo adjacente a `cursor` (`forward`: o
    /// próximo; senão, o anterior) — um parágrafo termina numa linha
    /// vazia.
    fn adjacent_paragraph_boundary(&self, cursor: &Cursor, forward: bool) -> usize {
        let total = self.rope.len_lines();
        let mut line = self.rope.char_to_line(cursor.position);
        if forward {
            while line < total && !self.is_line_blank(line) {
                line += 1;
            }
            while line < total && self.is_line_blank(line) {
                line += 1;
            }
            if line >= total {
                self.rope.len_chars()
            } else {
                self.rope.line_to_char(line)
            }
        } else {
            // Primeiro pula linhas em branco logo antes (o "vão" entre
            // parágrafos), depois pula o parágrafo em si — pra parar no
            // começo dele, não no meio.
            while line > 0 && self.is_line_blank(line - 1) {
                line -= 1;
            }
            while line > 0 && !self.is_line_blank(line - 1) {
                line -= 1;
            }
            self.rope.line_to_char(line)
        }
    }

    fn matches_at(&self, pos: usize, query: &[char]) -> bool {
        if pos + query.len() > self.rope.len_chars() {
            return false;
        }
        self.rope
            .chars_at(pos)
            .take(query.len())
            .eq(query.iter().copied())
    }

    fn move_to_visual_column_on_line(
        &mut self,
        cursor: &mut Cursor,
        line: usize,
        target_column: usize,
    ) {
        let line_start = self.rope.line_to_char(line);
        let line_end = line_ending::line_end_char_index(&self.rope.slice(..), line);
        cursor.position = self.char_offset_for_visual_column(line_start, line_end, target_column);
    }

    /// Insere uma quebra de linha no estilo do arquivo aberto (CRLF se o
    /// arquivo já usava CRLF, LF por padrão em buffers novos).
    pub fn insert_newline(&mut self, cursor: &mut Cursor) {
        let selection = Selection::point(cursor.position);
        let original = history::State {
            doc: self.rope.clone(),
            selection: selection.clone(),
        };
        let text: Tendril = self.line_ending.as_str().into();
        let transaction = Transaction::insert(&self.rope, &selection, text);
        self.apply(cursor, transaction, original);
        cursor.position = graphemes::next_grapheme_boundary(self.rope.slice(..), cursor.position);
    }

    pub fn insert_char(&mut self, cursor: &mut Cursor, ch: char) {
        let selection = Selection::point(cursor.position);
        let original = history::State {
            doc: self.rope.clone(),
            selection: selection.clone(),
        };
        let mut text = Tendril::new();
        text.push(ch);
        let transaction = Transaction::insert(&self.rope, &selection, text);
        self.apply(cursor, transaction, original);
        cursor.position = graphemes::next_grapheme_boundary(self.rope.slice(..), cursor.position);
    }

    pub fn delete_backward(&mut self, cursor: &mut Cursor) {
        if cursor.position == 0 {
            return;
        }
        let from = graphemes::prev_grapheme_boundary(self.rope.slice(..), cursor.position);
        let to = cursor.position;
        self.delete_range(cursor, from, to);
        cursor.position = from;
    }

    pub fn delete_forward(&mut self, cursor: &mut Cursor) {
        let to = graphemes::next_grapheme_boundary(self.rope.slice(..), cursor.position);
        if to == cursor.position {
            return;
        }
        self.delete_range(cursor, cursor.position, to);
    }

    fn delete_range(&mut self, cursor: &mut Cursor, from: usize, to: usize) {
        let original = history::State {
            doc: self.rope.clone(),
            selection: Selection::point(cursor.position),
        };
        let transaction = Transaction::delete(&self.rope, [(from, to)].into_iter());
        self.apply(cursor, transaction, original);
    }

    /// Applies a computed transaction: records the resulting
    /// [`TextChange`] (for syntax-highlight sync and for mapping every
    /// *other* window's cursor through `Cursor::after_change`), advances
    /// `revision`, mutates the rope, commits to the undo history, and
    /// clears `cursor`'s active selection — any edit invalidates it,
    /// same as before `Cursor` was pulled out of `Document` (otherwise
    /// the highlighted selection would keep growing together with the
    /// typed text).
    ///
    /// Returns the changes it queued (usually one; one per region for a
    /// multi-region transaction — see [`describe_transaction`]).
    /// `revision` advances by one per change, so a consumer of the
    /// queue can keep checking `revision_before + changes.len()`.
    fn apply(
        &mut self,
        cursor: &mut Cursor,
        transaction: Transaction,
        original: history::State,
    ) -> Vec<TextChange> {
        let changes = self.commit(transaction, original);
        cursor.selection_anchor = None;
        changes
    }

    /// [`Document::apply`] without a cursor: queues the changes,
    /// advances `revision`, mutates the rope and commits to the undo
    /// history, whose stored selection (`original.selection`) is what
    /// undo puts back (docs/decisions/0018-multiple-selections.md §3).
    fn commit(&mut self, transaction: Transaction, original: history::State) -> Vec<TextChange> {
        let changes = describe_transaction(&original.doc, &transaction);
        self.pending_changes.extend(changes.iter().cloned());
        self.revision += changes.len() as u64;
        transaction.apply(&mut self.rope);
        self.history.commit_revision(&transaction, &original);
        changes
    }

    /// Substitui o conteúdo inteiro do buffer por `new_text` — como
    /// restaurar um checkpoint (docs/decisions/0005 §7): passa pelo
    /// `apply()` normal, então entra no desfazer por tecla (`u`) e
    /// devolve o `TextChange` pra journalar com o comando
    /// `"restore-checkpoint"`. `cursor` é mantido se ainda cabe no
    /// novo texto, senão vai pro fim.
    pub fn replace_all(&mut self, cursor: &mut Cursor, new_text: &str) -> TextChange {
        let old_text = self.rope.to_string();
        let from = 0;
        let to = self.rope.len_chars();

        let selection = Selection::point(cursor.position);
        let original = history::State {
            doc: self.rope.clone(),
            selection: selection.clone(),
        };
        let tendril: Tendril = new_text.into();
        let transaction =
            Transaction::change(&self.rope, std::iter::once((from, to, Some(tendril))));
        self.apply(cursor, transaction, original);
        cursor.position = cursor.position.min(self.rope.len_chars());

        TextChange {
            from,
            to,
            removed: old_text,
            inserted: new_text.to_string(),
        }
    }

    /// Como `replace_all`, mas restrito à região entre `from` e `to`
    /// (em caracteres) — usado por comandos que editam por busca de
    /// texto exato em vez de reescrever o buffer inteiro
    /// (docs/decisions/0006-ia-trabalha-pelo-nas.md §3).
    pub fn replace_region(
        &mut self,
        cursor: &mut Cursor,
        from: usize,
        to: usize,
        new_text: &str,
    ) -> TextChange {
        let old_text = self.rope.slice(from..to).to_string();

        let selection = Selection::point(cursor.position);
        let original = history::State {
            doc: self.rope.clone(),
            selection: selection.clone(),
        };
        let tendril: Tendril = new_text.into();
        let transaction =
            Transaction::change(&self.rope, std::iter::once((from, to, Some(tendril))));
        self.apply(cursor, transaction, original);
        cursor.position = cursor.position.min(self.rope.len_chars());

        TextChange {
            from,
            to,
            removed: old_text,
            inserted: new_text.to_string(),
        }
    }

    /// Undoes the last edit for a window with a single cursor — see
    /// [`Document::undo_cursors`]; `cursor` ends up as the primary of
    /// the selection that edit started from.
    pub fn undo(&mut self, cursor: &mut Cursor) -> Option<Vec<TextChange>> {
        let mut cursors = Cursors::single(*cursor);
        let changes = self.undo_cursors(&mut cursors);
        *cursor = cursors.primary();
        changes
    }

    /// Undoes the last edit, returning what changed (to journal it) —
    /// `None` when there is nothing to undo.
    ///
    /// `cursors` (the window that asked) gets back the selection the
    /// undone edit started from — every range of a multi-cursor edit,
    /// and for one cursor the place the edit was made
    /// (docs/decisions/0018-multiple-selections.md §3). A range whose
    /// anchor equals its head comes back as a plain cursor. An edit
    /// that stored no selection leaves `cursors` clamped to the new
    /// length.
    ///
    /// Undoing a multi-region edit (a replace-all, a multi-cursor edit)
    /// is still **one** step, and yields one change per region, in the
    /// same sequential coordinates as [`describe_transaction`] — the
    /// caller journals them as one group
    /// (docs/decisions/0017-search-and-replace.md §5).
    pub fn undo_cursors(&mut self, cursors: &mut Cursors) -> Option<Vec<TextChange>> {
        let inversion = self.history.undo()?.clone();
        Some(self.travel(inversion, cursors))
    }

    /// Undoes every edit made since the last save or load, as one step
    /// for the caller: one set of changes, the selection the first of
    /// those edits started from. `None`, changing nothing, when the
    /// saved text isn't behind this point: nothing was edited since,
    /// the save itself was undone, or it was on a branch a later edit
    /// dropped.
    pub fn undo_to_saved(&mut self, cursors: &mut Cursors) -> Option<Vec<TextChange>> {
        let mut steps = 0usize;
        let mut whole: Option<Transaction> = None;
        while self.history.current_revision() != self.saved_revision {
            let Some(inversion) = self.history.undo().cloned() else {
                // The save isn't an ancestor: go back to where we were.
                // Redo follows the newest child, which is the way we came.
                for _ in 0..steps {
                    self.history.redo();
                }
                return None;
            };
            steps += 1;
            whole = Some(compose(whole, inversion));
        }
        Some(self.travel(whole?, cursors))
    }

    /// Brings back the edit the last undo took away — `None` when there
    /// is none. Linear: an edit made after an undo drops what was
    /// undone. `cursors` ends up where the edit left them.
    pub fn redo_cursors(&mut self, cursors: &mut Cursors) -> Option<Vec<TextChange>> {
        self.redo_while(cursors, |_| false)
    }

    /// Redoes one edit, then goes on for as long as `more` accepts the
    /// revision the next one leads to ([`Document::undo_revision`]), as
    /// one step for the caller. Lets the caller stop where the author
    /// of the edits changes.
    pub fn redo_while(
        &mut self,
        cursors: &mut Cursors,
        mut more: impl FnMut(usize) -> bool,
    ) -> Option<Vec<TextChange>> {
        let mut whole = self.history.redo()?.clone();
        while let Some(next) = self.history.redo().cloned() {
            if !more(self.history.current_revision()) {
                self.history.undo();
                break;
            }
            whole = compose(Some(whole), next);
        }
        // The last edit's cursors: the selection it started from, which
        // only its inversion stores, carried through it.
        let before = self.history.undo().and_then(|t| t.selection().cloned());
        let last = self.history.redo().expect("just undone");
        let selection = before.map(|selection| {
            let changes = last.changes();
            Selection::new(
                selection
                    .ranges()
                    .iter()
                    .map(|range| Range::point(changes.map_pos(range.head, Assoc::After)))
                    .collect(),
                selection.primary_index(),
            )
        });
        if let Some(selection) = selection {
            whole = whole.with_selection(selection);
        }
        Some(self.travel(whole, cursors))
    }

    /// The revision a redo would lead to, if there is one to redo.
    pub fn redo_revision(&mut self) -> Option<usize> {
        self.history.redo()?;
        let next = self.history.current_revision();
        self.history.undo();
        Some(next)
    }

    /// Which undo revision the buffer is at. Each edit makes a new one;
    /// undo and redo go back to existing ones. For a caller that keeps
    /// something about each edit, like who made it.
    pub fn undo_revision(&self) -> usize {
        self.history.current_revision()
    }

    /// Applies a transaction the undo history handed out (an undo, a
    /// redo, several of either composed), and puts `cursors` on the
    /// selection it carries.
    fn travel(&mut self, transaction: Transaction, cursors: &mut Cursors) -> Vec<TextChange> {
        let mut changes = describe_transaction(&self.rope, &transaction);
        // Composed edits can cancel out: text deleted, then typed back.
        changes.retain(|change| change.removed != change.inserted);
        self.pending_changes.extend(changes.iter().cloned());
        self.revision += changes.len() as u64;
        transaction.apply(&mut self.rope);
        let len = self.rope.len_chars();
        match transaction.selection() {
            Some(selection) => *cursors = cursors_from_selection(selection, len),
            None => {
                cursors.clear_anchors();
                cursors.clamp(len);
            }
        }
        changes
    }

    /// The matches of `query` and what each becomes, at most `limit` of
    /// them — over the whole document, or only inside `scope` (a
    /// character range, e.g. the active selection). Read-only: nothing
    /// changes until [`Document::apply_replacements`]
    /// (docs/decisions/0017-search-and-replace.md §4). `\n` in a regex
    /// replacement becomes this document's own line ending.
    pub fn find_replacements(
        &self,
        query: &CompiledQuery,
        scope: Option<(usize, usize)>,
        limit: usize,
    ) -> Replacements {
        let len = self.rope.len_chars();
        let range = match scope {
            Some((from, to)) => from.min(len)..to.min(len).max(from.min(len)),
            None => 0..len,
        };
        crate::replace::find(
            self.rope.slice(..),
            query,
            range,
            limit,
            self.line_ending.as_str(),
        )
    }

    /// Applies `replacements` (as [`Document::find_replacements`]
    /// returns them: in document order, not overlapping, over the text
    /// as it is now) as **one** transaction — one undo step, however
    /// many matches (docs/decisions/0017-search-and-replace.md §5).
    /// Returns one [`TextChange`] per changed region, in sequential
    /// coordinates; the caller journals them as one group. A
    /// replacement whose text equals what it replaces changes nothing
    /// and is left out; so is one that is out of bounds or overlaps
    /// the previous one (never the case for what `find_replacements`
    /// returns — a guard against a stale list, not a supported input).
    /// An empty result means nothing changed and nothing was committed.
    ///
    /// `cursor` (the window that asked) is mapped through the edit like
    /// any other window's: before a match it stays, inside one it moves
    /// to that match's start, after one it shifts.
    /// Applies `replacements` (sorted, as [`Document::apply_replacements`]
    /// takes them) as one undo step that remembers `cursors` as they
    /// were, and leaves them at `landed`, offsets into the new text, the
    /// primary at `primary`: an edit that says where its selections go,
    /// as a package's `buffer-edit` may (docs/ashilla.md). Undo brings
    /// the cursors back; redo carries them through the edit again.
    pub fn apply_replacements_landing(
        &mut self,
        cursors: &mut Cursors,
        replacements: &[Replacement],
        landed: Vec<Cursor>,
        primary: usize,
    ) -> Vec<TextChange> {
        let edits = self.replacement_edits(replacements);
        if edits.is_empty() {
            return Vec::new();
        }
        let original = history::State {
            doc: self.rope.clone(),
            selection: selection_of(cursors),
        };
        let transaction = Transaction::change(&self.rope, edits.into_iter());
        let changes = self.commit(transaction, original);
        *cursors = Cursors::from_ranges(landed, primary);
        cursors.clamp(self.rope.len_chars());
        changes
    }

    /// `replacements` as a transaction's edits: in order, in range, and
    /// not already the text they would put there.
    fn replacement_edits(
        &self,
        replacements: &[Replacement],
    ) -> Vec<(usize, usize, Option<Tendril>)> {
        let len = self.rope.len_chars();
        let mut previous_end = 0usize;
        let mut edits = Vec::new();
        for replacement in replacements {
            if replacement.from < previous_end
                || replacement.to > len
                || replacement.from > replacement.to
            {
                tracing::warn!(
                    from = replacement.from,
                    to = replacement.to,
                    "skipping an out-of-order or out-of-bounds replacement"
                );
                continue;
            }
            previous_end = replacement.to;
            if self.rope.slice(replacement.from..replacement.to) == replacement.text.as_str() {
                continue;
            }
            edits.push((
                replacement.from,
                replacement.to,
                Some(Tendril::from(replacement.text.as_str())),
            ));
        }
        edits
    }

    pub fn apply_replacements(
        &mut self,
        cursor: &mut Cursor,
        replacements: &[Replacement],
    ) -> Vec<TextChange> {
        let edits = self.replacement_edits(replacements);
        if edits.is_empty() {
            return Vec::new();
        }

        let original = history::State {
            doc: self.rope.clone(),
            selection: Selection::point(cursor.position),
        };
        let transaction = Transaction::change(&self.rope, edits.into_iter());
        let changes = self.apply(cursor, transaction, original);
        let mut mapped = *cursor;
        for change in &changes {
            mapped = mapped.after_change(change);
        }
        cursor.position = mapped.position.min(self.rope.len_chars());
        changes
    }
}

/// Where each cursor lands after [`Document::edit_each`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Landing {
    /// After the text that replaced its region — typing, pasting.
    AfterText,
    /// At the start of its region — deleting.
    AtStart,
}

/// Editing with many cursors (docs/decisions/0018-multiple-selections.md
/// §3): every method makes **one** transaction over every range of a
/// [`Cursors`] — one undo step that puts the whole set back — and
/// returns its changes in sequential coordinates, like every other edit.
impl Document {
    /// One edit per range: `edits[i]` replaces `from..to` with `text`
    /// for `cursors.ranges()[i]`. Regions that overlap are merged into
    /// one first (two cursors in one word deleting it); regions that
    /// change nothing are left out. Every range then becomes a plain
    /// cursor where `landing` says, and ranges that meet merge.
    /// Nothing to change leaves `cursors` alone and returns nothing.
    fn edit_each(
        &mut self,
        cursors: &mut Cursors,
        edits: Vec<(usize, usize, String)>,
        landing: Landing,
    ) -> Vec<TextChange> {
        debug_assert_eq!(edits.len(), cursors.len());
        let len = self.rope.len_chars();
        // (from, to, text, the ranges whose edit this region is)
        let mut indexed: Vec<(usize, usize, String, usize)> = edits
            .into_iter()
            .enumerate()
            .map(|(index, (from, to, text))| {
                let to = to.min(len);
                (from.min(to), to, text, index)
            })
            .collect();
        indexed.sort_by_key(|(from, to, ..)| (*from, *to));
        let mut regions: Vec<(usize, usize, String, Vec<usize>)> = Vec::new();
        for (from, to, text, index) in indexed {
            if let Some(last) = regions.last_mut()
                && from < last.1
            {
                last.1 = last.1.max(to);
                last.2.push_str(&text);
                last.3.push(index);
                continue;
            }
            regions.push((from, to, text, vec![index]));
        }
        let is_noop = |rope: &Rope, from: usize, to: usize, text: &str| {
            from == to && text.is_empty() || rope.slice(from..to) == text
        };
        if regions
            .iter()
            .all(|(from, to, text, _)| is_noop(&self.rope, *from, *to, text))
        {
            return Vec::new();
        }

        // Where every range lands, in the text after the edit.
        let mut landed = cursors.ranges().to_vec();
        let mut delta = 0isize;
        for (from, to, text, members) in &regions {
            let start = from.checked_add_signed(delta).unwrap_or(0);
            let text_len = text.chars().count();
            let at = match landing {
                Landing::AfterText => start + text_len,
                Landing::AtStart => start,
            };
            for &member in members {
                landed[member] = Cursor {
                    position: at,
                    selection_anchor: None,
                };
            }
            delta += text_len as isize - (to - from) as isize;
        }

        let original = history::State {
            doc: self.rope.clone(),
            selection: selection_of(cursors),
        };
        let changes = regions
            .into_iter()
            .filter(|(from, to, text, _)| !is_noop(&self.rope, *from, *to, text))
            .map(|(from, to, text, _)| {
                let text = (!text.is_empty()).then(|| Tendril::from(text.as_str()));
                (from, to, text)
            })
            .collect::<Vec<_>>();
        let transaction = Transaction::change(&self.rope, changes.into_iter());
        let applied = self.commit(transaction, original);
        *cursors = Cursors::from_ranges(landed, cursors.primary_index());
        applied
    }

    /// Inserts `text` at every head, verbatim; each cursor ends after
    /// it. Anchors are dropped, as typing with one cursor does.
    pub fn insert_at_cursors(&mut self, cursors: &mut Cursors, text: &str) -> Vec<TextChange> {
        let edits = cursors
            .ranges()
            .iter()
            .map(|range| (range.position, range.position, text.to_string()))
            .collect();
        self.edit_each(cursors, edits, Landing::AfterText)
    }

    /// A line break in the document's own style at every head.
    pub fn insert_newline_at_cursors(&mut self, cursors: &mut Cursors) -> Vec<TextChange> {
        let ending = self.line_ending.as_str().to_string();
        self.insert_at_cursors(cursors, &ending)
    }

    /// Pastes: `parts[i]` goes to range `i` when there is one part per
    /// range, otherwise every range gets all the parts joined with
    /// `\n` (docs/decisions/0018-multiple-selections.md §3). With
    /// selections, each selection is replaced; without, the text goes
    /// in at each head. Line breaks (`\n`, `\r\n`, a lone `\r`) become
    /// the document's own. One transaction — one undo step — however
    /// long the text and however many cursors.
    pub fn paste_at_cursors(&mut self, cursors: &mut Cursors, parts: &[String]) -> Vec<TextChange> {
        let ending = self.line_ending.as_str();
        let spread = parts.len() == cursors.len();
        let joined = normalize_line_endings(&parts.join("\n"), ending);
        let edits = cursors
            .ranges()
            .iter()
            .enumerate()
            .map(|(index, range)| {
                let (from, to) = range_bounds(range);
                let text = if spread {
                    normalize_line_endings(&parts[index], ending)
                } else {
                    joined.clone()
                };
                (from, to, text)
            })
            .collect();
        self.edit_each(cursors, edits, Landing::AfterText)
    }

    /// `Backspace` at every cursor: the grapheme before each head. A
    /// cursor at the start of the document is left where it is.
    pub fn delete_backward_at_cursors(&mut self, cursors: &mut Cursors) -> Vec<TextChange> {
        self.delete_object_at_cursors(cursors, RegionObject::CharLeft)
            .0
    }

    /// `Delete` at every cursor: the grapheme after each head.
    pub fn delete_forward_at_cursors(&mut self, cursors: &mut Cursors) -> Vec<TextChange> {
        self.delete_object_at_cursors(cursors, RegionObject::CharRight)
            .0
    }

    /// The text of `object`'s region for every range, in range order —
    /// for copying without deleting.
    pub fn object_texts(&self, cursors: &Cursors, object: RegionObject) -> Vec<String> {
        cursors
            .ranges()
            .iter()
            .map(|range| {
                let (from, to) = self.region_for(range, object);
                self.text_in(from, to)
            })
            .collect()
    }

    /// A new empty line below (or `above`) the line of every cursor,
    /// in the document's own line ending; each cursor ends on its new
    /// line. Cursors on the same line share one.
    pub fn open_line_at_cursors(&mut self, cursors: &mut Cursors, above: bool) -> Vec<TextChange> {
        let mut lines: Vec<usize> = cursors
            .ranges()
            .iter()
            .map(|range| self.current_line(range))
            .collect();
        let primary_line = lines[cursors.primary_index()];
        lines.dedup();
        let ending = self.line_ending.as_str();
        let ending_len = ending.chars().count();
        let mut landed = Vec::with_capacity(lines.len());
        let mut edits = Vec::with_capacity(lines.len());
        for (index, &line) in lines.iter().enumerate() {
            let at = if above {
                self.rope.line_to_char(line)
            } else {
                line_ending::line_end_char_index(&self.rope.slice(..), line)
            };
            let shift = ending_len * if above { index } else { index + 1 };
            landed.push(Cursor {
                position: at + shift,
                selection_anchor: None,
            });
            edits.push((at, at, Some(Tendril::from(ending))));
        }
        let original = history::State {
            doc: self.rope.clone(),
            selection: selection_of(cursors),
        };
        let transaction = Transaction::change(&self.rope, edits.into_iter());
        let changes = self.commit(transaction, original);
        let primary = lines.iter().position(|&l| l == primary_line).unwrap_or(0);
        *cursors = Cursors::from_ranges(landed, primary);
        changes
    }

    /// Deletes `object`'s region at every range (a verb with an object,
    /// docs/keys.md §5.3); each cursor ends at the start of what it
    /// removed. Also returns the text of each range's region, in range
    /// order, for the register.
    pub fn delete_object_at_cursors(
        &mut self,
        cursors: &mut Cursors,
        object: RegionObject,
    ) -> (Vec<TextChange>, Vec<String>) {
        let mut texts = Vec::with_capacity(cursors.len());
        let edits = cursors
            .ranges()
            .iter()
            .map(|range| {
                let (from, to) = self.region_for(range, object);
                texts.push(self.text_in(from, to));
                (from, to, String::new())
            })
            .collect();
        (self.edit_each(cursors, edits, Landing::AtStart), texts)
    }

    /// The selected text of every range, in range order; empty when
    /// there are no selections.
    pub fn selected_texts(&self, cursors: &Cursors) -> Vec<String> {
        if !cursors.has_selection() {
            return Vec::new();
        }
        cursors
            .ranges()
            .iter()
            .map(|range| {
                let (from, to) = range_bounds(range);
                self.text_in(from, to)
            })
            .collect()
    }

    /// Deletes every selection; each cursor ends where its selection
    /// started. Returns each selection's text, in range order. Without
    /// selections, nothing happens.
    pub fn delete_selections(&mut self, cursors: &mut Cursors) -> (Vec<TextChange>, Vec<String>) {
        let texts = self.selected_texts(cursors);
        if texts.is_empty() {
            return (Vec::new(), texts);
        }
        let edits = cursors
            .ranges()
            .iter()
            .map(|range| {
                let (from, to) = range_bounds(range);
                (from, to, String::new())
            })
            .collect();
        let changes = self.edit_each(cursors, edits, Landing::AtStart);
        // Empty selections change nothing, but they still end.
        cursors.clear_anchors();
        (changes, texts)
    }

    /// `cursor` moved one logical line down (`down`) or up — its head
    /// and its anchor each keep their visual column, clamped to the
    /// target line's end, like `move_down`/`move_up` — or `None` at the
    /// edge of the document. For adding a cursor on the next line
    /// (`v k`/`v l`, docs/decisions/0018-multiple-selections.md §2).
    pub fn cursor_on_adjacent_line(&self, cursor: &Cursor, down: bool) -> Option<Cursor> {
        let shift = |pos: usize| -> Option<usize> {
            let line = self.rope.char_to_line(pos);
            let target = if down {
                (line + 1 < self.rope.len_lines()).then_some(line + 1)?
            } else {
                line.checked_sub(1)?
            };
            let line_start = self.rope.line_to_char(line);
            let column = grapheme_width_between(&self.rope, line_start, pos);
            let target_start = self.rope.line_to_char(target);
            let target_end = line_ending::line_end_char_index(&self.rope.slice(..), target);
            Some(self.char_offset_for_visual_column(target_start, target_end, column))
        };
        Some(Cursor {
            position: shift(cursor.position)?,
            selection_anchor: match cursor.selection_anchor {
                Some(anchor) => Some(shift(anchor)?),
                None => None,
            },
        })
    }

    /// The word around `pos` — touching it from either side — as a
    /// character range, or `None` when `pos` touches no word character.
    pub fn word_at(&self, pos: usize) -> Option<(usize, usize)> {
        let len = self.rope.len_chars();
        let is_word =
            |at: usize| at < len && categorize_char(self.rope.char(at)) == CharCategory::Word;
        let seed = if is_word(pos) {
            pos
        } else if pos > 0 && is_word(pos - 1) {
            pos - 1
        } else {
            return None;
        };
        let mut start = seed;
        while start > 0 && is_word(start - 1) {
            start -= 1;
        }
        let mut end = seed;
        while is_word(end) {
            end += 1;
        }
        Some((start, end))
    }

    /// Whether `from..to` is exactly one whole word.
    pub fn is_whole_word(&self, from: usize, to: usize) -> bool {
        from < to && self.word_at(from) == Some((from, to))
    }

    /// The last occurrence of `query` starting before `before`,
    /// wrapping around to the end of the document — the way back of
    /// [`Document::find_from`], which matches the same way.
    pub fn find_before(&self, before: usize, query: &str) -> Option<usize> {
        let query: Vec<char> = query.chars().collect();
        if query.is_empty() {
            return None;
        }
        let len = self.rope.len_chars();
        let before = before.min(len);
        (0..before)
            .rev()
            .chain((before..len).rev())
            .find(|&pos| self.matches_at(pos, &query))
    }

    /// The first occurrence of `text` starting at or after `after`,
    /// wrapping around to the start of the document — exact case, and
    /// a whole word when `whole_word` — through the search engine of
    /// docs/decisions/0017-search-and-replace.md. `None` when there is
    /// none, or `text` is empty.
    pub fn find_occurrence(
        &self,
        text: &str,
        after: usize,
        whole_word: bool,
    ) -> Option<(usize, usize)> {
        let query = ReplaceQuery {
            pattern: text.to_string(),
            replacement: String::new(),
            regex: false,
            case: CaseMode::Sensitive,
            whole_word,
        }
        .compile()
        .ok()?;
        let len = self.rope.len_chars();
        let after = after.min(len);
        [(after, len), (0, len)].into_iter().find_map(|scope| {
            self.find_replacements(&query, Some(scope), 1)
                .items
                .first()
                .map(|found| (found.from, found.to))
        })
    }
}

/// `next` after `whole`, as one transaction, with `next`'s selection.
fn compose(whole: Option<Transaction>, next: Transaction) -> Transaction {
    match whole {
        Some(whole) => whole.compose(next),
        None => next,
    }
}

/// Start and end of a range, `start <= end` (a plain cursor is an empty
/// range at its head).
fn range_bounds(range: &Cursor) -> (usize, usize) {
    match range.selection_anchor {
        Some(anchor) => (anchor.min(range.position), anchor.max(range.position)),
        None => (range.position, range.position),
    }
}

/// Every line break in `text` (`\r\n`, `\n`, a lone `\r`) as `ending`.
fn normalize_line_endings(text: &str, ending: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str(ending);
            }
            '\n' => out.push_str(ending),
            _ => out.push(c),
        }
    }
    out
}

/// `cursors` as the helix `Selection` the undo history stores.
fn selection_of(cursors: &Cursors) -> Selection {
    let ranges = cursors
        .ranges()
        .iter()
        .map(|range| {
            Range::new(
                range.selection_anchor.unwrap_or(range.position),
                range.position,
            )
        })
        .collect();
    Selection::new(ranges, cursors.primary_index())
}

/// A stored selection back as [`Cursors`], clamped to `len`: a range
/// whose anchor is its head is a plain cursor.
fn cursors_from_selection(selection: &Selection, len: usize) -> Cursors {
    let ranges = selection
        .ranges()
        .iter()
        .map(|range| {
            let head = range.head.min(len);
            let anchor = range.anchor.min(len);
            Cursor {
                position: head,
                selection_anchor: (anchor != head).then_some(anchor),
            }
        })
        .collect();
    Cursors::from_ranges(ranges, selection.primary_index())
}

/// Escreve `rope` em `path` atomicamente: cria um arquivo temporário na
/// mesma pasta do arquivo *real* (seguindo a cadeia de symlinks, se
/// `path` for um link — para não substituir o link por um arquivo
/// comum, o que quebraria ferramentas como o GNU stow), copia as
/// permissões do arquivo original se ele existir, sincroniza o conteúdo
/// em disco (fsync) e só então substitui o arquivo real por rename. Se
/// o arquivo real ainda não existir, usa 0o666 como os demais editores
/// (ex.: `File::create`) — o kernel aplica o umask do processo por
/// cima, então o resultado típico é 0o644.
///
/// Returns the permissions it couldn't keep, if any ([`keep_permissions`]).
fn write_atomic(path: &Path, rope: &Rope) -> io::Result<Option<PermissionsNotKept>> {
    let real_path = resolve_symlink_target(path)?;
    let dir = match real_path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };

    let mut builder = tempfile::Builder::new();
    let original = fs::metadata(&real_path).map(|m| m.permissions()).ok();
    match &original {
        Some(permissions) => {
            builder.permissions(permissions.clone());
        }
        None => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                builder.permissions(fs::Permissions::from_mode(0o666));
            }
        }
    }
    let tmp = builder.tempfile_in(dir).map_err(without_its_path)?;
    #[cfg(unix)]
    let not_kept = match original {
        Some(original) => keep_permissions(tmp.as_file(), original, fs::File::set_permissions)?,
        None => None,
    };
    #[cfg(not(unix))]
    let not_kept = None;

    // Flushed here because dropping a `BufWriter` ignores the error, and
    // the end of the file would be lost.
    let mut writer = BufWriter::new(tmp.as_file());
    rope.write_to(&mut writer)?;
    writer.flush()?;
    drop(writer);
    tmp.as_file().sync_all()?;
    tmp.persist(&real_path).map_err(|err| err.error)?;

    // fsync do diretório é uma garantia extra de durabilidade do rename;
    // não é crítico o bastante para falhar o salvamento se não der.
    if let Ok(dir_file) = fs::File::open(dir) {
        let _ = dir_file.sync_all();
    }

    Ok(not_kept)
}

/// `tempfile` ends its errors with the temporary file's name: a random
/// one, of a file that isn't there, and nothing to you. It gives the
/// error without it in no other way.
fn without_its_path(err: io::Error) -> io::Error {
    match err.to_string().split_once(" at path ") {
        Some((what, _)) => io::Error::new(err.kind(), what),
        None => err,
    }
}

/// Puts `original` on `file`, still empty, which was created with those
/// permissions less the umask's bits. Here the umask doesn't apply, but
/// a file system may refuse any change. Then the save is refused only
/// if the file is more open than the original; if less, saving matters
/// more, and what was lost is returned. `set` is
/// `File::set_permissions`, or a test's refusal.
#[cfg(unix)]
fn keep_permissions(
    file: &fs::File,
    original: fs::Permissions,
    set: impl Fn(&fs::File, fs::Permissions) -> io::Result<()>,
) -> io::Result<Option<PermissionsNotKept>> {
    use std::os::unix::fs::PermissionsExt;

    if file.metadata()?.permissions() == original {
        return Ok(None);
    }
    // Judged by the result, not by the error: some file systems ignore
    // the change and say it worked.
    let refused = set(file, original.clone()).err();
    let lost = PermissionsNotKept {
        original: original.mode() & 0o7777,
        new: file.metadata()?.permissions().mode() & 0o7777,
    };
    if lost.new == lost.original {
        return Ok(None);
    }
    tracing::warn!(error = ?refused, "{lost}");
    if lost.new & !lost.original != 0 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, lost));
    }
    Ok(Some(lost))
}

/// Se `path` for um symlink, segue a cadeia inteira até o arquivo real
/// (para o rename do salvamento acontecer nele, mantendo o link
/// intacto). Se não for um symlink (ou não existir ainda), devolve o
/// próprio `path`.
fn resolve_symlink_target(path: &Path) -> io::Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => fs::canonicalize(path),
        _ => Ok(path.to_path_buf()),
    }
}

/// Conta quantos graphemes existem entre `from` e `to` (em caracteres).
fn grapheme_count(rope: &Rope, from: usize, to: usize) -> usize {
    let slice = rope.slice(..);
    let mut pos = from;
    let mut count = 0;
    while pos < to {
        pos = graphemes::next_grapheme_boundary(slice, pos);
        count += 1;
    }
    count
}

/// Soma a largura visual (em células de terminal) dos graphemes entre
/// `from` e `to` (em caracteres).
fn grapheme_width_between(rope: &Rope, from: usize, to: usize) -> usize {
    let slice = rope.slice(..);
    let mut pos = from;
    let mut width = 0;
    while pos < to {
        let next = graphemes::next_grapheme_boundary(slice, pos);
        let text = Cow::from(rope.slice(pos..next));
        width += graphemes::grapheme_width(&text);
        pos = next;
    }
    width
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc_text(doc: &Document) -> String {
        doc.rope.to_string()
    }

    #[test]
    fn insere_apaga_e_desfaz_com_transaction_e_history() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        assert_eq!(doc_text(&doc), "ola mundo");
        assert!(doc.is_modified());

        // apaga "mundo" (5 caracteres) com backspace
        for _ in 0.."mundo".chars().count() {
            doc.delete_backward(&mut cursor);
        }
        assert_eq!(doc_text(&doc), "ola ");

        // desfaz as 5 remoções, uma por revisão
        for _ in 0.."mundo".chars().count() {
            assert!(doc.undo(&mut cursor).is_some());
        }
        assert_eq!(doc_text(&doc), "ola mundo");

        // desfaz também as 9 inserções, até a raiz do histórico
        for _ in 0.."ola mundo".chars().count() {
            assert!(doc.undo(&mut cursor).is_some());
        }
        assert_eq!(doc_text(&doc), "");
        assert!(
            doc.undo(&mut cursor).is_none(),
            "não há mais nada para desfazer na raiz"
        );
    }

    #[test]
    fn full_text_devolve_o_conteudo_inteiro() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola\nmundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        assert_eq!(doc.full_text(), "ola\nmundo");
    }

    #[test]
    fn pending_changes_refletem_cada_edicao_e_sao_consumidas_de_uma_vez() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        assert!(doc.take_pending_changes().is_empty());
        assert_eq!(doc.revision(), 0);

        doc.insert_char(&mut cursor, 'a');
        let changes = doc.take_pending_changes();
        assert_eq!(changes.len(), 1);
        assert_eq!((changes[0].from, changes[0].to), (0, 0));
        assert_eq!(changes[0].inserted, "a");
        assert_eq!(doc.revision(), 1);
        // consumida — não aparece de novo sem outra edição.
        assert!(doc.take_pending_changes().is_empty());

        doc.delete_backward(&mut cursor);
        let changes = doc.take_pending_changes();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].removed, "a");
        assert_eq!(doc.revision(), 2);

        doc.undo(&mut cursor);
        assert_eq!(
            doc.take_pending_changes().len(),
            1,
            "undo também deveria deixar uma mudança pendente"
        );
        assert_eq!(doc.revision(), 3);
    }

    #[test]
    fn pending_changes_acumula_mais_de_uma_edicao_sem_perder_nenhuma() {
        // A revisão do PR #47: duas edições antes de uma sincronização
        // (ex.: um buffer de fundo recebendo duas `replace_all` antes
        // do próximo frame) não podem perder a primeira — `Option`
        // (versão anterior) sobrescrevia; `Vec` acumula as duas, em
        // ordem.
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        doc.insert_char(&mut cursor, 'a');
        doc.insert_char(&mut cursor, 'b');
        doc.insert_char(&mut cursor, 'c');

        let changes = doc.take_pending_changes();
        assert_eq!(changes.len(), 3);
        assert_eq!(changes[0].inserted, "a");
        assert_eq!(changes[1].inserted, "b");
        assert_eq!(changes[2].inserted, "c");
        assert_eq!(doc.revision(), 3);
    }

    #[test]
    fn char_to_byte_e_line_to_byte_contam_bytes_nao_caracteres() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "á\nb".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        // "á" ocupa 2 bytes em UTF-8; "\n" é o 3º caractere (índice 2
        // em `char_to_byte`), no byte 3.
        assert_eq!(doc.char_to_byte(0), 0);
        assert_eq!(doc.char_to_byte(2), 3);
        assert_eq!(doc.char_to_line(2), 1);
        assert_eq!(doc.line_to_byte(1), 3);
        assert_eq!(doc.len_bytes(), "á\nb".len());
    }

    #[test]
    fn visual_width_between_e_char_offset_for_visual_column_sao_inversos() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        // "ab猫cd" (5 caracteres) — "猫" é largura 2 (CJK); o resto,
        // largura 1 cada. Larguras acumuladas: a=1 b=2 猫=4 c=5 d=6.
        for ch in "ab猫cd".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        assert_eq!(doc.visual_width_between(0, 5), 6);
        // Uma coluna alvo que cai *dentro* de um grapheme largo arredonda
        // pro início dele, nunca o atravessa (mesma regra de
        // `move_to_visual_column_on_line`).
        assert_eq!(doc.char_offset_for_visual_column(0, 5, 2), 2);
        assert_eq!(doc.char_offset_for_visual_column(0, 5, 3), 2);
        assert_eq!(doc.char_offset_for_visual_column(0, 5, 4), 3);
        // Um intervalo que não começa no início da linha também funciona
        // — é o que uma linha visual (um segmento de uma quebra) usa.
        assert_eq!(doc.visual_width_between(3, 5), 2);
        assert_eq!(doc.char_offset_for_visual_column(3, 5, 1), 4);
    }

    #[test]
    fn visual_width_between_com_to_menor_que_from_e_zero() {
        // ADR 0011 §2: `ae::wrap` conta com isto pra posicionar
        // o cursor no início de um segmento quando ele está, na
        // verdade, um pouco antes dele (o espaço descartado de uma
        // quebra) — nunca um `usize` que estourasse por subtração.
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        assert_eq!(doc.visual_width_between(5, 3), 0);
    }

    #[test]
    fn replace_all_troca_o_conteudo_e_e_desfazivel() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "velho".chars() {
            doc.insert_char(&mut cursor, ch);
        }

        let change = doc.replace_all(&mut cursor, "novo conteudo");
        assert_eq!(change.from, 0);
        assert_eq!(change.to, 5); // "velho" tinha 5 caracteres
        assert_eq!(change.removed, "velho");
        assert_eq!(change.inserted, "novo conteudo");
        assert_eq!(doc_text(&doc), "novo conteudo");
        assert!(doc.is_modified());

        assert!(doc.undo(&mut cursor).is_some());
        assert_eq!(doc_text(&doc), "velho");
    }

    #[test]
    fn replace_all_mantem_o_cursor_se_ainda_cabe_senao_vai_pro_fim() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.set_cursor(&mut cursor, 4);

        doc.replace_all(&mut cursor, "abc"); // mais curto que a posição 4
        assert_eq!(
            cursor.position, 3,
            "cursor deveria ter sido ajustado pro fim do novo texto"
        );

        doc.set_cursor(&mut cursor, 1);
        doc.replace_all(&mut cursor, "um texto bem mais longo");
        assert_eq!(
            cursor.position, 1,
            "cursor que ainda cabe não deveria mudar"
        );
    }

    #[test]
    fn check_external_change_nada_mudou_e_none() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("arquivo.txt");
        fs::write(&path, "conteudo").unwrap();

        let mut doc = Document::open(&path).expect("abrir deve funcionar");
        assert_eq!(doc.check_external_change().unwrap(), None);
        assert!(!doc.external_change_pending());
    }

    #[test]
    fn check_external_change_detecta_conteudo_novo_no_disco() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("arquivo.txt");
        fs::write(&path, "original").unwrap();

        let mut doc = Document::open(&path).expect("abrir deve funcionar");
        // dorme um pouco pra garantir um mtime diferente em sistemas
        // de arquivo com granularidade grosseira.
        std::thread::sleep(std::time::Duration::from_millis(10));
        fs::write(&path, "mudou por fora").unwrap();

        let change = doc
            .check_external_change()
            .unwrap()
            .expect("deveria ter detectado a mudança");
        assert_eq!(change.removed, "original");
        assert_eq!(change.inserted, "mudou por fora");
        assert!(doc.external_change_pending());

        // a segunda chamada não detecta nada novo — já está ciente.
        assert_eq!(doc.check_external_change().unwrap(), None);
    }

    #[test]
    fn check_external_change_touch_sem_mudar_conteudo_nao_reporta_mudanca() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("arquivo.txt");
        fs::write(&path, "conteudo").unwrap();

        let mut doc = Document::open(&path).expect("abrir deve funcionar");
        std::thread::sleep(std::time::Duration::from_millis(10));
        fs::write(&path, "conteudo").unwrap(); // "touch": mtime muda, conteúdo não

        assert_eq!(doc.check_external_change().unwrap(), None);
        assert!(!doc.external_change_pending());
    }

    #[test]
    fn check_external_change_detecta_arquivo_apagado() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("arquivo.txt");
        fs::write(&path, "conteudo").unwrap();

        let mut doc = Document::open(&path).expect("abrir deve funcionar");
        fs::remove_file(&path).unwrap();

        let change = doc
            .check_external_change()
            .unwrap()
            .expect("deveria ter detectado a remoção");
        assert_eq!(change.removed, "conteudo");
        assert_eq!(change.inserted, "");
    }

    #[test]
    fn check_external_change_sem_caminho_e_none() {
        let mut doc = Document::empty();
        assert_eq!(doc.check_external_change().unwrap(), None);
    }

    #[test]
    fn reload_atualiza_o_buffer_e_fica_nao_modificado() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("arquivo.txt");
        fs::write(&path, "original").unwrap();

        let mut doc = Document::open(&path).expect("abrir deve funcionar");
        let mut cursor = Cursor::at_start();
        doc.insert_char(&mut cursor, 'X'); // edição local não salva
        assert!(doc.is_modified());

        fs::write(&path, "mudou por fora").unwrap();
        doc.check_external_change().unwrap();
        assert!(doc.external_change_pending());

        let change = doc.reload().unwrap().expect("deveria ter recarregado");
        assert_eq!(change.inserted, "mudou por fora");
        assert_eq!(doc_text(&doc), "mudou por fora");
        assert!(!doc.is_modified(), "recarregar sincroniza com o disco");
        assert!(!doc.external_change_pending());
    }

    #[test]
    fn reload_com_conteudo_ja_igual_devolve_none() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("arquivo.txt");
        fs::write(&path, "conteudo").unwrap();

        let mut doc = Document::open(&path).expect("abrir deve funcionar");
        assert_eq!(doc.reload().unwrap(), None);
    }

    #[test]
    fn reload_sem_caminho_e_none() {
        let mut doc = Document::empty();
        assert_eq!(doc.reload().unwrap(), None);
    }

    #[test]
    fn undo_devolve_o_text_change_da_edicao_desfeita() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ab".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        // desfaz a inserção de 'b' (a segunda revisão)
        let change = doc
            .undo(&mut cursor)
            .expect("deveria ter algo pra desfazer")
            .remove(0);
        assert_eq!(change.from, 1);
        assert_eq!(change.to, 2);
        assert_eq!(change.removed, "b");
        assert_eq!(change.inserted, "");
        assert_eq!(doc_text(&doc), "a");

        doc.insert_char(&mut cursor, 'b');
        doc.move_to_buffer_start(&mut cursor);
        doc.delete_forward(&mut cursor); // apaga 'a', documento agora é "b"
        let change = doc
            .undo(&mut cursor)
            .expect("deveria ter algo pra desfazer")
            .remove(0);
        assert_eq!(change.from, 0);
        assert_eq!(change.to, 0);
        assert_eq!(change.removed, "");
        assert_eq!(change.inserted, "a");
        assert_eq!(doc_text(&doc), "ab");
    }

    #[test]
    fn delete_forward_remove_o_caractere_a_frente_do_cursor() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "abc".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.move_left(&mut cursor);
        doc.move_left(&mut cursor);
        doc.delete_forward(&mut cursor); // remove o "b", que fica entre "a" e "c"
        assert_eq!(doc_text(&doc), "ac");
    }

    #[test]
    fn navega_por_graphemes_com_largura_visual_correta() {
        // "é", "ç", "ã" são 1 caractere e 1 coluna visual; "🙂" e os
        // caracteres CJK ("日", "本", "語") são 1 caractere mas 2 colunas
        // visuais (confirmado com helix_core::graphemes::grapheme_width).
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        let text = "café 🙂日本語";
        for ch in text.chars() {
            doc.insert_char(&mut cursor, ch);
        }
        assert_eq!(doc_text(&doc), text);

        let grapheme_count = text.chars().count();
        for _ in 0..grapheme_count {
            doc.move_left(&mut cursor);
        }
        assert_eq!(
            doc.cursor_position(&cursor),
            Position { line: 0, column: 0 }
        );
        assert_eq!(doc.cursor_visual_column(&cursor), 0);

        // "café " = 5 caracteres e 5 colunas visuais
        for _ in 0..5 {
            doc.move_right(&mut cursor);
        }
        assert_eq!(doc.cursor_position(&cursor).column, 5);
        assert_eq!(doc.cursor_visual_column(&cursor), 5);

        // "🙂" é 1 caractere, mas ocupa 2 colunas visuais
        doc.move_right(&mut cursor);
        assert_eq!(doc.cursor_position(&cursor).column, 6);
        assert_eq!(doc.cursor_visual_column(&cursor), 7);

        // "日" também é 1 caractere e ocupa 2 colunas visuais
        doc.move_right(&mut cursor);
        assert_eq!(doc.cursor_position(&cursor).column, 7);
        assert_eq!(doc.cursor_visual_column(&cursor), 9);
    }

    #[test]
    fn move_up_e_down_preservam_a_coluna_visual_entre_linhas() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "日本語\nab".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        // cursor no fim de "ab" (linha 1, coluna visual 2)
        assert_eq!(
            doc.cursor_position(&cursor),
            Position { line: 1, column: 2 }
        );

        doc.move_up(&mut cursor);
        // na linha 0, coluna visual 2 cai no meio de "本" (que ocupa as
        // colunas 2-3); como não cabe inteiro, o cursor fica antes dele
        assert_eq!(
            doc.cursor_position(&cursor),
            Position { line: 0, column: 1 }
        );
        assert_eq!(doc.cursor_visual_column(&cursor), 2);

        doc.move_down(&mut cursor);
        assert_eq!(
            doc.cursor_position(&cursor),
            Position { line: 1, column: 2 }
        );
    }

    #[test]
    fn move_to_line_e_buffer_start_end() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "um\ndois\ntres".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        // cursor no fim de "tres" (linha 2)
        doc.move_to_line_start(&mut cursor);
        assert_eq!(
            doc.cursor_position(&cursor),
            Position { line: 2, column: 0 }
        );

        doc.move_to_line_end(&mut cursor);
        assert_eq!(
            doc.cursor_position(&cursor),
            Position { line: 2, column: 4 }
        );

        doc.move_to_buffer_start(&mut cursor);
        assert_eq!(
            doc.cursor_position(&cursor),
            Position { line: 0, column: 0 }
        );

        doc.move_to_buffer_end(&mut cursor);
        assert_eq!(
            doc.cursor_position(&cursor),
            Position { line: 2, column: 4 }
        );
    }

    #[test]
    fn cursor_offset_e_set_cursor() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "abc".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        assert_eq!(cursor.position, 3);
        doc.set_cursor(&mut cursor, 1);
        assert_eq!(cursor.position, 1);
        doc.set_cursor(&mut cursor, 100); // além do fim: fica no fim
        assert_eq!(cursor.position, 3);
    }

    #[test]
    fn find_from_acha_a_frente_do_cursor() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo ola de novo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        // a primeira ocorrência de "ola" a partir de 4 (depois do primeiro
        // "ola ") é a segunda ocorrência, em "ola de novo"
        assert_eq!(doc.find_from(4, "ola"), Some(10));
    }

    #[test]
    fn find_from_da_a_volta_pro_inicio_se_nao_achar_antes_do_fim() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        // só há uma ocorrência de "ola", antes de onde a busca começa —
        // dá a volta e encontra no início.
        assert_eq!(doc.find_from(5, "ola"), Some(0));
    }

    #[test]
    fn find_from_nao_acha_o_que_nao_existe_ou_consulta_vazia() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        assert_eq!(doc.find_from(0, "xyz"), None);
        assert_eq!(doc.find_from(0, ""), None);
    }

    #[test]
    fn selecao_estende_com_o_movimento_do_cursor() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.move_to_buffer_start(&mut cursor);
        doc.start_selection(&mut cursor);
        assert_eq!(doc.selection_range(&cursor), Some((0, 0)));

        for _ in 0..3 {
            doc.move_right(&mut cursor);
        }
        assert_eq!(doc.selection_range(&cursor), Some((0, 3)));
        assert_eq!(doc.selected_text(&cursor), Some("ola".to_string()));
    }

    #[test]
    fn selecao_funciona_com_a_ancora_depois_do_cursor_tambem() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        // âncora em 9 (fim), cursor volta pro início: intervalo (0, 9)
        doc.start_selection(&mut cursor);
        doc.move_to_buffer_start(&mut cursor);
        assert_eq!(doc.selection_range(&cursor), Some((0, 9)));
        assert_eq!(doc.selected_text(&cursor), Some("ola mundo".to_string()));
    }

    #[test]
    fn select_all_seleciona_o_documento_inteiro() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.move_to_buffer_start(&mut cursor);
        doc.select_all(&mut cursor);
        assert_eq!(doc.selection_range(&cursor), Some((0, 9)));
    }

    #[test]
    fn editar_descarta_a_selecao_ativa() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.move_to_buffer_start(&mut cursor);
        doc.start_selection(&mut cursor);
        doc.move_right(&mut cursor);
        assert!(doc.selection_range(&cursor).is_some());

        doc.insert_char(&mut cursor, 'X');
        assert_eq!(
            doc.selection_range(&cursor),
            None,
            "editar deveria descartar a seleção, senão o destaque cresceria junto com o texto"
        );
    }

    #[test]
    fn delete_selection_apaga_o_trecho_e_descarta_a_selecao() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.move_to_buffer_start(&mut cursor);
        doc.start_selection(&mut cursor);
        for _ in 0..4 {
            doc.move_right(&mut cursor); // seleciona "ola "
        }
        doc.delete_selection(&mut cursor);

        assert_eq!(doc_text(&doc), "mundo");
        assert_eq!(doc.selection_range(&cursor), None);
        assert_eq!(cursor.position, 0);
    }

    #[test]
    fn delete_selection_sem_selecao_nao_faz_nada() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.delete_selection(&mut cursor);
        assert_eq!(doc_text(&doc), "ola");
    }

    #[test]
    fn goto_line_vai_para_o_inicio_da_linha_1_indexada() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "um\ndois\ntres".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.goto_line(&mut cursor, 2);
        assert_eq!(
            doc.cursor_position(&cursor),
            Position { line: 1, column: 0 }
        );

        doc.goto_line(&mut cursor, 100); // além do fim: fica na última linha
        assert_eq!(
            doc.cursor_position(&cursor),
            Position { line: 2, column: 0 }
        );

        doc.goto_line(&mut cursor, 0); // abaixo do início: fica na primeira
        assert_eq!(
            doc.cursor_position(&cursor),
            Position { line: 0, column: 0 }
        );
    }

    #[test]
    fn move_word_forward_e_backward() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo, tudo bem?".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.move_to_buffer_start(&mut cursor);

        doc.move_word_forward(&mut cursor);
        assert_eq!(cursor.position, 3); // depois de "ola"
        doc.move_word_forward(&mut cursor);
        assert_eq!(cursor.position, 9); // depois de "mundo", antes da vírgula

        doc.move_word_backward(&mut cursor);
        assert_eq!(cursor.position, 4); // início de "mundo"
    }

    #[test]
    fn move_paragraph_forward_e_backward() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "um\n\ndois\ntres\n\nquatro".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.move_to_buffer_start(&mut cursor);

        doc.move_paragraph_forward(&mut cursor);
        assert_eq!(
            doc.cursor_position(&cursor),
            Position { line: 2, column: 0 }
        ); // início de "dois"

        doc.move_paragraph_forward(&mut cursor);
        assert_eq!(
            doc.cursor_position(&cursor),
            Position { line: 5, column: 0 }
        ); // início de "quatro"

        doc.move_paragraph_backward(&mut cursor);
        assert_eq!(
            doc.cursor_position(&cursor),
            Position { line: 2, column: 0 }
        ); // volta pra "dois"
    }

    #[test]
    fn region_for_movimentos_horizontais() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo, tudo bem?".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.set_cursor(&mut cursor, 4); // início de "mundo"

        assert_eq!(doc.region_for(&cursor, RegionObject::CharLeft), (3, 4));
        assert_eq!(doc.region_for(&cursor, RegionObject::CharRight), (4, 5));
        assert_eq!(doc.region_for(&cursor, RegionObject::LineStart), (0, 4));
        assert_eq!(doc.region_for(&cursor, RegionObject::LineEnd), (4, 20));
        assert_eq!(doc.region_for(&cursor, RegionObject::WordBackward), (0, 4));
        assert_eq!(doc.region_for(&cursor, RegionObject::WordForward), (4, 9));
    }

    #[test]
    fn region_for_movimentos_verticais() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "um\ndois\ntres\nquatro".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.goto_line(&mut cursor, 2); // "dois"

        assert_eq!(doc.region_for(&cursor, RegionObject::LineDown), (3, 13)); // "dois\ntres\n"
        assert_eq!(doc.region_for(&cursor, RegionObject::LineUp), (0, 8)); // "um\ndois\n"
        assert_eq!(doc.region_for(&cursor, RegionObject::BufferEnd), (3, 19)); // "dois\ntres\nquatro"
        assert_eq!(doc.region_for(&cursor, RegionObject::BufferStart), (0, 8)); // "um\ndois\n"
        assert_eq!(doc.region_for(&cursor, RegionObject::CurrentLine), (3, 8)); // "dois\n"
    }

    #[test]
    fn region_for_paragrafos() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "um\n\ndois\ntres\n\nquatro".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.move_to_buffer_start(&mut cursor);

        // do início de "um" até o início de "dois" (a linha em branco
        // entre eles também entra, inclusive)
        assert_eq!(
            doc.region_for(&cursor, RegionObject::ParagraphForward),
            (0, 9)
        );

        doc.goto_line(&mut cursor, 4); // "tres"
        // de "tres" (linha 3) de volta até o início de "dois" (linha 2)
        assert_eq!(
            doc.region_for(&cursor, RegionObject::ParagraphBackward),
            (4, 14)
        );
    }

    #[test]
    fn region_for_whole_buffer() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        assert_eq!(doc.region_for(&cursor, RegionObject::WholeBuffer), (0, 9));
    }

    #[test]
    fn text_in_nao_apaga_nem_move_o_cursor() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.move_to_buffer_start(&mut cursor);
        assert_eq!(doc.text_in(0, 3), "ola");
        assert_eq!(doc_text(&doc), "ola mundo");
        assert_eq!(cursor.position, 0);
    }

    #[test]
    fn delete_region_apaga_e_devolve_o_texto_com_cursor_no_inicio() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.move_to_buffer_start(&mut cursor);
        let removed = doc.delete_region(&mut cursor, 4, 9);
        assert_eq!(removed, "mundo");
        assert_eq!(doc_text(&doc), "ola ");
        assert_eq!(cursor.position, 4);
    }

    #[test]
    fn delete_region_do_arquivo_inteiro() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        let (from, to) = doc.region_for(&cursor, RegionObject::WholeBuffer);
        let removed = doc.delete_region(&mut cursor, from, to);
        assert_eq!(removed, "ola mundo");
        assert_eq!(doc_text(&doc), "");
        assert_eq!(cursor.position, 0);
    }

    #[test]
    fn replace_region_substitui_so_a_regiao_e_devolve_o_text_change() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.move_to_buffer_start(&mut cursor);
        let change = doc.replace_region(&mut cursor, 4, 9, "terra");
        assert_eq!(change.from, 4);
        assert_eq!(change.to, 9);
        assert_eq!(change.removed, "mundo");
        assert_eq!(change.inserted, "terra");
        assert_eq!(doc_text(&doc), "ola terra");
    }

    #[test]
    fn replace_region_entra_no_desfazer_por_tecla() {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        for ch in "ola mundo".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        doc.move_to_buffer_start(&mut cursor);
        doc.replace_region(&mut cursor, 4, 9, "terra");
        let change = doc
            .undo(&mut cursor)
            .expect("deveria ter algo pra desfazer")
            .remove(0);
        assert_eq!(change.removed, "terra");
        assert_eq!(change.inserted, "mundo");
        assert_eq!(doc_text(&doc), "ola mundo");
    }

    #[test]
    fn abrir_arquivo_inexistente_cria_buffer_vazio_com_caminho() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("novo.txt");

        let mut doc = Document::open(&path).expect("abrir arquivo inexistente não deve falhar");
        let mut cursor = Cursor::at_start();
        assert_eq!(doc_text(&doc), "");
        assert!(!doc.is_modified());

        for ch in "oi".chars() {
            doc.insert_char(&mut cursor, ch);
        }
        assert!(doc.save().expect("salvar deve funcionar"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "oi");
    }

    #[test]
    #[cfg(unix)]
    fn salvar_e_atomico_e_preserva_permissoes() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("atomic.txt");
        fs::write(&path, "conteúdo original\n").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

        let mut doc = Document::open(&path).expect("abrir deve funcionar");
        let mut cursor = Cursor::at_start();
        doc.insert_char(&mut cursor, 'X');
        assert!(doc.save().expect("salvar deve funcionar"));

        assert_eq!(fs::read_to_string(&path).unwrap(), "Xconteúdo original\n");
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "permissões do arquivo original devem ser preservadas"
        );
    }

    #[test]
    #[cfg(unix)]
    fn saving_keeps_permissions_the_umask_would_take_away() {
        use std::os::unix::fs::PermissionsExt;

        // The umask belongs to the whole process, and tests run in
        // parallel, so it isn't set here: 0o777 loses a bit to any
        // umask but 0, and the others are the usual cases.
        let dir = tempfile::tempdir().unwrap();
        for mode in [0o777, 0o775, 0o664, 0o666, 0o444] {
            let path = dir.path().join(format!("{mode:o}.txt"));
            fs::write(&path, "one").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();

            let mut doc = Document::open(&path).unwrap();
            doc.insert_char(&mut Cursor::at_start(), 'X');
            assert!(doc.save().unwrap());

            assert_eq!(fs::read_to_string(&path).unwrap(), "Xone");
            let saved = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(saved, mode, "{saved:o} instead of {mode:o}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn permissions_that_cannot_be_kept_only_refuse_a_more_open_file() {
        use std::os::unix::fs::PermissionsExt;

        let refuses = |_: &fs::File, _| Err(io::Error::from(io::ErrorKind::PermissionDenied));
        let ignores = |_: &fs::File, _| Ok(());
        let keep = |original, new, set: &dyn Fn(&fs::File, fs::Permissions) -> io::Result<()>| {
            let file = tempfile::tempfile().unwrap();
            file.set_permissions(fs::Permissions::from_mode(new))
                .unwrap();
            keep_permissions(&file, fs::Permissions::from_mode(0o100_000 | original), set)
        };

        for set in [&refuses as &dyn Fn(&fs::File, _) -> _, &ignores] {
            // Less open: saved, and told.
            let lost = PermissionsNotKept {
                original: 0o664,
                new: 0o644,
            };
            assert_eq!(keep(0o664, 0o644, set).unwrap(), Some(lost));
            // The same: nothing to tell.
            assert_eq!(keep(0o644, 0o644, set).unwrap(), None);
            // More open, even when it also loses something: refused.
            for (original, new) in [(0o600, 0o644), (0o660, 0o604)] {
                let err = keep(original, new, set).unwrap_err();
                let refused = PermissionsNotKept { original, new };
                assert_eq!(PermissionsNotKept::of(&err), Some(&refused));
            }
        }
        let works = fs::File::set_permissions;
        assert_eq!(keep(0o664, 0o644, &works).unwrap(), None);
        assert_eq!(keep(0o600, 0o644, &works).unwrap(), None);
    }

    #[test]
    #[cfg(unix)]
    fn a_save_that_fails_doesnt_name_a_file_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("sub");
        fs::create_dir(&folder).unwrap();
        let mut document = Document::open(folder.join("a.txt")).unwrap();
        fs::remove_dir(&folder).unwrap();
        let err = document.save().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert_eq!(err.to_string(), "No such file or directory (os error 2)");
    }

    #[test]
    #[cfg(unix)]
    fn salvar_atraves_de_symlink_preserva_o_link() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let real = dir.path().join("symlink_real.txt");
        let link = dir.path().join("symlink_link.txt");
        fs::write(&real, "conteúdo original\n").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        let mut doc = Document::open(&link).expect("abrir pelo link deve funcionar");
        let mut cursor = Cursor::at_start();
        doc.insert_char(&mut cursor, 'X');
        assert!(doc.save().expect("salvar deve funcionar"));

        let link_metadata = fs::symlink_metadata(&link).unwrap();
        assert!(
            link_metadata.file_type().is_symlink(),
            "o link não deveria ter sido substituído por um arquivo comum"
        );
        assert_eq!(fs::read_link(&link).unwrap(), real);
        assert_eq!(
            fs::read_to_string(&real).unwrap(),
            "Xconteúdo original\n",
            "o conteúdo deve ter mudado no arquivo real"
        );
    }

    #[test]
    #[cfg(unix)]
    fn salvar_arquivo_novo_aplica_o_mesmo_umask_que_file_create() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("diretório temporário");

        // Em vez de fixar um umask (processo inteiro, não por thread — e
        // os testes correm em paralelo), usamos File::create como
        // referência do que o umask atual do processo realmente produz.
        let reference_path = dir.path().join("umask_referencia.txt");
        fs::File::create(&reference_path).unwrap();
        let expected_mode = fs::metadata(&reference_path).unwrap().permissions().mode() & 0o777;
        let _ = fs::remove_file(&reference_path);

        let path = dir.path().join("umask_novo.txt");
        let mut doc = Document::open(&path).expect("abrir arquivo inexistente não deve falhar");
        let mut cursor = Cursor::at_start();
        doc.insert_char(&mut cursor, 'X');
        assert!(doc.save().expect("salvar deve funcionar"));

        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, expected_mode,
            "deveria aplicar o mesmo umask do processo que File::create aplica"
        );
    }

    #[test]
    fn preserva_crlf_e_usa_crlf_em_linhas_novas() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("crlf.txt");
        fs::write(&path, "linha um\r\nlinha dois\r\n").unwrap();

        let mut doc = Document::open(&path).expect("abrir deve funcionar");
        let mut cursor = Cursor::at_start();
        doc.insert_newline(&mut cursor);
        doc.insert_char(&mut cursor, 'X');
        assert!(doc.save().expect("salvar deve funcionar"));

        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "\r\nXlinha um\r\nlinha dois\r\n"
        );
    }

    #[test]
    fn preserva_ausencia_de_quebra_de_linha_final() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("sem_quebra.txt");
        fs::write(&path, "sem quebra no final").unwrap();

        let mut doc = Document::open(&path).expect("abrir deve funcionar");
        let mut cursor = Cursor::at_start();
        doc.insert_char(&mut cursor, 'X');
        assert!(doc.save().expect("salvar deve funcionar"));

        let saved = fs::read_to_string(&path).unwrap();
        assert_eq!(saved, "Xsem quebra no final");
        assert!(!saved.ends_with('\n'));
    }

    #[test]
    fn recusa_arquivo_que_nao_e_utf8_valido() {
        let dir = tempfile::tempdir().expect("diretório temporário");
        let path = dir.path().join("binario.bin");
        fs::write(&path, [0xFF, 0xFE, 0x00, 0x01]).unwrap();

        match Document::open(&path) {
            Err(OpenError::NotUtf8) => {}
            Ok(_) => panic!("esperava recusa por UTF-8 inválido, mas o arquivo abriu"),
            Err(other) => panic!("esperava OpenError::NotUtf8, obteve outro erro: {other}"),
        }
    }

    // --- Cursor::after_change (new in docs/decisions/0015-windows.md §1) ---

    fn text_change(from: usize, to: usize, removed: &str, inserted: &str) -> TextChange {
        TextChange {
            from,
            to,
            removed: removed.to_string(),
            inserted: inserted.to_string(),
        }
    }

    #[test]
    fn after_change_position_before_the_edit_is_unaffected() {
        let cursor = Cursor {
            position: 2,
            selection_anchor: None,
        };
        let change = text_change(5, 5, "", "xyz");
        assert_eq!(cursor.after_change(&change).position, 2);
    }

    #[test]
    fn after_change_position_after_an_insertion_shifts_forward() {
        let cursor = Cursor {
            position: 10,
            selection_anchor: None,
        };
        let change = text_change(5, 5, "", "abc"); // inserted 3 chars at 5
        assert_eq!(cursor.after_change(&change).position, 13);
    }

    #[test]
    fn after_change_position_after_a_deletion_shifts_backward() {
        let cursor = Cursor {
            position: 10,
            selection_anchor: None,
        };
        let change = text_change(5, 8, "abc", ""); // removed 3 chars at 5..8
        assert_eq!(cursor.after_change(&change).position, 7);
    }

    #[test]
    fn after_change_position_exactly_at_the_start_of_an_insertion_does_not_move_for_other_windows()
    {
        // Another window's cursor sitting right where someone else just
        // inserted text does not get carried past it — only the editing
        // window's own cursor moves forward through what it typed (that
        // happens through the direct &mut Cursor path in insert_char, not
        // through this function).
        let cursor = Cursor {
            position: 5,
            selection_anchor: None,
        };
        let change = text_change(5, 5, "", "abc");
        assert_eq!(cursor.after_change(&change).position, 5);
    }

    #[test]
    fn after_change_position_inside_a_deleted_range_collapses_to_its_start() {
        let cursor = Cursor {
            position: 6,
            selection_anchor: None,
        };
        let change = text_change(5, 8, "abc", "");
        assert_eq!(cursor.after_change(&change).position, 5);
    }

    #[test]
    fn after_change_selection_anchor_maps_the_same_way_as_position() {
        let cursor = Cursor {
            position: 10,
            selection_anchor: Some(2),
        };
        let change = text_change(5, 5, "", "abc");
        let mapped = cursor.after_change(&change);
        assert_eq!(mapped.position, 13);
        assert_eq!(mapped.selection_anchor, Some(2));
    }

    // ---- Search and replace (docs/decisions/0017-search-and-replace.md) ----

    fn doc_from(text: &str) -> Document {
        let mut doc = Document::empty();
        let mut cursor = Cursor::at_start();
        doc.replace_all(&mut cursor, text);
        doc.take_pending_changes();
        doc
    }

    /// Replays `changes` one at a time over `text` — what the journal,
    /// syntax-highlight sync and other windows' cursors all do.
    fn replay(text: &str, changes: &[TextChange]) -> String {
        let mut chars: Vec<char> = text.chars().collect();
        for change in changes {
            let removed: String = chars[change.from..change.to].iter().collect();
            assert_eq!(removed, change.removed, "change {change:?} doesn't line up");
            chars.splice(change.from..change.to, change.inserted.chars());
        }
        chars.into_iter().collect()
    }

    fn replace_all_matches(
        doc: &mut Document,
        cursor: &mut Cursor,
        query: &ReplaceQuery,
    ) -> Vec<TextChange> {
        let compiled = query.compile().unwrap();
        let found = doc.find_replacements(&compiled, None, usize::MAX);
        doc.apply_replacements(cursor, &found.items)
    }

    use crate::replace::ReplaceQuery;

    #[test]
    fn replace_all_is_one_undo_step() {
        let original = "foo bar foo baz foo";
        let mut doc = doc_from(original);
        let mut cursor = Cursor::at_start();
        let changes =
            replace_all_matches(&mut doc, &mut cursor, &ReplaceQuery::literal("foo", "quux"));
        assert_eq!(changes.len(), 3);
        assert_eq!(doc_text(&doc), "quux bar quux baz quux");

        let undone = doc.undo(&mut cursor).expect("one step to undo");
        assert_eq!(undone.len(), 3);
        assert_eq!(doc_text(&doc), original);
        // The replace-all was the only edit after `doc_from`'s setup.
        doc.undo(&mut cursor);
        assert!(doc.undo(&mut cursor).is_none());
    }

    #[test]
    fn replace_changes_replay_to_the_same_text_in_sequential_coordinates() {
        let original = "a1 b22 c333 d";
        let mut doc = doc_from(original);
        let mut cursor = Cursor::at_start();
        let query = ReplaceQuery {
            regex: true,
            ..ReplaceQuery::literal(r"\d+", "<$0>")
        };
        let changes = replace_all_matches(&mut doc, &mut cursor, &query);
        assert_eq!(replay(original, &changes), doc_text(&doc));
        assert_eq!(doc_text(&doc), "a<1> b<22> c<333> d");

        let after = doc_text(&doc);
        let undone = doc.undo(&mut cursor).unwrap();
        assert_eq!(replay(&after, &undone), original);
    }

    #[test]
    fn replace_queues_one_change_per_region_and_advances_revision_to_match() {
        let mut doc = doc_from("x.x.x");
        let before = doc.revision();
        let mut cursor = Cursor::at_start();
        replace_all_matches(&mut doc, &mut cursor, &ReplaceQuery::literal("x", "yy"));
        let queued = doc.take_pending_changes();
        assert_eq!(queued.len(), 3);
        assert_eq!(doc.revision(), before + queued.len() as u64);
    }

    #[test]
    fn replacement_equal_to_the_match_is_skipped_and_nothing_left_commits_nothing() {
        let mut doc = doc_from("foo foo");
        let mut cursor = Cursor::at_start();
        let changes =
            replace_all_matches(&mut doc, &mut cursor, &ReplaceQuery::literal("foo", "foo"));
        assert!(changes.is_empty());
        assert!(doc.take_pending_changes().is_empty());
        // Nothing to undo beyond `doc_from`'s own setup.
        doc.undo(&mut cursor);
        assert!(doc.undo(&mut cursor).is_none());
    }

    #[test]
    fn replace_maps_the_editing_cursor_through_the_edit() {
        let mut doc = doc_from("aa X aa X aa");
        // Sitting on the last "aa" (offset 10).
        let mut cursor = Cursor {
            position: 10,
            selection_anchor: None,
        };
        replace_all_matches(&mut doc, &mut cursor, &ReplaceQuery::literal("X", "long"));
        assert_eq!(doc_text(&doc), "aa long aa long aa");
        assert_eq!(cursor.position, 16);
        assert_eq!(&doc_text(&doc)[16..], "aa");
    }

    #[test]
    fn another_window_cursor_maps_through_the_queued_changes() {
        let mut doc = doc_from("X one X two X");
        let mut other = Cursor {
            position: 8, // the "t" of "two"
            selection_anchor: None,
        };
        let mut cursor = Cursor::at_start();
        replace_all_matches(&mut doc, &mut cursor, &ReplaceQuery::literal("X", "!!!"));
        for change in doc.take_pending_changes() {
            other = other.after_change(&change);
        }
        assert_eq!(&doc_text(&doc)[other.position..other.position + 3], "two");
    }

    #[test]
    fn replace_in_scope_leaves_the_rest_alone() {
        let mut doc = doc_from("a a a a");
        let compiled = ReplaceQuery::literal("a", "b").compile().unwrap();
        let found = doc.find_replacements(&compiled, Some((2, 5)), usize::MAX);
        let mut cursor = Cursor::at_start();
        doc.apply_replacements(&mut cursor, &found.items);
        assert_eq!(doc_text(&doc), "a b b a");
    }

    #[test]
    fn regex_newline_replacement_uses_the_files_line_ending() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("crlf.txt");
        std::fs::write(&path, "a,b\r\n").unwrap();
        let mut doc = Document::open(&path).unwrap();
        let mut cursor = Cursor::at_start();
        let query = ReplaceQuery {
            regex: true,
            ..ReplaceQuery::literal(",", r"\n")
        };
        replace_all_matches(&mut doc, &mut cursor, &query);
        assert_eq!(doc_text(&doc), "a\r\nb\r\n");
    }

    #[test]
    fn stale_overlapping_replacements_are_skipped_not_applied() {
        let mut doc = doc_from("abcdef");
        let mut cursor = Cursor::at_start();
        let stale = [
            Replacement {
                from: 0,
                to: 3,
                text: "X".into(),
            },
            Replacement {
                from: 2,
                to: 4,
                text: "Y".into(),
            },
            Replacement {
                from: 4,
                to: 99,
                text: "Z".into(),
            },
        ];
        doc.apply_replacements(&mut cursor, &stale);
        assert_eq!(doc_text(&doc), "Xdef");
    }
}

#[cfg(test)]
mod multi_cursor_tests {
    use super::*;

    fn doc_with(text: &str) -> Document {
        let mut doc = Document::empty();
        doc.replace_all(&mut Cursor::at_start(), text);
        doc
    }

    fn point(position: usize) -> Cursor {
        Cursor {
            position,
            selection_anchor: None,
        }
    }

    fn sel(anchor: usize, position: usize) -> Cursor {
        Cursor {
            position,
            selection_anchor: Some(anchor),
        }
    }

    fn heads(cursors: &Cursors) -> Vec<usize> {
        cursors
            .ranges()
            .iter()
            .map(|range| range.position)
            .collect()
    }

    #[test]
    fn typing_at_three_cursors_is_one_undo_step_that_restores_all_three() {
        let mut doc = doc_with("ab\ncd\nef");
        let mut cursors = Cursors::from_ranges(vec![point(1), point(4), point(7)], 1);
        let changes = doc.insert_at_cursors(&mut cursors, "X");
        assert_eq!(doc.full_text(), "aXb\ncXd\neXf");
        assert_eq!(changes.len(), 3);
        assert_eq!(heads(&cursors), vec![2, 6, 10]);
        assert_eq!(cursors.primary(), point(6));

        let undone = doc.undo_cursors(&mut cursors).expect("one step");
        assert_eq!(undone.len(), 3);
        assert_eq!(doc.full_text(), "ab\ncd\nef");
        assert_eq!(heads(&cursors), vec![1, 4, 7]);
        assert_eq!(cursors.primary(), point(4));
    }

    #[test]
    fn backspace_skips_a_cursor_at_the_start_and_cursors_that_meet_merge() {
        let mut doc = doc_with("abcd");
        let mut cursors = Cursors::from_ranges(vec![point(0), point(2), point(3)], 0);
        doc.delete_backward_at_cursors(&mut cursors);
        assert_eq!(doc.full_text(), "ad");
        assert_eq!(heads(&cursors), vec![0, 1]);
        doc.delete_backward_at_cursors(&mut cursors);
        assert_eq!(doc.full_text(), "d");
        assert_eq!(heads(&cursors), vec![0]);
    }

    #[test]
    fn overlapping_regions_are_deleted_once() {
        // Two cursors inside one word, `d w ;`: the regions overlap.
        let mut doc = doc_with("hello world");
        let mut cursors = Cursors::from_ranges(vec![point(1), point(3)], 0);
        let (changes, texts) =
            doc.delete_object_at_cursors(&mut cursors, RegionObject::WordForward);
        assert_eq!(doc.full_text(), "h world");
        assert_eq!(changes.len(), 1);
        assert_eq!(texts, vec!["ello".to_string(), "lo".to_string()]);
        assert_eq!(heads(&cursors), vec![1]);
    }

    #[test]
    fn deleting_selections_restores_them_on_undo() {
        let mut doc = doc_with("foo bar foo");
        let mut cursors = Cursors::from_ranges(vec![sel(0, 3), sel(8, 11)], 0);
        let (_, texts) = doc.delete_selections(&mut cursors);
        assert_eq!(texts, vec!["foo".to_string(), "foo".to_string()]);
        assert_eq!(doc.full_text(), " bar ");
        assert_eq!(cursors.ranges(), &[point(0), point(5)]);
        doc.undo_cursors(&mut cursors);
        assert_eq!(doc.full_text(), "foo bar foo");
        assert_eq!(cursors.ranges(), &[sel(0, 3), sel(8, 11)]);
    }

    #[test]
    fn paste_spreads_one_part_per_selection_and_falls_back_to_the_whole_text() {
        let mut doc = doc_with("a b c");
        let mut cursors = Cursors::from_ranges(vec![sel(0, 1), sel(2, 3), sel(4, 5)], 0);
        let parts = vec!["1".to_string(), "2".to_string(), "3".to_string()];
        doc.paste_at_cursors(&mut cursors, &parts);
        assert_eq!(doc.full_text(), "1 2 3");
        assert_eq!(heads(&cursors), vec![1, 3, 5]);

        let two = vec!["x".to_string(), "y".to_string()];
        doc.paste_at_cursors(&mut cursors, &two);
        assert_eq!(doc.full_text(), "1x\ny 2x\ny 3x\ny");
    }

    #[test]
    fn a_multi_line_paste_is_one_undo_step_with_the_files_line_ending() {
        let mut doc = Document::empty();
        doc.line_ending = LineEnding::Crlf;
        let mut cursors = Cursors::default();
        doc.paste_at_cursors(&mut cursors, &["one\ntwo\r\nthree".to_string()]);
        assert_eq!(doc.full_text(), "one\r\ntwo\r\nthree");
        assert_eq!(cursors.primary(), point(15));
        doc.undo_cursors(&mut cursors);
        assert_eq!(doc.full_text(), "");
        assert!(doc.undo_cursors(&mut cursors).is_none());
    }

    #[test]
    fn undo_puts_a_single_cursor_back_where_the_edit_was_made() {
        let mut doc = doc_with("hello");
        let mut cursors = Cursors::single(point(2));
        doc.insert_at_cursors(&mut cursors, "XY");
        cursors.set_single(point(7));
        doc.undo_cursors(&mut cursors);
        assert_eq!(doc.full_text(), "hello");
        assert_eq!(cursors.ranges(), &[point(2)]);
    }

    #[test]
    fn nothing_to_change_commits_nothing() {
        let mut doc = doc_with("ab");
        let revision = doc.revision();
        let mut cursors = Cursors::single(point(0));
        assert!(doc.delete_backward_at_cursors(&mut cursors).is_empty());
        assert_eq!(doc.revision(), revision);
    }

    #[test]
    fn a_cursor_on_the_next_line_keeps_its_column_clamped_to_the_line_end() {
        let doc = doc_with("abcdef\nab\nabcdef");
        let below = doc.cursor_on_adjacent_line(&point(4), true).unwrap();
        assert_eq!(below, point(9));
        let selection = doc.cursor_on_adjacent_line(&sel(1, 3), true).unwrap();
        assert_eq!(selection, sel(8, 9));
        assert_eq!(doc.cursor_on_adjacent_line(&point(4), false), None);
        assert_eq!(doc.cursor_on_adjacent_line(&point(12), true), None);
    }

    #[test]
    fn word_at_and_the_next_whole_word_occurrence_wrapping_around() {
        let doc = doc_with("foo food foo");
        assert_eq!(doc.word_at(1), Some((0, 3)));
        assert_eq!(doc.word_at(3), Some((0, 3)));
        assert_eq!(doc.word_at(8), Some((4, 8)));
        assert!(doc.is_whole_word(0, 3));
        assert!(!doc.is_whole_word(4, 7));
        assert_eq!(doc.find_occurrence("foo", 3, true), Some((9, 12)));
        assert_eq!(doc.find_occurrence("foo", 3, false), Some((4, 7)));
        assert_eq!(doc.find_occurrence("foo", 12, true), Some((0, 3)));
        assert_eq!(doc.find_occurrence("bar", 0, true), None);
    }

    /// `text` with a cursor at each of `at`, as `(head, anchor)`.
    fn with_cursors(text: &str, at: &[(usize, Option<usize>)]) -> (Document, Cursors) {
        let mut doc = Document::empty();
        doc.replace_all(&mut Cursor::at_start(), text);
        let ranges = at
            .iter()
            .map(|&(position, selection_anchor)| Cursor {
                position,
                selection_anchor,
            })
            .collect();
        (doc, Cursors::from_ranges(ranges, 0))
    }

    #[test]
    fn redo_brings_back_each_undone_edit_and_its_cursors() {
        let (mut doc, mut cursors) = with_cursors("ab\nab", &[(1, None), (4, None)]);
        doc.insert_at_cursors(&mut cursors, "x");
        doc.insert_at_cursors(&mut cursors, "y");
        assert_eq!(doc.full_text(), "axyb\naxyb");
        doc.undo_cursors(&mut cursors);
        doc.undo_cursors(&mut cursors);
        assert_eq!(doc.full_text(), "ab\nab");

        let before = doc.revision();
        let changes = doc.redo_cursors(&mut cursors).expect("one to redo");
        assert_eq!(doc.full_text(), "axb\naxb");
        assert_eq!(changes.len(), 2);
        assert_eq!(doc.revision(), before + 2);
        assert_eq!(heads(&cursors), [2, 6], "after the text it brought back");
        doc.redo_cursors(&mut cursors).expect("another");
        assert_eq!(doc.full_text(), "axyb\naxyb");
        assert!(doc.redo_cursors(&mut cursors).is_none());
    }

    #[test]
    fn an_edit_after_an_undo_drops_the_redo() {
        let (mut doc, mut cursors) = with_cursors("", &[(0, None)]);
        doc.insert_at_cursors(&mut cursors, "a");
        doc.undo_cursors(&mut cursors);
        doc.insert_at_cursors(&mut cursors, "b");
        assert!(doc.redo_cursors(&mut cursors).is_none());
        doc.undo_cursors(&mut cursors);
        doc.redo_cursors(&mut cursors);
        assert_eq!(doc.full_text(), "b", "only the newer edit comes back");
    }

    #[test]
    fn redo_while_stops_at_the_revision_the_caller_refuses() {
        let (mut doc, mut cursors) = with_cursors("", &[(0, None)]);
        let mut revisions = Vec::new();
        for text in ["a", "b", "c"] {
            doc.insert_at_cursors(&mut cursors, text);
            revisions.push(doc.undo_revision());
        }
        for _ in 0..3 {
            doc.undo_cursors(&mut cursors);
        }
        let changes = doc
            .redo_while(&mut cursors, |revision| revision != revisions[2])
            .unwrap();
        assert_eq!(doc.full_text(), "ab");
        assert_eq!(changes.len(), 1, "two edits, one region");
        assert_eq!(changes[0].inserted, "ab");
        assert_eq!(heads(&cursors), [2]);
        doc.redo_while(&mut cursors, |_| true).unwrap();
        assert_eq!(doc.full_text(), "abc");
    }

    #[test]
    fn undo_to_saved_goes_back_in_one_step_and_only_from_after_the_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "one").unwrap();
        let mut doc = Document::open(&path).unwrap();
        let mut cursors = Cursors::single(Cursor::at_start());
        assert!(doc.undo_to_saved(&mut cursors).is_none(), "nothing edited");
        doc.insert_at_cursors(&mut cursors, "x");
        doc.save().unwrap();
        doc.insert_at_cursors(&mut cursors, "y");
        doc.insert_at_cursors(&mut cursors, "z");

        let changes = doc.undo_to_saved(&mut cursors).expect("two edits back");
        assert_eq!(doc.full_text(), "xone");
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].removed, "yz");
        assert!(!doc.is_modified());

        // Past the save: it isn't behind any more, and nothing moves.
        doc.undo_cursors(&mut cursors);
        assert_eq!(doc.full_text(), "one");
        assert!(doc.undo_to_saved(&mut cursors).is_none());
        assert_eq!(doc.full_text(), "one");
        assert!(doc.is_modified());
        // The failed try left the redo as it was.
        doc.redo_while(&mut cursors, |_| true).unwrap();
        assert_eq!(doc.full_text(), "xyzone");

        // The save's branch dropped: the same refusal.
        for _ in 0..3 {
            doc.undo_cursors(&mut cursors);
        }
        doc.insert_at_cursors(&mut cursors, "w");
        assert!(doc.undo_to_saved(&mut cursors).is_none());
        assert!(doc.full_text().contains('w'));
    }

    #[test]
    fn modified_means_differs_from_the_last_save_or_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        fs::write(&path, "one").unwrap();
        let mut doc = Document::open(&path).unwrap();
        let mut cursors = Cursors::single(Cursor::at_start());
        doc.insert_at_cursors(&mut cursors, "x");
        assert!(doc.is_modified());
        doc.undo_cursors(&mut cursors);
        assert!(!doc.is_modified(), "undone back to the load");
        doc.redo_cursors(&mut cursors);
        assert!(doc.is_modified());
        doc.save().unwrap();
        doc.undo_cursors(&mut cursors);
        assert!(doc.is_modified(), "the text before the save");
        doc.redo_cursors(&mut cursors);
        assert!(!doc.is_modified(), "redone back to the save");

        fs::write(&path, "other").unwrap();
        doc.reload().unwrap();
        assert!(!doc.is_modified());
        doc.undo_cursors(&mut cursors);
        assert!(doc.is_modified(), "the text before the reload");
    }

    #[test]
    fn open_line_gives_each_cursor_a_new_line() {
        let (mut doc, mut cursors) = with_cursors("ab\ncd", &[(1, None), (3, None), (4, None)]);
        doc.open_line_at_cursors(&mut cursors, false);
        assert_eq!(doc.full_text(), "ab\n\ncd\n");
        assert_eq!(heads(&cursors), [3, 7], "one line for the two on cd");
        doc.undo_cursors(&mut cursors);
        assert_eq!(heads(&cursors), [1, 3, 4]);
        doc.open_line_at_cursors(&mut cursors, true);
        assert_eq!(doc.full_text(), "\nab\n\ncd");
        assert_eq!(heads(&cursors), [0, 4]);
    }

    #[test]
    fn find_before_goes_back_and_wraps() {
        let (doc, _) = with_cursors("x ab ab", &[(0, None)]);
        assert_eq!(doc.find_before(5, "ab"), Some(2));
        assert_eq!(doc.find_before(2, "ab"), Some(5));
        assert_eq!(doc.find_before(2, "zz"), None);
        assert_eq!(doc.find_before(2, ""), None);
    }
}

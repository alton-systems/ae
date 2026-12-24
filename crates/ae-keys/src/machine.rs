//! The key machine: how a state, a prefix, a verb, a unit and
//! Sequential work. WHICH keys do what is data the caller passes in, a
//! [`KeySystem`]; this crate has no keymap of its own other than the
//! emergency keys. The one ae uses is specified in
//! `crates/zigen/SPEC.md`, and the `docs/keys.md` sections cited below
//! are sections of it.
//!
//! The machine knows nothing about `ae-text::Document` or any terminal
//! library. It takes a [`Key`] (and, to decide whether a verb acts at
//! once on a selection, a `bool` saying if there is one) and returns
//! abstract [`Action`]s; the caller decides how to run them. The system
//! class (Ctrl + key) is resolved apart, by [`Machine::system_action`]:
//! it holds in every state, so it doesn't go through any of them.

use std::collections::HashMap;

use ae_translations::tr;

use crate::explain::{self, AskedKey, Outcome, Reading, Role};
use crate::groups::Groups;
use crate::key::{Key, KeyCode};
use crate::key_system::KeySystem;
use crate::keymap::{Binding, KeyResolution, Keymap};
use crate::layout::{self, Layout};
use crate::radicals::Radicals;

/// Which of the four states the machine is in. `Review`
/// (docs/decisions/0008-modo-de-revisao.md §4) is a read-only
/// buffer, with its own table (`[review]`, consulted before
/// `[visual]`) — see [`Machine::handle_review`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalState {
    Insert,
    Visual,
    Sequential,
    Review,
}

/// Um verbo (docs/keys.md §4.2): espera um objeto, ou age na hora
/// sobre uma seleção ativa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Verb {
    Delete,
    Copy,
    Cut,
}

impl Verb {
    /// Every verb that exists — the name source for
    /// [`all_command_names`], instead of a TOML table (ADR 0016 §2).
    pub(crate) const ALL: [Verb; 3] = [Verb::Delete, Verb::Copy, Verb::Cut];

    /// O nome usado como comando (também a chave `command-desc-<nome>`
    /// do catálogo de interface, docs/decisions/0016-i18n.md §2) —
    /// também o nome canônico que o journal de histórico usa pra
    /// registrar o comando de um verbo+objeto
    /// (`"delete:word-forward"`), docs/decisions/0005 §1.
    pub fn command_name(&self) -> &'static str {
        match self {
            Verb::Delete => "delete",
            Verb::Copy => "copy",
            Verb::Cut => "cut",
        }
    }
}

/// Uma unidade (docs/keys.md §4.1): sozinha, espera uma direção pra
/// mover; depois de um verbo, espera uma direção pra formar um objeto
/// composto (`d w ;`). `Hunk`/`File` (docs/decisions/0008-modo-de-revisao.md
/// §4) seguem o mesmo mecanismo genérico, só que nunca depois de um
/// verbo — `[review]` é a única tabela que as liga, e lá não há verbo
/// nenhum (bloqueado por nome de ação, ver `Keymap::review_resolution`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unit {
    Word,
    Paragraph,
    Hunk,
    File,
}

impl Unit {
    /// Every unit that exists — the name source for
    /// [`all_command_names`], instead of a TOML table (ADR 0016 §2).
    pub(crate) const ALL: [Unit; 4] = [Unit::Word, Unit::Paragraph, Unit::Hunk, Unit::File];

    pub(crate) fn command_name(&self) -> &'static str {
        match self {
            Unit::Word => "word",
            Unit::Paragraph => "paragraph",
            Unit::Hunk => "hunk",
            Unit::File => "file",
        }
    }
}

/// O objeto de um verbo (docs/keys.md §4.3): a região sobre a qual o
/// verbo age. As primeiras dez são posições de destino de um
/// movimento (o objeto é a região do cursor até lá); `CurrentLine` é o
/// verbo repetido (`d d`) ou a tecla `-`; `WholeBuffer` é a tecla `a`. Quem resolve a
/// região de verdade (em caracteres, ou linha a linha) é quem chama —
/// esta máquina não conhece o documento.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Object {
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
    /// Direção da unidade "trecho" (`h`), só em `[review]` —
    /// docs/decisions/0008-modo-de-revisao.md §4.
    HunkForward,
    HunkBackward,
    /// Direção da unidade "arquivo" (`H`), só em `[review]`.
    FileForward,
    FileBackward,
}

impl Object {
    /// Every object that exists — the name source for
    /// [`all_command_names`], instead of a TOML table (ADR 0016 §2).
    pub(crate) const ALL: [Object; 18] = [
        Object::CharLeft,
        Object::CharRight,
        Object::LineStart,
        Object::LineEnd,
        Object::LineDown,
        Object::LineUp,
        Object::BufferEnd,
        Object::BufferStart,
        Object::WordBackward,
        Object::WordForward,
        Object::ParagraphForward,
        Object::ParagraphBackward,
        Object::CurrentLine,
        Object::WholeBuffer,
        Object::HunkForward,
        Object::HunkBackward,
        Object::FileForward,
        Object::FileBackward,
    ];

    /// O nome usado como comando (também a chave `command-desc-<nome>`
    /// do catálogo de interface, docs/decisions/0016-i18n.md §2) —
    /// também o nome canônico que o journal de histórico usa como a
    /// parte "objeto" do comando de um verbo+objeto, docs/decisions/0005 §1.
    pub fn command_name(&self) -> &'static str {
        match self {
            Object::CharLeft => "char-left",
            Object::CharRight => "char-right",
            Object::LineStart => "line-start",
            Object::LineEnd => "line-end",
            Object::LineDown => "line-down",
            Object::LineUp => "line-up",
            Object::BufferEnd => "buffer-end",
            Object::BufferStart => "buffer-start",
            Object::WordBackward => "word-backward",
            Object::WordForward => "word-forward",
            Object::ParagraphForward => "paragraph-forward",
            Object::ParagraphBackward => "paragraph-backward",
            Object::CurrentLine => "current-line",
            Object::WholeBuffer => "whole-buffer",
            Object::HunkForward => "hunk-forward",
            Object::HunkBackward => "hunk-backward",
            Object::FileForward => "file-forward",
            Object::FileBackward => "file-backward",
        }
    }
}

/// A system command (docs/keys.md §5.7): the editor as a *program*, not
/// a text edit — open, save, close, reload, quit, and the history and
/// review commands. The first group is the Ctrl class, resolved by
/// [`Machine::system_action`] in any state. The history group is bound
/// in the "time" prefix (`@`, `M-@`), a modal prefix, through
/// [`Action::System`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SystemAction {
    Save,
    Quit,
    OpenFile,
    CloseBuffer,
    /// `Ctrl+r` — recarrega o buffer atual a partir do disco,
    /// descartando qualquer edição local não salva (pede confirmação
    /// se houver uma) — docs/decisions/0005 §1.
    ReloadBuffer,
    /// `@ n` — cria um checkpoint nomeado do projeto.
    CheckpointNew,
    /// `* @` — lista os checkpoints do projeto.
    ListCheckpoints,
    /// `@ =` — diff entre os dois checkpoints mais recentes.
    CheckpointDiff,
    /// `@ r` — restaura um checkpoint.
    CheckpointRestore,
    /// `@ -` — autoria (histórico de edições) do arquivo atual.
    CheckpointBlame,
    /// `@ z` — apaga o histórico do projeto, com confirmação.
    HistoryDelete,
    /// `* >` — abre o histórico de mensagens (a echo area,
    /// docs/keys.md regra 8) numa visualização — "mensagens".
    ListMessages,
    /// `@ h` — abre a revisão **direto**, no padrão (sessão de
    /// IA mais recente) — docs/decisions/0008-modo-de-revisao.md §1/§4.
    ReviewOpen,
    /// `* h` — abre a revisão com a lista de checkpoints
    /// pra escolher qual usar como "antes" — mesma ADR, §1/§4.
    ListHunks,
    /// Palette and command line only, no key: opens the read-only
    /// "How to support ae" page, which the start screen points to.
    Sponsor,
    /// Palette and command line only, no key: opens `*scratch*`, a
    /// buffer to try Ashilla in, where `,` evaluates.
    Scratch,
    /// Palette and command line only, no key, like Vim's `:intro`:
    /// shows the start screen again over an empty unnamed buffer.
    Intro,
    /// `? ?`, `F1`: opens the key system's manual, read-only.
    Help,
    /// `? Space`: picks a command and tells what it does.
    HelpCommand,
    /// `* *`: the other commands of the prefix this one is in
    /// ([`Machine::commands_beside`]).
    ListLists,
    /// `* #`: the open windows; choosing one goes to it.
    ListWindows,
    /// `! >`: puts away the notifications on the screen (docs/
    /// decisions/0026-placement-notifications-scratchpad.md §3).
    DismissNotifications,
    /// Palette and command line only, no key: nothing pops up until
    /// it runs again, or for as long as its argument says.
    DoNotDisturb,
}

impl SystemAction {
    /// Every system action that exists — the name source for
    /// [`all_command_names`], instead of a TOML table (ADR 0016 §2).
    pub(crate) const ALL: [SystemAction; 23] = [
        SystemAction::Save,
        SystemAction::Quit,
        SystemAction::OpenFile,
        SystemAction::CloseBuffer,
        SystemAction::ReloadBuffer,
        SystemAction::CheckpointNew,
        SystemAction::ListCheckpoints,
        SystemAction::CheckpointDiff,
        SystemAction::CheckpointRestore,
        SystemAction::CheckpointBlame,
        SystemAction::HistoryDelete,
        SystemAction::ListMessages,
        SystemAction::ReviewOpen,
        SystemAction::ListHunks,
        SystemAction::Sponsor,
        SystemAction::Scratch,
        SystemAction::Intro,
        SystemAction::Help,
        SystemAction::HelpCommand,
        SystemAction::ListLists,
        SystemAction::ListWindows,
        SystemAction::DismissNotifications,
        SystemAction::DoNotDisturb,
    ];

    /// O nome usado como comando (também a chave `command-desc-<nome>`
    /// do catálogo de interface, docs/decisions/0016-i18n.md §2).
    pub fn command_name(&self) -> &'static str {
        match self {
            SystemAction::Save => "save",
            SystemAction::Quit => "quit",
            SystemAction::OpenFile => "open-file",
            SystemAction::CloseBuffer => "close-buffer",
            SystemAction::ReloadBuffer => "reload-buffer",
            SystemAction::CheckpointNew => "checkpoint-new",
            SystemAction::ListCheckpoints => "list-checkpoints",
            SystemAction::CheckpointDiff => "checkpoint-diff",
            SystemAction::CheckpointRestore => "checkpoint-restore",
            SystemAction::CheckpointBlame => "checkpoint-blame",
            SystemAction::HistoryDelete => "history-delete",
            SystemAction::ListMessages => "list-messages",
            SystemAction::ReviewOpen => "review-open",
            SystemAction::ListHunks => "list-hunks",
            SystemAction::Sponsor => "sponsor",
            SystemAction::Scratch => "scratch",
            SystemAction::Intro => "intro",
            SystemAction::Help => "help",
            SystemAction::HelpCommand => "help-command",
            SystemAction::ListLists => "list-lists",
            SystemAction::ListWindows => "list-windows",
            SystemAction::DismissNotifications => "dismiss-notifications",
            SystemAction::DoNotDisturb => "do-not-disturb",
        }
    }
}

/// O que fazer, em resposta a uma tecla — a máquina nunca executa nada
/// sozinha, só devolve a lista (possivelmente vazia) de ações.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    MoveLeft,
    MoveRight,
    MoveUp,
    MoveDown,
    MoveLineStart,
    MoveLineEnd,
    MoveBufferStart,
    MoveBufferEnd,
    MoveWordBackward,
    MoveWordForward,
    MoveParagraphForward,
    MoveParagraphBackward,
    DeleteForward,
    DeleteBackward,
    Undo,
    InsertChar(char),
    InsertNewline,
    /// Pede a quem chama pra abrir uma linha de entrada de busca
    /// incremental (líder `f`, isearch-forward).
    PromptSearch,
    /// Pede a quem chama pra abrir uma linha de entrada pedindo um
    /// número de linha (prefixo `g`, `-`, goto-line).
    PromptGotoLine,
    /// Asks the caller to open the search-and-replace prompt, with its
    /// live preview (leader `r`, docs/decisions/0017-search-and-replace.md
    /// §1). The prompt's own keys are the `[replace]`/`[replace_step]`
    /// tables ([`crate::ReplaceAction`]), not modal state.
    PromptReplace,
    /// Marca o início de uma seleção no cursor (`s`, set-mark-command).
    StartSelection,
    /// Seleciona o documento inteiro (`S`, mark-whole-buffer).
    SelectAll,
    /// Copia a seleção pra área de transferência agora — `c` com uma
    /// seleção ativa (docs/keys.md §4.2, "seleção primeiro").
    Copy,
    /// Recorta a seleção pra área de transferência agora — `x` com
    /// uma seleção ativa.
    Cut,
    /// Apaga a seleção agora — `d` com uma seleção ativa.
    DeleteSelection,
    /// Cola o que está na área de transferência (`y`, yank). Com uma
    /// seleção ativa, substitui a seleção — decisão de quem chama, a
    /// máquina só sabe que `y` foi pressionado.
    Paste,
    /// Um verbo agindo sobre um objeto (`d ;`, `d w ;`, `d k`, `d d`,
    /// `d a`, ...) — docs/keys.md §4.2 e §4.3. Quem chama resolve a
    /// região de verdade a partir do objeto e aplica o verbo sobre ela.
    VerbObject(Verb, Object),
    /// Desfaz a seleção ativa, sem apagar nada — `Esc` sem nenhum
    /// verbo/prefixo/unidade pendente (docs/keys.md §3, "Esc
    /// cancela").
    ClearSelection,
    /// Abre a paleta de comandos (`* Espaço`). Quem chama decide
    /// como mostrar e executar a paleta — a máquina só sabe que foi
    /// pedida.
    ListCommands,
    /// Abre a linha de comando direta (`/`, docs/decisions/0014-
    /// linha-de-comando-direta.md) — uma entrada na echo area pro
    /// mesmo motor de argumentos que a paleta já usa, sem tela
    /// cheia. Quem chama decide como mostrar; a máquina só sabe que
    /// foi pedida.
    OpenCommandLine,
    /// `Enter`, dentro de `Review` — aceita o trecho sob o cursor
    /// (docs/decisions/0008-modo-de-revisao.md §3/§4). Reaproveita o
    /// significado que `Enter` já tem em todo outro estado (avançar/
    /// confirmar o que está pendente), não uma redefinição isolada.
    ReviewAccept,
    /// `u`, dentro de `Review` — rejeita o trecho sob o cursor. Não é
    /// uma tecla nova: é o `u` de sempre (desfazer), com o alvo "o
    /// trecho atual" em vez de "a última transação" — por isso não
    /// entra no bloqueio por nome de ação (§4).
    ReviewReject,
    /// Próximo/anterior trecho (`h k`/`h l`) e próximo/anterior
    /// arquivo (`H k`/`H l`) — produzidos por
    /// [`plain_motion_for`] a partir de [`Object::HunkForward`] etc.,
    /// do mesmo jeito que `w ;`/`W k` já produzem `MoveWordForward`/
    /// `MoveParagraphForward`.
    ReviewNextHunk,
    ReviewPrevHunk,
    ReviewNextFile,
    ReviewPrevFile,
    /// `Esc` dentro de `Review`, sem nada pendente e sem seleção — um
    /// degrau a mais na mesma cascata de cancelamento que `Esc` já
    /// segue (verbo/prefixo/unidade pendente, depois seleção, depois
    /// isto). Quem chama (`ae`) fecha o buffer de revisão e
    /// registra o fim da sessão (ADR 0008 §5); a própria `Machine` já
    /// volta pro estado `Visual` antes de devolver esta ação.
    ReviewExit,
    /// Uma tecla que, em `Review`, resolveria pra um verbo (apagar/
    /// copiar/recortar), `start-selection`, `select-all`, `paste` ou
    /// `repeat` — bloqueada por nome de ação, não por tecla física
    /// (ADR 0008 §4): essas ações não fazem sentido num buffer
    /// somente leitura. Quem chama mostra um aviso na echo area,
    /// nunca falha em silêncio.
    ReviewActionBlocked,
    /// `g h`, em `[prefixes.go]` (global, não só em `Review`): "ir até
    /// lá" — abre, no arquivo real, a linha do trecho sob o cursor.
    /// Sem um trecho atual (fora da revisão), quem chama não tem o
    /// que fazer com isto — mesma ideia de tecla válida sem alvo que
    /// já existe noutros compostos (ADR 0008 §4).
    GotoHunk,
    /// `/ -`, em `[prefixes.split]` (docs/decisions/0011-quebra-de-linha.md
    /// §1/§4) — liga/desliga a quebra de linha visual só no buffer
    /// atual, por cima do que `config.toml` (`wrap`) já decidiu.
    /// Classe alternar (Alt): "ligado"/"desligado" são as duas coisas
    /// entre as quais se alterna, do mesmo jeito que `Alt+Espaço` já
    /// alterna Insert/Visual — docs/keys.md §4.
    ToggleWrap,
    /// `, ,` (the `,` prefix, "evaluate", doubled: this): evaluates the
    /// expression at the cursor in the host's language.
    EvaluateExpression,
    /// `, a`: evaluates the whole buffer.
    EvaluateBuffer,
    /// `,` with a selection: evaluates the selection.
    EvaluateSelection,
    /// `Alt+b` (`[universal]`): the window's previous buffer — press
    /// again to go back, like Vim's `Ctrl+^`. Alternate class: the
    /// window alternates between two buffers (docs/keys.md §4).
    SwitchBuffer,
    /// `* b`: the buffer
    /// list, to pick any open buffer for the window.
    ListBuffers,
    /// `Alt+j`/`Alt+;`/`Alt+k`/`Alt+l` — move focus to the window to
    /// the left/right/below/above (docs/keys.md §5.8,
    /// docs/decisions/0015-windows.md §3). Classe alternar (Alt):
    /// switching which of two (or more) windows is focused, the same
    /// idea `Alt+Espaço` applies to Insert/Visual. Produced by
    /// `universal_action`, not a `[visual]`/`[insert]` table entry —
    /// it has to work in every state the same way, not just one.
    FocusWindowLeft,
    FocusWindowRight,
    FocusWindowDown,
    FocusWindowUp,
    /// `Alt+Shift+j`/`;`/`k`/`l` — split the active window and focus
    /// the new one, to the left/right/below/above (docs/keys.md §5.8,
    /// docs/decisions/0015-windows.md, amendment 2026-12-12). Shift
    /// intensifies the same direction radical `Alt+j`/`;`/`k`/`l`
    /// already uses to navigate — "go past the edge" instead of to
    /// the neighboring window. Produced by `universal_action`, same
    /// as `FocusWindowLeft` etc.
    SplitLeft,
    SplitRight,
    SplitBelow,
    SplitAbove,
    /// `# q q` — closes the active window (not the buffer it shows,
    /// which stays open, like Emacs) — distinct from `close-buffer`.
    CloseWindow,
    /// `# q j`/`;`/`k`/`l` — closes the window to the left/right/
    /// below/above of the active one, without moving focus
    /// (docs/keys.md §5.8, docs/decisions/0015-windows.md, close-prefix
    /// amendment).
    CloseWindowLeft,
    CloseWindowRight,
    CloseWindowDown,
    CloseWindowUp,
    /// `# q <n>` — closes the window labelled `n` (1–9, numbered
    /// left to right, top to bottom) while the close prefix is
    /// pending; the active window's own number closes it, like
    /// `CloseWindow`.
    CloseWindowNumber(u8),
    /// `# 1` ... `# 9`: goes to the window showing that number.
    FocusWindowNumber(u8),
    /// The keys asked about (`explain-keys`) resolved, or can't:
    /// [`Machine::explanation`] has the answer.
    ShowExplanation,
    /// `# q !` — keeps only the active window, closing every other
    /// one (buffers stay open).
    OnlyWindow,
    /// A key the keymap holds for a command that isn't there yet
    /// (`Binding::Reserved`, `# ! q`): it only says so.
    ReservedKey,
    /// `# =` — resets every split in the whole layout to an even
    /// 50/50 ratio (matches Vim's `Ctrl+w =`).
    EqualizeWindows,
    /// `# +`, `Alt++` — grows the active window's share of its nearest
    /// enclosing split.
    GrowWindow,
    /// `# -`, `Alt+-` — shrinks the active window's share of its
    /// nearest enclosing split.
    ShrinkWindow,
    /// `# Enter` (like i3's `$mod+f` fullscreen / tmux's zoom) —
    /// toggles whether the active window fills the whole content area.
    ZoomWindow,
    /// `# /` — flips the split directly enclosing
    /// the active window between side-by-side and stacked, same two
    /// windows, same ratio.
    ToggleSplitAxis,
    /// `# s` — shows the scratchpad's next window, goes to the one on
    /// screen, or hides it.
    ScratchpadShow,
    /// `# S` — sends the active window's buffer to the scratchpad.
    ScratchpadSend,
    /// `# ! S` — brings the scratchpad's buffer back to a window.
    ScratchpadReturn,
    /// Shrinks the active window's width, moving the nearest
    /// `Horizontal` border, even when the split right around the window
    /// is of the other axis (`GrowWindow`/`ShrinkWindow` only move that
    /// one). The four `Resize*` actions have no default key: the palette
    /// and the command line run them.
    ResizeShrinkWidth,
    /// Grows the active window's width, moving the nearest `Horizontal` border.
    ResizeGrowWidth,
    /// Grows the active window's height, moving the nearest `Vertical` border.
    ResizeGrowHeight,
    /// Shrinks the active window's height, moving the nearest `Vertical` border.
    ResizeShrinkHeight,
    /// `| k` (docs/decisions/0018-multiple-selections.md §2): a copy
    /// of the primary one line down, made the new primary.
    AddCursorBelow,
    /// `| l`: the same one line up.
    AddCursorAbove,
    /// `| Tab`: select the word under every cursor; with selections, add
    /// the next occurrence of the primary's text.
    SelectNextOccurrence,
    /// `| ;`: the next selection, in document order, becomes primary.
    RotatePrimaryForward,
    /// `| j`: the previous selection becomes primary.
    RotatePrimaryBackward,
    /// `| u`: remove the primary selection (the text stays).
    RemovePrimarySelection,
    /// Collapse to the primary — `Esc` with several cursors and nothing
    /// pending, or the palette.
    KeepPrimarySelection,
    /// `| f`: a prompt for a pattern; every match inside the
    /// selections (or the buffer) becomes a selection.
    SelectMatches,
    /// `| Enter`: a prompt for a pattern; the selections containing a
    /// match are kept.
    KeepMatchingSelections,
    /// `| U`: a prompt for a pattern; the selections containing a match
    /// are removed.
    RemoveMatchingSelections,
    /// `| a`: every occurrence of the primary's word or text.
    SelectAllOccurrences,
    /// `| /`: each selection split into its lines.
    SplitSelectionsIntoLines,
    /// `U`: undo every edit made since the last save or load.
    UndoToSaved,
    /// `! u`: bring back the edit the last undo took away.
    Redo,
    /// `! U`: bring back every undone edit.
    RedoAll,
    /// `Tab`: the next match of the last search.
    SearchNext,
    /// `Shift+Tab`: the previous match of the last search.
    SearchPrevious,
    /// `- k`: the current line, or the lines the selections touch, one
    /// line down.
    MoveLineDown,
    /// `- l`: the same, one line up.
    MoveLineUp,
    /// `- Enter`: a new line below, and Insert. The caller enters Insert
    /// ([`Machine::dispatch`]) once the line is there: a read-only
    /// buffer refuses it.
    OpenLineBelow,
    /// `- Shift+Enter`: a new line above, and Insert.
    OpenLineAbove,
    /// `p k`: scroll half a screen down. How tall a screen is only the
    /// caller knows.
    HalfPageDown,
    /// `p l`: scroll half a screen up.
    HalfPageUp,
    /// `P k`, `Page Down`: scroll a full screen down.
    PageDown,
    /// `P l`, `Page Up`: scroll a full screen up.
    PageUp,
    /// `a` in `Review`: accept every hunk still undecided.
    ReviewAcceptRest,
    /// `U` in `Review`: reject every hunk still undecided.
    ReviewRejectRest,
    /// `| !`: select what the selections leave out.
    InvertSelections,
    /// A system command (`checkpoint-new`, `review-open`, ...) bound in a
    /// modal table — the history keys live in the "time" prefix (`@`,
    /// `M-@`), a modal prefix, while staying system commands. `ae`
    /// runs it exactly as a Ctrl key would (`dispatch_system_action`).
    System(SystemAction),
}

impl Action {
    /// The actions that change the text and have keys of their own,
    /// apart from the verbs and paste: refused in the read-only review,
    /// where nothing they act on is there to change.
    pub fn is_edit(&self) -> bool {
        matches!(
            self,
            Action::UndoToSaved
                | Action::Redo
                | Action::RedoAll
                | Action::MoveLineDown
                | Action::MoveLineUp
                | Action::OpenLineBelow
                | Action::OpenLineAbove
        )
    }

    /// The actions that create, drop or rearrange selections
    /// (docs/decisions/0018-multiple-selections.md) — refused in the
    /// read-only review, like the other selection actions.
    pub(crate) fn is_multi_cursor(&self) -> bool {
        matches!(
            self,
            Action::AddCursorBelow
                | Action::AddCursorAbove
                | Action::SelectNextOccurrence
                | Action::RotatePrimaryForward
                | Action::RotatePrimaryBackward
                | Action::RemovePrimarySelection
                | Action::KeepPrimarySelection
                | Action::SelectMatches
                | Action::KeepMatchingSelections
                | Action::RemoveMatchingSelections
                | Action::SelectAllOccurrences
                | Action::SplitSelectionsIntoLines
                | Action::InvertSelections
        )
    }

    /// Whether it acts on the window showing a number: a prefix that
    /// binds one labels the windows while it is pending.
    pub(crate) fn is_window_number(&self) -> bool {
        matches!(
            self,
            Action::CloseWindowNumber(_) | Action::FocusWindowNumber(_)
        )
    }

    /// O nome usado como comando (também a chave `command-desc-<nome>`
    /// do catálogo de interface, docs/decisions/0016-i18n.md §2), para
    /// as ações que podem aparecer como alvo nomeado de uma tecla
    /// (prefixo ou binding direto). `None` para ações que só a máquina
    /// produz internamente (nunca aparecem como string no TOML).
    pub fn command_name(&self) -> Option<&'static str> {
        Some(match self {
            Action::MoveLeft => "move-left",
            Action::MoveRight => "move-right",
            Action::MoveUp => "move-up",
            Action::MoveDown => "move-down",
            Action::MoveLineStart => "move-line-start",
            Action::MoveLineEnd => "move-line-end",
            Action::MoveBufferStart => "move-buffer-start",
            Action::MoveBufferEnd => "move-buffer-end",
            Action::MoveWordBackward => "move-word-backward",
            Action::MoveWordForward => "move-word-forward",
            Action::MoveParagraphForward => "move-paragraph-forward",
            Action::MoveParagraphBackward => "move-paragraph-backward",
            Action::Undo => "undo",
            // Nomes "search"/"goto-line", não "prompt-*" — o prefixo
            // descrevia a implementação da tecla (abre um prompt),
            // não o que quem digita o nome na linha de comando quer
            // dizer (docs/decisions/0013-linha-de-comando.md). O nome
            // antigo continua aceito em `parse_action`, só não é mais
            // o que `Keymap::catalog` mostra/aceita por aqui.
            Action::PromptSearch => "search",
            Action::PromptGotoLine => "goto-line",
            Action::PromptReplace => "replace",
            Action::StartSelection => "start-selection",
            Action::SelectAll => "select-all",
            Action::Paste => "paste",
            Action::ListCommands => "list-commands",
            Action::OpenCommandLine => "open-command-line",
            Action::ReviewAccept => "review-accept",
            Action::ReviewReject => "review-reject",
            Action::ReviewNextHunk => "review-next-hunk",
            Action::ReviewPrevHunk => "review-prev-hunk",
            Action::ReviewNextFile => "review-next-file",
            Action::ReviewPrevFile => "review-prev-file",
            Action::GotoHunk => "goto-hunk",
            Action::ToggleWrap => "toggle-wrap",
            Action::EvaluateExpression => "evaluate-expression",
            Action::EvaluateBuffer => "evaluate-buffer",
            Action::EvaluateSelection => "evaluate-selection",
            Action::SwitchBuffer => "switch-buffer",
            Action::ListBuffers => "list-buffers",
            Action::FocusWindowLeft => "focus-window-left",
            Action::FocusWindowRight => "focus-window-right",
            Action::FocusWindowDown => "focus-window-down",
            Action::FocusWindowUp => "focus-window-up",
            Action::SplitLeft => "split-left",
            Action::SplitRight => "split-right",
            Action::SplitBelow => "split-below",
            Action::SplitAbove => "split-above",
            Action::CloseWindow => "close-window",
            Action::CloseWindowLeft => "close-window-left",
            Action::CloseWindowRight => "close-window-right",
            Action::CloseWindowDown => "close-window-down",
            Action::CloseWindowUp => "close-window-up",
            Action::CloseWindowNumber(n) => {
                return CLOSE_WINDOW_NUMBER_NAMES
                    .get(usize::from(*n).checked_sub(1)?)
                    .copied();
            }
            Action::FocusWindowNumber(n) => {
                return FOCUS_WINDOW_NUMBER_NAMES
                    .get(usize::from(*n).checked_sub(1)?)
                    .copied();
            }
            Action::OnlyWindow => "only-window",
            Action::EqualizeWindows => "equalize-windows",
            Action::GrowWindow => "grow-window",
            Action::ShrinkWindow => "shrink-window",
            Action::ZoomWindow => "zoom-window",
            Action::ToggleSplitAxis => "toggle-split-axis",
            Action::ScratchpadShow => "scratchpad-show",
            Action::ScratchpadSend => "scratchpad-send",
            Action::ScratchpadReturn => "scratchpad-return",
            Action::ResizeShrinkWidth => "resize-shrink-width",
            Action::ResizeGrowWidth => "resize-grow-width",
            Action::ResizeGrowHeight => "resize-grow-height",
            Action::ResizeShrinkHeight => "resize-shrink-height",
            Action::AddCursorBelow => "add-cursor-below",
            Action::AddCursorAbove => "add-cursor-above",
            Action::SelectNextOccurrence => "select-next-occurrence",
            Action::RotatePrimaryForward => "rotate-primary-forward",
            Action::RotatePrimaryBackward => "rotate-primary-backward",
            Action::RemovePrimarySelection => "remove-primary-selection",
            Action::KeepPrimarySelection => "keep-primary-selection",
            Action::SelectMatches => "select-matches",
            Action::KeepMatchingSelections => "keep-matching-selections",
            Action::RemoveMatchingSelections => "remove-matching-selections",
            Action::SelectAllOccurrences => "select-all-occurrences",
            Action::SplitSelectionsIntoLines => "split-selections-into-lines",
            Action::UndoToSaved => "undo-to-saved",
            Action::Redo => "redo",
            Action::RedoAll => "redo-all",
            Action::SearchNext => "search-next",
            Action::SearchPrevious => "search-previous",
            Action::MoveLineDown => "move-line-down",
            Action::MoveLineUp => "move-line-up",
            Action::OpenLineBelow => "open-line-below",
            Action::OpenLineAbove => "open-line-above",
            Action::HalfPageDown => "half-page-down",
            Action::HalfPageUp => "half-page-up",
            Action::PageDown => "page-down",
            Action::PageUp => "page-up",
            Action::ReviewAcceptRest => "review-accept-rest",
            Action::ReviewRejectRest => "review-reject-rest",
            Action::InvertSelections => "invert-selections",
            Action::System(action) => action.command_name(),
            Action::DeleteForward
            | Action::DeleteBackward
            | Action::InsertChar(_)
            | Action::InsertNewline
            | Action::Copy
            | Action::Cut
            | Action::DeleteSelection
            | Action::VerbObject(_, _)
            | Action::ClearSelection
            | Action::ReviewExit
            | Action::ReviewActionBlocked
            | Action::ShowExplanation
            | Action::ReservedKey => return None,
        })
    }

    /// Se este movimento é um objeto **horizontal** (docs/keys.md
    /// §5.3) — o objeto correspondente, pra que `d`/`c`/`x` aceitem a
    /// mesma tecla que já move o cursor assim. `None` para qualquer
    /// ação que não seja um movimento horizontal (inclusive os
    /// verticais). Único lugar onde essa classificação existe: o
    /// `[objects.horizontal]`/`[objects.vertical]` do keymap antigo
    /// foram removidos a favor de derivar isso direto do `[visual]` —
    /// mudar a tecla de um movimento no TOML muda o objeto junto, sem
    /// precisar editar dois lugares.
    pub(crate) fn as_horizontal_object(&self) -> Option<Object> {
        match self {
            Action::MoveLeft => Some(Object::CharLeft),
            Action::MoveRight => Some(Object::CharRight),
            Action::MoveLineStart => Some(Object::LineStart),
            Action::MoveLineEnd => Some(Object::LineEnd),
            _ => None,
        }
    }

    /// O objeto **vertical** correspondente, se este movimento for um
    /// — mesma ideia de [`Action::as_horizontal_object`], pro eixo
    /// vertical (movimento por linha).
    pub(crate) fn as_vertical_object(&self) -> Option<Object> {
        match self {
            Action::MoveDown => Some(Object::LineDown),
            Action::MoveUp => Some(Object::LineUp),
            Action::MoveBufferEnd => Some(Object::BufferEnd),
            Action::MoveBufferStart => Some(Object::BufferStart),
            _ => None,
        }
    }
}

/// The `Action` variants that have an [`Action::command_name`] — every
/// variant that carries data (`InsertChar`, `VerbObject`, ...) is left
/// out, since `command_name` already returns `None` for those. A name
/// source for [`all_command_names`], alongside `Verb::ALL`/`Unit::ALL`/
/// `Object::ALL`/`SystemAction::ALL`.
pub(crate) const NAMED_ACTIONS: &[Action] = &[
    Action::MoveLeft,
    Action::MoveRight,
    Action::MoveUp,
    Action::MoveDown,
    Action::MoveLineStart,
    Action::MoveLineEnd,
    Action::MoveBufferStart,
    Action::MoveBufferEnd,
    Action::MoveWordBackward,
    Action::MoveWordForward,
    Action::MoveParagraphForward,
    Action::MoveParagraphBackward,
    Action::Undo,
    Action::PromptSearch,
    Action::PromptGotoLine,
    Action::PromptReplace,
    Action::StartSelection,
    Action::SelectAll,
    Action::Paste,
    Action::ListCommands,
    Action::OpenCommandLine,
    Action::ReviewAccept,
    Action::ReviewReject,
    Action::ReviewNextHunk,
    Action::ReviewPrevHunk,
    Action::ReviewNextFile,
    Action::ReviewPrevFile,
    Action::GotoHunk,
    Action::ToggleWrap,
    Action::EvaluateExpression,
    Action::EvaluateBuffer,
    Action::EvaluateSelection,
    Action::SwitchBuffer,
    Action::ListBuffers,
    Action::FocusWindowLeft,
    Action::FocusWindowRight,
    Action::FocusWindowDown,
    Action::FocusWindowUp,
    Action::SplitLeft,
    Action::SplitRight,
    Action::SplitBelow,
    Action::SplitAbove,
    Action::CloseWindow,
    Action::CloseWindowLeft,
    Action::CloseWindowRight,
    Action::CloseWindowDown,
    Action::CloseWindowUp,
    Action::CloseWindowNumber(1),
    Action::CloseWindowNumber(2),
    Action::CloseWindowNumber(3),
    Action::CloseWindowNumber(4),
    Action::CloseWindowNumber(5),
    Action::CloseWindowNumber(6),
    Action::CloseWindowNumber(7),
    Action::CloseWindowNumber(8),
    Action::CloseWindowNumber(9),
    Action::FocusWindowNumber(1),
    Action::FocusWindowNumber(2),
    Action::FocusWindowNumber(3),
    Action::FocusWindowNumber(4),
    Action::FocusWindowNumber(5),
    Action::FocusWindowNumber(6),
    Action::FocusWindowNumber(7),
    Action::FocusWindowNumber(8),
    Action::FocusWindowNumber(9),
    Action::OnlyWindow,
    Action::EqualizeWindows,
    Action::GrowWindow,
    Action::ShrinkWindow,
    Action::ZoomWindow,
    Action::ToggleSplitAxis,
    Action::ScratchpadShow,
    Action::ScratchpadSend,
    Action::ScratchpadReturn,
    Action::ResizeShrinkWidth,
    Action::ResizeGrowWidth,
    Action::ResizeGrowHeight,
    Action::ResizeShrinkHeight,
    Action::AddCursorBelow,
    Action::AddCursorAbove,
    Action::SelectNextOccurrence,
    Action::RotatePrimaryForward,
    Action::RotatePrimaryBackward,
    Action::RemovePrimarySelection,
    Action::KeepPrimarySelection,
    Action::SelectMatches,
    Action::KeepMatchingSelections,
    Action::RemoveMatchingSelections,
    Action::SelectAllOccurrences,
    Action::SplitSelectionsIntoLines,
    Action::UndoToSaved,
    Action::Redo,
    Action::RedoAll,
    Action::SearchNext,
    Action::SearchPrevious,
    Action::MoveLineDown,
    Action::MoveLineUp,
    Action::OpenLineBelow,
    Action::OpenLineAbove,
    Action::HalfPageDown,
    Action::HalfPageUp,
    Action::PageDown,
    Action::PageUp,
    Action::ReviewAcceptRest,
    Action::ReviewRejectRest,
    Action::InvertSelections,
];

/// The command names of `Action::CloseWindowNumber(1..=9)`, in order
/// — window labels stop at 9, one digit each.
pub(crate) const CLOSE_WINDOW_NUMBER_NAMES: [&str; 9] = [
    "close-window-1",
    "close-window-2",
    "close-window-3",
    "close-window-4",
    "close-window-5",
    "close-window-6",
    "close-window-7",
    "close-window-8",
    "close-window-9",
];

/// The same for `Action::FocusWindowNumber(1..=9)`.
pub(crate) const FOCUS_WINDOW_NUMBER_NAMES: [&str; 9] = [
    "focus-window-1",
    "focus-window-2",
    "focus-window-3",
    "focus-window-4",
    "focus-window-5",
    "focus-window-6",
    "focus-window-7",
    "focus-window-8",
    "focus-window-9",
];

/// Special bindings that aren't an `Action` (see [`Binding`] in
/// `keymap.rs`), but are still a command name — each has its own
/// `command-desc-<name>` key in the interface catalog.
const SPECIAL_BINDING_NAMES: &[&str] = &[
    "enter-insert",
    "enter-visual",
    "enter-sequential",
    "repeat",
    "explain-keys",
];

/// Every command name that exists (docs/decisions/0016-i18n.md §2) —
/// the source of truth for "which commands exist" for
/// [`Keymap::catalog`] and for `validate_aliases`, now that
/// descriptions no longer live in a `[commands]` table of the keymap.
/// Never includes a prefix name (`go`, `leader`, `time`) —
/// a prefix isn't, by itself, an executable command; see
/// `Keymap::catalog`, which still describes prefixes outside this
/// list, by looking the same catalog up under the
/// `command-desc-<prefix-name>` key.
pub(crate) fn all_command_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = NAMED_ACTIONS
        .iter()
        .filter_map(Action::command_name)
        .collect();
    names.extend(Verb::ALL.iter().map(Verb::command_name));
    names.extend(Unit::ALL.iter().map(Unit::command_name));
    names.extend(Object::ALL.iter().map(Object::command_name));
    names.extend(SystemAction::ALL.iter().map(SystemAction::command_name));
    names.extend(SPECIAL_BINDING_NAMES.iter().copied());
    names
}

/// Prefixo, verbo ou unidade aguardando a(s) próxima(s) tecla(s).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Pending {
    /// `g`, líder: espera uma tecla do prefixo nomeado. Tecla inválida
    /// cancela (volta pro Visual sem ação) — igual a antes do
    /// redesenho; ver docs/keys.md §4.5/§4.6, que não pedem persistir.
    Prefix(String),
    /// A prefix declared with `rearm`, re-armed after one of its
    /// keys ran (docs/decisions/0018-multiple-selections.md §2): a key
    /// it claims runs and re-arms it again; any other key disarms it
    /// and is handled as if nothing were pending.
    RepeatPrefix(String),
    /// Um verbo esperando o primeiro objeto (docs/keys.md §4.3).
    /// Tecla inválida **persiste**: o verbo continua pendente.
    Verb(Verb),
    /// Um verbo que viu uma unidade (`w`/`W`) e agora espera a
    /// direção que completa o objeto composto (`d w ;`). Também
    /// persiste em tecla inválida — ainda estamos resolvendo o
    /// objeto do verbo.
    VerbUnit(Verb, Unit),
    /// Uma unidade sozinha (sem verbo) esperando uma direção —
    /// movimento puro. Tecla inválida cancela, como um prefixo (não
    /// está envolvida num verbo, então §4.3 não se aplica).
    Unit(Unit),
    /// `explain-keys`: the keys so far, read but not run, waiting for
    /// the one that completes them.
    Explain(Vec<AskedKey>),
}

/// The answer to "explain these keys", for the interface to write out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Explanation {
    /// What the keys do together. `None`: nothing.
    pub does: Option<String>,
    /// Each key asked about, as the user's layout shows it.
    pub keys: Vec<ExplainedKey>,
}

/// One key of an [`Explanation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExplainedKey {
    pub key: Key,
    pub ctrl: bool,
    /// What the key means on its own. `None` when the key system
    /// doesn't say (a key only the user's keymap binds).
    pub meaning: Option<String>,
}

/// Rótulo e teclas válidas para a dica mostrada enquanto algo está
/// pendente (verbo, unidade, prefixo da máquina modal, ou prefixo de
/// sistema) — docs/keys.md regra 8 (descobrível).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingHint {
    /// A tecla (ou teclas) que levou a este pendente — ex.: `"d"`,
    /// `"g"`, `"d w"` (verbo seguido de unidade), `"@"`. Vazia se
    /// não houver uma tecla única (não deveria acontecer em uso
    /// normal, só uma salvaguarda).
    pub keys: String,
    pub label: String,
    /// Key, description, and whether it's destructive (a prefix key
    /// declared `destructive = true`, today only `@ z`). In no
    /// meaningful order — they come from a `HashMap`, and whoever shows
    /// them sorts them.
    pub entries: Vec<(Key, String, bool)>,
}

/// Um comando do catálogo da paleta de comandos (`* Espaço`,
/// docs/keys.md "paleta de comandos") — **todo** nome de `[commands]`
/// do keymap, menos os próprios prefixos (`go`, `leader`, `time`), já
/// com o keymap do usuário aplicado. Produzido por
/// [`Machine::command_catalog`], com as teclas traduzidas pro layout
/// físico do usuário (pra exibição — ver [`crate::layout::to_physical`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogEntry {
    /// O nome usado em `[commands]` do keymap — também o que entra em
    /// `App::recent_commands` quando executado pela paleta.
    pub name: String,
    pub description: String,
    /// Vazio se o comando não tem (mais) um atalho que o alcance
    /// sozinho a partir do estado Visual — por natureza (ex.:
    /// `current-line`, só "o verbo repetido", nunca uma tecla própria)
    /// ou porque o keymap do usuário removeu o único vínculo que
    /// existia (`chave = false`, docs/config.md). A runnable command
    /// without a key stays in the palette, shown by its command-line
    /// form (docs/keys.md §5.9).
    pub keys: Vec<Key>,
    /// `true` if the **first** key of `keys` is Ctrl (the system
    /// class) — never a later one. The time prefix (`@ n`) isn't Ctrl.
    pub ctrl: bool,
    /// Ação destrutiva (hoje só `history-delete`, `@ z`) — a
    /// paleta marca essas com a mesma cor de alerta que o which-key já
    /// usa (`ui::which_key_lines`, `HINT_DESTRUCTIVE_COLOR`).
    pub destructive: bool,
    /// Como executar este comando **sem** passar por nenhuma tecla —
    /// usado só quando `keys` está vazio (quem chama prefere sempre
    /// repetir a tecla de verdade, quando existe uma: isso preserva
    /// nuances como "só arma o pendente se não houver seleção ativa
    /// agora", que `dispatch`/dispatch de sistema não sabem decidir
    /// sozinhos). `None` só para os nomes de **objeto** puro (`char-left`,
    /// `whole-buffer` fora de um verbo pendente, `current-line`, ...) —
    /// esses não têm execução autônoma coerente, por não serem um
    /// `Binding` nem uma `SystemAction` nomeada; só fazem sentido como
    /// o complemento de um verbo já pendente.
    ///
    /// The palette lists only what has a target: a pure object does
    /// nothing on its own.
    pub target: Option<CommandTarget>,
    /// The palette's area for this command — data that comes with
    /// the key system. `None` for a pure object, and for every command
    /// on the emergency keys.
    pub group: Option<crate::CommandGroup>,
    /// Apelidos de `[aliases]` que apontam pra `name` (docs/decisions/
    /// 0013-linha-de-comando.md), ordenados — sinônimo pra buscar e
    /// digitar na linha de comando; a paleta mostra os dois, nunca o
    /// apelido no lugar do nome. Vazio pro comum: a maioria dos
    /// comandos não tem apelido nenhum.
    pub aliases: Vec<String>,
}

/// O que executar quando um comando do catálogo não tem tecla
/// nenhuma pra "repetir" — ver [`CatalogEntry::target`]. As duas
/// variantes espelham as duas classes de comando que o keymap conhece
/// (modal, resolvida por [`Machine::dispatch`]; sistema/Ctrl,
/// resolvida por quem chama — `App::dispatch_system_action` em
/// `ae` — já que `Machine` não sabe nada de classe sistema).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandTarget {
    Modal(Binding),
    System(SystemAction),
    /// A command the host registered while running ([`HostCommand`]):
    /// the machine lists it, and the host runs it by its name.
    Host(String),
}

/// A command the host adds to the catalog while running — one a script
/// defined, say. It has no key of its own (a keymap can't name it yet),
/// so the palette and the command line reach it by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostCommand {
    pub name: String,
    pub description: String,
    /// Its palette area, after the key system's own: the title is the
    /// catalog key `palette-group-<group>`.
    pub group: String,
}

/// Fills `PendingHint::entries`' third field with `false`, for hints
/// with no destructive keys (only a prefix declares any).
fn without_destructive(entries: Vec<(Key, String)>) -> Vec<(Key, String, bool)> {
    entries
        .into_iter()
        .map(|(key, desc)| (key, desc, false))
        .collect()
}

/// A key pressed: where it is and what it types. Bindings look up `key`;
/// text is only ever `typed`.
#[derive(Debug, Clone, Copy)]
struct Press {
    /// In its qwerty position.
    key: Key,
    /// As the terminal sent it.
    typed: Key,
}

/// A máquina de estados. Testável sem terminal: alimente com [`Key`]s e
/// confira as [`Action`]s e o estado resultantes. As teclas que cada
/// estado reconhece vêm do [`Keymap`] — ver [`crate::keymap`].
pub struct Machine {
    keymap: Keymap,
    /// The palette's areas. Apart from the keymap: remapping a key
    /// doesn't change what a command is about.
    groups: Groups,
    radicals: Radicals,
    manual: Option<String>,
    layout_table: HashMap<char, char>,
    state: ModalState,
    pending: Option<Pending>,
    sequence: Vec<Press>,
    /// O último composto verbo+objeto que alterou o texto (Delete ou
    /// Cut — nunca Copy, que não altera nada), pra `.` repetir
    /// (docs/keys.md §4.2). `None` se nenhum composto desses ainda
    /// rodou nesta sessão.
    last_altering_compound: Option<(Verb, Object)>,
    /// The active window has more than one cursor — set by the caller
    /// before each key, so `Esc` can collapse them before clearing a
    /// selection (docs/decisions/0018-multiple-selections.md §2).
    multiple_cursors: bool,
    /// The last keys asked about, already resolved
    /// ([`Machine::explanation`]).
    explained: Option<Reading>,
    /// What the host registered ([`Machine::set_host_commands`]).
    host_commands: Vec<HostCommand>,
}

impl Machine {
    /// Starts in Visual, running `system`. Keys are translated from the
    /// physical `layout` to canonical qwerty before the keymap sees
    /// them.
    pub fn new(system: &KeySystem, layout: Layout) -> Self {
        Self {
            keymap: system.keymap.clone(),
            groups: system.groups.clone(),
            radicals: system.radicals.clone(),
            manual: system.manual.clone(),
            layout_table: layout.translation_table(),
            state: ModalState::Visual,
            pending: None,
            sequence: Vec::new(),
            last_altering_compound: None,
            multiple_cursors: false,
            explained: None,
            host_commands: Vec::new(),
        }
    }

    /// Replaces the host's commands. One named like a command of the
    /// key system is left out: the key system's name wins.
    pub fn set_host_commands(&mut self, commands: Vec<HostCommand>) {
        let taken = all_command_names();
        self.host_commands = commands
            .into_iter()
            .filter(|command| !taken.contains(&command.name.as_str()))
            .collect();
    }

    pub fn host_commands(&self) -> &[HostCommand] {
        &self.host_commands
    }

    /// Tells the machine whether the active window has more than one
    /// cursor — the `Esc` cascade needs it (pending key → several
    /// cursors → selection), docs/decisions/0018-multiple-selections.md
    /// §2.
    pub fn set_multiple_cursors(&mut self, multiple: bool) {
        self.multiple_cursors = multiple;
    }

    pub fn state(&self) -> ModalState {
        self.state
    }

    /// Troca o keymap em uso — ADR 0007-configuracao-em-camadas.md,
    /// Parte 2, "Recarregar": depois de validar um `keymap.toml`
    /// novo por completo, a troca é só isto, sem reconstruir a
    /// `Machine` (que perderia o estado modal atual, a sequência
    /// pendente, etc.).
    pub fn set_keymap(&mut self, keymap: Keymap) {
        self.keymap = keymap;
    }

    /// Troca o layout físico de teclado em uso — mesma ideia de
    /// `set_keymap`, pro `keyboard_layout` de `config.toml`
    /// (ADR 0007-configuracao-em-camadas.md) também valer sem
    /// reconstruir a `Machine` ao recarregar.
    pub fn set_layout(&mut self, layout: Layout) {
        self.layout_table = layout.translation_table();
    }

    /// Drops whatever is pending — a verb, a unit, a prefix, a
    /// repeating prefix still armed. For the caller that hands the
    /// keys to something else (a prompt opened from inside a prefix,
    /// like `| f`), so the prefix isn't still armed when it comes back.
    pub fn cancel_pending(&mut self) {
        self.pending = None;
    }

    /// Whether the pending prefix binds any key to a window number
    /// ([`Action::is_window_number`]) — then every window shows its
    /// number until the prefix resolves (docs/keys.md §5.8). Generic:
    /// any prefix that binds a number gets the labels, whatever its
    /// name or key. Not while re-armed: only the keys that re-arm mean
    /// anything then.
    pub fn pending_window_labels(&self) -> bool {
        let waiting = match &self.pending {
            Some(Pending::Explain(asked)) => {
                match explain::read(&self.keymap, self.state, asked).outcome {
                    Outcome::Waits(pending) => Some(pending),
                    _ => None,
                }
            }
            pending => pending.clone(),
        };
        match waiting {
            Some(Pending::Prefix(name)) => self.keymap.prefix_binds_window_number(&name),
            _ => false,
        }
    }

    /// As teclas acumuladas no estado Sequential (vazio em qualquer outro
    /// estado).
    pub fn pending_sequence(&self) -> Vec<Key> {
        self.sequence.iter().map(|press| press.key).collect()
    }

    /// Enquanto um verbo, unidade ou prefixo está pendente: seu rótulo
    /// e as teclas válidas pra continuar, com uma descrição curta de
    /// cada — pra `ae` mostrar na barra de status
    /// (docs/keys.md regra 8). `None` fora do Visual ou sem nada
    /// pendente. `catalog` traduz cada nome pra uma descrição
    /// (docs/decisions/0016-i18n.md §2) — a máquina nunca guarda um
    /// catálogo, só o recebe por fora a cada chamada.
    pub fn pending_hint(&self, catalog: &ae_translations::Catalog) -> Option<PendingHint> {
        let mut hint = self.pending_hint_qwerty(catalog)?;
        hint.entries = self.shown_entries(hint.entries);
        Some(hint)
    }

    /// `pending_hint` with its entries still in qwerty, as the keymap
    /// declares them.
    fn pending_hint_qwerty(&self, catalog: &ae_translations::Catalog) -> Option<PendingHint> {
        match self.pending.as_ref()? {
            Pending::Explain(asked) => Some(self.explain_hint(asked, catalog)),
            pending => self.hint_for(pending, catalog),
        }
    }

    /// The hint while keys are asked about: what can follow them, under
    /// the keys as pressed.
    fn explain_hint(&self, asked: &[AskedKey], catalog: &ae_translations::Catalog) -> PendingHint {
        let asking = self.keymap.describe("explain-keys", catalog);
        let mut keys: Vec<String> = self
            .keymap
            .key_for_explain()
            .map(|key| crate::key_label(self.shown_key(key), false))
            .into_iter()
            .collect();
        keys.extend(
            asked
                .iter()
                .map(|k| crate::key_label(self.shown_key(k.key), k.ctrl)),
        );
        let keys = keys.join(" ");
        let next = match explain::read(&self.keymap, self.state, asked).outcome {
            Outcome::Waits(pending) => self.hint_for(&pending, catalog),
            _ => None,
        };
        match next {
            Some(hint) => PendingHint {
                keys,
                label: format!("{asking}: {}", hint.label),
                entries: hint.entries,
            },
            None => PendingHint {
                keys,
                label: asking,
                entries: without_destructive(self.keymap.hint_for_explain(catalog)),
            },
        }
    }

    /// What can follow `pending`, in qwerty.
    fn hint_for(
        &self,
        pending: &Pending,
        catalog: &ae_translations::Catalog,
    ) -> Option<PendingHint> {
        // The window numbers are labelled on the windows themselves
        // (`pending_window_labels`), not listed.
        let labelled = self.pending_window_labels();
        match pending {
            Pending::Explain(_) => None,
            Pending::Prefix(name) | Pending::RepeatPrefix(name) => {
                Some(PendingHint {
                    keys: self.key_text_for_prefix(name),
                    label: self.keymap.describe(name, catalog),
                    // Re-armed, only the keys that stay in the prefix
                    // are listed.
                    entries: self.with_destructive(
                        name,
                        self.keymap
                            .hint_for_prefix(name, catalog)
                            .into_iter()
                            .filter(|(key, _)| {
                                !labelled
                                    || !self
                                        .keymap
                                        .prefix_action(name, *key)
                                        .is_some_and(|action| action.is_window_number())
                            })
                            .filter(|(key, _)| {
                                !matches!(pending, Pending::RepeatPrefix(_))
                                    || self.keymap.rearms(name, *key)
                            })
                            .collect(),
                    ),
                })
            }
            Pending::Verb(verb) => Some(PendingHint {
                keys: self.key_text_for_verb(*verb),
                label: self.keymap.describe(verb.command_name(), catalog),
                entries: without_destructive(self.keymap.hint_for_verb(catalog)),
            }),
            Pending::VerbUnit(verb, unit) => Some(PendingHint {
                keys: format!(
                    "{} {}",
                    self.key_text_for_verb(*verb),
                    self.key_text_for_unit(*unit)
                ),
                label: format!(
                    "{} {}",
                    self.keymap.describe(verb.command_name(), catalog),
                    self.keymap.describe(unit.command_name(), catalog)
                ),
                entries: without_destructive(self.keymap.hint_for_unit(*unit, catalog)),
            }),
            Pending::Unit(unit) => Some(PendingHint {
                keys: self.key_text_for_unit(*unit),
                label: self.keymap.describe(unit.command_name(), catalog),
                entries: without_destructive(self.keymap.hint_for_unit(*unit, catalog)),
            }),
        }
    }

    /// The command palette's catalog (docs/keys.md "paleta de
    /// comandos") — **every** command name that exists
    /// (`ae_keys::all_command_names`, since ADR 0016 §2 — no longer a
    /// `[commands]` table of the keymap), minus the prefixes
    /// themselves (`go`, `leader`, `time`), with the shortcut that
    /// reaches it on its own from Visual, if there is one, and keys
    /// already translated to the physical layout in use (for display —
    /// the machine still resolves everything in canonical qwerty
    /// internally). Deterministic: same input, same order, every time
    /// (see `Keymap::catalog`) — the caller decides display order
    /// (recency, search) on its own. `catalog` translates each name
    /// into a description — the machine never holds one, only
    /// receives it from the caller on each call.
    ///
    /// **Filtered by the current state** since ADR 0008 §4: commands
    /// that only exist in `[review]` (accept, navigate by hunk/file)
    /// only show up when the state is `Review` — outside review there
    /// is no hunk for those actions to act on. Global commands
    /// (`[visual]`, the system class, `[prefixes.go]` — including
    /// `goto-hunk`) keep showing up in any state, as before.
    /// Resolve um apelido de `[aliases]` (docs/decisions/0013-linha-
    /// de-comando.md) pro nome real do comando — devolve `typed` sem
    /// mudança se não for um apelido conhecido.
    pub fn resolve_command_alias<'a>(&'a self, typed: &'a str) -> &'a str {
        self.keymap.resolve_alias(typed)
    }

    pub fn command_catalog(&self, catalog: &ae_translations::Catalog) -> Vec<CatalogEntry> {
        let mut entries: Vec<CatalogEntry> = self
            .keymap
            .catalog(self.state, catalog)
            .into_iter()
            .map(|mut entry| {
                for key in &mut entry.keys {
                    *key = self.shown_key(*key);
                }
                entry.group = self.groups.of(&entry.name);
                entry
            })
            .collect();
        entries.extend(self.host_commands.iter().map(|command| CatalogEntry {
            name: command.name.clone(),
            description: command.description.clone(),
            keys: Vec::new(),
            ctrl: false,
            destructive: false,
            target: Some(CommandTarget::Host(command.name.clone())),
            group: Some(crate::CommandGroup::after_the_key_system(&command.group)),
            aliases: Vec::new(),
        }));
        entries
    }

    /// The other commands of the prefix that binds `command`, as
    /// [`Machine::command_catalog`] gives them, but with their keys
    /// inside that prefix, sorted by them.
    pub fn commands_beside(
        &self,
        command: &str,
        catalog: &ae_translations::Catalog,
    ) -> Vec<CatalogEntry> {
        let entries = self.command_catalog(catalog);
        self.keymap
            .commands_beside(command)
            .into_iter()
            .filter_map(|(name, keys)| {
                let mut entry = entries.iter().find(|entry| entry.name == name)?.clone();
                entry.keys = keys.into_iter().map(|key| self.shown_key(key)).collect();
                entry.ctrl = false;
                Some(entry)
            })
            .collect()
    }

    /// Every way the keys reach `command` from the current state, as
    /// the user's layout shows them, and whether the first key of each
    /// takes Ctrl.
    pub fn shortcuts_of(&self, command: &str) -> Vec<(Vec<Key>, bool)> {
        self.keymap
            .shortcuts_of(command, self.state)
            .into_iter()
            .map(|(keys, ctrl)| {
                let keys = keys.into_iter().map(|key| self.shown_key(key)).collect();
                (keys, ctrl)
            })
            .collect()
    }

    /// The key system's manual, or `None` on the emergency keys.
    pub fn manual(&self) -> Option<&str> {
        self.manual.as_deref()
    }

    /// Whether the next key is asked about instead of run — then a Ctrl
    /// key goes to [`Machine::explain_ctrl`], not to the system class.
    pub fn is_explaining(&self) -> bool {
        matches!(self.pending, Some(Pending::Explain(_)))
    }

    /// Ctrl + `key` while [`Machine::is_explaining`].
    pub fn explain_ctrl(&mut self, key: Key) -> Vec<Action> {
        let key = layout::to_qwerty(&self.layout_table, key);
        match self.pending.take() {
            Some(Pending::Explain(asked)) => self.explain_next(asked, AskedKey { key, ctrl: true }),
            other => {
                self.pending = other;
                Vec::new()
            }
        }
    }

    /// The answer to the last keys asked about, after
    /// [`Action::ShowExplanation`].
    pub fn explanation(&self, catalog: &ae_translations::Catalog) -> Option<Explanation> {
        let reading = self.explained.as_ref()?;
        let meaning = |step: &explain::Step| {
            let AskedKey { key, ctrl } = step.asked;
            let meaning = self
                .radicals
                .explain(key, ctrl, step.place.as_deref(), catalog)?;
            Some(match step.role {
                Some(Role::Verb) => tr!(catalog, "radical-verb", "meaning" => meaning),
                Some(Role::Unit) => tr!(catalog, "radical-unit", "meaning" => meaning),
                None => meaning,
            })
        };
        let keys: Vec<ExplainedKey> = reading
            .steps
            .iter()
            .map(|step| ExplainedKey {
                key: self.shown_key(step.asked.key),
                ctrl: step.asked.ctrl,
                meaning: meaning(step),
            })
            .collect();
        let does = match &reading.outcome {
            Outcome::Runs(names) => {
                let described: Vec<_> = names
                    .iter()
                    .map(|name| self.keymap.describe(name, catalog))
                    .collect();
                Some(described.join(" "))
            }
            Outcome::Reserved(name) => Some(self.keymap.describe_reserved(name, catalog)),
            // Plain typing: the key's own meaning says it all.
            Outcome::Types => reading.steps.last().and_then(meaning),
            _ => None,
        };
        Some(Explanation { does, keys })
    }

    /// Takes one more key to explain: answers once they resolve, or
    /// can't.
    fn explain_next(&mut self, mut asked: Vec<AskedKey>, key: AskedKey) -> Vec<Action> {
        self.pending = None;
        if key.key == Key::escape() && !key.ctrl {
            return Vec::new();
        }
        if asked.is_empty()
            && !key.ctrl
            && let Some(action) = self.keymap.explain_action(&key.key)
        {
            return vec![Action::System(action)];
        }
        asked.push(key);
        let reading = explain::read(&self.keymap, self.state, &asked);
        if matches!(reading.outcome, Outcome::Waits(_)) {
            self.pending = Some(Pending::Explain(asked));
            return Vec::new();
        }
        self.explained = Some(reading);
        vec![Action::ShowExplanation]
    }

    /// The key to show for `physical` (a key as `command_catalog`
    /// gives it) when the layout's own key for that qwerty character
    /// types it unchanged: ABNT2 has a dedicated `/` key outside the
    /// diagram, so the split prefix reads `/` there rather than the
    /// `;` in qwerty's `/` position (docs/keys.md, split prefix). Any
    /// key whose qwerty character is itself translated (`;` → `ç`)
    /// keeps its physical form. Display only — the palette, the
    /// which-key hints and the start screen all show keys through it
    /// (`shown_key`), so a key reads the same everywhere.
    pub fn display_key(&self, physical: Key) -> Key {
        let qwerty = layout::to_qwerty(&self.layout_table, physical);
        match qwerty.code {
            KeyCode::Char(c) if !self.layout_table.contains_key(&c) => qwerty,
            _ => physical,
        }
    }

    /// How a keymap key (qwerty, as the keymap declares it) is shown to
    /// the user: in their physical layout (`layout::to_physical`), then
    /// `display_key`. Always a key that types itself on that layout, so
    /// the palette can replay it as if pressed.
    fn shown_key(&self, qwerty: Key) -> Key {
        self.display_key(layout::to_physical(&self.layout_table, qwerty))
    }

    /// Marks the keys of prefix `name` declared destructive (`@ z`).
    fn with_destructive(
        &self,
        name: &str,
        entries: Vec<(Key, String)>,
    ) -> Vec<(Key, String, bool)> {
        entries
            .into_iter()
            .map(|(key, desc)| {
                let destructive = self.keymap.is_destructive(name, key);
                (key, desc, destructive)
            })
            .collect()
    }

    /// `shown_key` over a hint's entries.
    fn shown_entries(&self, entries: Vec<(Key, String, bool)>) -> Vec<(Key, String, bool)> {
        entries
            .into_iter()
            .map(|(key, desc, destructive)| (self.shown_key(key), desc, destructive))
            .collect()
    }

    /// A dica which-key **persistente** de `[review]` — ao contrário
    /// de [`Machine::pending_hint`] (só enquanto algo está pendente),
    /// esta vale o tempo todo em que o estado for `Review`
    /// (docs/decisions/0008-modo-de-revisao.md §4: "a dica fica
    /// persistente enquanto o estado for Review"). `None` fora de
    /// `Review`. Não inclui `g h` (vive em `[prefixes.go]`, global,
    /// não em `[review]`) nem `Esc` (universal) — quem exibe
    /// (`ae`) acrescenta os dois por conta própria.
    pub fn review_hint(&self, catalog: &ae_translations::Catalog) -> Option<PendingHint> {
        if self.state != ModalState::Review {
            return None;
        }
        Some(PendingHint {
            keys: String::new(),
            label: self.keymap.describe("review", catalog),
            entries: self.shown_entries(without_destructive(self.keymap.hint_for_review(catalog))),
        })
    }

    /// Which way `key` scrolls read-only text shown over the screen:
    /// `Some(true)` down, `Some(false)` up. Whatever moves the cursor
    /// down and up in Visual does it, so it follows a remap, and the
    /// arrows always do.
    pub fn scroll_direction(&self, key: Key) -> Option<bool> {
        let key = layout::to_qwerty(&self.layout_table, key);
        match (self.keymap.visual.get(&key), key) {
            (Some(Binding::Action(Action::MoveDown)), _) => Some(true),
            (Some(Binding::Action(Action::MoveUp)), _) => Some(false),
            (_, Key { alt: true, .. }) => None,
            (_, key) => match key.code {
                KeyCode::Down => Some(true),
                KeyCode::Up => Some(false),
                _ => None,
            },
        }
    }

    /// What `key` does in the replace prompt (docs/decisions/
    /// 0017-search-and-replace.md §1): looked up in `[replace_step]`
    /// while the confirm step is active (`step`), in `[replace]`
    /// otherwise, after translating the physical layout to qwerty like
    /// every other table. `None` means the table doesn't claim it — the
    /// caller then treats it as text (fields) or ignores it (step).
    pub fn replace_action(&self, key: Key, step: bool) -> Option<crate::ReplaceAction> {
        let key = layout::to_qwerty(&self.layout_table, key);
        let table = if step {
            &self.keymap.replace_step
        } else {
            &self.keymap.replace
        };
        let found = table.get(&key).copied();
        // Shift+Enter is a plain Enter unless the table says otherwise.
        if found.is_none() && key.code == KeyCode::ShiftEnter {
            let plain = Key {
                code: KeyCode::Enter,
                ..key
            };
            return table.get(&plain).copied();
        }
        found
    }

    /// The key bound to `action` in its table, as the user's physical
    /// layout shows it — for the prompt's own option line ("M-r regex
    /// · M-c case ..."), so a remapped key is what gets displayed.
    /// When several keys are bound to one action, the first in display
    /// order wins, so the result is stable.
    pub fn replace_key(&self, action: crate::ReplaceAction) -> Option<Key> {
        let table = if action.is_step() {
            &self.keymap.replace_step
        } else {
            &self.keymap.replace
        };
        table
            .iter()
            .filter(|(_, bound)| **bound == action)
            .map(|(key, _)| self.shown_key(*key))
            .min_by_key(Key::to_string)
    }

    /// The persistent which-key hint of the replace prompt's confirm
    /// step — `[replace_step]`'s entries, in the user's physical layout.
    pub fn replace_step_hint(&self, catalog: &ae_translations::Catalog) -> PendingHint {
        PendingHint {
            keys: String::new(),
            label: self.keymap.describe("replace", catalog),
            entries: without_destructive(
                self.keymap
                    .hint_for_replace_step(catalog)
                    .into_iter()
                    .map(|(key, desc)| (self.shown_key(key), desc))
                    .collect(),
            ),
        }
    }

    /// Executa diretamente o que a tecla ligada a `binding` faria —
    /// usado pela paleta de comandos quando `CatalogEntry::keys` está
    /// vazio (nenhuma tecla pra "repetir", ver `CommandTarget::Modal`).
    /// Mesmo efeito de [`Machine::handle_key`] resolver pra este
    /// `binding`, com um desvio: um verbo sempre arma o pendente,
    /// nunca age na hora sobre uma seleção — sem uma tecla de verdade
    /// não há como saber se existe uma seleção ativa *agora* (ver
    /// `run_binding`); isso só importa no caso raro de o usuário ter
    /// removido a única tecla de um verbo do keymap.
    pub fn dispatch(&mut self, binding: Binding) -> Vec<Action> {
        self.run_binding(binding)
    }

    fn key_text_for_prefix(&self, name: &str) -> String {
        self.keymap
            .keys_for_prefix(name)
            .unwrap_or_default()
            .into_iter()
            .map(|key| crate::key_label(self.shown_key(key), false))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn key_text_for_verb(&self, verb: Verb) -> String {
        self.keymap
            .key_for_verb(verb)
            .map(|k| crate::key_label(self.shown_key(k), false))
            .unwrap_or_default()
    }

    fn key_text_for_unit(&self, unit: Unit) -> String {
        self.keymap
            .key_for_unit(unit)
            .map(|k| crate::key_label(self.shown_key(k), false))
            .unwrap_or_default()
    }

    /// Resolve uma tecla da classe sistema (Ctrl + tecla, docs/keys.md
    /// §5.7) — `None` se a tecla não estiver em `[system]`. Puro: não
    /// muda estado nem consome nenhum prefixo/verbo/unidade pendente
    /// — a classe sistema vale em qualquer estado, independente do
    /// que a máquina modal esteja fazendo. A tecla ainda passa pela
    /// tradução de layout físico, como qualquer outra (docs/keys.md
    /// regra 6).
    /// The action `key` names in `[universal]`, the keys that hold in
    /// every state, if it names one: a text line (the palette, the
    /// command line, search) asks it, since its keys never reach the
    /// machine. Pure, after the layout's translation.
    pub fn universal_action(&self, key: Key) -> Option<Action> {
        let key = layout::to_qwerty(&self.layout_table, key);
        match self.keymap.universal.get(&key) {
            Some(Binding::Action(action)) => Some(*action),
            _ => None,
        }
    }

    pub fn system_action(&self, key: Key) -> Option<SystemAction> {
        let key = layout::to_qwerty(&self.layout_table, key);
        self.keymap.system_action(&key)
    }

    /// Equivalente a `nas--lighter`: um rótulo curto para a barra de
    /// status, mostrando as teclas acumuladas quando em Sequential.
    /// The one-letter states (I, V, S) are symbols, the same in every
    /// language; the two worded ones come from `catalog`.
    pub fn status_label(&self, catalog: &ae_translations::Catalog) -> String {
        match self.state {
            ModalState::Insert => "I".to_string(),
            ModalState::Visual => "V".to_string(),
            ModalState::Review => catalog.get("state-label-review"),
            ModalState::Sequential => {
                if self.sequence.is_empty() {
                    "S".to_string()
                } else {
                    let keys = self
                        .sequence
                        .iter()
                        .map(|press| press.key.to_string())
                        .collect::<Vec<_>>()
                        .join(" ");
                    format!("S: {keys}")
                }
            }
        }
    }

    /// Processa uma tecla e devolve as ações resultantes. `has_selection`
    /// diz se há uma seleção ativa *agora*, no documento de quem chama —
    /// só importa pra decidir se um verbo (`d`/`c`/`x`) age na hora
    /// sobre ela (docs/keys.md §4.2, "seleção primeiro") ou entra em
    /// espera por um objeto; em qualquer outro contexto é ignorado. A
    /// tecla é traduzida do layout físico configurado para o qwerty
    /// canônico antes de consultar o keymap; what it types in Insert is
    /// never translated ([`Press`]).
    pub fn handle_key(&mut self, typed: Key, has_selection: bool) -> Vec<Action> {
        let mut key = layout::to_qwerty(&self.layout_table, typed);
        if key.code == KeyCode::ShiftEnter && !self.binds_now(&key) {
            key.code = KeyCode::Enter;
        }
        self.dispatch_key(Press { key, typed }, has_selection)
    }

    /// Whether the table the next key is looked up in has `key`. Only
    /// for Shift+Enter, which is a plain Enter wherever it isn't bound.
    fn binds_now(&self, key: &Key) -> bool {
        let keymap = &self.keymap;
        match &self.pending {
            Some(Pending::Prefix(name) | Pending::RepeatPrefix(name)) => keymap
                .prefixes
                .get(name)
                .is_some_and(|bindings| bindings.contains_key(key)),
            // Decided when the key is read (`explain::read`).
            Some(Pending::Explain(_)) => true,
            Some(_) => false,
            None => {
                let state_table = match self.state {
                    ModalState::Insert => keymap.insert.contains_key(key),
                    ModalState::Visual => keymap.visual.contains_key(key),
                    ModalState::Review => {
                        keymap.review.contains_key(key) || keymap.visual.contains_key(key)
                    }
                    // Enter runs the phrase, with Shift or without.
                    ModalState::Sequential => return false,
                };
                state_table || keymap.universal.contains_key(key)
            }
        }
    }

    /// [`Machine::handle_key`] for a key already translated —
    /// also where a re-armed repeating prefix sends a key it doesn't
    /// claim, to be handled as if nothing were pending.
    fn dispatch_key(&mut self, press: Press, has_selection: bool) -> Vec<Action> {
        match self.state {
            ModalState::Insert => self.handle_insert(press),
            ModalState::Visual => self.handle_visual(press, has_selection),
            ModalState::Sequential => self.handle_sequential(press, has_selection),
            ModalState::Review => self.handle_review(press, has_selection),
        }
    }

    fn enter_insert(&mut self) {
        self.state = ModalState::Insert;
        self.pending = None;
    }

    fn enter_visual(&mut self) {
        self.state = ModalState::Visual;
        self.pending = None;
    }

    fn enter_sequential(&mut self) {
        self.sequence.clear();
        self.state = ModalState::Sequential;
        self.pending = None;
    }

    /// Entra em `Review` — chamado por `ae` ao abrir a revisão
    /// (`@ h`/`* h`, classe sistema, fora desta máquina),
    /// nunca pela máquina modal sozinha: montar o buffer sintético é
    /// responsabilidade de quem chama, não desta crate (ADR 0008 §2).
    pub fn enter_review(&mut self) {
        self.state = ModalState::Review;
        self.pending = None;
    }

    /// Sai de `Review` de volta pro `Visual` — chamado internamente
    /// pelo `Esc` dentro da revisão (`handle_review`), e também por
    /// `ae` quando a sessão de revisão termina por outro
    /// caminho (trocar/fechar buffer, sair do ae — ADR 0008 §5):
    /// nesses casos, quem decide fechar a sessão é a classe sistema,
    /// fora da máquina modal, então ela precisa de um jeito de levar
    /// o estado de volta sem passar por uma tecla `Esc` de verdade.
    pub fn exit_review(&mut self) {
        self.state = ModalState::Visual;
        self.pending = None;
    }

    /// Em insert, só as teclas do keymap (M-SPC) são interceptadas — o
    /// resto cai para a edição normal (`nas-insert-map` só sobrescreve a
    /// troca de modo). The key following a pending prefix (e.g. `M-/`
    /// from `[universal]`, docs/decisions/0015-windows.md, split-key
    /// amendment) has to be checked first — nothing else below this
    /// looks at `self.pending`, so it would never resolve otherwise.
    fn handle_insert(&mut self, press: Press) -> Vec<Action> {
        let key = press.key;
        if let Some(pending) = self.pending.clone() {
            // Only Esc leaves a verb, which the palette can start here.
            if key == Key::escape() {
                self.pending = None;
                return Vec::new();
            }
            return self.resolve_pending(pending, press, false);
        }
        if let Some(binding) = self.keymap.insert.get(&key).cloned() {
            return self.run_binding(binding);
        }
        let universal = self.universal(key);
        if !universal.is_empty() {
            return universal;
        }
        match press.typed.code {
            KeyCode::Char(c) if !key.alt => vec![Action::InsertChar(c)],
            KeyCode::Enter | KeyCode::ShiftEnter => vec![Action::InsertNewline],
            _ => Vec::new(),
        }
    }

    /// Em visual, letras são comandos (self-insert suprimido); setas,
    /// Backspace, Delete e Tab não são interceptados pelo nas-map.el e
    /// continuam funcionando normalmente.
    fn handle_visual(&mut self, press: Press, has_selection: bool) -> Vec<Action> {
        let key = press.key;
        // Esc cancela qualquer verbo, prefixo ou unidade pendente; sem
        // nada pendente, desfaz uma seleção ativa — docs/keys.md §3
        // (Esc = cancelar). Um cancela de cada vez: se há algo
        // pendente E uma seleção ativa ao mesmo tempo (ex.: seleção
        // iniciada antes de um prefixo `g`), o primeiro Esc só cancela
        // o pendente, um segundo desfaz a seleção.
        if matches!(key.code, KeyCode::Escape) && !key.alt {
            if self.pending.is_some() {
                self.pending = None;
                return Vec::new();
            }
            if self.multiple_cursors {
                return vec![Action::KeepPrimarySelection];
            }
            if has_selection {
                return vec![Action::ClearSelection];
            }
            return Vec::new();
        }

        if let Some(pending) = self.pending.clone() {
            return self.resolve_pending(pending, press, has_selection);
        }

        if let Some(binding) = self.keymap.visual.get(&key).cloned() {
            if let Binding::Verb(verb) = binding {
                return self.enter_verb(verb, has_selection);
            }
            if let Binding::Prefix(name) = &binding
                && has_selection
                && let Some(instead) = self.keymap.on_selection(name).cloned()
            {
                return self.run_binding(instead);
            }
            return self.run_binding(binding);
        }

        self.universal(key)
    }

    /// `Review` (docs/decisions/0008-modo-de-revisao.md §4): `[review]`
    /// é consultada **primeiro**; o que ela não menciona cai no
    /// `[visual]` já resolvido (com o `keymap.toml` do usuário
    /// aplicado) — exceto o que `Keymap::review_resolution` bloqueia
    /// por nome de ação (verbo, `start-selection`, `select-all`,
    /// `paste`, `repeat`), que nunca chega a rodar aqui. `Esc` ganha
    /// um degrau a mais na mesma cascata de sempre: sem nada pendente
    /// e sem seleção, sai da revisão.
    fn handle_review(&mut self, press: Press, has_selection: bool) -> Vec<Action> {
        let key = press.key;
        if matches!(key.code, KeyCode::Escape) && !key.alt {
            if self.pending.is_some() {
                self.pending = None;
                return Vec::new();
            }
            if self.multiple_cursors {
                return vec![Action::KeepPrimarySelection];
            }
            if has_selection {
                return vec![Action::ClearSelection];
            }
            self.exit_review();
            return vec![Action::ReviewExit];
        }

        if let Some(pending) = self.pending.clone() {
            return self.resolve_pending(pending, press, has_selection);
        }

        match self.keymap.review_resolution(&key) {
            KeyResolution::Blocked => vec![Action::ReviewActionBlocked],
            KeyResolution::Found(Binding::Verb(verb)) => self.enter_verb(verb, has_selection),
            KeyResolution::Found(binding) => self.run_binding(binding),
            KeyResolution::None => self.universal(key),
        }
    }

    /// Keys that work in Insert, Visual and Review — not Sequential,
    /// which captures everything via `[t]`. `[universal]` (docs/decisions/
    /// 0015-windows.md, amendment 2026-12-12) is consulted first — it's
    /// a real keymap table, not a hardcoded match, so every binding
    /// in it (window management today, anything else a user adds) is
    /// discoverable in the palette (`command_catalog`) and
    /// user-rebindable the same way `[visual]`/`[insert]` already
    /// are. Going through `run_binding` (not just wrapping an
    /// `Action`) is what lets `[universal]` open prefixes alongside
    /// plain actions.
    ///
    /// `Backspace`/`Delete`/arrows/`Tab` stay hardcoded below — unlike
    /// everything in `[universal]`, they aren't named commands (no
    /// `command_name`), just the base text editor, so there's nothing
    /// for a keymap table or the palette to show.
    fn universal(&mut self, key: Key) -> Vec<Action> {
        if let Some(binding) = self.keymap.universal.get(&key).cloned() {
            return self.run_binding(binding);
        }
        base_key(key).into_iter().collect()
    }

    /// `d`/`c`/`x`: com seleção ativa, age na hora; senão, começa a
    /// esperar um objeto.
    fn enter_verb(&mut self, verb: Verb, has_selection: bool) -> Vec<Action> {
        if has_selection {
            return vec![match verb {
                Verb::Delete => Action::DeleteSelection,
                Verb::Copy => Action::Copy,
                Verb::Cut => Action::Cut,
            }];
        }
        self.pending = Some(Pending::Verb(verb));
        Vec::new()
    }

    /// Executa uma ligação do keymap que não depende de contexto além
    /// da tecla em si (trocas de estado e entrada em prefixo já sabem
    /// qual prefixo é pelo nome; `Binding::Verb` é tratado à parte em
    /// [`Machine::enter_verb`], que precisa saber se há seleção).
    fn run_binding(&mut self, binding: Binding) -> Vec<Action> {
        match binding {
            Binding::Action(action) => vec![action],
            Binding::EnterInsert => {
                self.enter_insert();
                Vec::new()
            }
            Binding::EnterVisual => {
                self.enter_visual();
                Vec::new()
            }
            Binding::EnterSequential => {
                self.enter_sequential();
                Vec::new()
            }
            Binding::Prefix(name) => {
                self.pending = Some(Pending::Prefix(name));
                Vec::new()
            }
            Binding::Verb(verb) => {
                // Só chega aqui fora do Visual (ex.: Sequential, que
                // reprocessa cada tecla por handle_visual — então na
                // prática nunca chega aqui sem seleção decidida; mas
                // pra manter run_binding total, sem seleção por padrão).
                self.enter_verb(verb, false)
            }
            Binding::Unit(unit) => {
                self.pending = Some(Pending::Unit(unit));
                Vec::new()
            }
            Binding::ExplainKeys => {
                self.pending = Some(Pending::Explain(Vec::new()));
                Vec::new()
            }
            Binding::Reserved(_) => vec![Action::ReservedKey],
            Binding::Repeat => self
                .last_altering_compound
                .map(|(verb, object)| vec![Action::VerbObject(verb, object)])
                .unwrap_or_default(),
        }
    }

    fn resolve_pending(
        &mut self,
        pending: Pending,
        press: Press,
        has_selection: bool,
    ) -> Vec<Action> {
        let key = press.key;
        let rearmed = matches!(pending, Pending::RepeatPrefix(_));
        match pending {
            Pending::Prefix(name) | Pending::RepeatPrefix(name) => {
                // Tecla inválida cancela (consome e não faz nada) —
                // comportamento de antes do redesenho, que docs/keys.md
                // não pede mudar pra prefixos. A re-armed prefix keeps
                // only its rearm keys and hands any other key on, as
                // if nothing were pending
                // (docs/decisions/0018-multiple-selections.md §2,
                // re-arm amendment): `| k k d w ;` deletes a word at
                // every cursor, `| k k Enter` enters Insert.
                let rearms = self.keymap.rearms(&name, key);
                let binding = if rearmed && !rearms {
                    None
                } else {
                    self.keymap
                        .prefixes
                        .get(&name)
                        .and_then(|bindings| bindings.get(&key))
                        .cloned()
                };
                self.pending = None;
                match binding {
                    // "! >" is fine in the review, "! u" isn't: the
                    // prefix opens, and each key is refused by name.
                    Some(binding)
                        if self.state == ModalState::Review
                            && self.keymap.blocked_in_review(&binding) =>
                    {
                        vec![Action::ReviewActionBlocked]
                    }
                    Some(binding) => {
                        let repeats = rearms && matches!(binding, Binding::Action(_));
                        let actions = self.run_binding(binding);
                        if repeats && self.pending.is_none() {
                            self.pending = Some(Pending::RepeatPrefix(name));
                        }
                        actions
                    }
                    None if rearmed => self.dispatch_key(press, has_selection),
                    None => Vec::new(),
                }
            }
            Pending::Unit(unit) => {
                // Unidade sozinha: tecla inválida cancela, como um
                // prefixo — não há verbo em jogo, então §4.3 (que pede
                // persistir) não se aplica.
                let object = self.keymap.objects_for_unit(unit).get(&key).copied();
                self.pending = None;
                match object.and_then(plain_motion_for) {
                    Some(action) => vec![action],
                    None => Vec::new(),
                }
            }
            Pending::Explain(asked) => self.explain_next(asked, AskedKey { key, ctrl: false }),
            Pending::Verb(verb) => self.resolve_verb(verb, key),
            Pending::VerbUnit(verb, unit) => {
                match self.keymap.objects_for_unit(unit).get(&key).copied() {
                    Some(object) => {
                        self.pending = None;
                        self.remember_if_altering(verb, object);
                        vec![Action::VerbObject(verb, object)]
                    }
                    // Direção que não serve pra essa unidade (ex. "d w k"):
                    // ainda estamos resolvendo o objeto do verbo — persiste.
                    None => {
                        self.pending = Some(Pending::VerbUnit(verb, unit));
                        Vec::new()
                    }
                }
            }
        }
    }

    /// Resolve a tecla seguinte a um verbo pendente contra os objetos
    /// possíveis (docs/keys.md §4.3): um movimento horizontal ou
    /// vertical, o arquivo inteiro (`a`), o próprio verbo repetido
    /// (linha atual) ou uma unidade (que passa a esperar a direção).
    /// Tecla inválida: persiste, sem executar nada.
    fn resolve_verb(&mut self, verb: Verb, key: Key) -> Vec<Action> {
        if let Some(object) = self.keymap.plain_object(&key) {
            self.pending = None;
            self.remember_if_altering(verb, object);
            return vec![Action::VerbObject(verb, object)];
        }

        match self.keymap.visual.get(&key).cloned() {
            // O próprio verbo repetido (`d d`, `c c`, `x x`): a linha
            // atual inteira.
            Some(Binding::Verb(same)) if same == verb => {
                self.pending = None;
                self.remember_if_altering(verb, Object::CurrentLine);
                vec![Action::VerbObject(verb, Object::CurrentLine)]
            }
            // Uma unidade (`w`, `W`): o objeto ainda não está completo,
            // falta a direção.
            Some(Binding::Unit(unit)) => {
                self.pending = Some(Pending::VerbUnit(verb, unit));
                Vec::new()
            }
            // Tecla inválida como objeto: o verbo continua esperando.
            _ => {
                self.pending = Some(Pending::Verb(verb));
                Vec::new()
            }
        }
    }

    /// Guarda o composto pra `.` repetir, exceto quando o verbo é
    /// `Copy` — copiar não altera o texto, então `.` não deveria
    /// repeti-lo (docs/keys.md §4.2: "repete o último composto que
    /// alterou o texto").
    fn remember_if_altering(&mut self, verb: Verb, object: Object) {
        if verb != Verb::Copy {
            self.last_altering_compound = Some((verb, object));
        }
    }

    /// Em sequential, nada passa direto: RET executa, ESC cancela, DEL
    /// remove a última tecla acumulada, e qualquer outra tecla (incluindo
    /// setas, Delete, Tab — tudo) é só acumulada, igual ao catch-all `[t]`
    /// do nas-sequential-map.
    fn handle_sequential(&mut self, press: Press, has_selection: bool) -> Vec<Action> {
        let key = press.key;
        match key.code {
            KeyCode::Enter if !key.alt => self.execute_sequential(has_selection),
            KeyCode::Escape if !key.alt => {
                self.sequence.clear();
                self.enter_visual();
                Vec::new()
            }
            KeyCode::Backspace if !key.alt => {
                self.sequence.pop();
                Vec::new()
            }
            _ => {
                self.sequence.push(press);
                Vec::new()
            }
        }
    }

    fn execute_sequential(&mut self, has_selection: bool) -> Vec<Action> {
        let presses = std::mem::take(&mut self.sequence);
        self.enter_visual();
        let mut actions = Vec::new();
        for press in presses {
            actions.extend(self.handle_visual(press, has_selection));
        }
        actions
    }
}

/// The keys of the base text editor, fixed in every state where
/// nothing in the keymap claims them (`Machine::universal`).
pub(crate) fn base_key(key: Key) -> Option<Action> {
    if key.alt {
        return None;
    }
    Some(match key.code {
        KeyCode::Backspace => Action::DeleteBackward,
        KeyCode::Delete => Action::DeleteForward,
        KeyCode::Left => Action::MoveLeft,
        KeyCode::Right => Action::MoveRight,
        KeyCode::Up => Action::MoveUp,
        KeyCode::Down => Action::MoveDown,
        KeyCode::Tab => Action::InsertChar('\t'),
        _ => return None,
    })
}

/// Traduz um objeto de unidade (palavra/parágrafo) num movimento puro,
/// pra quando a unidade é usada sozinha (sem verbo). As demais
/// variantes de [`Object`] nunca aparecem aqui — só palavra e
/// parágrafo têm tabela de unidade no keymap. `pub(crate)` porque
/// `Keymap::catalog` (keymap.rs) também precisa dela, pra saber que
/// "unidade palavra/parágrafo + direção" (`w ;`, `w j`, `W k`, `W l`)
/// alcança `move-word-*`/`move-paragraph-*` na paleta de comandos —
/// a mesma resolução que `Machine::resolve_pending` já faz em tempo
/// de tecla.
pub(crate) fn plain_motion_for(object: Object) -> Option<Action> {
    match object {
        Object::WordBackward => Some(Action::MoveWordBackward),
        Object::WordForward => Some(Action::MoveWordForward),
        Object::ParagraphForward => Some(Action::MoveParagraphForward),
        Object::ParagraphBackward => Some(Action::MoveParagraphBackward),
        Object::HunkForward => Some(Action::ReviewNextHunk),
        Object::HunkBackward => Some(Action::ReviewPrevHunk),
        Object::FileForward => Some(Action::ReviewNextFile),
        Object::FileBackward => Some(Action::ReviewPrevFile),
        _ => None,
    }
}

/// Keys that work in Insert, Visual and Review — not Sequential,
/// which captures everything via `[t]`. `[universal]` (docs/decisions/
/// 0015-windows.md, amendment 2026-12-12) is consulted first — it's
/// a real keymap table, not a hardcoded match, so every Alt binding
/// in it (window management today, anything else a user adds) is
/// discoverable in the palette (`command_catalog`,
/// `collect_universal_catalog` in `keymap.rs`) and user-rebindable
/// the same way `[visual]`/`[insert]` already are.
///
/// `Backspace`/`Delete`/arrows/`Tab` stay hardcoded below — unlike
/// everything in `[universal]`, they aren't named commands (no
/// `command_name`), just the base text editor, so there's nothing
/// for a keymap table or the palette to show.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::radicals;

    /// A machine running zigen, on qwerty.
    fn zigen() -> Machine {
        zigen_on(Layout::Qwerty)
    }

    fn zigen_on(layout: Layout) -> Machine {
        Machine::new(&KeySystem::load(crate::key_system::ZIGEN), layout)
    }

    #[test]
    fn alt_y_is_paste_from_any_state_and_the_palette_still_shows_y() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            let machine = zigen_on(layout);
            assert_eq!(
                machine.universal_action(Key::alt_char('y')),
                Some(Action::Paste),
                "{layout:?}"
            );
            assert_eq!(machine.universal_action(Key::char('y')), None);
        }
        let catalog = zigen().command_catalog(&english_catalog());
        let paste = catalog.iter().find(|e| e.name == "paste").unwrap();
        assert_eq!(paste.keys, vec![Key::char('y')]);
    }

    #[test]
    fn comma_evaluates_doubled_this_a_the_buffer_and_a_selection_at_once() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            let mut machine = zigen_on(layout);
            assert_eq!(press(&mut machine, ", ,"), vec![Action::EvaluateExpression]);
            assert_eq!(press(&mut machine, ", a"), vec![Action::EvaluateBuffer]);
            assert_eq!(
                machine.handle_key(Key::char(','), true),
                vec![Action::EvaluateSelection],
                "{layout:?}"
            );
            assert!(machine.pending_hint(&english_catalog()).is_none());
        }
    }

    #[test]
    fn host_commands_join_the_catalog_after_the_key_system_and_never_shadow_it() {
        let mut machine = zigen();
        let command = |name: &str| HostCommand {
            name: name.to_string(),
            description: format!("{name}!"),
            group: "yours".to_string(),
        };
        machine.set_host_commands(vec![command("shout"), command("save")]);
        let catalog = machine.command_catalog(&english_catalog());
        let shout = catalog.iter().find(|e| e.name == "shout").expect("listed");
        assert_eq!(shout.target, Some(CommandTarget::Host("shout".into())));
        assert!(shout.keys.is_empty());
        let groups: Vec<_> = catalog.iter().filter_map(|e| e.group.clone()).collect();
        assert_eq!(groups.iter().max().unwrap().name, "yours");
        let saves: Vec<_> = catalog.iter().filter(|e| e.name == "save").collect();
        assert_eq!(saves.len(), 1);
        assert_eq!(
            saves[0].target,
            Some(CommandTarget::System(SystemAction::Save))
        );
    }

    /// The embedded English catalog, no override — every test that
    /// needs a `&ae_translations::Catalog` to call a hint/catalog method
    /// uses this one.
    fn english_catalog() -> ae_translations::Catalog {
        ae_translations::Catalog::load("en", None).0
    }

    /// Guards against a new `Verb` variant silently missing from
    /// `Verb::ALL` (above) — a new variant fails to compile here
    /// until it's added to this match too, which is the nudge to add
    /// it to `Verb::ALL` and bump the count in the same change.
    #[test]
    fn verb_all_covers_every_variant_exhaustively() {
        fn exhaustive(v: Verb) {
            match v {
                Verb::Delete | Verb::Copy | Verb::Cut => {}
            }
        }
        for v in Verb::ALL {
            exhaustive(v);
        }
        assert_eq!(Verb::ALL.len(), 3);
    }

    /// Same guard as `verb_all_covers_every_variant_exhaustively`, for
    /// `Unit::ALL`.
    #[test]
    fn unit_all_covers_every_variant_exhaustively() {
        fn exhaustive(u: Unit) {
            match u {
                Unit::Word | Unit::Paragraph | Unit::Hunk | Unit::File => {}
            }
        }
        for u in Unit::ALL {
            exhaustive(u);
        }
        assert_eq!(Unit::ALL.len(), 4);
    }

    /// Same guard as `verb_all_covers_every_variant_exhaustively`, for
    /// `Object::ALL`.
    #[test]
    fn object_all_covers_every_variant_exhaustively() {
        fn exhaustive(o: Object) {
            match o {
                Object::CharLeft
                | Object::CharRight
                | Object::LineStart
                | Object::LineEnd
                | Object::LineDown
                | Object::LineUp
                | Object::BufferEnd
                | Object::BufferStart
                | Object::WordBackward
                | Object::WordForward
                | Object::ParagraphForward
                | Object::ParagraphBackward
                | Object::CurrentLine
                | Object::WholeBuffer
                | Object::HunkForward
                | Object::HunkBackward
                | Object::FileForward
                | Object::FileBackward => {}
            }
        }
        for o in Object::ALL {
            exhaustive(o);
        }
        assert_eq!(Object::ALL.len(), 18);
    }

    /// Same guard as `verb_all_covers_every_variant_exhaustively`, for
    /// `SystemAction::ALL`.
    #[test]
    fn system_action_all_covers_every_variant_exhaustively() {
        fn exhaustive(a: SystemAction) {
            match a {
                SystemAction::Save
                | SystemAction::Quit
                | SystemAction::OpenFile
                | SystemAction::CloseBuffer
                | SystemAction::ReloadBuffer
                | SystemAction::CheckpointNew
                | SystemAction::ListCheckpoints
                | SystemAction::CheckpointDiff
                | SystemAction::CheckpointRestore
                | SystemAction::CheckpointBlame
                | SystemAction::HistoryDelete
                | SystemAction::ListMessages
                | SystemAction::ReviewOpen
                | SystemAction::ListHunks
                | SystemAction::Sponsor
                | SystemAction::Scratch
                | SystemAction::Intro
                | SystemAction::Help
                | SystemAction::HelpCommand
                | SystemAction::ListLists
                | SystemAction::ListWindows
                | SystemAction::DismissNotifications
                | SystemAction::DoNotDisturb => {}
            }
        }
        for a in SystemAction::ALL {
            exhaustive(a);
        }
        assert_eq!(SystemAction::ALL.len(), 23);
    }

    /// Guards against a new `Action` variant silently missing from
    /// `NAMED_ACTIONS` (above) — a new variant fails to compile here
    /// until it's classified true (goes in `NAMED_ACTIONS` too) or
    /// false (stays internal-only, like `Action::command_name`'s own
    /// `None` group, which this mirrors) in this match.
    #[test]
    fn named_actions_covers_every_action_with_a_command_name() {
        fn is_named(action: &Action) -> bool {
            match action {
                Action::MoveLeft
                | Action::MoveRight
                | Action::MoveUp
                | Action::MoveDown
                | Action::MoveLineStart
                | Action::MoveLineEnd
                | Action::MoveBufferStart
                | Action::MoveBufferEnd
                | Action::MoveWordBackward
                | Action::MoveWordForward
                | Action::MoveParagraphForward
                | Action::MoveParagraphBackward
                | Action::Undo
                | Action::PromptSearch
                | Action::PromptGotoLine
                | Action::PromptReplace
                | Action::StartSelection
                | Action::SelectAll
                | Action::Paste
                | Action::ListCommands
                | Action::OpenCommandLine
                | Action::ReviewAccept
                | Action::ReviewReject
                | Action::ReviewNextHunk
                | Action::ReviewPrevHunk
                | Action::ReviewNextFile
                | Action::ReviewPrevFile
                | Action::GotoHunk
                | Action::ToggleWrap
                | Action::EvaluateExpression
                | Action::EvaluateBuffer
                | Action::EvaluateSelection
                | Action::SwitchBuffer
                | Action::ListBuffers
                | Action::FocusWindowLeft
                | Action::FocusWindowRight
                | Action::FocusWindowDown
                | Action::FocusWindowUp
                | Action::SplitLeft
                | Action::SplitRight
                | Action::SplitBelow
                | Action::SplitAbove
                | Action::CloseWindow
                | Action::CloseWindowLeft
                | Action::CloseWindowRight
                | Action::CloseWindowDown
                | Action::CloseWindowUp
                | Action::CloseWindowNumber(_)
                | Action::FocusWindowNumber(_)
                | Action::OnlyWindow
                | Action::EqualizeWindows
                | Action::GrowWindow
                | Action::ShrinkWindow
                | Action::ZoomWindow
                | Action::ToggleSplitAxis
                | Action::ScratchpadShow
                | Action::ScratchpadSend
                | Action::ScratchpadReturn
                | Action::ResizeShrinkWidth
                | Action::ResizeGrowWidth
                | Action::ResizeGrowHeight
                | Action::ResizeShrinkHeight
                | Action::AddCursorBelow
                | Action::AddCursorAbove
                | Action::SelectNextOccurrence
                | Action::RotatePrimaryForward
                | Action::RotatePrimaryBackward
                | Action::RemovePrimarySelection
                | Action::KeepPrimarySelection
                | Action::SelectMatches
                | Action::KeepMatchingSelections
                | Action::RemoveMatchingSelections
                | Action::SelectAllOccurrences
                | Action::SplitSelectionsIntoLines
                | Action::UndoToSaved
                | Action::Redo
                | Action::RedoAll
                | Action::SearchNext
                | Action::SearchPrevious
                | Action::MoveLineDown
                | Action::MoveLineUp
                | Action::OpenLineBelow
                | Action::OpenLineAbove
                | Action::HalfPageDown
                | Action::HalfPageUp
                | Action::PageDown
                | Action::PageUp
                | Action::ReviewAcceptRest
                | Action::ReviewRejectRest
                | Action::InvertSelections => true,
                // Named through `SystemAction::ALL` instead.
                Action::System(_) => false,
                Action::DeleteForward
                | Action::DeleteBackward
                | Action::InsertChar(_)
                | Action::InsertNewline
                | Action::Copy
                | Action::Cut
                | Action::DeleteSelection
                | Action::VerbObject(_, _)
                | Action::ClearSelection
                | Action::ReviewExit
                | Action::ReviewActionBlocked
                | Action::ShowExplanation
                | Action::ReservedKey => false,
            }
        }
        for action in NAMED_ACTIONS {
            assert!(
                is_named(action),
                "{action:?} is in NAMED_ACTIONS but isn't classified as named here"
            );
        }
        assert_eq!(NAMED_ACTIONS.len(), 106);
    }

    fn keys(s: &str) -> Vec<Key> {
        s.chars().map(Key::char).collect()
    }

    fn run(machine: &mut Machine, s: &str) -> Vec<Action> {
        run_sel(machine, s, false)
    }

    fn run_sel(machine: &mut Machine, s: &str, has_selection: bool) -> Vec<Action> {
        let mut actions = Vec::new();
        for key in keys(s) {
            actions.extend(machine.handle_key(key, has_selection));
        }
        actions
    }

    #[test]
    fn comeca_em_visual() {
        let machine = zigen();
        assert_eq!(machine.state(), ModalState::Visual);
    }

    #[test]
    fn enter_insert_troca_estado() {
        let mut machine = zigen();
        machine.handle_key(Key::enter(), false);
        assert_eq!(machine.state(), ModalState::Insert);
    }

    #[test]
    fn enter_sequential_limpa_sequencia_acumulada() {
        let mut machine = zigen();
        run(&mut machine, "  "); // Espaço, Espaço (líder, depois SPC resolve pra Sequential)
        assert_eq!(machine.state(), ModalState::Sequential);
        assert!(machine.pending_sequence().is_empty());
    }

    #[test]
    fn status_label_por_estado() {
        let mut machine = zigen();
        machine.handle_key(Key::enter(), false);
        assert_eq!(machine.status_label(&english_catalog()), "I");

        machine.handle_key(Key::alt_char(' '), false);
        assert_eq!(machine.status_label(&english_catalog()), "V");

        run(&mut machine, " "); // entra no leader
        machine.handle_key(Key::char(' '), false); // resolve o leader -> sequential
        assert_eq!(machine.status_label(&english_catalog()), "S");

        machine.handle_key(Key::char('j'), false);
        machine.handle_key(Key::char('k'), false);
        assert_eq!(machine.status_label(&english_catalog()), "S: j k");
    }

    #[test]
    fn visual_motion_por_caractere() {
        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "jjj"),
            vec![Action::MoveLeft, Action::MoveLeft, Action::MoveLeft]
        );

        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, ";;;"),
            vec![Action::MoveRight, Action::MoveRight, Action::MoveRight]
        );
    }

    #[test]
    fn visual_motion_de_linha() {
        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "kl"),
            vec![Action::MoveDown, Action::MoveUp]
        );
    }

    #[test]
    fn visual_motion_extrema() {
        let mut machine = zigen();
        assert_eq!(
            machine.handle_key(Key::char('J'), false),
            vec![Action::MoveLineStart]
        );
        assert_eq!(
            machine.handle_key(Key::char(':'), false),
            vec![Action::MoveLineEnd]
        );
        assert_eq!(
            machine.handle_key(Key::char('L'), false),
            vec![Action::MoveBufferStart]
        );
        assert_eq!(
            machine.handle_key(Key::char('K'), false),
            vec![Action::MoveBufferEnd]
        );
    }

    #[test]
    fn enter_em_visual_troca_para_insert_em_vez_de_inserir_texto() {
        let mut machine = zigen();
        assert_eq!(
            machine.handle_key(Key::enter(), false),
            Vec::<Action>::new()
        );
        assert_eq!(machine.state(), ModalState::Insert);
        // a próxima tecla já insere texto, não é mais um comando visual
        assert_eq!(
            machine.handle_key(Key::char('X'), false),
            vec![Action::InsertChar('X')]
        );
    }

    #[test]
    fn alt_espaco_no_insert_troca_para_visual_e_a_proxima_tecla_e_comando() {
        let mut machine = zigen();
        machine.handle_key(Key::enter(), false); // Insert
        assert_eq!(
            machine.handle_key(Key::alt_char(' '), false),
            Vec::<Action>::new()
        );
        assert_eq!(machine.state(), ModalState::Visual);
        assert_eq!(
            machine.handle_key(Key::char('j'), false),
            vec![Action::MoveLeft]
        );
    }

    #[test]
    fn prefixo_go_duplo_g_vai_para_inicio_do_buffer() {
        let mut machine = zigen();
        assert_eq!(run(&mut machine, "gg"), vec![Action::MoveBufferStart]);
    }

    #[test]
    fn prefixo_go_com_tecla_nao_mapeada_cancela() {
        // Prefixos continuam cancelando numa tecla inválida — só o
        // verbo (§4.3) persiste; docs/keys.md não pede mudar isso.
        let mut machine = zigen();
        assert_eq!(run(&mut machine, "gz"), Vec::<Action>::new());
        assert_eq!(machine.state(), ModalState::Visual);
        assert!(machine.pending_hint(&english_catalog()).is_none());
    }

    #[test]
    fn go_dash_opens_the_goto_line_prompt() {
        let mut machine = zigen();
        assert_eq!(run(&mut machine, "g-"), vec![Action::PromptGotoLine]);
    }

    #[test]
    fn leader_f_abre_prompt_de_busca() {
        let mut machine = zigen();
        assert_eq!(run(&mut machine, " f"), vec![Action::PromptSearch]);
        assert_eq!(machine.state(), ModalState::Visual);
    }

    #[test]
    fn selecao_e_area_de_transferencia() {
        let mut machine = zigen();
        assert_eq!(
            machine.handle_key(Key::char('s'), false),
            vec![Action::StartSelection]
        );
        assert_eq!(
            machine.handle_key(Key::char('S'), false),
            vec![Action::SelectAll]
        );
        assert_eq!(
            machine.handle_key(Key::char('y'), false),
            vec![Action::Paste]
        );
    }

    #[test]
    fn verbo_com_selecao_ativa_age_na_hora() {
        let mut machine = zigen();
        assert_eq!(
            run_sel(&mut machine, "d", true),
            vec![Action::DeleteSelection]
        );
        assert_eq!(machine.state(), ModalState::Visual);
        assert!(machine.pending_hint(&english_catalog()).is_none());

        let mut machine = zigen();
        assert_eq!(run_sel(&mut machine, "c", true), vec![Action::Copy]);

        let mut machine = zigen();
        assert_eq!(run_sel(&mut machine, "x", true), vec![Action::Cut]);
    }

    #[test]
    fn verbo_sem_selecao_espera_objeto() {
        let mut machine = zigen();
        assert_eq!(run(&mut machine, "d"), Vec::<Action>::new());
        let hint = machine
            .pending_hint(&english_catalog())
            .expect("d deveria deixar uma dica");
        assert_eq!(hint.label, "delete");
    }

    #[test]
    fn verbo_mais_objeto_horizontal_e_vertical() {
        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "d;"),
            vec![Action::VerbObject(Verb::Delete, Object::CharRight)]
        );

        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "dj"),
            vec![Action::VerbObject(Verb::Delete, Object::CharLeft)]
        );

        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "dJ"),
            vec![Action::VerbObject(Verb::Delete, Object::LineStart)]
        );

        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "d:"),
            vec![Action::VerbObject(Verb::Delete, Object::LineEnd)]
        );

        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "dk"),
            vec![Action::VerbObject(Verb::Delete, Object::LineDown)]
        );

        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "dl"),
            vec![Action::VerbObject(Verb::Delete, Object::LineUp)]
        );

        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "dK"),
            vec![Action::VerbObject(Verb::Delete, Object::BufferEnd)]
        );

        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "dL"),
            vec![Action::VerbObject(Verb::Delete, Object::BufferStart)]
        );
    }

    #[test]
    fn verbo_mais_unidade_mais_direcao() {
        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "dw;"),
            vec![Action::VerbObject(Verb::Delete, Object::WordForward)]
        );

        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "dwj"),
            vec![Action::VerbObject(Verb::Delete, Object::WordBackward)]
        );

        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "dWk"),
            vec![Action::VerbObject(Verb::Delete, Object::ParagraphForward)]
        );

        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "dWl"),
            vec![Action::VerbObject(Verb::Delete, Object::ParagraphBackward)]
        );
    }

    #[test]
    fn verbo_repetido_e_a_linha_atual() {
        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "dd"),
            vec![Action::VerbObject(Verb::Delete, Object::CurrentLine)]
        );

        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "cc"),
            vec![Action::VerbObject(Verb::Copy, Object::CurrentLine)]
        );

        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "xx"),
            vec![Action::VerbObject(Verb::Cut, Object::CurrentLine)]
        );
    }

    #[test]
    fn verbo_mais_a_e_o_arquivo_inteiro() {
        let mut machine = zigen();
        assert_eq!(
            run(&mut machine, "da"),
            vec![Action::VerbObject(Verb::Delete, Object::WholeBuffer)]
        );
    }

    #[test]
    fn tecla_invalida_depois_de_verbo_nao_executa_nada_e_persiste() {
        // 'u' (desfazer) não é um objeto válido: o verbo continua
        // pendente, esperando — ao contrário do dispatch antigo, não
        // reprocessa 'u' como comando visual nem cancela.
        let mut machine = zigen();
        assert_eq!(run(&mut machine, "du"), Vec::<Action>::new());
        assert!(machine.pending_hint(&english_catalog()).is_some());

        // uma tecla válida em seguida ainda resolve o verbo pendente.
        assert_eq!(
            run(&mut machine, ";"),
            vec![Action::VerbObject(Verb::Delete, Object::CharRight)]
        );
    }

    #[test]
    fn tecla_invalida_depois_de_verbo_mais_unidade_tambem_persiste() {
        // "d w k": 'k' não é direção válida pra unidade palavra —
        // continua esperando j ou ;.
        let mut machine = zigen();
        assert_eq!(run(&mut machine, "dwk"), Vec::<Action>::new());
        assert_eq!(
            run(&mut machine, ";"),
            vec![Action::VerbObject(Verb::Delete, Object::WordForward)]
        );
    }

    #[test]
    fn esc_cancela_verbo_pendente() {
        let mut machine = zigen();
        run(&mut machine, "d");
        assert!(machine.pending_hint(&english_catalog()).is_some());
        assert_eq!(
            machine.handle_key(Key::escape(), false),
            Vec::<Action>::new()
        );
        assert!(machine.pending_hint(&english_catalog()).is_none());
        // depois do cancelamento, uma tecla normal volta a ser comando.
        assert_eq!(
            machine.handle_key(Key::char(';'), false),
            vec![Action::MoveRight]
        );
    }

    #[test]
    fn esc_cancela_verbo_mais_unidade_pendente() {
        let mut machine = zigen();
        run(&mut machine, "dw");
        assert!(machine.pending_hint(&english_catalog()).is_some());
        machine.handle_key(Key::escape(), false);
        assert!(machine.pending_hint(&english_catalog()).is_none());
    }

    #[test]
    fn esc_desfaz_a_selecao_ativa_quando_nao_ha_nada_pendente() {
        let mut machine = zigen();
        assert_eq!(
            machine.handle_key(Key::escape(), true),
            vec![Action::ClearSelection]
        );
    }

    #[test]
    fn esc_sem_pendente_nem_selecao_nao_faz_nada() {
        let mut machine = zigen();
        assert_eq!(
            machine.handle_key(Key::escape(), false),
            Vec::<Action>::new()
        );
    }

    #[test]
    fn esc_cancela_o_pendente_antes_de_desfazer_a_selecao() {
        // Com um prefixo pendente E uma seleção ativa ao mesmo tempo
        // (ex.: seleção marcada antes de "g"), o primeiro Esc só
        // cancela o prefixo — a seleção precisa de outro Esc.
        let mut machine = zigen();
        run(&mut machine, "g");
        assert!(machine.pending_hint(&english_catalog()).is_some());

        assert_eq!(
            machine.handle_key(Key::escape(), true),
            Vec::<Action>::new()
        );
        assert!(machine.pending_hint(&english_catalog()).is_none());

        assert_eq!(
            machine.handle_key(Key::escape(), true),
            vec![Action::ClearSelection]
        );
    }

    #[test]
    fn unidade_sozinha_move_o_cursor() {
        let mut machine = zigen();
        assert_eq!(run(&mut machine, "w;"), vec![Action::MoveWordForward]);

        let mut machine = zigen();
        assert_eq!(run(&mut machine, "wj"), vec![Action::MoveWordBackward]);

        let mut machine = zigen();
        assert_eq!(run(&mut machine, "Wk"), vec![Action::MoveParagraphForward]);

        let mut machine = zigen();
        assert_eq!(run(&mut machine, "Wl"), vec![Action::MoveParagraphBackward]);
    }

    #[test]
    fn unidade_sozinha_com_direcao_invalida_cancela() {
        // "w k" não faz sentido pra unidade palavra: cancela, não
        // persiste (sem verbo em jogo).
        let mut machine = zigen();
        assert_eq!(run(&mut machine, "wk"), Vec::<Action>::new());
        assert!(machine.pending_hint(&english_catalog()).is_none());
        assert_eq!(
            machine.handle_key(Key::char('k'), false),
            vec![Action::MoveDown]
        );
    }

    /// "p" is the page, not the paragraph ("W"): half a screen. "P" is
    /// the full one. Both stay armed until another key.
    #[test]
    fn p_is_the_page() {
        let mut machine = zigen();
        assert_eq!(
            press(&mut machine, "p k k l ;"),
            vec![
                Action::HalfPageDown,
                Action::HalfPageDown,
                Action::HalfPageUp,
                Action::MoveRight
            ]
        );
        assert_eq!(
            press(&mut machine, "P k k l ;"),
            vec![
                Action::PageDown,
                Action::PageDown,
                Action::PageUp,
                Action::MoveRight
            ]
        );
    }

    #[test]
    fn a_moved_line_stays_armed_and_an_opened_one_does_not() {
        let mut machine = zigen();
        assert_eq!(
            press(&mut machine, "- k k l"),
            vec![
                Action::MoveLineDown,
                Action::MoveLineDown,
                Action::MoveLineUp
            ]
        );
        assert!(machine.pending_hint(&english_catalog()).is_some());
        press(&mut machine, "ESC");
        press(&mut machine, "- RET");
        assert!(machine.pending_hint(&english_catalog()).is_none());
    }

    /// Shift+Enter means something only where a table binds it.
    #[test]
    fn shift_enter_is_a_plain_enter_where_it_is_not_bound() {
        let mut machine = zigen();
        assert_eq!(press(&mut machine, "- S-RET"), vec![Action::OpenLineAbove]);
        assert_eq!(
            press(&mut machine, "| S-RET"),
            vec![Action::KeepMatchingSelections]
        );
        press(&mut machine, "S-RET");
        assert_eq!(machine.state(), ModalState::Insert);
        let shifted = press(&mut machine, "S-RET");
        assert_eq!(shifted, press(&mut machine, "RET"));
        assert!(!shifted.is_empty());
        for plain in ["RET", "S-RET"] {
            let key: Key = plain.parse().unwrap();
            assert_eq!(key.to_string(), plain);
        }
        assert_eq!(
            machine.replace_action("S-RET".parse().unwrap(), true),
            machine.replace_action(Key::enter(), true)
        );
    }

    #[test]
    fn the_review_decides_the_rest_and_refuses_edits() {
        let mut machine = zigen();
        machine.enter_review();
        assert_eq!(press(&mut machine, "a"), vec![Action::ReviewAcceptRest]);
        assert_eq!(press(&mut machine, "U"), vec![Action::ReviewRejectRest]);
        for keys in ["! u", "! U", "- k", "- RET", "| !"] {
            assert!(
                press(&mut machine, keys)
                    .iter()
                    .all(|action| !action.is_edit() && *action != Action::InvertSelections),
                "{keys}"
            );
            press(&mut machine, "ESC");
            machine.enter_review();
        }
        // Scrolling is fine, and so are the notifications, which share
        // "!" with redo.
        assert_eq!(press(&mut machine, "p k"), vec![Action::HalfPageDown]);
        assert_eq!(press(&mut machine, "! u"), [Action::ReviewActionBlocked]);
        assert_eq!(
            press(&mut machine, "! >"),
            [Action::System(SystemAction::DismissNotifications)]
        );
    }

    #[test]
    fn repetir_o_ultimo_composto_que_alterou_o_texto() {
        let mut machine = zigen();
        run(&mut machine, "dw;"); // d w ; : apaga até a próxima palavra
        assert_eq!(
            run(&mut machine, "."),
            vec![Action::VerbObject(Verb::Delete, Object::WordForward)]
        );
    }

    #[test]
    fn repetir_sem_composto_anterior_nao_faz_nada() {
        let mut machine = zigen();
        assert_eq!(run(&mut machine, "."), Vec::<Action>::new());
    }

    #[test]
    fn copiar_nao_fica_disponivel_pro_repetir() {
        // Copiar não altera o texto — "." não deveria repeti-lo.
        let mut machine = zigen();
        run(&mut machine, "c;"); // copia 1 caractere
        assert_eq!(run(&mut machine, "."), Vec::<Action>::new());
    }

    #[test]
    fn sequential_captura_e_executa() {
        let mut machine = zigen();
        let mut actions = run(&mut machine, "  jj");
        assert_eq!(actions, Vec::<Action>::new());
        actions.extend(machine.handle_key(Key::enter(), false));
        assert_eq!(actions, vec![Action::MoveLeft, Action::MoveLeft]);
        assert_eq!(machine.state(), ModalState::Visual);
    }

    #[test]
    fn sequential_cancela_e_descarta_entrada() {
        let mut machine = zigen();
        run(&mut machine, "  jj");
        let actions = machine.handle_key(Key::escape(), false);
        assert_eq!(actions, Vec::<Action>::new());
        assert_eq!(machine.state(), ModalState::Visual);
        assert!(machine.pending_sequence().is_empty());
    }

    #[test]
    fn sequential_backspace_remove_a_ultima_tecla() {
        let mut machine = zigen();
        run(&mut machine, "  jk");
        assert_eq!(
            machine.pending_sequence(),
            &[Key::char('j'), Key::char('k')]
        );
        machine.handle_key(Key::backspace(), false);
        assert_eq!(machine.pending_sequence(), &[Key::char('j')]);
    }

    #[test]
    fn sequential_captura_composto_e_resolve_na_execucao() {
        // "d ;" dentro do Sequential não apaga nada ao digitar — só é
        // interpretado (como verbo+objeto) quando a sequência é
        // executada.
        let mut machine = zigen();
        run(&mut machine, "  ");
        assert_eq!(run(&mut machine, "d;"), Vec::<Action>::new());
        assert_eq!(
            machine.handle_key(Key::enter(), false),
            vec![Action::VerbObject(Verb::Delete, Object::CharRight)]
        );
    }

    #[test]
    fn teclas_universais_funcionam_em_insert_e_visual() {
        let mut machine = zigen();
        machine.handle_key(Key::enter(), false); // Insert
        assert_eq!(
            machine.handle_key(Key::backspace(), false),
            vec![Action::DeleteBackward]
        );

        machine.handle_key(Key::alt_char(' '), false); // Visual
        assert_eq!(
            machine.handle_key(Key::backspace(), false),
            vec![Action::DeleteBackward]
        );
    }

    #[test]
    fn em_sequential_ate_as_teclas_universais_sao_so_capturadas() {
        // Em Insert/Visual, Left sempre move o cursor na hora. Em
        // Sequential nada passa direto — Left também só é acumulado,
        // igual ao catch-all `[t]` do nas-sequential-map.
        let mut machine = zigen();
        run(&mut machine, "  ");
        let actions = machine.handle_key(Key::new(KeyCode::Left), false);
        assert_eq!(actions, Vec::<Action>::new());
        assert_eq!(machine.pending_sequence(), &[Key::new(KeyCode::Left)]);
    }

    #[test]
    fn insert_types_the_character_sent_whatever_the_layout() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            let mut machine = zigen_on(layout);
            machine.handle_key(Key::enter(), false);
            assert_eq!(machine.state(), ModalState::Insert);
            for c in "ç;:/?Ç~^'\"".chars() {
                assert_eq!(
                    machine.handle_key(Key::char(c), false),
                    vec![Action::InsertChar(c)],
                    "{layout:?}"
                );
            }
        }
    }

    /// A repeating prefix still armed hands on the keys it doesn't
    /// claim: in Insert they are text.
    #[test]
    fn a_key_handed_on_by_an_armed_prefix_types_itself() {
        let mut machine = zigen_on(Layout::QwertyAbnt);
        machine.handle_key(Key::enter(), false);
        for c in "ç;:/?".chars() {
            press(&mut machine, "M-# +");
            assert!(machine.pending_hint(&english_catalog()).is_some());
            assert_eq!(
                machine.handle_key(Key::char(c), false),
                vec![Action::InsertChar(c)]
            );
        }
    }

    /// One of each kind of binding, by a key that ABNT2 has in another
    /// place: they go by position, not by what the key types.
    #[test]
    fn every_kind_of_binding_goes_by_position_on_abnt() {
        for (qwerty, abnt) in [
            (";", "ç"),         // a movement
            (":", "Ç"),         // with Shift
            ("d ;", "d ç"),     // a verb and an object
            ("w ;", "w ç"),     // a unit alone
            ("d w ;", "d w ç"), // a verb, a unit and a direction
            ("/ ;", "; ç"),     // a prefix, and its key
            ("| k ;", "| k ç"), // a prefix that stays armed
            ("M-;", "M-ç"),     // Alt, in any state
            ("M-/ ;", "M-; ç"), // a prefix opened with Alt
            ("? ;", ": ç"),     // asking about a key
        ] {
            let expected = press(&mut zigen(), qwerty);
            assert!(!expected.is_empty(), "{qwerty}");
            let mut machine = zigen_on(Layout::QwertyAbnt);
            assert_eq!(press(&mut machine, abnt), expected, "{abnt}");
        }
        // A phrase runs the same bindings.
        let mut machine = zigen_on(Layout::QwertyAbnt);
        machine.enter_sequential();
        assert_eq!(press(&mut machine, "d ç"), vec![]);
        assert_eq!(
            press(&mut machine, "RET"),
            press(&mut zigen(), "d ;"),
            "in Sequential"
        );
    }

    /// The tables with no such key of their own: Ctrl and the replace
    /// prompt's.
    #[test]
    fn ctrl_and_the_replace_step_go_by_position_on_abnt() {
        let keymap = crate::key_system::ZIGEN
            .keymap
            .replace("s = \"save\"", "\";\" = \"save\"")
            .replace("u = \"replace-skip\"", "\";\" = \"replace-skip\"");
        let system = KeySystem::load(crate::KeySystemFiles {
            keymap: &keymap,
            ..crate::key_system::ZIGEN
        });
        assert!(system.error().is_none());
        let machine = Machine::new(&system, Layout::QwertyAbnt);
        let key = Key::char('ç');
        assert_eq!(machine.system_action(key), Some(SystemAction::Save));
        assert_eq!(
            machine.replace_action(key, true),
            Some(crate::ReplaceAction::Skip)
        );
    }

    #[test]
    fn layout_abnt_traduz_antes_de_consultar_o_keymap() {
        // No ABNT2 a posição do ';' do qwerty produz 'ç' — digitar 'ç'
        // deve disparar o mesmo comando que ';' dispara no qwerty.
        let mut qwerty = zigen();
        let mut abnt = zigen_on(Layout::QwertyAbnt);

        assert_eq!(
            qwerty.handle_key(Key::char(';'), false),
            abnt.handle_key(Key::char('ç'), false)
        );
        assert_eq!(
            qwerty.handle_key(Key::char(';'), false),
            vec![Action::MoveRight]
        );
    }

    #[test]
    fn sistema_resolve_em_qualquer_estado() {
        let mut machine = zigen();
        assert_eq!(
            machine.system_action(Key::char('s')),
            Some(SystemAction::Save)
        );

        // continua resolvendo em Insert...
        machine.handle_key(Key::enter(), false);
        assert_eq!(machine.state(), ModalState::Insert);
        assert_eq!(
            machine.system_action(Key::char('q')),
            Some(SystemAction::Quit)
        );

        // ...e em Sequential, sem ser capturado pela sequência.
        machine.handle_key(Key::alt_char(' '), false); // volta pro Visual
        run(&mut machine, "  "); // entra no Sequential
        assert_eq!(machine.state(), ModalState::Sequential);
        assert_eq!(
            machine.system_action(Key::char('r')),
            Some(SystemAction::ReloadBuffer)
        );
        // de fato não foi capturado: a sequência continua vazia.
        assert!(machine.pending_sequence().is_empty());
    }

    /// Every key of the time prefix runs its system command, on both
    /// layouts: "@" and "=" sit on the number row, outside the layout
    /// diagrams, so they're the same key on qwerty and qwerty-abnt.
    #[test]
    fn each_time_key_runs_its_command_in_both_layouts() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            for (key, action) in [
                ('n', SystemAction::CheckpointNew),
                ('=', SystemAction::CheckpointDiff),
                ('r', SystemAction::CheckpointRestore),
                ('-', SystemAction::CheckpointBlame),
                ('h', SystemAction::ReviewOpen),
                ('z', SystemAction::HistoryDelete),
            ] {
                let mut machine = zigen_on(layout);
                assert!(machine.handle_key(Key::char('@'), false).is_empty());
                assert_eq!(
                    machine.handle_key(Key::char(key), false),
                    vec![Action::System(action)],
                    "{layout:?}: @ {key}"
                );
                assert!(machine.pending_hint(&english_catalog()).is_none());
            }
        }
    }

    /// Feeds a whitespace-separated key sequence, as the keymap writes
    /// keys ("M-# q q"), and returns everything it produced.
    fn press(machine: &mut Machine, keys: &str) -> Vec<Action> {
        keys.split_whitespace()
            .flat_map(|key| machine.handle_key(key.parse().expect("a valid key"), false))
            .collect()
    }

    /// The keys of the 2026-12-16 zigen remap, on both layouts. "ç" is
    /// the ABNT2 key in qwerty's ";" position.
    #[test]
    fn every_remapped_key_runs_its_action_in_both_layouts() {
        use SystemAction as S;
        let current = |verb| Action::VerbObject(verb, Object::CurrentLine);
        let cases = [
            ("d -", current(Verb::Delete)),
            ("c -", current(Verb::Copy)),
            ("x -", current(Verb::Cut)),
            ("d d", current(Verb::Delete)),
            ("c c", current(Verb::Copy)),
            ("x x", current(Verb::Cut)),
            ("g -", Action::PromptGotoLine),
            ("/ -", Action::ToggleWrap),
            ("M-/ -", Action::ToggleWrap),
            ("* SPC", Action::ListCommands),
            ("* @", Action::System(S::ListCheckpoints)),
            ("* >", Action::System(S::ListMessages)),
            ("* h", Action::System(S::ListHunks)),
            ("* b", Action::ListBuffers),
            ("@ -", Action::System(S::CheckpointBlame)),
            ("@ h", Action::System(S::ReviewOpen)),
            ("| TAB", Action::SelectNextOccurrence),
            ("| a", Action::SelectAllOccurrences),
            ("| u", Action::RemovePrimarySelection),
            ("| RET", Action::KeepMatchingSelections),
            ("# RET", Action::ZoomWindow),
            ("# q !", Action::OnlyWindow),
            ("# =", Action::EqualizeWindows),
            ("# /", Action::ToggleSplitAxis),
            ("# s", Action::ScratchpadShow),
            ("M-# s", Action::ScratchpadShow),
            ("# S", Action::ScratchpadSend),
            ("# ! S", Action::ScratchpadReturn),
            ("# q q", Action::CloseWindow),
            ("# q j", Action::CloseWindowLeft),
            ("# q k", Action::CloseWindowDown),
            ("# q l", Action::CloseWindowUp),
            ("# q 1", Action::CloseWindowNumber(1)),
            ("# q 9", Action::CloseWindowNumber(9)),
            ("# +", Action::GrowWindow),
            ("# -", Action::ShrinkWindow),
            ("M-+", Action::GrowWindow),
            ("M--", Action::ShrinkWindow),
            ("u", Action::Undo),
            ("U", Action::UndoToSaved),
            ("! u", Action::Redo),
            ("! U", Action::RedoAll),
            ("| !", Action::InvertSelections),
            ("| U", Action::RemoveMatchingSelections),
            ("TAB", Action::SearchNext),
            ("<backtab>", Action::SearchPrevious),
            ("- k", Action::MoveLineDown),
            ("- l", Action::MoveLineUp),
            ("- RET", Action::OpenLineBelow),
            ("- S-RET", Action::OpenLineAbove),
            ("p k", Action::HalfPageDown),
            ("p l", Action::HalfPageUp),
            ("P k", Action::PageDown),
            ("P l", Action::PageUp),
            ("<pagedown>", Action::PageDown),
            ("<pageup>", Action::PageUp),
        ];
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            for (keys, expected) in cases {
                let mut machine = zigen_on(layout);
                assert_eq!(
                    press(&mut machine, keys),
                    vec![expected],
                    "{layout:?}: {keys}"
                );
            }
            let right = match layout {
                Layout::Qwerty => "# q ;",
                Layout::QwertyAbnt => "# q ç",
            };
            let mut machine = zigen_on(layout);
            assert_eq!(press(&mut machine, right), vec![Action::CloseWindowRight]);
        }
    }

    #[test]
    fn the_keys_the_remap_removed_do_nothing() {
        for keys in [
            "g l", "SPC p", "@ @", "@ m", "@ V", "@ b", "@ v", "| n", "| N", "| d", "M-w", "M-B",
            "M-f", "M-s", "M-i", "M-e", "M-r", "M-q", "M-Q",
        ] {
            let mut machine = zigen();
            assert_eq!(press(&mut machine, keys), vec![], "{keys}");
            assert!(machine.pending_hint(&english_catalog()).is_none(), "{keys}");
            assert_eq!(machine.state(), ModalState::Visual, "{keys}");
        }
        assert_eq!(zigen().system_action(Key::char('k')), None);
    }

    #[test]
    fn ctrl_enter_saves_like_ctrl_s() {
        let machine = zigen();
        for key in [Key::enter(), Key::char('s')] {
            assert_eq!(machine.system_action(key), Some(SystemAction::Save));
        }
    }

    #[test]
    fn the_windows_prefix_works_from_insert_and_the_review() {
        let mut machine = zigen();
        machine.handle_key(Key::enter(), false); // Visual -> Insert
        assert_eq!(press(&mut machine, "M-# RET"), vec![Action::ZoomWindow]);
        assert_eq!(press(&mut machine, "M-# q q"), vec![Action::CloseWindow]);
        assert_eq!(machine.state(), ModalState::Insert);
        // Bare "#" is text there.
        assert_eq!(press(&mut machine, "#"), vec![Action::InsertChar('#')]);

        let mut machine = zigen();
        machine.enter_review();
        assert_eq!(press(&mut machine, "# ="), vec![Action::EqualizeWindows]);
        assert_eq!(machine.state(), ModalState::Review);
    }

    #[test]
    fn growing_rearms_the_windows_prefix_until_another_key_which_then_runs() {
        use Action::{GrowWindow, MoveDown, ShrinkWindow};
        for open in ["#", "M-#"] {
            let mut machine = zigen();
            press(&mut machine, open);
            assert_eq!(
                press(&mut machine, "+ + - +"),
                vec![GrowWindow, GrowWindow, ShrinkWindow, GrowWindow]
            );
            let hint = machine.pending_hint(&english_catalog()).unwrap();
            assert_eq!(hint.entries.len(), 2, "only + and - stay");
            assert_eq!(press(&mut machine, "k"), vec![MoveDown]);
            assert!(machine.pending_hint(&english_catalog()).is_none());
        }
        // The other keys of the prefix don't re-arm it.
        let mut machine = zigen();
        press(&mut machine, "# =");
        assert!(machine.pending_hint(&english_catalog()).is_none());
    }

    #[test]
    fn a_nested_prefix_shows_its_whole_path_and_esc_cancels_it() {
        for (keys, path) in [("# q", "# q"), ("M-# q", "# q")] {
            let mut machine = zigen();
            press(&mut machine, keys);
            let hint = machine.pending_hint(&english_catalog()).unwrap();
            assert_eq!(hint.keys, path);
            assert_eq!(press(&mut machine, "ESC"), vec![]);
            assert!(machine.pending_hint(&english_catalog()).is_none());
        }
    }

    #[test]
    fn text_over_the_screen_scrolls_with_the_movement_keys() {
        let machine = zigen();
        for (key, down) in [
            (Key::char('k'), Some(true)),
            (Key::char('l'), Some(false)),
            (Key::new(KeyCode::Down), Some(true)),
            (Key::new(KeyCode::Up), Some(false)),
            (Key::char('j'), None),
            (Key::escape(), None),
        ] {
            assert_eq!(machine.scroll_direction(key), down, "{key}");
        }

        let mut remapped = zigen();
        remapped.set_keymap(Keymap::from_toml_str("[visual]\nn = \"move-down\"\n").unwrap());
        assert_eq!(remapped.scroll_direction(Key::char('n')), Some(true));
        assert_eq!(remapped.scroll_direction(Key::char('k')), None);
        assert_eq!(
            remapped.scroll_direction(Key::new(KeyCode::Up)),
            Some(false)
        );
    }

    #[test]
    fn ctrl_t_is_no_longer_a_system_key() {
        let machine = zigen();
        assert_eq!(machine.system_action(Key::char('t')), None);
    }

    #[test]
    fn the_time_hint_marks_history_delete_destructive() {
        let mut machine = zigen();
        machine.handle_key(Key::char('@'), false);
        let hint = machine
            .pending_hint(&english_catalog())
            .expect("time pending");
        assert_eq!(hint.keys, "@");
        let destructive: Vec<Key> = hint
            .entries
            .iter()
            .filter(|(_, _, destructive)| *destructive)
            .map(|(key, _, _)| *key)
            .collect();
        assert_eq!(destructive, vec![Key::char('z')]);
        assert_eq!(hint.entries.len(), 6);
    }

    #[test]
    fn alt_w_is_no_longer_a_system_prefix() {
        // docs/decisions/0015-windows.md, amendment 2026-12-12: the
        // `Ctrl+w` prefix is gone, no alias — every window command it
        // used to hold moved to the Alt class instead.
        let machine = zigen();
        assert_eq!(machine.system_action(Key::char('w')), None);
    }

    #[test]
    fn alt_shift_direction_is_unbound_reserved_for_move_window() {
        // docs/decisions/0015-windows.md, split-key amendment:
        // splitting moved off Alt+Shift+direction onto the "/"
        // prefix (below) — Alt+Shift+direction itself is left
        // unbound, reserved for a future move-window, as in i3.
        let mut machine = zigen();
        for key in [
            Key::with_alt(KeyCode::Char('J')),
            Key::with_alt(KeyCode::Char(':')),
            Key::with_alt(KeyCode::Char('K')),
            Key::with_alt(KeyCode::Char('L')),
        ] {
            assert_eq!(machine.handle_key(key, false), Vec::new());
        }
    }

    #[test]
    fn slash_prefix_splits_in_each_direction_and_esc_cancels() {
        // docs/decisions/0015-windows.md, split-key amendment: "/"
        // reads as "divide" — the same direction radicals as
        // navigation, no Shift form (the prefix itself already
        // says "split").
        for (key, expected) in [
            (Key::char('j'), Action::SplitLeft),
            (Key::char(';'), Action::SplitRight),
            (Key::char('k'), Action::SplitBelow),
            (Key::char('l'), Action::SplitAbove),
        ] {
            let mut machine = zigen();
            assert_eq!(machine.handle_key(Key::char('/'), false), Vec::new());
            assert_eq!(machine.handle_key(key, false), vec![expected]);
        }

        let mut machine = zigen();
        machine.handle_key(Key::char('/'), false);
        assert_eq!(machine.handle_key(Key::escape(), false), Vec::new());
        // Esc cancelled the prefix — the next direction key is a
        // plain movement again, not a split.
        assert_eq!(
            machine.handle_key(Key::char('j'), false),
            vec![Action::MoveLeft]
        );
    }

    // ---- The close prefix (docs/decisions/0015-windows.md, close-prefix amendment) ----

    #[test]
    fn hash_q_then_a_direction_or_a_number_closes_that_window() {
        for (key, expected) in [
            (Key::char('j'), Action::CloseWindowLeft),
            (Key::char(';'), Action::CloseWindowRight),
            (Key::char('k'), Action::CloseWindowDown),
            (Key::char('l'), Action::CloseWindowUp),
            (Key::char('1'), Action::CloseWindowNumber(1)),
            (Key::char('9'), Action::CloseWindowNumber(9)),
        ] {
            let mut machine = zigen();
            assert_eq!(press(&mut machine, "# q"), Vec::new());
            assert_eq!(machine.handle_key(key, false), vec![expected]);
            assert!(!machine.pending_window_labels());
        }
    }

    #[test]
    fn the_close_prefix_works_from_insert_and_under_qwerty_abnt() {
        let mut machine = zigen();
        machine.handle_key(Key::enter(), false); // Visual -> Insert
        press(&mut machine, "M-# q");
        assert_eq!(
            machine.handle_key(Key::char('k'), false),
            vec![Action::CloseWindowDown]
        );

        let mut abnt = zigen_on(Layout::QwertyAbnt);
        press(&mut abnt, "# q");
        assert_eq!(
            abnt.handle_key(Key::char('ç'), false),
            vec![Action::CloseWindowRight]
        );
    }

    #[test]
    fn the_close_prefix_works_from_the_review() {
        let mut machine = zigen();
        machine.enter_review();
        press(&mut machine, "# q");
        assert!(machine.pending_window_labels());
        assert_eq!(
            machine.handle_key(Key::char('2'), false),
            vec![Action::CloseWindowNumber(2)]
        );
        assert_eq!(machine.state(), ModalState::Review);
    }

    #[test]
    fn window_labels_show_only_while_the_close_prefix_is_pending() {
        let mut machine = zigen();
        assert!(!machine.pending_window_labels());
        machine.handle_key(Key::char('/'), false);
        assert!(
            !machine.pending_window_labels(),
            "the split prefix binds no number"
        );
        machine.handle_key(Key::escape(), false);
        press(&mut machine, "# q");
        assert!(machine.pending_window_labels());
        machine.handle_key(Key::escape(), false);
        assert!(!machine.pending_window_labels());
    }

    #[test]
    fn any_other_key_after_hash_q_cancels_without_running() {
        let mut machine = zigen();
        press(&mut machine, "# q");
        assert_eq!(machine.handle_key(Key::char('x'), false), Vec::new());
        assert!(machine.pending_hint(&english_catalog()).is_none());
        assert_eq!(
            machine.handle_key(Key::char('j'), false),
            vec![Action::MoveLeft]
        );
    }

    #[test]
    fn the_close_hint_lists_the_directions_but_not_the_numbers() {
        let mut machine = zigen();
        press(&mut machine, "# q");
        let hint = machine.pending_hint(&english_catalog()).unwrap();
        let keys: Vec<Key> = hint.entries.iter().map(|(key, ..)| *key).collect();
        assert_eq!(keys.len(), 6, "q, the directions and !: {keys:?}");
        assert!(!keys.contains(&Key::char('1')));
        assert_eq!(hint.label, "close a window");
    }

    #[test]
    fn hash_q_bang_closes_the_other_windows() {
        let mut machine = zigen();
        press(&mut machine, "# q");
        let hint = machine.pending_hint(&english_catalog()).unwrap();
        assert!(
            hint.entries
                .iter()
                .any(|(key, desc, _)| *key == Key::char('!') && desc == "close the other windows"),
            "{:?}",
            hint.entries
        );
        assert_eq!(
            machine.handle_key(Key::char('!'), false),
            vec![Action::OnlyWindow]
        );
    }

    #[test]
    fn hash_bang_q_is_reserved_for_reopening_a_window() {
        let catalog = english_catalog();
        let mut machine = zigen();
        press(&mut machine, "# !");
        let mut hint = machine.pending_hint(&catalog).unwrap();
        assert_eq!(hint.label, "not");
        // They come in no order: who shows them sorts them.
        hint.entries.sort_by_key(|(key, ..)| key.to_string());
        assert_eq!(
            hint.entries,
            vec![
                (
                    Key::char('S'),
                    "bring the scratchpad's buffer back to this window".to_string(),
                    false
                ),
                (
                    Key::char('q'),
                    "reopen the last closed window (reserved)".to_string(),
                    false
                )
            ]
        );
        assert_eq!(
            machine.handle_key(Key::char('q'), false),
            vec![Action::ReservedKey]
        );
        assert!(
            !machine
                .command_catalog(&catalog)
                .iter()
                .any(|entry| entry.name == "reopen-window"),
            "a reserved key is not a command"
        );
    }

    #[test]
    fn explaining_bang_tells_its_two_positions() {
        let catalog = english_catalog();
        let mut machine = zigen();
        press(&mut machine, "? # ! q");
        let explanation = machine.explanation(&catalog).unwrap();
        let meanings: Vec<_> = explanation
            .keys
            .iter()
            .map(|key| key.meaning.clone().unwrap_or_default())
            .collect();
        assert_eq!(
            meanings,
            [
                "windows",
                "not: the opposite of the action after it",
                "close"
            ]
        );
        assert_eq!(
            explanation.does.as_deref(),
            Some("reopen the last closed window (reserved)")
        );

        press(&mut machine, "? # q !");
        let explanation = machine.explanation(&catalog).unwrap();
        assert_eq!(
            explanation.keys[2].meaning.as_deref(),
            Some("not this one: the others")
        );
        assert_eq!(explanation.does.as_deref(), Some("close the other windows"));
    }

    // ---- Multiple selections (docs/decisions/0018-multiple-selections.md §2) ----

    #[test]
    fn bar_prefix_keys_resolve_to_the_multi_cursor_actions() {
        for (key, expected) in [
            (Key::char('k'), Action::AddCursorBelow),
            (Key::char('l'), Action::AddCursorAbove),
            (Key::new(KeyCode::Tab), Action::SelectNextOccurrence),
            (Key::char('j'), Action::RotatePrimaryBackward),
            (Key::char(';'), Action::RotatePrimaryForward),
            (Key::char('u'), Action::RemovePrimarySelection),
            (Key::char('a'), Action::SelectAllOccurrences),
            (Key::char('f'), Action::SelectMatches),
            (Key::char('/'), Action::SplitSelectionsIntoLines),
            (Key::enter(), Action::KeepMatchingSelections),
        ] {
            let mut machine = zigen();
            assert_eq!(machine.handle_key(Key::char('|'), false), Vec::new());
            assert_eq!(machine.handle_key(key, false), vec![expected]);
        }
    }

    #[test]
    fn bar_prefix_keys_resolve_the_same_in_qwerty_and_qwerty_abnt() {
        // `|` is in neither layout diagram, so it passes the ABNT2
        // translation unchanged; the prefix's own keys translate like
        // any other (`ç` is qwerty `;`).
        for (physical, expected) in [
            (Key::char('k'), Action::AddCursorBelow),
            (Key::char('l'), Action::AddCursorAbove),
            (Key::new(KeyCode::Tab), Action::SelectNextOccurrence),
            (Key::char('j'), Action::RotatePrimaryBackward),
            (Key::char('ç'), Action::RotatePrimaryForward),
            (Key::char('u'), Action::RemovePrimarySelection),
        ] {
            let mut abnt = zigen_on(Layout::QwertyAbnt);
            assert_eq!(abnt.handle_key(Key::char('|'), false), Vec::new());
            assert_eq!(abnt.handle_key(physical, false), vec![expected]);
        }
    }

    #[test]
    fn cancel_pending_disarms_a_repeating_prefix() {
        let mut machine = zigen();
        machine.handle_key(Key::char('|'), false);
        machine.handle_key(Key::char('f'), false);
        machine.cancel_pending();
        assert!(machine.pending_hint(&english_catalog()).is_none());
        assert_eq!(
            machine.handle_key(Key::char('k'), false),
            vec![Action::MoveDown]
        );
    }

    #[test]
    fn v_is_free_again() {
        let mut machine = zigen();
        assert_eq!(machine.handle_key(Key::char('v'), false), Vec::new());
        assert!(
            machine
                .pending_hint(&ae_translations::Catalog::load("en", None).0)
                .is_none(),
            "v arms nothing"
        );
    }

    #[test]
    fn the_bar_prefix_stays_armed_until_a_key_it_does_not_claim_which_then_runs() {
        let mut machine = zigen();
        machine.handle_key(Key::char('|'), false);
        for _ in 0..3 {
            assert_eq!(
                machine.handle_key(Key::char('k'), false),
                vec![Action::AddCursorBelow]
            );
        }
        assert!(
            machine
                .pending_hint(&ae_translations::Catalog::load("en", None).0)
                .is_some()
        );
        // `w` is not in the prefix: it disarms it and starts the word
        // unit, as if nothing were pending.
        assert_eq!(machine.handle_key(Key::char('w'), false), Vec::new());
        assert_eq!(
            machine.handle_key(Key::char(';'), false),
            vec![Action::MoveWordForward]
        );
    }

    #[test]
    fn u_right_after_bar_removes_the_primary() {
        let mut machine = zigen();
        machine.handle_key(Key::char('|'), false);
        assert_eq!(
            machine.handle_key(Key::char('u'), false),
            vec![Action::RemovePrimarySelection]
        );
        // `u` doesn't re-arm: the next `k` is a plain motion.
        assert_eq!(
            machine.handle_key(Key::char('k'), false),
            vec![Action::MoveDown]
        );
    }

    #[test]
    fn once_rearmed_only_the_rearm_keys_stay_in_the_bar_prefix() {
        // `| k k d w ;`: d is the delete verb, w ; its object.
        let mut machine = zigen();
        for key in ['|', 'k', 'k'] {
            machine.handle_key(Key::char(key), false);
        }
        assert_eq!(machine.handle_key(Key::char('d'), false), Vec::new());
        assert_eq!(machine.handle_key(Key::char('w'), false), Vec::new());
        assert_eq!(
            machine.handle_key(Key::char(';'), false),
            vec![Action::VerbObject(Verb::Delete, Object::WordForward)]
        );

        // `| k k u` undoes.
        let mut machine = zigen();
        for key in ['|', 'k', 'k'] {
            machine.handle_key(Key::char(key), false);
        }
        assert_eq!(
            machine.handle_key(Key::char('u'), false),
            vec![Action::Undo]
        );

        // `| k k Enter` enters Insert.
        let mut machine = zigen();
        for key in ['|', 'k', 'k'] {
            machine.handle_key(Key::char(key), false);
        }
        machine.handle_key(Key::enter(), false);
        assert_eq!(machine.state(), ModalState::Insert);

        // `x` is not in the prefix either: the cut verb.
        let mut machine = zigen();
        machine.handle_key(Key::char('|'), false);
        machine.handle_key(Key::char('k'), false);
        assert_eq!(machine.handle_key(Key::char('x'), false), Vec::new());
        assert_eq!(
            machine.handle_key(Key::char('x'), false),
            vec![Action::VerbObject(Verb::Cut, Object::CurrentLine)]
        );
    }

    #[test]
    fn the_rearmed_hint_lists_only_the_rearm_keys() {
        let catalog = english_catalog();
        let mut machine = zigen();
        machine.handle_key(Key::char('|'), false);
        let first = machine.pending_hint(&catalog).unwrap().entries.len();
        machine.handle_key(Key::char('k'), false);
        let rearmed = machine.pending_hint(&catalog).unwrap().entries.len();
        assert_eq!(rearmed, 5, "k l Tab j ;");
        assert!(first > rearmed);
    }

    #[test]
    fn an_unknown_key_right_after_bar_cancels_like_any_prefix() {
        let mut machine = zigen();
        machine.handle_key(Key::char('|'), false);
        assert_eq!(machine.handle_key(Key::char('x'), false), Vec::new());
        assert_eq!(
            machine.handle_key(Key::char('j'), false),
            vec![Action::MoveLeft]
        );
    }

    #[test]
    fn esc_disarms_the_bar_prefix_then_collapses_then_clears_the_selection() {
        let mut machine = zigen();
        machine.set_multiple_cursors(true);
        machine.handle_key(Key::char('|'), true);
        machine.handle_key(Key::char('k'), true);
        assert_eq!(machine.handle_key(Key::escape(), true), Vec::new());
        assert_eq!(
            machine.handle_key(Key::escape(), true),
            vec![Action::KeepPrimarySelection]
        );
        machine.set_multiple_cursors(false);
        assert_eq!(
            machine.handle_key(Key::escape(), true),
            vec![Action::ClearSelection]
        );
    }

    #[test]
    fn the_bar_prefix_is_blocked_in_review() {
        let mut machine = zigen();
        machine.enter_review();
        assert_eq!(
            machine.handle_key(Key::char('|'), false),
            vec![Action::ReviewActionBlocked]
        );
    }

    #[test]
    fn rearm_on_a_prefix_parses_and_only_marks_that_prefix() {
        let keymap = Keymap::from_toml_str(
            "[visual]\nv = { prefix = \"selections\", rearm = [\"k\"] }\ng = { prefix = \"go\" }\n",
        )
        .unwrap();
        assert!(keymap.is_repeating_prefix("selections"));
        assert!(!keymap.is_repeating_prefix("go"));
    }

    #[test]
    fn alt_slash_opens_the_split_prefix_from_insert_too() {
        // docs/decisions/0015-windows.md, split-key amendment: the
        // same prefix "M-/" opens in [universal], so splitting works
        // from Insert without leaving it first.
        let mut machine = zigen();
        machine.handle_key(Key::with_alt(KeyCode::Char(' ')), false); // Alt+Space: Visual -> Insert
        assert_eq!(machine.state(), ModalState::Insert);
        assert_eq!(
            machine.handle_key(Key::with_alt(KeyCode::Char('/')), false),
            Vec::new()
        );
        assert_eq!(
            machine.handle_key(Key::char(';'), false),
            vec![Action::SplitRight]
        );
        assert_eq!(
            machine.state(),
            ModalState::Insert,
            "the split prefix never changes the modal state"
        );
    }

    #[test]
    fn alt_window_bindings_resolve_the_same_in_qwerty_and_qwerty_abnt() {
        // j/k/l are physically identical in both layouts
        // (`abnt_preserva_letras_iguais_nos_dois_layouts`, layout.rs)
        // — only `;`/`:` (qwerty) vs. `ç`/`Ç` (ABNT2, physical Shift+ç)
        // differ, so that's the one binding that needs its own
        // physical key per layout below.
        let mut qwerty = zigen();
        let mut abnt = zigen_on(Layout::QwertyAbnt);

        for (physical, expected) in [
            (Key::alt_char('j'), Action::FocusWindowLeft),
            (Key::alt_char('k'), Action::FocusWindowDown),
            (Key::alt_char('l'), Action::FocusWindowUp),
        ] {
            assert_eq!(qwerty.handle_key(physical, false), vec![expected]);
            assert_eq!(abnt.handle_key(physical, false), vec![expected]);
        }

        // The one binding where the physical key differs: qwerty
        // types `;` directly; ABNT2 types it via the physical `ç` key.
        assert_eq!(
            qwerty.handle_key(Key::alt_char(';'), false),
            vec![Action::FocusWindowRight]
        );
        assert_eq!(
            abnt.handle_key(Key::alt_char('ç'), false),
            vec![Action::FocusWindowRight]
        );
    }

    #[test]
    fn split_prefix_bindings_resolve_the_same_in_qwerty_and_qwerty_abnt() {
        // docs/decisions/0015-windows.md, split-key amendment: once
        // the "/" prefix is open, j/k/l are physically identical in
        // both layouts; only `;` (qwerty) vs. the physical `ç` key
        // (ABNT2) differs — same split as every other j/k/l/; table.
        let mut qwerty = zigen();
        let mut abnt = zigen_on(Layout::QwertyAbnt);

        for (physical, expected) in [
            (Key::char('j'), Action::SplitLeft),
            (Key::char('k'), Action::SplitBelow),
            (Key::char('l'), Action::SplitAbove),
        ] {
            qwerty.handle_key(Key::char('/'), false);
            abnt.handle_key(Key::char('/'), false);
            assert_eq!(qwerty.handle_key(physical, false), vec![expected]);
            assert_eq!(abnt.handle_key(physical, false), vec![expected]);
        }

        qwerty.handle_key(Key::char('/'), false);
        abnt.handle_key(Key::char('/'), false);
        assert_eq!(
            qwerty.handle_key(Key::char(';'), false),
            vec![Action::SplitRight]
        );
        assert_eq!(
            abnt.handle_key(Key::char('ç'), false),
            vec![Action::SplitRight]
        );
    }

    #[test]
    fn alt_direction_focuses_a_window_in_insert_visual_and_review() {
        // docs/keys.md §5.8: the "alternar" class works in every
        // state that falls through to `Machine::universal` — not a
        // `[visual]`/`[insert]` table entry, so one assertion per
        // state is the only way to confirm it isn't accidentally
        // tied to just one of them.
        let mut machine = zigen();
        assert_eq!(
            machine.handle_key(Key::alt_char('j'), false),
            vec![Action::FocusWindowLeft]
        );
        assert_eq!(
            machine.handle_key(Key::alt_char(';'), false),
            vec![Action::FocusWindowRight]
        );
        assert_eq!(
            machine.handle_key(Key::alt_char('k'), false),
            vec![Action::FocusWindowDown]
        );
        assert_eq!(
            machine.handle_key(Key::alt_char('l'), false),
            vec![Action::FocusWindowUp]
        );

        machine.handle_key(Key::enter(), false); // Visual -> Insert
        assert_eq!(machine.state(), ModalState::Insert);
        assert_eq!(
            machine.handle_key(Key::alt_char('j'), false),
            vec![Action::FocusWindowLeft]
        );

        machine.handle_key(Key::alt_char(' '), false); // Insert -> Visual
        machine.enter_review();
        assert_eq!(machine.state(), ModalState::Review);
        assert_eq!(
            machine.handle_key(Key::alt_char('j'), false),
            vec![Action::FocusWindowLeft]
        );
    }

    #[test]
    fn alt_at_opens_the_time_prefix_from_insert() {
        for layout in [Layout::Qwerty, Layout::QwertyAbnt] {
            let mut machine = zigen_on(layout);
            machine.handle_key(Key::enter(), false); // Visual -> Insert
            assert_eq!(machine.state(), ModalState::Insert);

            assert!(machine.handle_key(Key::alt_char('@'), false).is_empty());
            assert_eq!(
                machine.handle_key(Key::char('h'), false),
                vec![Action::System(SystemAction::ReviewOpen)],
                "{layout:?}"
            );
            assert_eq!(machine.state(), ModalState::Insert, "{layout:?}");
            // Plain "@" in Insert still types itself.
            assert_eq!(
                machine.handle_key(Key::char('@'), false),
                vec![Action::InsertChar('@')]
            );
        }
    }

    #[test]
    fn sistema_nao_resolve_tecla_fora_de_system() {
        let machine = zigen();
        assert_eq!(machine.system_action(Key::char('j')), None);
    }

    #[test]
    fn sistema_nao_e_afetado_por_verbo_pendente() {
        let mut machine = zigen();
        run(&mut machine, "d"); // 'd' pendente, esperando objeto
        assert!(machine.pending_hint(&english_catalog()).is_some());
        assert_eq!(
            machine.system_action(Key::char('s')),
            Some(SystemAction::Save)
        );
        // o verbo continua pendente — consultar a classe sistema não
        // interfere no estado da máquina modal.
        assert!(machine.pending_hint(&english_catalog()).is_some());
    }

    #[test]
    fn command_catalog_traduz_as_teclas_pro_layout_fisico_em_uso() {
        let qwerty = zigen();
        let abnt = zigen_on(Layout::QwertyAbnt);

        let find = |catalog: &[CatalogEntry], name: &str| {
            catalog
                .iter()
                .find(|entry| entry.name == name)
                .cloned()
                .unwrap_or_else(|| panic!("{name} não encontrado no catálogo"))
        };

        // "move-right" é "j" no qwerty... não, é ";" — na posição do
        // qwerty onde o ABNT2 tem 'ç'. A exibição deveria mostrar 'ç'
        // pro usuário ABNT2, nunca ';' (docs/keys.md, "paleta de
        // comandos").
        let qwerty_entry = find(&qwerty.command_catalog(&english_catalog()), "move-right");
        assert_eq!(qwerty_entry.keys, vec![Key::char(';')]);

        let abnt_entry = find(&abnt.command_catalog(&english_catalog()), "move-right");
        assert_eq!(abnt_entry.keys, vec![Key::char('ç')]);

        // uma tecla que não difere entre os dois layouts (letras)
        // continua igual.
        let qwerty_delete = find(&qwerty.command_catalog(&english_catalog()), "delete");
        let abnt_delete = find(&abnt.command_catalog(&english_catalog()), "delete");
        assert_eq!(qwerty_delete.keys, abnt_delete.keys);

        // Same thing for a "split" prefix entry (docs/decisions/
        // 0015-windows.md, split-key amendment): split-right is "/"
        // then ";" in qwerty terms — each key of the sequence
        // translates on its own. ABNT2's own "/" key (outside the
        // diagram) types "/" unchanged, so `display_key` shows "/"
        // rather than the ";" in qwerty's "/" position: `/` then `ç`,
        // the same as the start screen.
        let qwerty_split_right = find(&qwerty.command_catalog(&english_catalog()), "split-right");
        assert_eq!(
            qwerty_split_right.keys,
            vec![Key::char('/'), Key::char(';')]
        );
        let abnt_split_right = find(&abnt.command_catalog(&english_catalog()), "split-right");
        assert_eq!(abnt_split_right.keys, vec![Key::char('/'), Key::char('ç')]);
    }

    /// The which-key hints show keys like the palette: on ABNT2 the
    /// split prefix reads "/" and its "split right" entry "ç".
    #[test]
    fn which_key_hints_show_keys_in_the_physical_layout() {
        let mut abnt = zigen_on(Layout::QwertyAbnt);
        abnt.handle_key(Key::char('/'), false);
        let hint = abnt
            .pending_hint(&english_catalog())
            .expect("split prefix pending");
        assert_eq!(hint.keys, "/");
        let keys: Vec<Key> = hint.entries.iter().map(|(key, _, _)| *key).collect();
        assert!(keys.contains(&Key::char('ç')), "{keys:?}");
        assert!(!keys.contains(&Key::char(';')), "{keys:?}");

        let mut qwerty = zigen_on(Layout::Qwerty);
        qwerty.handle_key(Key::char('/'), false);
        let hint = qwerty
            .pending_hint(&english_catalog())
            .expect("split prefix pending");
        let keys: Vec<Key> = hint.entries.iter().map(|(key, _, _)| *key).collect();
        assert!(keys.contains(&Key::char(';')), "{keys:?}");
    }

    /// Dynamic-key CI check (docs/decisions/0016-i18n.md §5): every
    /// name `all_command_names` lists must have a matching
    /// `command-desc-<name>` key in `en.ftl` — the static scanner in
    /// `ae-translations`'s `tests/catalog_keys_used.rs` can't see this, since
    /// the key is built at runtime (`Keymap::describe`), never a
    /// string literal next to the translation macro.
    #[test]
    fn every_command_name_has_a_command_desc_key_in_english() {
        let catalog = english_catalog();
        for name in all_command_names() {
            let key = format!("command-desc-{name}");
            assert_ne!(
                catalog.get(&key),
                key,
                "missing english catalog entry for command {name:?} (expected key {key:?})"
            );
        }
    }

    /// Same check as above, for the handful of names `describe` is
    /// called with that aren't themselves a command (the prefix names
    /// of zigen's keymap, and `"review"`, the which-key label of
    /// `Machine::review_hint`) —
    /// not part of `all_command_names` (a prefix isn't an executable
    /// command), but still a `command-desc-<name>` key a which-key
    /// hint needs.
    #[test]
    fn every_prefix_and_review_label_has_a_command_desc_key_in_english() {
        let catalog = english_catalog();
        let prefixes = zigen().keymap.prefixes;
        for name in prefixes.keys().map(String::as_str).chain(["review"]) {
            let key = format!("command-desc-{name}");
            assert_ne!(
                catalog.get(&key),
                key,
                "missing english catalog entry for {name:?} (expected key {key:?})"
            );
        }
    }

    #[test]
    fn layout_abnt_nao_muda_letras_identicas_nos_dois_layouts() {
        // "g g" continua funcionando igual, já que 'g' é o mesmo nos
        // dois layouts.
        let mut machine = zigen_on(Layout::QwertyAbnt);
        assert_eq!(run(&mut machine, "gg"), vec![Action::MoveBufferStart]);
    }

    // --- ADR 0008 (modo de revisão) ---

    #[test]
    fn enter_review_troca_estado_e_mostra_dica_persistente() {
        let mut machine = zigen();
        assert!(machine.review_hint(&english_catalog()).is_none());
        machine.enter_review();
        assert_eq!(machine.state(), ModalState::Review);
        assert_eq!(machine.status_label(&english_catalog()), "Review");
        let hint = machine
            .review_hint(&english_catalog())
            .expect("deveria ter dica em Review");
        assert!(!hint.entries.is_empty());
    }

    #[test]
    fn review_enter_aceita_o_trecho() {
        let mut machine = zigen();
        machine.enter_review();
        assert_eq!(
            machine.handle_key(Key::enter(), false),
            vec![Action::ReviewAccept]
        );
        // RET em Review nunca entra no Insert — é redefinido, não cai
        // no [visual] (que teria RET = "enter-insert").
        assert_eq!(machine.state(), ModalState::Review);
    }

    #[test]
    fn review_u_rejeita_em_vez_de_desfazer() {
        let mut machine = zigen();
        machine.enter_review();
        assert_eq!(
            machine.handle_key(Key::char('u'), false),
            vec![Action::ReviewReject]
        );
    }

    #[test]
    fn review_h_e_unidade_trecho_k_l_navegam() {
        let mut machine = zigen();
        machine.enter_review();
        assert_eq!(run(&mut machine, "hk"), vec![Action::ReviewNextHunk]);
        assert_eq!(run(&mut machine, "hl"), vec![Action::ReviewPrevHunk]);
    }

    #[test]
    fn review_h_maiusculo_e_unidade_arquivo() {
        let mut machine = zigen();
        machine.enter_review();
        assert_eq!(run(&mut machine, "Hk"), vec![Action::ReviewNextFile]);
        assert_eq!(run(&mut machine, "Hl"), vec![Action::ReviewPrevFile]);
    }

    #[test]
    fn review_movimento_de_caractere_e_linha_cai_no_visual() {
        // j/k/l/;/J/:/K/L não são redefinidos em [review] — caem no
        // [visual], exatamente com o mesmo significado de sempre
        // (ADR 0008 §4: "o que não estiver nela cai no [visual]").
        let mut machine = zigen();
        machine.enter_review();
        assert_eq!(
            run(&mut machine, "j;kl"),
            vec![
                Action::MoveLeft,
                Action::MoveRight,
                Action::MoveDown,
                Action::MoveUp
            ]
        );
        assert_eq!(
            machine.handle_key(Key::char('J'), false),
            vec![Action::MoveLineStart]
        );
    }

    #[test]
    fn review_bloqueia_verbo_selecao_colar_e_repetir_por_nome_de_acao() {
        let mut machine = zigen();
        machine.enter_review();
        for key in ['d', 'c', 'x', 's', 'S', 'y', '.'] {
            assert_eq!(
                machine.handle_key(Key::char(key), false),
                vec![Action::ReviewActionBlocked],
                "{key} deveria ser bloqueada em Review"
            );
            assert!(
                machine.pending_hint(&english_catalog()).is_none(),
                "bloquear não deveria deixar nada pendente"
            );
        }
        assert_eq!(machine.state(), ModalState::Review);
    }

    #[test]
    fn review_esc_sem_pendente_sai_para_visual() {
        let mut machine = zigen();
        machine.enter_review();
        assert_eq!(
            machine.handle_key(Key::escape(), false),
            vec![Action::ReviewExit]
        );
        assert_eq!(machine.state(), ModalState::Visual);
    }

    #[test]
    fn review_esc_cancela_pendente_antes_de_sair() {
        let mut machine = zigen();
        machine.enter_review();
        run(&mut machine, "h"); // unidade "trecho" pendente, esperando k/l
        assert!(machine.pending_hint(&english_catalog()).is_some());
        assert_eq!(
            machine.handle_key(Key::escape(), false),
            Vec::<Action>::new()
        );
        assert_eq!(
            machine.state(),
            ModalState::Review,
            "o primeiro Esc só cancela o pendente, não sai da revisão"
        );
        assert_eq!(
            machine.handle_key(Key::escape(), false),
            vec![Action::ReviewExit]
        );
    }

    #[test]
    fn review_g_prefixo_ir_para_continua_funcionando_por_queda() {
        // "g" não está em [review] — cai no [visual], que o liga ao
        // prefixo "go" (global); "g h" é uma entrada nova desse
        // prefixo, não de [review] (ADR 0008 §4).
        let mut machine = zigen();
        machine.enter_review();
        assert_eq!(run(&mut machine, "gh"), vec![Action::GotoHunk]);
    }

    #[test]
    fn goto_hunk_funciona_fora_da_revisao_tambem_pois_e_global() {
        let mut machine = zigen();
        assert_eq!(run(&mut machine, "gh"), vec![Action::GotoHunk]);
    }

    #[test]
    fn review_remapeamento_do_usuario_em_movimento_tambem_vale_na_revisao() {
        // "ADR 0008 §4: uma tecla de movimento remapeada pelo usuário
        // tem que valer na revisão também" — simulado aqui com um
        // keymap.toml que troca "move-right" de ";" para "z".
        let mut machine = zigen();
        machine.set_keymap(
            crate::keymap::Keymap::from_toml_str(
                r#"[visual]
z = "move-right"
"#,
            )
            .unwrap(),
        );
        machine.enter_review();
        assert_eq!(
            machine.handle_key(Key::char('z'), false),
            vec![Action::MoveRight]
        );
    }

    #[test]
    fn review_bloqueio_vale_mesmo_se_usuario_remapear_o_verbo_pra_outra_tecla() {
        // O bloqueio é por NOME de ação, não por tecla física — um
        // keymap.toml que move "apagar" pra "z" continua bloqueado em
        // Review, porque o que importa é que "z" resolveria pra um
        // verbo (ADR 0008 §4).
        let mut machine = zigen();
        machine.set_keymap(
            crate::keymap::Keymap::from_toml_str(
                r#"[visual]
z = { verb = "delete" }
"#,
            )
            .unwrap(),
        );
        machine.enter_review();
        assert_eq!(
            machine.handle_key(Key::char('z'), false),
            vec![Action::ReviewActionBlocked]
        );
    }

    #[test]
    fn command_catalog_so_mostra_comandos_de_review_dentro_da_revisao() {
        let mut machine = zigen();
        let outside = machine.command_catalog(&english_catalog());
        assert!(
            !outside.iter().any(|entry| entry.name == "review-accept"),
            "review-accept não deveria aparecer fora da revisão"
        );
        assert!(
            outside.iter().any(|entry| entry.name == "goto-hunk"),
            "goto-hunk é global (vive em [prefixes.go]) — deveria aparecer sempre"
        );

        machine.enter_review();
        let inside = machine.command_catalog(&english_catalog());
        assert!(
            inside.iter().any(|entry| entry.name == "review-accept"),
            "review-accept deveria aparecer dentro da revisão"
        );
        let accept = inside
            .iter()
            .find(|entry| entry.name == "review-accept")
            .unwrap();
        assert_eq!(accept.keys, vec![Key::enter()]);
    }

    // --- ADR 0017 (search and replace) ---

    #[test]
    fn leader_r_opens_the_replace_prompt() {
        let mut machine = zigen();
        assert_eq!(run(&mut machine, " r"), vec![Action::PromptReplace]);
        assert_eq!(machine.state(), ModalState::Visual);
    }

    #[test]
    fn replace_is_a_palette_command_reached_by_leader_r() {
        let machine = zigen();
        let catalog = machine.command_catalog(&english_catalog());
        let entry = catalog
            .iter()
            .find(|entry| entry.name == "replace")
            .expect("replace should be in the palette");
        assert_eq!(entry.keys, vec![Key::char(' '), Key::char('r')]);
    }

    #[test]
    fn default_replace_tables_bind_the_planned_keys() {
        let machine = zigen();
        let field = |key: Key| machine.replace_action(key, false);
        let step = |key: Key| machine.replace_action(key, true);

        assert_eq!(
            field(Key::new(KeyCode::Tab)),
            Some(crate::ReplaceAction::NextField)
        );
        assert_eq!(
            field(Key::new(KeyCode::BackTab)),
            Some(crate::ReplaceAction::PreviousField)
        );
        assert_eq!(field(Key::enter()), Some(crate::ReplaceAction::Confirm));
        assert_eq!(
            field(Key::with_alt(KeyCode::Enter)),
            Some(crate::ReplaceAction::Step)
        );
        assert_eq!(
            field(Key::alt_char('r')),
            Some(crate::ReplaceAction::ToggleRegex)
        );
        assert_eq!(
            field(Key::alt_char('c')),
            Some(crate::ReplaceAction::CycleCase)
        );
        assert_eq!(
            field(Key::alt_char('w')),
            Some(crate::ReplaceAction::ToggleWholeWord)
        );
        assert_eq!(
            field(Key::new(KeyCode::Up)),
            Some(crate::ReplaceAction::HistoryOlder)
        );
        // A plain letter is text in the fields, never an action.
        assert_eq!(field(Key::char('u')), None);

        assert_eq!(step(Key::enter()), Some(crate::ReplaceAction::Accept));
        assert_eq!(step(Key::char('u')), Some(crate::ReplaceAction::Skip));
        assert_eq!(step(Key::char('k')), Some(crate::ReplaceAction::NextMatch));
        assert_eq!(
            step(Key::char('l')),
            Some(crate::ReplaceAction::PreviousMatch)
        );
        assert_eq!(step(Key::char('a')), Some(crate::ReplaceAction::AcceptRest));
        assert_eq!(step(Key::char('U')), Some(crate::ReplaceAction::SkipRest));
        assert_eq!(
            step(Key::new(KeyCode::Tab)),
            Some(crate::ReplaceAction::BackToFields)
        );
    }

    #[test]
    fn replace_keys_follow_the_physical_layout_both_ways() {
        let machine = zigen_on(Layout::QwertyAbnt);
        // ABNT2's "ç" sits where qwerty's ";" is; nothing in the replace
        // tables is on that key, but the lookup still goes through the
        // translation like every other table.
        assert_eq!(
            machine.replace_action(Key::alt_char('r'), false),
            Some(crate::ReplaceAction::ToggleRegex)
        );
        assert_eq!(
            machine.replace_key(crate::ReplaceAction::ToggleRegex),
            Some(Key::alt_char('r'))
        );
    }

    #[test]
    fn a_replace_action_in_the_wrong_table_is_a_keymap_error() {
        let source = format!("{}\n[replace_step.extra]\n", zigen::KEYMAP);
        assert!(Keymap::from_toml_str(&source).is_err());
        let wrong = zigen::KEYMAP.replace(
            "a = \"replace-accept-rest\"",
            "a = \"replace-toggle-regex\"",
        );
        assert!(matches!(
            Keymap::from_toml_str(&wrong),
            Err(crate::KeymapError::UnknownAction(name)) if name == "replace-toggle-regex"
        ));
    }

    #[test]
    fn replace_step_hint_lists_the_step_table() {
        let machine = zigen();
        let hint = machine.replace_step_hint(&english_catalog());
        assert_eq!(hint.entries.len(), 7);
        assert!(
            hint.entries
                .iter()
                .any(|(key, desc, _)| *key == Key::char('u') && desc == "skip this match")
        );
    }

    /// The `command-desc-<name>` keys of the replace tables are built at
    /// runtime (`Keymap::describe`), so the static scanner in ae-translations
    /// can't see them — same check as for `all_command_names`.
    #[test]
    fn every_replace_action_has_a_command_desc_key_in_english() {
        let catalog = english_catalog();
        for action in crate::ReplaceAction::ALL {
            let key = format!("command-desc-{}", action.command_name());
            assert_ne!(catalog.get(&key), key, "missing english entry {key:?}");
        }
    }

    fn catalog_in(language: &str) -> ae_translations::Catalog {
        ae_translations::Catalog::load(language, None).0
    }

    /// `? <keys>` in English, as "does | key meaning | ...".
    fn explained(machine: &mut Machine, keys: &str) -> String {
        machine.handle_key(Key::char('?'), false);
        let mut actions = Vec::new();
        for key in keys.split(' ') {
            actions = machine.handle_key(key.parse().unwrap(), false);
        }
        assert_eq!(actions, vec![Action::ShowExplanation], "{keys}");
        assert!(!machine.is_explaining());
        rendered(machine)
    }

    fn rendered(machine: &Machine) -> String {
        let answer = machine.explanation(&catalog_in("en")).unwrap();
        let mut parts = vec![answer.does.unwrap_or("nothing".to_string())];
        parts.extend(answer.keys.iter().map(|k| {
            let meaning = k.meaning.clone().unwrap_or("-".to_string());
            format!("{} {meaning}", k.key)
        }));
        parts.join(" | ")
    }

    #[test]
    fn question_mark_explains_the_keys_radical_by_radical() {
        let mut machine = zigen();
        for (keys, expected) in [
            ("d -", "delete the current line | d delete (verb) | - line"),
            (
                ", ,",
                "evaluate the expression at the cursor | , evaluate (a comma, as in Lisp's quasiquote) | , this one",
            ),
            (
                ", a",
                "evaluate the whole buffer | , evaluate (a comma, as in Lisp's quasiquote) | a all",
            ),
            (
                "d w ;",
                "delete to the next word | d delete (verb) | w word (unit) | ; right",
            ),
            (
                "d d",
                "delete the current line | d delete (verb) | d this one",
            ),
            ("J", "start of line | J left, taken to the extreme"),
            ("# -", "shrink this window | # windows | - less"),
            ("M--", "shrink this window | M-- less (Alt: from any mode)"),
            (
                "# q 2",
                "close window 2 | # windows | q close | 2 that number",
            ),
            ("# 2", "go to window 2 | # windows | 2 that number"),
            ("RET", "enter insert mode | RET go ahead"),
            // Plain typing has no command of its own.
            (
                "DEL",
                "erase the character before | DEL erase the character before",
            ),
            // Nothing there: each key still says what it means.
            ("z", "nothing | z erase for good"),
            ("d z", "nothing | d delete (verb) | z erase for good"),
            ("g d", "nothing | g go to | d delete"),
        ] {
            assert_eq!(explained(&mut machine, keys), expected, "? {keys}");
        }
        assert_eq!(machine.state(), ModalState::Visual);
    }

    #[test]
    fn explaining_shift_enter_falls_back_to_enter_like_running_it() {
        let mut machine = zigen();
        let bound = explained(&mut machine, "- S-RET");
        assert!(bound.starts_with("open a line above"), "{bound}");
        let plain = explained(&mut machine, "S-RET");
        assert!(plain.starts_with("enter insert mode | RET"), "{plain}");
    }

    #[test]
    fn a_ctrl_key_is_explained_by_the_system_class() {
        let mut machine = zigen();
        machine.handle_key(Key::char('?'), false);
        assert!(machine.is_explaining());
        assert_eq!(
            machine.explain_ctrl(Key::char('s')),
            vec![Action::ShowExplanation]
        );
        assert_eq!(
            rendered(&machine),
            "save | s save (Ctrl: the editor itself)"
        );
        assert!(!machine.is_explaining());
    }

    #[test]
    fn the_first_key_after_question_mark_can_open_the_help_itself() {
        let mut machine = zigen();
        for (key, action) in [(' ', SystemAction::HelpCommand), ('?', SystemAction::Help)] {
            machine.handle_key(Key::char('?'), false);
            assert_eq!(
                machine.handle_key(Key::char(key), false),
                vec![Action::System(action)]
            );
            assert!(!machine.is_explaining());
        }
        // Only the first one: Space after "g" is a key to explain.
        assert!(explained(&mut machine, "g SPC").starts_with("nothing"));
    }

    #[test]
    fn esc_stops_asking_and_the_hint_says_what_can_follow() {
        let mut machine = zigen();
        let catalog = catalog_in("en");
        machine.handle_key(Key::char('?'), false);
        let hint = machine.pending_hint(&catalog).unwrap();
        assert_eq!(
            (hint.keys.as_str(), hint.label.as_str()),
            ("?", "explain keys")
        );
        assert_eq!(hint.entries.len(), 2);
        machine.handle_key(Key::char('#'), false);
        let hint = machine.pending_hint(&catalog).unwrap();
        assert_eq!(hint.keys, "? #");
        // The windows show their numbers here too, so the hint doesn't.
        assert!(machine.pending_window_labels());
        assert!(!hint.entries.iter().any(|(key, ..)| *key == Key::char('1')));
        assert_eq!(machine.handle_key(Key::escape(), false), vec![]);
        assert_eq!(machine.pending_hint(&catalog), None);
        assert_eq!(
            machine.handle_key(Key::char('j'), false),
            vec![Action::MoveLeft]
        );
    }

    #[test]
    fn explaining_shows_the_users_layout() {
        let mut machine = zigen_on(Layout::QwertyAbnt);
        let answer = explained(&mut machine, "d w ç");
        assert!(answer.ends_with("| ç right"), "{answer}");
    }

    #[test]
    fn a_verb_the_review_refuses_explains_as_nothing_there() {
        let mut machine = zigen();
        machine.enter_review();
        assert!(explained(&mut machine, "d").starts_with("nothing"));
        assert!(explained(&mut machine, "u").starts_with("reject the hunk"));
        assert_eq!(machine.state(), ModalState::Review);
    }

    /// `explain::read` is a second reading of the tables; this holds it
    /// to what the keys really do, for every path in the catalog and
    /// every verb with every object.
    #[test]
    fn explaining_agrees_with_running_the_keys() {
        for state in [ModalState::Visual, ModalState::Review] {
            let mut machine = zigen();
            let keymap = machine.keymap.clone();
            let mut paths: Vec<Vec<Key>> = Vec::new();
            // Breadth first over every key any table knows.
            let mut every_key: Vec<Key> = [&keymap.visual, &keymap.review, &keymap.universal]
                .into_iter()
                .chain(keymap.prefixes.values())
                .flat_map(|table| table.keys().copied())
                .collect();
            every_key.sort_by_key(Key::to_string);
            every_key.dedup();
            let mut open = vec![Vec::new()];
            while let Some(path) = open.pop() {
                for key in &every_key {
                    let path = [path.as_slice(), &[*key]].concat();
                    let asked: Vec<_> = path
                        .iter()
                        .map(|key| AskedKey {
                            key: *key,
                            ctrl: false,
                        })
                        .collect();
                    if let Outcome::Waits(_) = explain::read(&keymap, state, &asked).outcome {
                        open.push(path.clone());
                    }
                    paths.push(path);
                }
            }
            assert!(paths.len() > 500);
            for path in paths {
                let asked: Vec<_> = path
                    .iter()
                    .map(|key| AskedKey {
                        key: *key,
                        ctrl: false,
                    })
                    .collect();
                let outcome = explain::read(&keymap, state, &asked).outcome;
                machine.state = state;
                machine.pending = None;
                machine.last_altering_compound = None;
                let mut actions = Vec::new();
                for key in &path {
                    actions = machine.handle_key(*key, false);
                }
                let ran = match (&machine.pending, actions.as_slice()) {
                    (_, [Action::VerbObject(verb, object)]) => {
                        Outcome::Runs(vec![verb.command_name(), object.command_name()])
                    }
                    (_, [Action::ReviewActionBlocked]) => Outcome::Nothing,
                    // The action doesn't carry the name it is held for.
                    (_, [Action::ReservedKey]) if matches!(outcome, Outcome::Reserved(_)) => {
                        outcome.clone()
                    }
                    (_, [action]) => match action.command_name() {
                        Some(name) => Outcome::Runs(vec![name]),
                        None => Outcome::Types,
                    },
                    (Some(Pending::Explain(_)), _) => Outcome::Runs(vec!["explain-keys"]),
                    // An invalid object leaves the verb waiting.
                    (Some(pending), _) => match &outcome {
                        Outcome::Nothing
                            if matches!(pending, Pending::Verb(_) | Pending::VerbUnit(..)) =>
                        {
                            Outcome::Nothing
                        }
                        _ => Outcome::Waits(pending.clone()),
                    },
                    (None, _) => match machine.state() {
                        ModalState::Insert => Outcome::Runs(vec!["enter-insert"]),
                        ModalState::Sequential => Outcome::Runs(vec!["enter-sequential"]),
                        // "." with nothing to repeat yet.
                        _ if path == [Key::char('.')] && state == ModalState::Visual => {
                            Outcome::Runs(vec!["repeat"])
                        }
                        _ => Outcome::Nothing,
                    },
                };
                assert_eq!(outcome, ran, "{path:?} in {state:?}");
            }
        }
    }

    #[test]
    fn every_key_of_zigen_has_a_meaning_in_both_languages() {
        let machine = zigen();
        let keymap = &machine.keymap;
        let mut used: Vec<(Option<&str>, Key, bool)> = Vec::new();
        for table in [&keymap.insert, &keymap.visual, &keymap.review] {
            used.extend(table.keys().map(|key| (None, *key, false)));
        }
        let universal = keymap.universal.keys();
        used.extend(universal.map(|key| (key.alt.then_some(radicals::UNIVERSAL), *key, false)));
        for (name, table) in &keymap.prefixes {
            used.extend(table.keys().map(|key| (Some(name.as_str()), *key, false)));
        }
        for unit in Unit::ALL {
            let after_verb = Some(radicals::AFTER_VERB);
            let keys = keymap.objects_for_unit(unit).keys();
            used.extend(keys.map(|key| (after_verb, *key, false)));
        }
        for action in SystemAction::ALL {
            let name = action.command_name();
            for (keys, ctrl) in keymap.shortcuts_of(name, ModalState::Visual) {
                used.extend(
                    keys.iter()
                        .filter(|_| ctrl)
                        .map(|key| (Some(radicals::SYSTEM), *key, true)),
                );
            }
        }
        for language in ["en", "pt-BR"] {
            let catalog = catalog_in(language);
            for (place, key, ctrl) in &used {
                let meaning = machine.radicals.explain(*key, *ctrl, *place, &catalog);
                assert!(meaning.is_some(), "{key} in {place:?} has no radical");
            }
            for name in machine.radicals.names() {
                let key = format!("radical-{name}");
                assert_ne!(catalog.get(&key), key, "{language}");
            }
        }
        // A misspelt place would never apply.
        for place in machine.radicals.places() {
            let known = keymap.prefixes.contains_key(place)
                || [radicals::AFTER_VERB, radicals::SYSTEM, radicals::UNIVERSAL]
                    .contains(&place.as_str());
            assert!(known, "{place}");
        }
    }

    #[test]
    fn digits_after_the_windows_prefix_focus_a_window() {
        for opening in ["#", "M-#"] {
            let mut machine = zigen();
            machine.handle_key(opening.parse().unwrap(), false);
            assert!(machine.pending_window_labels());
            assert_eq!(
                machine.handle_key(Key::char('3'), false),
                vec![Action::FocusWindowNumber(3)]
            );
            assert!(!machine.pending_window_labels());
        }
        // Re-armed, the digits mean nothing, so the labels are gone.
        let mut machine = zigen();
        machine.handle_key(Key::char('#'), false);
        machine.handle_key(Key::char('+'), false);
        assert!(!machine.pending_window_labels());
    }

    #[test]
    fn alt_star_opens_the_lists_and_f1_the_manual_from_insert() {
        let mut machine = zigen();
        machine.handle_key(Key::enter(), false);
        assert_eq!(
            machine.handle_key("<f1>".parse().unwrap(), false),
            vec![Action::System(SystemAction::Help)]
        );
        assert_eq!(machine.handle_key(Key::alt_char('*'), false), vec![]);
        assert_eq!(
            machine.handle_key(Key::char('b'), false),
            vec![Action::ListBuffers]
        );
        assert_eq!(machine.state(), ModalState::Insert);
        assert!(machine.manual().unwrap().contains("### 5.16 Help"));
    }

    #[test]
    fn the_list_of_lists_is_the_rest_of_its_prefix() {
        let machine = zigen();
        let lists = machine.commands_beside("list-lists", &catalog_in("en"));
        let shown: Vec<String> = lists
            .iter()
            .map(|entry| {
                let keys: Vec<_> = entry.keys.iter().map(Key::to_string).collect();
                format!("{}: {}", keys.join(" "), entry.name)
            })
            .collect();
        assert_eq!(
            shown,
            [
                "* #: list-windows",
                "* >: list-messages",
                "* @: list-checkpoints",
                "* SPC: list-commands",
                "* b: list-buffers",
                "* h: list-hunks",
            ]
        );
    }

    #[test]
    fn every_way_to_a_command_is_found() {
        let machine = zigen_on(Layout::QwertyAbnt);
        let shown = |command: &str| -> Vec<String> {
            machine
                .shortcuts_of(command)
                .iter()
                .map(|(keys, ctrl)| {
                    let keys: Vec<_> = keys.iter().map(Key::to_string).collect();
                    format!("{}{}", if *ctrl { "C-" } else { "" }, keys.join(" "))
                })
                .collect()
        };
        assert_eq!(shown("help"), ["<f1>", "? ?"]);
        assert_eq!(shown("save"), ["C-RET", "C-s"]);
        assert_eq!(shown("split-right"), ["/ ç", "M-/ ç"]);
    }
}

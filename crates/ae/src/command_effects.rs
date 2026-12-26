//! The declared effect of every command of the editor (CLAUDE.md,
//! "Platform of pieces"), with the vocabulary the AI's commands use
//! (`ae_commands::Effect`). For now it only tells the person what a
//! command touches (`? Space`); nothing is permitted or refused by it.
//!
//! Every match lists its variants, so a new command doesn't build until
//! it declares one.

use ae_commands::Effect;
use ae_keys::{Action, Binding, CommandTarget, SystemAction, Verb};

/// A host command's effects are the host's to tell
/// (`App::explain_command`); here it is `Pure`, the one a command that
/// declares none has.
pub fn effect_of(target: &CommandTarget) -> Effect {
    match target {
        CommandTarget::Host(_) => Effect::Pure,
        CommandTarget::System(action) => of_system(*action),
        CommandTarget::Modal(binding) => match binding {
            Binding::Action(action) => of_action(*action),
            Binding::Verb(verb) => of_verb(*verb),
            // It runs the last verb again, and only one that edits.
            Binding::Repeat => Effect::WriteBuffer,
            Binding::EnterInsert
            | Binding::EnterVisual
            | Binding::EnterSequential
            | Binding::Prefix(_)
            | Binding::Unit(_)
            | Binding::ExplainKeys
            | Binding::Reserved(_) => Effect::Pure,
        },
    }
}

/// The catalog key of the effect's text.
pub fn catalog_key(effect: Effect) -> &'static str {
    match effect {
        Effect::Pure => "effect-pure",
        Effect::ReadFile => "effect-read-file",
        Effect::WriteBuffer => "effect-write-buffer",
        Effect::WriteHistory => "effect-write-history",
        Effect::WriteFile => "effect-write-file",
        Effect::Shell => "effect-shell",
        Effect::Network => "effect-network",
    }
}

fn of_verb(verb: Verb) -> Effect {
    match verb {
        Verb::Copy => Effect::Pure,
        Verb::Delete | Verb::Cut => Effect::WriteBuffer,
    }
}

fn of_system(action: SystemAction) -> Effect {
    match action {
        // The screen `config` opens writes your `config.toml`.
        SystemAction::Save | SystemAction::CheckpointRestore | SystemAction::Config => {
            Effect::WriteFile
        }
        // Closing drops what wasn't saved, and reloading replaces it.
        SystemAction::CloseBuffer | SystemAction::ReloadBuffer => Effect::WriteBuffer,
        // tmux, Kitty and i3, to focus the agent's terminal.
        SystemAction::GoToAgent => Effect::Shell,
        SystemAction::CheckpointNew | SystemAction::HistoryDelete => Effect::WriteHistory,
        SystemAction::OpenFile
        | SystemAction::ListCheckpoints
        | SystemAction::CheckpointDiff
        | SystemAction::CheckpointBlame
        | SystemAction::ReviewOpen
        | SystemAction::ListHunks => Effect::ReadFile,
        SystemAction::Quit
        | SystemAction::ListMessages
        | SystemAction::Sponsor
        | SystemAction::Scratch
        | SystemAction::Intro
        | SystemAction::Help
        | SystemAction::HelpCommand
        | SystemAction::ListLists
        | SystemAction::ListWindows
        | SystemAction::DismissNotifications
        | SystemAction::DoNotDisturb => Effect::Pure,
    }
}

fn of_action(action: Action) -> Effect {
    match action {
        // Your session's Ashilla engine: it edits buffers, and reads
        // files (outside the project only with approval).
        Action::EvaluateExpression | Action::EvaluateBuffer | Action::EvaluateSelection => {
            Effect::WriteBuffer
        }
        Action::System(action) => of_system(action),
        Action::VerbObject(verb, _) => of_verb(verb),
        Action::ReviewAccept | Action::ReviewAcceptRest => Effect::WriteHistory,
        // Saved at once when the file isn't open.
        Action::ReviewReject | Action::ReviewRejectRest => Effect::WriteFile,
        Action::DeleteForward
        | Action::DeleteBackward
        | Action::Undo
        | Action::UndoToSaved
        | Action::Redo
        | Action::RedoAll
        | Action::InsertChar(_)
        | Action::InsertNewline
        | Action::Cut
        | Action::Paste
        | Action::DeleteSelection
        | Action::PromptReplace
        | Action::MoveLineDown
        | Action::MoveLineUp
        | Action::OpenLineBelow
        | Action::OpenLineAbove => Effect::WriteBuffer,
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
        | Action::PromptSearch
        | Action::PromptGotoLine
        | Action::StartSelection
        | Action::SelectAll
        | Action::Copy
        | Action::ClearSelection
        | Action::ListCommands
        | Action::OpenCommandLine
        | Action::ReviewNextHunk
        | Action::ReviewPrevHunk
        | Action::ReviewNextFile
        | Action::ReviewPrevFile
        | Action::ReviewExit
        | Action::ReviewActionBlocked
        | Action::GotoHunk
        | Action::ToggleWrap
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
        | Action::ShowExplanation
        | Action::OnlyWindow
        | Action::ReservedKey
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
        | Action::SearchNext
        | Action::SearchPrevious
        | Action::HalfPageDown
        | Action::HalfPageUp
        | Action::PageDown
        | Action::PageUp
        | Action::InvertSelections => Effect::Pure,
    }
}

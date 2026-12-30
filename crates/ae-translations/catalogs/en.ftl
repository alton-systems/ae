# English catalog — the reference catalog (docs/decisions/0016-i18n.md).
# A key used anywhere in the workspace but missing here is a hard
# failure, checked by ae-translations's own test suite (tests/
# catalog_keys_used.rs scans every `tr!(...)` call site); a key
# present here but missing from another catalog falls back to this
# file at runtime (`Catalog::get`).

window-split-review-refused = Can't split the review window.
window-close-only-window = Only one window — nothing to close.
key-reserved = This key is reserved: not done yet.
key-reserved-desc = { $does } (reserved)
window-close-last-split = The last window of the layout can't be closed.
window-not-a-split = Not in a side column: it isn't one of the splits.
window-floating-not-a-split = Not in a floating window: it isn't in the layout.
scratchpad-empty = The scratchpad is empty: { $send } sends this window's buffer there.
scratchpad-sent = { $name } is in the scratchpad: { $show } shows it.
scratchpad-review-refused = The review can't go to the scratchpad.
window-close-no-window = No window there.
window-toggle-axis-only-window = Only one window — nothing to flip.
window-resize-no-border = No border to move on that axis.

# Command descriptions (docs/decisions/0016-i18n.md §2) — the short
# text the which-key hints and the command palette show for each
# name `ae-keys` knows about (`ae_keys::Keymap::describe`), keyed
# `command-desc-<name>`. The list of names itself (which keys exist
# here) comes from `ae-keys::all_command_names` and the prefix names
# declared in `crates/zigen/keymap/default.toml` — never from a
# user's `keymap.toml`, which stopped being able to override a
# description directly once this catalog took over (§2; a leftover
# `[commands]` table there is simply ignored, warned by
# `ae --check-config`).
command-desc-move-left = previous character
command-desc-move-right = next character
command-desc-move-down = line below
command-desc-move-up = line above
command-desc-move-line-start = start of line
command-desc-move-line-end = end of line
command-desc-move-buffer-start = start of file
command-desc-move-buffer-end = end of file
command-desc-move-word-backward = previous word
command-desc-move-word-forward = next word
command-desc-move-paragraph-forward = next paragraph
command-desc-move-paragraph-backward = previous paragraph
command-desc-undo = undo
command-desc-line = line
command-desc-page = page (half a screen)
command-desc-full-page = page (a full screen)
command-desc-undo-to-saved = undo back to the last save
command-desc-redo = redo
command-desc-redo-all = redo everything undone
command-desc-search-next = next match of the last search
command-desc-search-previous = previous match of the last search
command-desc-move-line-down = move the line down
command-desc-move-line-up = move the line up
command-desc-open-line-below = open a line below
command-desc-open-line-above = open a line above
command-desc-half-page-down = half a screen down
command-desc-half-page-up = half a screen up
command-desc-page-down = a screen down
command-desc-page-up = a screen up
command-desc-review-accept-rest = accept every hunk left
command-desc-review-reject-rest = reject every hunk left
command-desc-invert-selections = invert the selections
command-desc-start-selection = mark selection
command-desc-select-all = select all
command-desc-paste = paste
command-desc-repeat = repeat the last command that changed the text
command-desc-search = search
command-desc-goto-line = go to a line
command-desc-replace = search and replace
command-desc-replace-next-field = next field
command-desc-replace-previous-field = previous field
command-desc-replace-confirm = next field, or replace all
command-desc-replace-step = confirm one by one
command-desc-replace-toggle-regex = regex
command-desc-replace-cycle-case = case
command-desc-replace-toggle-whole-word = whole word
command-desc-replace-history-older = older query
command-desc-replace-history-newer = newer query
command-desc-replace-accept = replace this match
command-desc-replace-skip = skip this match
command-desc-replace-next-match = next match
command-desc-replace-previous-match = previous match
command-desc-replace-accept-rest = replace all the rest
command-desc-replace-skip-rest = skip all the rest
command-desc-replace-back = back to the fields
command-desc-enter-insert = enter insert mode
command-desc-enter-visual = enter visual mode
command-desc-enter-sequential = sequential mode
command-desc-list-commands = command palette
command-desc-open-command-line = command line
command-desc-delete = delete
command-desc-copy = copy
command-desc-cut = cut
command-desc-word = word
command-desc-paragraph = paragraph
command-desc-go = go to
command-desc-leader = leader
command-desc-split = split
command-desc-windows = windows
command-desc-list = lists
command-desc-opposite = not
command-desc-windows-not = not
command-desc-close = close a window
command-desc-char-left = up to here, backward
command-desc-char-right = up to here
command-desc-line-start = to the start of the line
command-desc-line-end = to the end of the line
command-desc-line-down = this line and the next
command-desc-line-up = this line and the previous
command-desc-buffer-end = to the end of the file
command-desc-buffer-start = to the start of the file
command-desc-word-backward = to the previous word
command-desc-word-forward = to the next word
command-desc-paragraph-forward = to the next paragraph
command-desc-paragraph-backward = to the previous paragraph
command-desc-current-line = the current line
command-desc-whole-buffer = the whole file
command-desc-save = save
command-desc-quit = quit the editor
command-desc-open-file = open file
command-desc-list-buffers = buffer list
command-desc-switch-buffer = the previous buffer, and back (this window)
command-desc-close-buffer = close the current buffer
command-desc-reload-buffer = reload the buffer from disk
command-desc-time = time (checkpoints and history)
command-desc-checkpoint-new = new checkpoint
command-desc-list-checkpoints = list checkpoints
command-desc-checkpoint-diff = diff between checkpoints
command-desc-checkpoint-restore = restore checkpoint
command-desc-checkpoint-blame = authorship (file history)
command-desc-history-delete = delete project history
command-desc-list-messages = message history
command-desc-review-open = review the most recent AI session
command-desc-list-hunks = review — choose the checkpoint
command-desc-dismiss-notifications = dismiss notifications
command-desc-do-not-disturb = do not disturb
command-desc-go-to-agent = go to the agent's terminal
command-desc-sponsor = how to support ae
command-desc-intro = show the start screen
command-desc-config = change the options of config.toml
command-desc-review = review
command-desc-review-accept = accept the hunk
command-desc-review-reject = reject the hunk
command-desc-review-next-hunk = next hunk
command-desc-review-prev-hunk = previous hunk
command-desc-review-next-file = next file
command-desc-review-prev-file = previous file
command-desc-hunk = hunk
command-desc-file = file
command-desc-hunk-forward = to the next hunk
command-desc-hunk-backward = to the previous hunk
command-desc-file-forward = to the next file
command-desc-file-backward = to the previous file
command-desc-goto-hunk = go to the current hunk
command-desc-toggle-wrap = toggle visual line wrap
command-desc-evaluate = evaluate Ashilla
command-desc-evaluate-expression = evaluate the expression at the cursor
command-desc-evaluate-buffer = evaluate the whole buffer
command-desc-evaluate-selection = evaluate the selection
command-desc-scratch = a buffer to try Ashilla in
command-desc-janela = window (split, close, resize)
command-desc-split-left = split to the left
command-desc-split-right = split to the right
command-desc-split-below = split below
command-desc-split-above = split above
command-desc-close-window = close this window
command-desc-close-window-left = close the window to the left
command-desc-close-window-right = close the window to the right
command-desc-close-window-down = close the window below
command-desc-close-window-up = close the window above
command-desc-close-window-1 = close window 1
command-desc-close-window-2 = close window 2
command-desc-close-window-3 = close window 3
command-desc-close-window-4 = close window 4
command-desc-close-window-5 = close window 5
command-desc-close-window-6 = close window 6
command-desc-close-window-7 = close window 7
command-desc-close-window-8 = close window 8
command-desc-close-window-9 = close window 9
command-desc-focus-window-1 = go to window 1
command-desc-focus-window-2 = go to window 2
command-desc-focus-window-3 = go to window 3
command-desc-focus-window-4 = go to window 4
command-desc-focus-window-5 = go to window 5
command-desc-focus-window-6 = go to window 6
command-desc-focus-window-7 = go to window 7
command-desc-focus-window-8 = go to window 8
command-desc-focus-window-9 = go to window 9
command-desc-list-lists = the lists
command-desc-list-windows = window list
command-desc-explain-keys = explain keys
command-desc-help = the manual of the keys
command-desc-help-command = explain a command
command-desc-only-window = close the other windows
command-desc-reopen-window = reopen the last closed window
command-desc-equalize-windows = equalize window sizes
command-desc-grow-window = grow this window
command-desc-shrink-window = shrink this window
command-desc-zoom-window = zoom this window (fullscreen)
command-desc-toggle-split-axis = flip this split between side-by-side and stacked
command-desc-scratchpad-show = show or hide the scratchpad
command-desc-scratchpad-send = send this buffer to the scratchpad
command-desc-scratchpad-return = bring the scratchpad's buffer back to this window
command-desc-resize-shrink-width = shrink width
command-desc-resize-grow-width = grow width
command-desc-resize-grow-height = grow height
command-desc-resize-shrink-height = shrink height
command-desc-selections = selections
command-desc-add-cursor-below = add a cursor below
command-desc-add-cursor-above = add a cursor above
command-desc-select-next-occurrence = select the next occurrence
command-desc-rotate-primary-forward = next selection becomes primary
command-desc-rotate-primary-backward = previous selection becomes primary
command-desc-remove-primary-selection = remove the primary selection
command-desc-keep-primary-selection = keep only the primary selection
command-desc-select-matches = select the matches of a pattern
command-desc-keep-matching-selections = keep the selections matching a pattern
command-desc-remove-matching-selections = remove the selections matching a pattern
command-desc-select-all-occurrences = select every occurrence
command-desc-split-selections-into-lines = split the selections into lines
command-desc-focus-window-left = go to the window on the left
command-desc-focus-window-right = go to the window on the right
command-desc-focus-window-down = go to the window below
command-desc-focus-window-up = go to the window above

# ae-keys::KeymapError (docs/decisions/0016-i18n.md §2) — rendered by
# whichever call site needs to show one of these to a human (today,
# ae --check-config); KeymapError's own Display stays English-only,
# for logs and test assertions.
keymap-error-toml = malformed keymap: { $details }
keymap-error-invalid-key = invalid keymap key: { $key }
keymap-error-unknown-action = unknown keymap action: { $name }
keymap-error-unknown-object = unknown keymap object: { $name }
keymap-error-unknown-command = [aliases] or [former-names] points at a command that doesn't exist: { $name }
keymap-error-alias-shadows-command = [aliases] or [former-names] can't use { $name }: already the name of an existing command
keymap-error-prefix-loop = prefix { $name } opens itself

# ae_config::ConfigErrorKind (docs/decisions/0016-i18n.md §2) — same
# rendering rule as KeymapError's own block, above: ConfigError's
# Display stays English-only; ae --check-config renders through
# these keys instead. config-error-suggestion is appended separately
# by the renderer when ConfigError::suggestion is set — it isn't a
# ConfigErrorKind variant, since any kind can carry one.
config-error-invalid-toml = invalid TOML: { $details }
config-error-missing-value = expected a value after =
config-error-unknown-key = unknown key: { $key }
config-error-project-only-option = option { $key } is only valid in the user configuration, not in the project
config-error-read-failed = couldn't read: { $details }
config-error-internal-merge-error = internal error combining the keymap: { $details }
config-error-system-prefixes-table-leftover = [system_prefixes] is no longer read — the history keys moved from Ctrl+t to [prefixes.time], opened by "@" (docs/keys.md §5.14)
config-error-resize-table-leftover = [resize] is no longer read — the resize mode is gone; "# +" and "# -" resize a window (crates/zigen/SPEC.md §5.8)
config-error-commands-table-leftover = [commands] is no longer read from here — command descriptions now come from ~/.config/ae/i18n/<lang>.ftl (docs/decisions/0016-i18n.md)
config-error-renamed-action = old name { $old }, use { $new }
config-error-switch-buffer-now = switch-buffer now switches to the previous buffer; the list is list-buffers
config-error-expected-table-at-root = expected a table at the root
config-error-unknown-theme-scope = unknown theme scope: { $scope } (see docs/decisions/0010-destaque-de-sintaxe.md)
config-error-expected-style-table = { $scope }: expected a style table (fg/bg/bold/italic/underline/reverse)
config-error-unknown-style-field = { $scope }.{ $field }: unknown style field (use fg, bg, bold, italic, underline or reverse)
config-error-expected-color-text = { $scope }.{ $field }: expected a string
config-error-expected-style-bool = { $scope }.{ $field }: expected a boolean
config-error-invalid-hex-color = { $scope }.{ $field }: expected a color in "#RRGGBB" format, got { $value }
config-error-reserved-color = theme scope { $scope } uses a color reserved for state (#{ $hex }) — see docs/decisions/0010-destaque-de-sintaxe.md §4
config-error-suggestion = (did you mean { $name }?)
config-error-window-rule-expected-tables = window_rule: expected tables, each under [[window_rule]]
config-error-window-rule-unknown-field = window_rule: unknown field: { $field }
config-error-window-rule-unknown-value = window_rule.{ $field }: unknown value { $value } — use one of { $known }
config-error-window-rule-buffer-name = window_rule.buffer: { $value } isn't a buffer ae or a package opens — write its name as shown, *review*
config-error-window-rule-buffer-and-kind = window_rule: buffer and kind together — use one
config-error-window-rule-no-buffer-or-kind = window_rule: missing buffer or kind
config-error-window-rule-missing-open = window_rule: missing open
config-error-window-rule-missing-edge = window_rule: open = "side" needs edge, "left" or "right"
config-error-window-rule-unused-field = window_rule: open = "{ $open }" has no use for { $field }
config-error-window-rule-review-in-scratchpad = window_rule: the review can't go to the scratchpad
config-error-window-rule-never-matches = window_rule: this rule never matches — the one on line { $line } already takes its buffers

# ae_config::OptionProblem — a config.toml option's own value
# problem; ConfigErrorKind::Option wraps one of these with the
# option's key, so every message below can use { $key } too.
config-error-expected-bool = { $key }: expected a boolean (true or false)
config-error-expected-int = { $key }: expected an integer
config-error-int-out-of-range = { $key }: expected a number between { $min } and { $max }, got { $value }
config-error-expected-string = { $key }: expected a string
config-error-expected-string-list = { $key }: expected a list of strings
config-error-unknown-keyboard-layout = { $key }: unknown keyboard layout { $value } — use "qwerty" or "qwerty-abnt"
config-error-unknown-wrap-value = { $key }: unknown value { $value } — use "auto", "on" or "off"
config-error-unknown-language = { $key }: unknown language { $value } — use { $supported }
config-error-unknown-theme = { $key }: unknown theme { $value } — use "fossa" or "fossa-matrix"

# App's palette & direct command-line dispatch (docs/decisions/
# 0016-i18n.md §2) — PR 4a.
ashilla-failed = Ashilla: { $error }
ashilla-bug = Ashilla stopped on a bug in its VM, and your session was reset: { $error }
ashilla-init-failed = init.ashl: { $error }
ashilla-init-reloaded = init.ashl reloaded: { $count } command(s)
ashilla-pasted-failed = Ashilla, expression { $number } of { $count }, { $expression }: { $error }
ashilla-not-here = , evaluates Ashilla: only in a .ashl buffer or in *scratch*
ashilla-nothing-at-cursor = No expression at the cursor.
scratch-intro = ;; scratch: Ashilla that isn't saved. Type an expression and press , ,
palette-group-yours = Yours (init.ashl)
ashilla-value-in-buffer = the value is in *ashilla*
command-line-shell-not-implemented = the command runner with provenance doesn't exist yet
command-line-ai-not-implemented = the AI isn't here yet
command-line-unknown-command = unknown command: "{ $typed }"

# Shared by App::goto_line and CommandArgs::validation_error — one
# message, two call sites.
goto-invalid-line-number = Invalid line number.

# command_line.rs's argument signature ("name: type") — ArgKind's
# short type label...
arg-kind-path = path
arg-kind-checkpoint = existing checkpoint
arg-kind-number = number
arg-kind-duration = time, like 30m or 1h30m
arg-kind-free-text = text
arg-kind-enum = one of these values

# ...and the argument's own display name, one per
# COMMAND_LINE_ARG_SPECS row.
arg-name-line = line
arg-name-time = for
arg-name-name = name
arg-name-checkpoint = checkpoint
arg-name-pattern = pattern

# App's buffer/file lifecycle (open, close, save, reload, external
# changes, undo) — PR 4a.
buffer-no-file-given = No file given.
buffer-open-not-utf8 = '{ $path }' isn't valid UTF-8.
buffer-open-error = Error opening '{ $path }': { $error }
buffer-folder-missing = folder { $folder } doesn't exist
buffer-selector-no-file-found = No file found.
buffer-no-previous = No previous buffer in this window.
list-title-list-buffers = buffers
buffer-list-empty = no buffer matches
list-title-list-windows = windows
window-list-empty = no window matches
list-title-list-lists = lists
list-list-empty = no list matches
buffer-close-unsaved-confirm = { $name } has unsaved changes — { $close } again closes without saving.
buffer-quit-unsaved-confirm = Unsaved changes in: { $names } — { $quit } again quits without saving, { $save } saves the current buffer
buffer-read-only = Read-only buffer.
buffer-save-overwrite-confirm = { $name } changed on disk since the last read — { $save } again overwrites, { $reload } reloads.
buffer-save-ok = Saved.
buffer-save-no-name = No file name; nothing to save.
buffer-save-error = Error saving: { $error }
buffer-save-folder-missing = Not saved: folder { $folder } doesn't exist.
buffer-save-permissions-not-kept = Its permissions couldn't be kept: { $original } became { $new }.
buffer-save-permissions-refused = its permissions can't be kept, and the new file would be more open ({ $new }) than the original ({ $original })
buffer-reload-confirm = { $name } has unsaved changes — { $reload } again discards them and reloads.
buffer-reload-ok = Reloaded.
buffer-reload-already-synced = Already in sync with disk.
buffer-reload-error = Error reloading: { $error }
buffer-external-change-pending = { $file } changed on disk, and you have unsaved edits to it
buffer-external-change-auto-reloaded = { $file } changed on disk and was reloaded
buffer-external-change-reload-failed = { $file } changed on disk, but couldn't be reloaded: { $error }
buffer-undo-none = Nothing to undo.
buffer-undo-to-saved-none = Nothing to undo back to the last save.
buffer-redo-none = Nothing to redo.
search-none-yet = Nothing searched yet.
search-no-match = No match for "{ $query }".
buffer-confirm-delete-whole = Delete the whole file? Repeat to confirm.
buffer-confirm-cut-whole = Cut the whole file? Repeat to confirm.
config-saved-and-reloaded = Saved, and the configuration was reloaded.
config-saved-and-reloaded-with-warnings = Saved, and the configuration was reloaded. Warnings — { $warnings }
config-saved-not-reloaded = Saved, but the configuration was not reloaded — { $errors }
# The modeline (docs/fossa.md, "The modeline"): the mode, whose first
# letter stands for it in a narrow window; and beside an agent's name,
# that it asks for permission, or stopped on an error.
mode-visual = VISUAL
mode-insert = INSERT
mode-review = REVIEW
mode-sequential = SEQ
agent-state-asks = asks
agent-state-stopped = stopped
status-zoom = zoom
# The echo line (docs/fossa.md, "The echo line"): the hints on the right,
# and what the undo and cancel keys do.
echo-agent-waits = { $agent } waits
echo-answer-there = answer in its own terminal
echo-review = review
echo-undo = undo
hint-cancel = cancel
buffer-unnamed = [no name]
# Multiple selections (docs/decisions/0018-multiple-selections.md §2).
selections-only-one = Only one selection — nothing to remove.
selections-no-line-below = No line below to add a cursor on.
selections-no-line-above = No line above to add a cursor on.
selections-no-word = No word under the cursor.
selections-all-occurrences = Every occurrence is already selected.
status-selections = { $count } sel
selections-too-many = More than { $limit } selections — narrow the selection first.
selections-no-match = No match — the selections are unchanged.
selections-none-left = No selection would be left.
selections-none = There are no selections to work on.
selections-prompt-select = select
selections-prompt-keep = keep
selections-prompt-remove = remove
selections-prompt-select-count = { $count ->
    [one] 1 selection
   *[other] { $count } selections
}
selections-prompt-keep-count = keeps { $kept } of { $total }
selections-prompt-remove-count = removes { $removed } of { $total }

# Checkpoints & history (@ n/=/-/r/z, * @) — PR 4b.
history-not-available = History isn't available.
checkpoint-pre-restore-name = before restoring { $name }
checkpoint-pre-restore-unknown = before restoring a checkpoint
checkpoint-session-name = before the { $agent } session
checkpoint-label-with-time = { $label } ({ $timestamp })
history-error-no-file-name-to-write = The path has no file name to write to.
history-error-no-file-name-to-trash = The path has no file name, so it can't go to the trash.
history-error-checkpoint-not-found = No checkpoint { $id }.
history-error-home-not-set = The HOME environment variable is not set.
history-error-unresolvable-path = The path can't be resolved.
checkpoint-no-name-given = No name given.
checkpoint-no-tracked-files = No tracked files yet.
checkpoint-create-error = Error creating checkpoint: { $error }
checkpoint-created = Checkpoint "{ $name }" created with { $count ->
        [0] no files
        [one] 1 file
       *[other] { $count } files
    }.
checkpoint-created-excluded = Left out of the content: { $excluded }.
checkpoint-excluded-too-large = too large
checkpoint-excluded-not-utf8 = not UTF-8

checkpoint-list-empty = No checkpoints yet.
checkpoint-list-error = Error listing checkpoints: { $error }
list-title-list-checkpoints = checkpoints
checkpoint-kind-automatic = automatic
checkpoint-kind-named = named

checkpoint-diff-need-two = Need at least two checkpoints to compare.
checkpoint-diff-empty = No differences.
checkpoint-diff-error = Error generating diff: { $error }
checkpoint-diff-title = Diff: { $from } → { $to } — any key closes
checkpoint-diff-now-title = Diff: { $from } → now — any key closes
checkpoint-diff-now-empty = Nothing has changed since this checkpoint.
checkpoint-list-no-match = No checkpoint matches.

checkpoint-blame-empty = No edits recorded for { $file }.
checkpoint-blame-error = Error reading history: { $error }
checkpoint-blame-title = Authorship: { $file } — any key closes

checkpoint-not-found-by-id = Checkpoint not found: { $id }
checkpoint-no-checkpoint-given = No checkpoint given.
checkpoint-not-found-by-query = No checkpoint found for "{ $query }".
checkpoint-restore-confirm-unsaved = Unsaved: { $files }.
checkpoint-restore-confirm-untracked = Not tracked by this checkpoint, going to original or trash: { $files }.
checkpoint-restore-confirm-suffix = { $key } again with the same name confirms.
checkpoint-restore-confirm-again = { $key } again confirms.
checkpoint-restore-done = Restored checkpoint "{ $name }" ({ $count ->
        [0] no files
        [one] 1 file
       *[other] { $count } files
    }).
checkpoint-restore-trashed = Sent to trash (not part of this checkpoint): { $files }.
checkpoint-restore-skipped = Left out (no stored content): { $files }.
checkpoint-restore-failed = FAILED: { $details }.

history-deleted = History deleted.
history-delete-wrong-confirmation = Wrong confirmation — history wasn't deleted.

# The margin's label, at the end of the cursor's line: "◆ claude-code ·
# session a1b2 · 4 min ago · ● not reviewed".
line-label-to-review = not reviewed
author-session = session { $session }
ago-now = just now
ago-minutes = { $count } min ago
ago-hours = { $count } h ago
ago-days = { $count ->
        [one] 1 day ago
       *[other] { $count } days ago
    }

# Author/evidence labels (checkpoints, blame, review headers) — small
# keys, joined into their caller's sentence directly in Rust rather
# than as Fluent placeables, since the set of authors in a hunk is a
# runtime-sized list (ADR 0016 §2 pattern 3).
author-you = you
author-ai = AI ({ $agent })
author-ai-with-session = AI ({ $agent }, session { $session })
author-extension = extension ({ $name })
author-external = external
author-unknown = unknown authorship
authors-mixed = mixed ({ $parts })
evidence-confirmed = confirmed
evidence-unknown = unknown

# Review (@ h, * h, g h, Esc, u) — PR 4b.
review-no-ai-session = No AI session to review yet.
review-live-update = review updated: { $sign }{ $count ->
        [one] { $count } hunk
       *[other] { $count } hunks
    }
review-no-hunk-under-cursor = No hunk under the cursor.
review-hunk-accepted = Hunk accepted.
review-nothing-left = No hunk left to decide.
review-rest-accepted = { $count ->
        [one] 1 hunk accepted.
       *[other] { $count } hunks accepted.
    }
review-rest-rejected = { $count ->
        [one] 1 hunk rejected.
       *[other] { $count } hunks rejected.
    }
review-rest-unsaved = Unsaved changes in { $files }.
review-rest-refused = { $count ->
        [one] 1 hunk refused
       *[other] { $count } hunks refused
    }, changed since the review or not writable: { $files }.
review-file-gone = '{ $file }' no longer exists.
review-file-changed-since-review = '{ $file }' changed since the review — reject refused.
review-save-error = Error saving '{ $file }': { $error }
review-reject-unsaved = Hunk rejected; file has unsaved changes.
review-reject-saved = Hunk rejected and saved.
review-removed-file-no-destination = Removed file — nowhere to go; reject recreates the file.
list-title-list-hunks = review
review-summary = Review — { $files ->
        [0] no files
        [one] 1 file
       *[other] { $files } files
    }{ $removed_note }, { $total ->
        [0] no hunks
        [one] 1 hunk
       *[other] { $total } hunks
    }, { $reviewed ->
        [0] none
       *[other] { $reviewed }
    } already reviewed
review-removed-count = { $count ->
        [one] 1 removed
       *[other] { $count } removed
    }
review-empty = Nothing to review.
# Once this review session decided every hunk. The counts are this
# session's, not the checkpoint's.
review-done-accepted = { $accepted ->
        [one] 1 hunk accepted
       *[other] { $accepted } hunks accepted
    } — nothing left to review
review-done-rejected = { $rejected ->
        [one] 1 hunk rejected
       *[other] { $rejected } hunks rejected
    } — nothing left to review
review-done-both = { $accepted ->
        [one] 1 hunk accepted
       *[other] { $accepted } hunks accepted
    }, { $rejected } rejected — nothing left to review
review-hunk-removed-file = { $file }  removed file  { $authors }
review-hunk-at = { $file }:{ $line }  { $authors }
review-marker-reviewed = [reviewed]
review-marker-rejected = [rejected]
review-list-title = session hunks
review-list-count = { $count } · { $files ->
        [one] 1 file
       *[other] { $files } files
    }
review-removed-file = removed file
review-about-multi-cursor = multiple cursors
review-key-accept = accept
review-key-reject = reject
review-key-accept-rest = accept the rest
review-key-reject-rest = reject the rest
review-key-next-hunk = next
review-key-prev-hunk = previous
review-key-next-file = next file
review-key-goto = go there
review-key-exit = exit
review-action-blocked = Action not available during the review.

# Review groups (docs/decisions/0017-search-and-replace.md §7): one
# header for every hunk of one journal group — a replace, an undo of one.
review-group-replace = replace '{ $removed }' → '{ $inserted }' · { $count ->
        [0] no matches
        [one] 1 match
       *[other] { $count } matches
    } · { $authors }
review-group-replace-varied = replace · { $count ->
        [0] no matches
        [one] 1 match
       *[other] { $count } matches
    } · { $authors }
review-group-other = { $command } · { $count ->
        [0] no changes
        [one] 1 change
       *[other] { $count } changes
    } · { $authors }
# A multi-cursor session whose edits had different commands
# (docs/decisions/0018-multiple-selections.md §4).
review-group-mixed = multi-cursor · { $count ->
        [0] no changes
        [one] 1 change
       *[other] { $count } changes
    } · { $authors }
review-group-hunk-at = · line { $line }
review-group-accepted = { $count ->
        [one] 1 hunk accepted.
       *[other] { $count } hunks accepted.
    }
review-group-reject-saved = { $count ->
        [one] 1 hunk rejected and saved.
       *[other] { $count } hunks rejected and saved, as one change.
    }
review-group-reject-unsaved = { $count ->
        [one] 1 hunk rejected; file has unsaved changes.
       *[other] { $count } hunks rejected as one change; file has unsaved changes.
    }

# Prompt labels for checkpoints/history (@ n/r/z) — PR 4b.
# history-delete-confirm-word is the word the prompt and the check in
# `App::confirm_delete_history` both resolve from, so they always
# agree (PR 7 review); "delete" is additionally always accepted, in
# any language, so a user on an already-English interface is never
# asked to type a word from another one.
prompt-checkpoint-name = Checkpoint name
prompt-restore-checkpoint = Restore checkpoint (name or id)
prompt-delete-history-confirm = Delete this project's entire history — type "{ $word }" to confirm
history-delete-confirm-word = delete
prompt-create-folder = { $folder } doesn't exist — create it and save? [y/N]

message-history-empty = No messages yet.

# Which-key hints, palette/command-line chrome and the file selector
# (ui.rs — PR 5). The "  »  " separator stays in Rust, not here: a
# trailing space inside a Fluent message is trimmed, and the cursor
# position after the prompt depends on its exact character count
# (`palette_prompt`/`file_selector_prompt`).
list-title-list-commands = commands
list-title-list-messages = messages
# The palette that only says what a command does (? Space).
palette-explain-prompt = explain a command
palette-empty = no command found
# The palette's sections: the commands used lately, then one per group
# of `crates/zigen/keymap/groups.toml`.
palette-group-recent = recent
palette-group-movement = movement
palette-group-editing = editing
palette-group-selections = selections
palette-group-windows = windows
palette-group-buffers = buffers and files
palette-group-history = history and review
palette-group-system = system
file-selector-prompt = files
file-selector-scanning = searching…
file-selector-empty = no file found

# The remaining prompt_label arms (ui.rs — PR 5); the rest already
# went through the catalog in PR 4b, above.
prompt-search = Search
prompt-goto-line = Go to line

# `ae history <subcommand>` (history_cli.rs — PR 6). "originals"/
# "last_saves" (the `source` placeable) are the on-disk folder names
# themselves, never translated, same reason event names like
# "SessionStart" below aren't either.
history-unknown-subcommand = ae history: unknown subcommand: { $name }
history-prune-usage = usage: ae history prune
history-prune-unknown-option = ae history prune: unknown option: { $name }
history-prune-running = another pruning of this history is running; nothing to do.
history-pruned-nothing = nothing to prune.
# One line, also in "* >": what was freed, then the rest if there is any.
history-pruned = history pruned: { $size } freed
history-pruned-checkpoints = { $count ->
        [one] 1 old checkpoint gone
       *[other] { $count } old checkpoints gone
    }
history-still-over-limit = still over { $limit }: only named checkpoints and those of open sessions are left
history-prune-keys-usage = usage: ae history prune-keys [--yes]
    ae history prune-keys --json
history-prune-keys-unknown-option = ae history prune-keys: unknown option: { $name }
history-prune-keys-json-only-lists = with --json, ae history prune-keys only lists: --yes has nothing to confirm
history-prune-reason-relative = relative
history-prune-reason-outside-root = outside the root
history-prune-keys-none-invalid = no invalid keys for this project ({ $root }) in originals/ or last_saves/.
history-prune-keys-invalid-header = invalid history keys for this project ({ $root }):
history-prune-keys-row =   [{ $source }] { $path } ({ $reason })
history-prune-keys-would-remove = { $count ->
        [one] 1 record would be removed from originals/ or last_saves/ — journal.jsonl and the stored objects stay intact; no edit is undone.
       *[other] { $count } records would be removed from originals/ or last_saves/ — journal.jsonl and the stored objects stay intact; no edit is undone.
    }
history-prune-keys-no-tty = no interactive terminal and no --yes: nothing removed.
history-prune-keys-confirm-prompt = remove these records? [y/N]
history-prune-keys-cancelled = cancelled — nothing removed.
history-prune-keys-removed = { $count ->
        [one] 1 record removed.
       *[other] { $count } records removed.
    }

# `ae --check-config` (main.rs — PR 6); the errors/warnings
# themselves already go through `ConfigError::catalog_key` via
# `config_render` (docs/decisions/0016-i18n.md §2) — these are just
# the surrounding chrome.
check-config-valid = Valid configuration.
config-invalid-using-default = Invalid configuration, using the default — { $details }
key-system-emergency = Emergency keys: enter writes, esc stops, p palette, > command line, ctrl+s saves, ctrl+q quits — the key system did not load: { $details }

# What the rename from "nas" moved or left behind (rename.rs,
# docs/decisions/0024-the-name.md) — each told once.
rename-moved = nas is now ae: moved { $old } to { $new }
rename-both-exist = Both { $old } and { $new } exist: using { $new }, the old one is untouched
rename-move-failed = Couldn't move { $old } to { $new }, it stays where it is: { $error }
rename-old-variable = { $old } is now { $new }; the old name still works for now

# `ae --permissions` (main.rs — PR 6). "write-file"/"shell"/
# "network", the policy fields themselves, stay untranslated — they're
# echoed in the same `key = value` syntax permissions.toml uses, meant
# to be read back into that file.
permissions-project-not-identified = couldn't identify the project (no $HOME set?)
permissions-file-path = Policy file: { $path }
permissions-file-created = Just created — everything denied until you allow something in it.
permissions-file-invalid = invalid file, everything denied until it's fixed: { $error }

# `ae hooks <subcommand>` (hooks_install.rs — PR 6). Event names
# (`SessionStart`/`PreToolUse`/`PostToolUse`, the `$name` placeable in
# the two `hooks-status-event-*` keys) are never translated, same as
# "originals"/"last_saves" above — they're the Claude Code hooks
# vocabulary itself, not interface chrome.
hooks-scope-personal = personal
hooks-scope-shared = shared
hooks-scope-user = user
hooks-unknown-subcommand = ae hooks: unknown subcommand: { $name }
hooks-usage = usage: ae hooks <install|uninstall|status> [--shared|--user] [--yes]
    ae hooks status --json
hooks-unknown-option = ae hooks: unknown option: { $name }
hooks-status-folder-from-variable = Claude Code's folder: { $path } (from { $variable })
hooks-status-folder-default = Claude Code's folder: { $path } ({ $variable } isn't set)
hooks-status-header = { $scope } ({ $path }):
hooks-status-pending = hook_pending/: { $count ->
        [0] no pending
        [one] 1 pending
       *[other] { $count } pending
    }
hooks-status-not-found =   doesn't exist
hooks-status-unexpected-structure =   unexpected structure (expected an object at the top)
hooks-status-invalid-json =   invalid JSON
hooks-status-no-ae-hooks =   no ae hooks
hooks-status-path-matches = matches
hooks-status-path-differs = differs from
hooks-status-binary-exists = exists
hooks-status-binary-not-found = not found
hooks-status-event-row =   { $name }: binary path { $path_status } the current one, binary { $binary_status }
hooks-status-event-missing =   { $name }: missing
hooks-status-event-outdated =   { $name }: outdated, still calls nas hook — run ae hooks install
hooks-invalid-json-untouched = { $path }: invalid JSON, file not touched — { $error }
hooks-error-hooks-not-object = "hooks" is not an object
hooks-error-event-not-array = "hooks.{ $event }" is not a list
hooks-error-group-not-object = an entry of "hooks.{ $event }" is not an object
hooks-error-group-hooks-not-array = "hooks" inside "hooks.{ $event }" is not a list
hooks-unexpected-top-level = { $path }: expected a JSON object at the top, file not touched
hooks-structural-error = { $path }: { $error }, file not touched
hooks-install-no-changes = already installed in { $path } — no changes.
hooks-uninstall-not-found = { $path } doesn't exist — nothing to remove.
hooks-uninstall-no-ae-hooks = no ae hooks in { $path } — nothing to remove.
hooks-written = written to { $path }.
hooks-diff-current = { $path } (current)
hooks-diff-proposed = { $path } (proposed)
hooks-no-tty = no interactive terminal and no --yes: nothing written to { $path }.
hooks-confirm-write-prompt = write to { $path }? [y/N]
hooks-cancelled = cancelled — nothing written.
hooks-gitignore-warning = warning: { $path } doesn't seem to be in this project's .gitignore — consider adding it, to avoid versioning a binary path specific to this machine.

# Search and replace (docs/decisions/0017-search-and-replace.md) —
# `ae_text::ReplaceError::catalog_key`. `$detail` is the regex
# parser's own short reason, in English, never translated.
replace-error-empty-pattern = nothing to search for
replace-error-invalid-regex = invalid regex: { $detail }
replace-error-unknown-group = the replacement uses group { $group }, which the pattern doesn't have

# The replace prompt (`Space r`, `>replace`) — docs/decisions/
# 0017-search-and-replace.md §1/§4. Option labels are short on purpose:
# they share one line with their keys.
replace-prompt-label = replace
replace-option-regex = regex
replace-option-case = case: { $mode }
replace-case-smart = smart
replace-case-sensitive = exact
replace-case-insensitive = ignore
replace-option-word = word
replace-option-in-selection = in selection
replace-option-in-selections = in { $count } selections
replace-option-next-field = replacement
replace-option-all = all
replace-option-step = one by one
replace-count = { $current } of { $total }
replace-count-capped = { $current } of { $total }+
replace-no-matches = no matches
replace-step-progress = { $accepted ->
        [0] none accepted
       *[other] { $accepted } accepted
    }, { $skipped ->
        [0] none skipped
       *[other] { $skipped } skipped
    }
replace-done = { $count ->
        [0] Nothing replaced.
        [one] Replaced 1 match.
       *[other] Replaced { $count } matches.
    }
replace-done-step = { $count ->
        [0] Nothing replaced ({ $total } skipped).
        [one] Replaced 1 of { $total } matches.
       *[other] Replaced { $count } of { $total } matches.
    }
replace-read-only = This buffer is read-only — nothing to replace here.
buffer-read-only = This buffer is read-only.
replace-sed-bad-delimiter = start with a delimiter, like /pattern/replacement/flags
replace-sed-unknown-flag = unknown flag "{ $flag }" — r regex, c exact case, i ignore case, w whole word
arg-name-expression = expression

# Start screen (docs/keys.md, "Start screen") — drawn over the empty
# buffer when ae opens with no file. The "type" lines read their keys
# from the keymap; only the words around them live here.
start-screen-title = ae
start-screen-version = version { $version }
start-screen-author = by 2gab
start-screen-license = ae is free software, GPL-3.0
start-screen-sponsor-heading = Sponsor ae development!
start-screen-type = type
start-screen-enter = <Enter>
start-screen-sponsor = to support ae
start-screen-open-file = to open a file
start-screen-palette = for all commands
start-screen-command-line = for the command line
start-screen-scratch = to try Ashilla
start-screen-split = to split the window
start-screen-review = to review AI changes
start-screen-quit = to quit
# The live line: every hunk is the agent's; only some are; none is known
# to be.
start-screen-pending = ● { $agent } · { $count ->
        [0] no hunks to review
        [one] 1 hunk to review
       *[other] { $count } hunks to review
    }
start-screen-pending-partly = ● { $count ->
        [one] 1 hunk to review
       *[other] { $count } hunks to review
    } · { $by_agent } by { $agent }
start-screen-pending-unknown = ● { $count ->
        [one] 1 hunk to review
       *[other] { $count } hunks to review
    }

# The `sponsor` command's read-only page.
sponsor-title = How to support ae
sponsor-intro = ae is free software, made in the open. Any of these helps:
sponsor-star = Star the repository: { $url }
sponsor-issues = Report problems and suggest ideas: { $url }/issues
sponsor-contribute = Contribute code: read CONTRIBUTING.md in the repository and open a pull request.
sponsor-coming-soon = Sponsorship is coming soon: { $url }

# What each key means on its own (crates/zigen/keymap/radicals.toml), for
# "? d -". The last five wrap a meaning: Shift, Alt and Ctrl are told by
# what they do to a key, and a verb and a unit wait for more keys.
radical-left = left
radical-right = right
radical-down = down
radical-up = up
radical-far-right = the end to the right
radical-word = word
radical-paragraph = paragraph
radical-hunk = changed hunk
radical-file = file
radical-line = line
radical-page = page
radical-all = all
radical-agent = agent
radical-number = that number
radical-delete = delete
radical-copy = copy
radical-cut = cut
radical-select = select
radical-paste = paste
radical-undo = undo
radical-repeat = repeat
radical-enter = go ahead
radical-shift-enter = go ahead, the other way
radical-next = next
radical-previous = previous
radical-find = find
radical-bring-back = bring back
radical-replace = replace
radical-close = close
radical-open = open
radical-save = save
radical-scratchpad = scratchpad
radical-into-scratchpad = into the scratchpad
radical-new = new
radical-end = erase for good
radical-buffer = buffer
radical-this = this one
radical-go = go to
radical-command = command
radical-split = split
radical-list = list
radical-windows = windows
radical-time = a point in time
radical-selections = selections
radical-not = not: the opposite of the action after it
radical-not-this = not this one: the others
radical-command-line = the command line
radical-evaluate = evaluate (a comma, as in Lisp's quasiquote)
radical-ask = ask
radical-equal = equal
radical-more = more
radical-less = less
radical-screen-down = a screen down
radical-screen-up = a screen up
radical-erase-before = erase the character before
radical-erase-after = erase the character after
radical-with-shift = { $meaning }, taken to the extreme
radical-with-alt = { $meaning } (Alt: from any mode)
radical-with-ctrl = { $meaning } (Ctrl: the editor itself)
radical-verb = { $meaning } (verb)
radical-unit = { $meaning } (unit)

# Help (docs/keys.md §5.16). An effect completes "effect: ...": what the
# command touches, as declared in crates/ae/src/command_effects.rs.
explain-nothing = nothing
explain-effect = effect: { $effect }
help-not-available = The keys in use have no manual.
effect-pure = changes no text and no file
effect-read-file = reads files
effect-write-buffer = changes the text, not the file
effect-write-history = writes to the project's history
effect-write-file = writes files
effect-shell = runs another program
effect-network = uses the network
# How the Delete key is called in a message.
key-delete = Delete

## The lists (crates/zigen/SPEC.md §5.15): what the last line of the
## box says each key does, and the dim text where the filter goes.
list-filter = type to filter
# In a list's title bar, while a filter hides some of its items.
list-count-filtered = { $shown } of { $total }
list-key-run = run
list-key-explain = explain
list-key-open = open
list-key-go = go
list-key-review = review
list-key-move = move
list-key-name = name
list-key-complete = complete
list-key-history = history
list-key-close-buffer = close buffer
list-key-scroll = scroll
list-key-close = close
list-key-compare = compare with now
list-key-restore = restore
## Beside a checkpoint in "* h": what its review would show.
review-preview-nothing = nothing changed since
review-preview-more = { $count ->
    [one] one more file
   *[other] { $count } more files
}
review-preview-hunk = { $file } · hunk { $number } of { $of }

# Notifications (docs/decisions/0026-placement-notifications-scratchpad.md
# §3). Under the last one, when more don't fit; $key opens the messages.
notice-more = +{ $count } more · { $key }
notice-none = No notifications to dismiss.
# do-not-disturb (alias dnd); $key opens the messages.
notice-quiet-on = Do not disturb is on. Messages go to { $key }.
notice-quiet-for = Do not disturb for { $time }. Messages go to { $key }.
notice-quiet-off = Do not disturb is off.
invalid-duration = Not a time: "{ $typed }". Type it like 30m, 90s or 1h30m.
# An agent's turn, as its hooks tell (app/agents.rs), under its name:
# "finished · ● 6 hunks", or the files when there is nothing to review.
agent-files-changed = { $count ->
    [one] 1 file changed
   *[other] { $count } files changed
}
agent-hunks = { $count ->
    [one] 1 hunk
   *[other] { $count } hunks
}
agent-finished = finished
agent-hunks-to-review = { $count ->
    [one] 1 hunk to review
   *[other] { $count } hunks to review
}
# It asks for permission, and the hook may say for which tool.
agent-asks = asks for permission
agent-asks-to-run = asks for permission to run { $tool }
agent-waiting = is waiting for you
agent-answer-there = answer in its own terminal
agent-answer-there-short = in its terminal
agent-terminal-unknown = ae doesn't know where that agent's terminal is.
agent-none-waits = No agent waits for you.
agent-stopped-on-error = stopped: { $error }
# Someone other than you interrupted it: a session of the agent, or a
# hook (also a plugin, a permission check or a service).
agent-stopped-by = was stopped by { $who }
agent-stopped-by-session = another session
agent-stopped-by-hook = a hook
hooks-newer-events = ae can tell when claude-code starts, finishes, stops or waits for you: run ae hooks install
# The kinds of error Claude Code tells (StopFailure's "error").
agent-error-rate-limit = rate limit
agent-error-authentication-failed = authentication failed
agent-error-oauth-org-not-allowed = organization not allowed
agent-error-account-on-hold = account on hold
agent-error-billing-error = billing error
agent-error-invalid-request = invalid request
agent-error-model-not-found = model not found
agent-error-server-error = server error
agent-error-max-output-tokens = output limit reached
agent-error-cloud-credential-error = cloud credential error
agent-error-unknown = unknown error

# The config screen, >config (docs/config.md, "The config screen").
config-group-editor = editor
config-group-screen = screen
config-group-agents = agents and notifications
config-group-keyboard = keyboard
## An option's name there: config-label-<option>.
config-label-tab-width = tab width
config-label-indent-with-spaces = spaces for tabs
config-label-wrap = line wrapping
config-label-line-numbers = line numbers
config-label-syntax = syntax colours
config-label-theme = theme
config-label-dim-inactive-windows = dim inactive windows
config-label-modeline-arrow = arrow in the modeline
config-label-spinner = agent's spinner
config-label-start-screen = start screen
config-label-scratch-at-start = *scratch* at startup
config-label-scratchpad-width = scratchpad width
config-label-scratchpad-height = scratchpad height
config-label-record-prompts = keep your requests
config-label-desktop-notifications = desktop notifications
config-label-notification-seconds = notification time
config-label-notification-allow = pass do not disturb
config-label-keyboard-layout = keyboard layout
config-label-language = language
## What a choice does, where its name doesn't tell:
## config-about-<option>-<value>.
config-about-keyboard-layout-qwerty = as the keys are printed
config-about-keyboard-layout-qwerty-abnt = shortcuts by their place on ABNT2
config-about-wrap-auto = in Markdown and text files
config-about-wrap-on = in every file
config-about-wrap-off = in none
config-about-desktop-notifications-auto = in Kitty
config-about-desktop-notifications-on = in every terminal
config-about-desktop-notifications-off = never
config-about-modeline-arrow-auto = in Kitty
config-about-modeline-arrow-on = the font must have it
config-about-modeline-arrow-off = straight blocks
config-about-language-en = English
config-about-language-pt-br = português do Brasil
config-value-yes = yes
config-value-no = no
config-value-none = none
config-value-system = the system's
config-current-value = current
config-from-you = yours :{ $line }
config-from-project = project :{ $line }
config-problem-note = ae goes on with the last config that worked; nothing is written until this is fixed
config-no-file = There is no config.toml to write to: ae runs without configuration.
config-file-has-changes = { $file } has changes that aren't saved: save it or reload it first.
config-undo-file-changed = config.toml was edited since; undo it there.
config-undone = back to { $name } = { $value }
config-by-screen-now = by the screen · now
config-by-screen = by the screen · { $ago }
config-project-file = this project's
config-project-wins = { $count ->
    [one] the project wins on this one
    [2] the project wins on these two
   *[other] the project wins on these { $count }
}
echo-open-line = opens line { $line }
echo-open-file = opens the file
list-key-choose = choose
list-key-write = write
list-key-mark = mark

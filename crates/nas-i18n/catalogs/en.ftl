# English catalog — the reference catalog (docs/decisions/0016-i18n.md).
# A key used anywhere in the workspace but missing here is a hard
# failure, checked by nas-i18n's own test suite (tests/
# catalog_keys_used.rs scans every `tr!(...)` call site); a key
# present here but missing from another catalog falls back to this
# file at runtime (`Catalog::get`).

window-split-review-refused = Can't split the review window.
window-close-only-window = Only one window — nothing to close.

# Command descriptions (docs/decisions/0016-i18n.md §2) — the short
# text the which-key hints and the command palette show for each
# name `nas-keys` knows about (`nas_keys::Keymap::describe`), keyed
# `command-desc-<name>`. The list of names itself (which keys exist
# here) comes from `nas-keys::all_command_names` and the prefix names
# declared in `crates/nas-keys/keymap/default.toml` — never from a
# user's `keymap.toml`, which stopped being able to override a
# description directly once this catalog took over (§2; a leftover
# `[commands]` table there is simply ignored, warned by
# `nas --check-config`).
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
command-desc-start-selection = mark selection
command-desc-select-all = select all
command-desc-paste = paste
command-desc-repeat = repeat the last command that changed the text
command-desc-search = search
command-desc-goto-line = go to a line
command-desc-enter-insert = enter insert mode
command-desc-enter-visual = enter visual mode
command-desc-enter-sequential = sequential mode
command-desc-open-command-palette = command palette
command-desc-open-command-line = command line
command-desc-delete = delete
command-desc-copy = copy
command-desc-cut = cut
command-desc-word = word
command-desc-paragraph = paragraph
command-desc-go = go to
command-desc-leader = leader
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
command-desc-switch-buffer = switch buffer
command-desc-close-buffer = close the current buffer
command-desc-reload-buffer = reload the buffer from disk
command-desc-tempo = time (checkpoints and history)
command-desc-checkpoint-new = new checkpoint
command-desc-checkpoint-list = list checkpoints
command-desc-checkpoint-diff = diff between checkpoints
command-desc-checkpoint-restore = restore checkpoint
command-desc-checkpoint-blame = authorship (file history)
command-desc-history-delete = delete project history
command-desc-message-history = message history
command-desc-review-open = review the most recent AI session
command-desc-review-open-picker = review — choose the checkpoint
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
command-desc-janela = window (split, close, resize)
command-desc-split-right = split beside
command-desc-split-below = split below
command-desc-close-window = close this window
command-desc-only-window = keep only this window
command-desc-equalize-windows = equalize window sizes
command-desc-grow-window = grow this window
command-desc-shrink-window = shrink this window
command-desc-focus-window-left = go to the window on the left
command-desc-focus-window-right = go to the window on the right
command-desc-focus-window-down = go to the window below
command-desc-focus-window-up = go to the window above

# nas-keys::KeymapError (docs/decisions/0016-i18n.md §2) — rendered by
# whichever call site needs to show one of these to a human (today,
# nas --check-config); KeymapError's own Display stays English-only,
# for logs and test assertions.
keymap-error-toml = malformed keymap: { $details }
keymap-error-invalid-key = invalid keymap key: { $key }
keymap-error-unknown-action = unknown keymap action: { $name }
keymap-error-unknown-object = unknown keymap object: { $name }
keymap-error-unknown-command = [aliases] points at a command that doesn't exist: { $name }
keymap-error-alias-shadows-command = [aliases] can't use { $name }: already the name of an existing command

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

# nas_config::ConfigErrorKind (docs/decisions/0016-i18n.md §2) — same
# rendering rule as KeymapError's own block, above: ConfigError's
# Display stays English-only; nas --check-config renders through
# these keys instead. config-error-suggestion is appended separately
# by the renderer when ConfigError::suggestion is set — it isn't a
# ConfigErrorKind variant, since any kind can carry one.
config-error-invalid-toml = invalid TOML: { $details }
config-error-unknown-key = unknown key: { $key }
config-error-project-only-option = option { $key } is only valid in the user configuration, not in the project
config-error-read-failed = couldn't read: { $details }
config-error-internal-merge-error = internal error combining the keymap: { $details }
config-error-commands-table-leftover = [commands] is no longer read from here — command descriptions now come from ~/.config/nas/i18n/<lang>.ftl (docs/decisions/0016-i18n.md)
config-error-renamed-action = old name { $old }, use { $new }
config-error-expected-table-at-root = expected a table at the root
config-error-unknown-theme-scope = unknown theme scope: { $scope } (see docs/decisions/0010-destaque-de-sintaxe.md)
config-error-expected-style-table = { $scope }: expected a style table (fg/bold/italic/underline)
config-error-unknown-style-field = { $scope }.{ $field }: unknown style field (use fg, bold, italic or underline)
config-error-expected-color-text = { $scope }.fg: expected a string
config-error-expected-style-bool = { $scope }.{ $field }: expected a boolean
config-error-invalid-hex-color = { $scope }.fg: expected a color in "#RRGGBB" format, got { $value }
config-error-reserved-color = theme scope { $scope } uses a color reserved for state (#{ $hex }) — see docs/decisions/0010-destaque-de-sintaxe.md §4
config-error-suggestion = (did you mean { $name }?)

# nas_config::OptionProblem — a config.toml option's own value
# problem; ConfigErrorKind::Option wraps one of these with the
# option's key, so every message below can use { $key } too.
config-error-expected-bool = { $key }: expected a boolean (true or false)
config-error-expected-int = { $key }: expected an integer
config-error-int-out-of-range = { $key }: expected a number between { $min } and { $max }, got { $value }
config-error-expected-string = { $key }: expected a string
config-error-unknown-keyboard-layout = { $key }: unknown keyboard layout { $value } — use "qwerty" or "qwerty-abnt"
config-error-unknown-wrap-value = { $key }: unknown value { $value } — use "auto", "on" or "off"
config-error-unknown-language = { $key }: unknown language { $value } — use { $supported }

# App's palette & direct command-line dispatch (docs/decisions/
# 0016-i18n.md §2) — PR 4a.
command-line-steel-not-implemented = evaluating expressions is coming with Steel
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
arg-kind-free-text = text
arg-kind-enum = one of these values

# ...and the argument's own display name, one per
# COMMAND_LINE_ARG_SPECS row.
arg-name-line = line
arg-name-name = name
arg-name-checkpoint = checkpoint
arg-name-pattern = pattern

# App's buffer/file lifecycle (open, close, save, reload, external
# changes, undo) — PR 4a.
buffer-no-file-given = No file given.
buffer-open-not-utf8 = '{ $path }' isn't valid UTF-8.
buffer-open-error = Error opening '{ $path }': { $error }
buffer-selector-no-file-found = No file found.
buffer-no-buffer-given = No buffer given.
buffer-not-found-for-query = No buffer found for "{ $query }".
buffer-close-unsaved-confirm = { $name } has unsaved changes — Ctrl+K again closes without saving.
buffer-quit-unsaved-confirm = Unsaved changes in: { $names } — Ctrl+Q again quits without saving, Ctrl+S saves the current buffer
buffer-read-only = Read-only buffer.
buffer-save-overwrite-confirm = { $name } changed on disk since the last read — Ctrl+S again overwrites, Ctrl+R reloads.
buffer-save-ok = Saved.
buffer-save-no-name = No file name; nothing to save.
buffer-save-error = Error saving: { $error }
buffer-reload-confirm = { $name } has unsaved changes — Ctrl+R again discards them and reloads.
buffer-reload-ok = Reloaded.
buffer-reload-already-synced = Already in sync with disk.
buffer-reload-error = Error reloading: { $error }
buffer-external-change-pending = { $file } changed on disk — Ctrl+R reloads
buffer-external-change-auto-reloaded = { $file } changed on disk and was reloaded automatically
buffer-external-change-reload-failed = { $file } changed on disk, but couldn't be reloaded: { $error }
buffer-undo-none = Nothing to undo.

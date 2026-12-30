# Output for programs: `--json`

Every ae command that prints state prints it as JSON too, with `--json`.
This page has the rules they all follow and the shape of each. The
examples here are what ae's tests compare its output with.

| Command | What it tells |
|---|---|
| `ae hooks status --json` | where ae's hooks are installed in Claude Code |
| `ae --check-config --json` | whether the configuration is valid, and what is wrong with it |
| `ae --permissions --json` | the project's permission policy |
| `ae history prune-keys --json` | the history's keys that aren't valid for the project; removes nothing |

The others have none, because they change something instead of telling
how it is, or already speak to a program: `ae hooks install`,
`ae hooks uninstall` and `ae history prune` refuse `--json`, and
`ae hook` and `ae --mcp` have protocols of their own.

## The rules

1. **It says what the text says.** Both are written from the same value
   in the code, so one can't change alone.
2. **One JSON object, alone on stdout**, and no text for a person, not
   even on stderr.
3. **`schema` is `1`.** It goes up when a program that reads the output
   would have to change.
4. **Names are stable.** Fields are in `snake_case` and states in
   `kebab-case`. A name that exists isn't renamed or removed, and doesn't
   change its meaning or type, without a new `schema`; a new one may
   appear, so a program ignores those it doesn't know.
5. **Always in English**, whatever the interface's language is. A
   `message` is for a person and may be reworded: a program reads the
   `kind` beside it.
6. **A field is always there.** One that doesn't apply is `null`, and a
   list with nothing in it is `[]`.
7. **A command that fails prints nothing on stdout**, a JSON object on
   stderr ([Errors](#errors)), and exits with a code that isn't zero.

Order and spacing aren't part of it. What the rename from nas moved, which
a command tells once on stderr, waits for the next one without `--json`.

## Errors

On stderr, when the command couldn't do what it was asked:

```json
{
  "schema": 1,
  "error": {
    "kind": "unknown-option",
    "message": "ae hooks: unknown option: --jsn"
  }
}
```

| `error.kind` | When |
|---|---|
| `missing-subcommand` | `ae hooks` or `ae history` with nothing after it |
| `unknown-subcommand` | one they don't have |
| `unknown-option` | an option the command doesn't take, or not with `--json` |
| `project-not-identified` | ae can't tell the project, or where its history is |
| `invalid-policy` | `permissions.toml` has an error: everything is denied until it's fixed |
| `io` | the system refused something: a file that can't be read, no `HOME` |

## ae hooks status --json

```json
{
  "schema": 1,
  "user_folder": { "path": "/home/you/.claude", "from": "default" },
  "files": [
    {
      "scope": "personal",
      "path": "/home/you/project/.claude/settings.local.json",
      "state": "installed",
      "error": null,
      "events": [
        {
          "name": "SessionStart",
          "state": "installed",
          "path_matches": true,
          "binary_exists": true
        },
        {
          "name": "Interrupt",
          "state": "missing",
          "path_matches": null,
          "binary_exists": null
        }
      ]
    },
    {
      "scope": "shared",
      "path": "/home/you/project/.claude/settings.json",
      "state": "invalid-json",
      "error": "expected `,` or `}` at line 4 column 3",
      "events": []
    },
    {
      "scope": "user",
      "path": "/home/you/.claude/settings.json",
      "state": "not-found",
      "error": null,
      "events": []
    }
  ],
  "pending": 0
}
```

| Field | What it is |
|---|---|
| `user_folder.path` | Claude Code's folder |
| `user_folder.from` | `CLAUDE_CONFIG_DIR`, or `default` if it isn't set |
| `files` | always three, in this order of `scope`: `personal`, `shared`, `user` |
| `files[].path` | the file, whether it exists or not |
| `files[].state` | `installed` (some of ae's hooks are there), `no-ae-hooks`, `not-found`, `invalid-json`, `unexpected-structure` |
| `files[].error` | with `invalid-json`, why it can't be read; otherwise `null` |
| `files[].events` | with `installed`, every event ae installs (the example has two); otherwise empty |
| `files[].events[].name` | the event, as Claude Code calls it |
| `files[].events[].state` | `installed`, `missing`, or `outdated` (it still calls `nas hook`) |
| `files[].events[].path_matches` | the hook calls the `ae` that is running; `null` unless `installed` |
| `files[].events[].binary_exists` | the binary the hook calls exists; `null` unless `installed` |
| `pending` | how many records a `PreToolUse` left with no `PostToolUse` |

## ae --check-config --json

A configuration with errors is an answer, not a failure of the command: it
is on stdout, with nothing on stderr. The exit code is the text's: zero
only when `valid` is `true`.

```json
{
  "schema": 1,
  "valid": false,
  "errors": [
    {
      "file": "/home/you/.config/ae/config.toml",
      "line": 3,
      "column": 1,
      "kind": "unknown-key",
      "message": "unknown key: tabwidth (did you mean tab_width?)",
      "suggestion": "tab_width"
    }
  ],
  "warnings": [
    {
      "file": "/home/you/.config/ae/i18n/en.ftl",
      "line": null,
      "column": null,
      "kind": "interface-catalog",
      "message": "not a valid catalog",
      "suggestion": null
    }
  ],
  "key_system_error": null
}
```

| Field | What it is |
|---|---|
| `valid` | ae would use this configuration; otherwise it opens with the defaults |
| `errors` | why it isn't valid; empty when it is |
| `warnings` | what is worth a look and changes nothing about `valid`; those of `config.toml`, `keymap.toml` and `theme.toml` are told only when it is valid |
| `errors[].file` | the file it is in |
| `errors[].line`, `errors[].column` | where, counted from 1; `null` when it isn't about one place |
| `errors[].kind` | what it is, from the list below |
| `errors[].message` | the same, for a person |
| `errors[].suggestion` | the name you may have meant, or `null` |
| `warnings[]` | the same fields as `errors[]` |
| `key_system_error` | why ae would run on its emergency keys, or `null` |

The kinds:

- of any file: `invalid-toml`, `missing-value`, `read-failed`,
  `expected-table-at-root`;
- of an option: `unknown-key`, `project-only-option`, `expected-bool`,
  `expected-int`, `int-out-of-range`, `expected-string`,
  `expected-string-list`, `unknown-keyboard-layout`,
  `unknown-wrap-value`, `unknown-language`, `unknown-theme`;
- of a `[[window_rule]]`: `window-rule-expected-tables`,
  `window-rule-unknown-field`, `window-rule-unknown-value`,
  `window-rule-buffer-name`, `window-rule-buffer-and-kind`,
  `window-rule-no-buffer-or-kind`, `window-rule-missing-open`,
  `window-rule-missing-edge`, `window-rule-unused-field`,
  `window-rule-review-in-scratchpad`, `window-rule-never-matches`;
- of `keymap.toml`: `keymap-toml`, `keymap-invalid-key`,
  `keymap-unknown-action`, `keymap-unknown-object`,
  `keymap-unknown-command`, `keymap-alias-shadows-command`,
  `keymap-prefix-loop`, `renamed-action`, `switch-buffer-now`,
  `commands-table-leftover`, `system-prefixes-table-leftover`,
  `resize-table-leftover`, `internal-merge-error`;
- of `theme.toml`: `unknown-theme-scope`, `expected-style-table`,
  `unknown-style-field`, `expected-color-text`, `expected-style-bool`,
  `invalid-hex-color`, `reserved-color`;
- of your interface catalog, only a warning: `interface-catalog`.

## ae --permissions --json

As without `--json`, the file is created, with everything denied, if it
isn't there.

```json
{
  "schema": 1,
  "path": "/home/you/.local/state/ae/history/3f2a/permissions.toml",
  "created": false,
  "policy": { "write_file": true, "shell": false, "network": false }
}
```

| Field | What it is |
|---|---|
| `path` | the project's `permissions.toml` |
| `created` | it wasn't there, and this command made it |
| `policy` | what the file allows, by effect: `true` is allowed |

## ae history prune-keys --json

Only the list: nothing is asked or removed, and it exits with zero whether
there are any or not. `--yes` is refused with it.

```json
{
  "schema": 1,
  "root": "/home/you/project",
  "invalid_keys": [
    {
      "source": "last_saves",
      "path": "/home/you/other/notes.md",
      "reason": "outside-root"
    },
    { "source": "originals", "path": "src/main.rs", "reason": "relative" }
  ]
}
```

| Field | What it is |
|---|---|
| `root` | the project's folder |
| `invalid_keys[].source` | the folder of the history the record is in: `originals` or `last_saves` |
| `invalid_keys[].path` | the key |
| `invalid_keys[].reason` | `relative`, or `outside-root` |

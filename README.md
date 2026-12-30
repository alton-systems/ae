# æ (pronounced *ash*) — Artificial Editing

*(formerly nas)*

ae is the editor where you can trust the AI's work, because you see,
understand and undo everything it does. In other editors the AI edits
files; in ae it works through the editor, with a contract, a
permission and an undo. The keys follow a system of radicals and
compounds of their own, called
[zigen](crates/zigen/README.md) and specified in [`crates/zigen/SPEC.md`](crates/zigen/SPEC.md).

## The four pillars

1. **Every command is a contract.** A name, typed arguments, a
   description and a declared effect (`pure`, `read-file`,
   `write-buffer`, `write-history`, `write-file`, …). Argument
   validation and the JSON Schema the AI receives come from it
   (`ae-commands`).
2. **Permission by effect.** What a command may do follows from its
   effect; anything that writes asks first, under a per-project policy
   (`ae --permissions`).
3. **Every change is reversible.** An authored history records who
   changed what (you or an agent), with named checkpoints and a review
   mode to accept or reject an agent's changes hunk by hunk.
4. **One editing language for people and AI.** Keys combine like
   words — a verb plus an object — so a sequence of commands reads as a
   sentence that can be shown before it runs.

## Status

- **Milestone 1 — a usable editor** with the modal key system: done.
- **Phase 2 — authored history**, journal and named checkpoints
  ([ADR 0005](docs/decisions/0005-historico-com-autoria.md)): done.
- **Phase 3 — "the AI works through ae"**
  ([ADR 0006](docs/decisions/0006-ia-trabalha-pelo-nas.md)): done. It
  ended where the ADR planned to decide, and the main integration
  became **observation**: `ae hook` records authorship and session
  checkpoints from Claude Code's hooks, without the agent changing
  tools ([ADR 0009](docs/decisions/0009-integracao-por-observacao.md),
  [`docs/observacao.md`](docs/observacao.md)). The MCP server
  (`ae --mcp`, [`docs/mcp.md`](docs/mcp.md)) remains, off by default.
- **Daily-use block** — done:
  - syntax highlighting with Tree-sitter ([ADR 0010](docs/decisions/0010-destaque-de-sintaxe.md))
  - soft wrap ([ADR 0011](docs/decisions/0011-quebra-de-linha.md))
  - a fuzzy file selector, a command palette and the `>` command line
    ([ADR 0013](docs/decisions/0013-linha-de-comando.md),
    [ADR 0014](docs/decisions/0014-linha-de-comando-direta.md))
  - windows managed in the i3 style ([ADR 0015](docs/decisions/0015-windows.md))
  - interface translations, English and Brazilian Portuguese
    ([ADR 0016](docs/decisions/0016-i18n.md))
  - search and replace with a live preview
    ([ADR 0017](docs/decisions/0017-search-and-replace.md))
  - multiple selections ([ADR 0018](docs/decisions/0018-multiple-selections.md))

An embedded Lisp for user scripting is postponed, not cancelled
([ADR 0006](docs/decisions/0006-ia-trabalha-pelo-nas.md)).

## Crates

```
crates/
  ae/              # the binary: ratatui/crossterm interface, event loop, ae hook
  ae-text/         # editor state: documents, cursors, transactions (on helix-core)
  ae-keys/         # the key machine: runs a key system, translates the keyboard layout
  ae-history/      # authored history, journal, checkpoints
  ae-commands/     # the typed command registry: name, arguments, effect
  ae-config/       # layered configuration: config.toml, keymap.toml, theme.toml
  ae-translations/ # interface catalogs (Project Fluent) and locale
  ae-mcp/          # the MCP adapter over ae-commands (ae --mcp)
  ae-syntax/       # Tree-sitter: syntax highlighting and symbols
  zigen/           # the default key system, a piece: keymap, palette groups, specification
docs/decisions/  # ADRs, one short note per important decision
```

Rules for people and agents working in this repository are in
[`CLAUDE.md`](CLAUDE.md).

## Install

Rust 1.96 or newer:

```sh
cargo install --path crates/ae --locked
```

This installs the `ae` binary.

## Usage

```sh
ae path/to/file.txt
```

While developing, without installing:

```sh
cargo run -p ae -- path/to/file.txt
```

Other entry points:

| Command | What it does |
|---|---|
| `ae hooks install` | registers `ae hook` in Claude Code's hooks ([`docs/observacao.md`](docs/observacao.md)) |
| `ae --check-config` | checks the configuration files and exits |
| `ae --no-config` | starts with the built-in defaults only |
| `ae --permissions` | shows (or creates) this project's permission policy |
| `ae hooks status --json` | where the hooks are installed, for a program; the other commands with `--json` are in [`docs/json.md`](docs/json.md) |
| `ae --mcp` | runs the MCP server over stdio ([`docs/mcp.md`](docs/mcp.md)) |

## Keys in short

Each key has one fixed meaning, and keys combine into commands: `d`
(delete) + `;` (right) deletes a character, `d w ;` the next word.
The full specification is [`crates/zigen/SPEC.md`](crates/zigen/SPEC.md).

| Class | How | Examples |
|---|---|---|
| Text | a bare key | `j` `;` `k` `l` move left, right, down, up; `d` `c` `x` delete, copy, cut an object; `s` selects; `y` pastes; `u` undoes, `! u` redoes; `Enter` enters Insert |
| Intensity | Shift | takes a key to the extreme: `J` `:` line start/end, `K` `L` file end/start; `W` is the paragraph unit; `U` undoes back to the last save |
| Line | prefix `-` | `- k` / `- l` move the line down / up, `- Enter` opens one below |
| Page | prefix `p`, `P` | `p k` / `p l` half a screen down / up, `P k` / `P l` a full one |
| Go to | prefix `g` | `g g` start of the file, `g -` a line |
| Leader | prefix `Space` | `Space f` search (then `Tab` / `Shift+Tab` through the matches), `Space r` search and replace |
| Ask | `?` | `? d -` explains the keys without running them, `? Space` tells what a command does, `? ?` or `F1` opens the manual |
| Lists | prefix `*` (`Alt+*` from Insert) | `* Space` every command, `* b` open buffers (`Delete` closes one), `* #` windows, `* @` checkpoints (`Enter` compares with now, `Alt+Enter` restores), `* >` messages, `* *` all the lists |
| Command line | `>` | a command typed in the echo area, e.g. `>replace /old/new/` |
| Cursors | prefix `\|` | `\| k` / `\| l` add a cursor below / above, `\| Tab` next occurrence, `\| a` every occurrence, `\| f` select matches |
| Split | prefix `/` | `/ ;` split right, `/ k` split below, `/ -` wrap long lines |
| Windows | prefix `#` (`Alt+#` from Insert) | `# 1`–`# 9` go to a window, `# Enter` zoom, `# q q` close this one, `# q !` close the others, `# +` / `# -` grow / shrink |
| Toggle | Alt | `Alt+Space` Insert ↔ Visual, `Alt+j` `;` `k` `l` move between windows, `Alt+b` previous buffer |
| System | Ctrl | `Ctrl+s` save (`Ctrl+Enter` too, where the terminal reports it), `Ctrl+o` open a file, `Ctrl+q` quit |
| Time | prefix `@` (`Alt+@` from Insert) | history and checkpoints: `@ n` new checkpoint, `@ h` review, `@ -` authorship |

Every key can be changed in `keymap.toml` ([`docs/config.md`](docs/config.md)).

### Keyboard layout

Keys are declared by their physical position on a US qwerty keyboard.
On another layout, set `AE_KEYBOARD_LAYOUT` so they stay in place:

```sh
export AE_KEYBOARD_LAYOUT=qwerty-abnt  # ABNT2: where qwerty has ';', ABNT2 has 'ç'
```

Unset or unknown, ae uses `qwerty`. Available: `qwerty`,
`qwerty-abnt`. The same setting exists as `keyboard_layout` in
`config.toml`.

### Language

The interface is in English or Brazilian Portuguese. ae picks the
`language` option in `config.toml` (`"en"` or `"pt-BR"`) if set;
otherwise the system locale, from `LC_ALL`, then `LC_MESSAGES`, then
`LANG`; otherwise English. See [`docs/config.md`](docs/config.md) and
[ADR 0016](docs/decisions/0016-i18n.md).

## Configuration

Everything works without a configuration file. Options, key bindings
and the theme live in `~/.config/ae/` (`config.toml`, `keymap.toml`,
`theme.toml`), with a restricted per-project `.ae/config.toml`; see
[`docs/config.md`](docs/config.md).

## Licence

GPL-3.0-or-later (see [`LICENSE`](LICENSE)). Ashilla, the Lisp of ae's
packages, is a project of its own, [alton-systems/ashilla](https://github.com/alton-systems/ashilla),
under MPL-2.0: any program may embed it, and changes to its own files
stay open ([ADR 0025](docs/decisions/0025-ashilla-for-the-light-tier.md)).
Permissive dependencies
(MIT, Apache-2.0, BSD, MPL-2.0) are compatible; anything that runs
inside the ae process must be GPL-compatible
([ADR 0012](docs/decisions/0012-licenca-gpl.md)). To contribute, see
[`CONTRIBUTING.md`](CONTRIBUTING.md) (DCO, no CLA).

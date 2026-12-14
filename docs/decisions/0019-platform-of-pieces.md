# 0019 — A platform of pieces

## Status

Proposed (2026-12-14). Four rules (§4) apply from now on and are also
in `CLAUDE.md`. Packages and `nas install` (§2, §3) are the direction,
not yet work: they arrive with Steel, in phase 6.

## Context

nas is the editor where you can trust the AI's work, because you see,
understand and undo everything it does. That promise rests on a few
things every change goes through: the text and its buffers, the
authored history, permission by effect, the typed command registry
(`nas-commands`, ADR 0006 §1) and the key machine (`nas-keys`, ADR
0003/0004). Everything else — syntax highlighting, windows, search and
replace, multiple selections, the review — was built inside the
editor, because there was nowhere else to put it.

The more features land in the core, the larger the surface that has
to be trusted, and the harder it is to say what a feature may do. If
features are pieces with declared effects, the promise covers them by
construction instead of by review.

## Decision

### 1. A minimal core, and pieces

The **core** is the table everything stands on:

- text and buffers (`nas-editor`);
- the authored history: journal, checkpoints, review (`nas-history`);
- permission by effect (`nas-commands` effects, the per-project
  policy);
- the command registry (`nas-commands`);
- the key machine (`nas-keys`).

Everything beyond it — official features included — is meant to
become a **package**:

- **light packages** in Steel, the embedded Scheme ADR 0006 postponed,
  running in the editor's process;
- **heavy packages** as a separate process that talks to nas over a
  protocol — for example airsteel's audio engine — so a crash or a
  slow loop never takes the editor with it.

When and in what order today's features move out is not decided
here. Until the package machinery exists, the rules in §4 keep new
features shaped so that the move can be mechanical.

### 2. Invisible by construction

A package gets **only the primitives of the effects it declares**
(`pure`, `read-file`, `write-buffer`, `write-history`, `write-file`,
`shell`, `network`). A package that declares no `network` effect has
no way to open a socket, not a promise not to; the same for files and
processes. Effects that need approval go through the same policy the
AI's tools already do (ADR 0006 §5).

**nas sends nothing out by default**: no telemetry, no update check,
no remote call that the user didn't ask for through a package with
the `network` effect.

### 3. `nas install` (with Steel, phase 6)

A future `nas install`, for **nas packages only** — not a general
package manager:

- installs from a git repository;
- **shows the effects a package declares before installing it**, and
  asks;
- each package has a **manifest** (name, version, effects, licence,
  entry point); installs are pinned in a **lockfile** with content
  **hashes**, so the same lockfile installs the same bytes;
- **clean removal**: uninstalling leaves nothing behind but the
  package's own data, if the user keeps it;
- packages must be **GPL-compatible** (ADR 0012): anything that runs
  inside the nas process is under the same licence terms as nas, and
  a separate-process package is held to the same rule so the
  ecosystem stays free.

It arrives with Steel in phase 6; nothing in this ADR asks for it
earlier.

### 4. The rules that apply from now on

These shape every new feature today, before any package machinery
exists:

1. **Every new feature goes through the command registry**, with a
   contract (name, typed arguments, description) and a declared
   effect.
2. **Features talk through commands and events, not by calling each
   other's code.** One feature may run another's command or react to
   an event; it does not reach into its modules.
3. **Keys, themes and strings stay data**: keymaps in TOML, themes in
   `theme.toml`, user-facing text in the Fluent catalogs — never
   hard-coded in a feature.
4. **Nothing touches the network without the `network` effect.**

## Consequences

- New features cost a little more up front: a command with an effect
  and, where features meet, an event instead of a direct call.
- The core can be audited as one small piece, and what a feature may
  do is written down in its effects rather than inferred from its code.
- Today's in-tree features do not follow rule 2 everywhere yet; this
  ADR doesn't schedule rewriting them.
- An event mechanism between features does not exist yet beyond the
  agent hooks (ADR 0009); the first feature that needs one defines it,
  in its own ADR.

## Related decisions (added 2026-12-14)

- docs/decisions/0020-reader.md — PDF rendering as a heavy piece: a separate helper process (§3), which also keeps MuPDF's AGPL out of the nas binary.

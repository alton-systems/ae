# 0022 — Working modes with AI

## Status

Proposed (2026-12-14). The decisions below were made by Gabriel; this
ADR records them before any code. Nothing is implemented yet.

## Context

nas observes an agent's work (ADR 0009) and lets the user review it
(ADR 0008): the agent edits, the user sees, accepts, rejects or undoes
every change. That fits delivering work — "write this feature". It
doesn't fit learning or thinking through a problem together, where the
point is that the user writes the code and the agent helps them do it,
not does it for them.

Today the only way to keep an agent from editing is to tell it so in
the prompt and hope it listens. nas already has what it takes to make
that a rule instead: permission by effect (ADR 0006 §5) for the tools
nas offers, and Claude Code hooks it is already installed in (ADR 0009
§5) for the tools the agent brings.

## Decision

### 1. Three modes: who types, what the AI may do

| Mode | Who types | What the AI may do |
|---|---|---|
| **manual** | the user, everything | read, explain, ask questions, point out mistakes. Never give the solution, never write code for the user, never edit files. |
| **pair** | the user | suggest concrete changes as **short snippets** for the user to type, explaining why each one. Never edit files. |
| **deliver** | the AI | edit freely; the user reviews afterwards (ADR 0008). |

**deliver is the default** — it is how nas works today, so nothing
changes for anyone who never picks a mode.

### 2. Enforced, not requested

The mode is enforced in two places, so it holds whichever way the
agent edits:

- **Permission by effect** (ADR 0006 §5): in manual and pair, nas's
  own tools (`nas-mcp`) refuse the editing effects (`write-buffer`,
  `write-file`) to an agent, whatever the project policy says.
- **Claude Code hooks** (ADR 0009 §5), which nas already installs
  (`nas hooks install`):
  - **deny edits** — in manual and pair, `PreToolUse` on the file
    tools (`Edit`, `Write`, `MultiEdit`, `NotebookEdit`) answers with
    a deny decision and a reason that names the mode, so the agent
    sees why and the user sees it in Claude Code;
  - **add context** — at the start of a session and with each prompt,
    the hook adds the mode's instructions to the agent's context:
    - manual: the **tutor** context — explain, ask questions, point
      out mistakes, never give the solution or write code for the
      user;
    - pair: suggest concrete changes as short snippets for the user to
      type themselves, explain why each one, never edit files;
    - deliver: no extra context.

Adding context to every prompt, not only at session start, means a
mode switched in the middle of a session takes effect on the next
prompt.

**Modes are a learning discipline, not a security boundary.** They
keep the agent to its role for someone who wants to learn or think by
typing; they are not a sandbox against an agent determined to edit.
Where enforcing a mode would mean nas blocking an agent without being
sure, nas allows, and makes it visible instead (§3, §4):

- **The mode can't be read** (no history, a locked or corrupt state
  file): the hook **allows the edit**, keeping ADR 0009 §5's promise
  that nas is never why an agent can't edit. The status line shows a
  warning, and the review marks every such edit **"mode unknown"**.
- **Edits through the shell** (`Bash`: `sed -i`, a redirect, `tee`)
  don't go through the file tools the deny covers. Observation still
  catches them after the fact (ADR 0009), and the review marks them
  **"out of mode"** when they happened in manual or pair. In manual,
  the hook may also deny obvious write commands (`sed -i`, output
  redirects, `tee`) as a best effort — a pattern check on the command,
  never a guarantee.

### 3. Authorship shows the mode at work

Every journal entry records the mode that was active when it was made
(ADR 0005 §1), next to its author. Blame and review can then say not
only who wrote a line, but how: typed by the user in manual or pair, or
delivered by the agent. Two marks flag what the mode didn't hold
(§2): **"mode unknown"** and **"out of mode"**.

### 4. A status-line indicator

The status line shows the current mode, so it's never a hidden state,
and a warning when the mode can't be read (§2).
Its exact form (a word, a letter like the modal state's `[V]`) and
whether deliver, the default, is shown at all are decided with the
implementation; the text goes through the catalog.

### 5. Per-folder mode, later

A first version has one mode per project. A mode per folder (manual
in `exercises/`, deliver everywhere else) comes later.

## Open questions

- **Where the mode is kept and how it's switched**: a per-project
  state file next to the history, a command (palette and `>`), and
  whether it gets a key.
- **Which shell commands count as "obvious writes"** for manual's
  best-effort deny (§2), and whether pair gets the same check.
- **Other agents**: only Claude Code has hooks wired today (ADR 0009
  §5).

## Consequences

- `nas hook` stops being purely an observer: in manual and pair it
  answers `PreToolUse` with a decision and adds context, so it writes
  to its output — a change to ADR 0009 §5's "only observes" shape,
  limited to these modes.
- The journal format gains a mode field; older entries have none and
  read as deliver.
- The same history can show a project's learning work apart from its
  delivered work.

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

### 3. Authorship shows the mode at work

Every journal entry records the mode that was active when it was made
(ADR 0005 §1), next to its author. Blame and review can then say not
only who wrote a line, but how: typed by the user in manual or pair, or
delivered by the agent.

### 4. A status-line indicator

The status line shows the current mode, so it's never a hidden state.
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
- **Fail open or closed.** ADR 0009 §5 has `nas hook` fail open: nas
  must never be why an agent can't edit. In manual and pair, denying
  is the point; if the hook can't read the mode (no history, a locked
  file), it must pick one. Failing open keeps ADR 0009's promise;
  failing closed keeps this ADR's. To decide with the implementation.
- **Edits through the shell.** A deny on the file tools doesn't stop
  an agent from editing with `Bash` (`sed -i`, a redirect). Observation
  still records those edits (ADR 0009); whether manual and pair also
  restrict `Bash`, and how, is open.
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

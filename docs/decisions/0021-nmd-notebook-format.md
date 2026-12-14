# 0021 — `nmd`, the notebook format

## Status

Proposed (2026-12-14). The decisions below were made by Gabriel; this
ADR records them before any code. Nothing is implemented yet.

## Context

Much of what gets written in nas is more than prose: notes with tasks
and dates, mathematics, code that is run and whose output matters,
results that need to be traced back to what produced them. Markdown
carries the prose well but has no agreed way to say "this is a task
due on a date", "this block is a theorem and this one its proof", or
"this output came from running that block, at that time".

Notebook formats that do carry this (Jupyter's JSON, for one) stop
being readable text, which nas — an editor whose history, review and
authorship work on text — depends on.

Djot, John MacFarlane's light markup language, keeps Markdown's
reading experience but has what Markdown lacks for this: a regular
grammar, and attributes on any element (`{.class #id key=value}`).

## Decision

### 1. `nmd`: a nas format on top of Djot, with a typed model underneath

`nmd` is nas's notebook format: **Djot syntax**, plus a **typed
document model** that nas builds from it. The file stays plain text,
readable and diffable; the model is what nas works with.

The model is made of typed nodes, each with **attributes** and a
stable **id**:

- **blocks** — paragraphs, headings, lists, quotes, as in Djot;
- **tasks** — with state and, optionally, dates;
- **dates** — typed values, not just text;
- **formulas** — mathematics (§4);
- **code** — blocks that can run (§5);
- **results** — the output of a code block, with its provenance;
- **theorems** and **proofs**.

Ids let other things point at a node and survive edits around it: a
result points at the code that produced it, a proof at its theorem, a
note or a review comment at a block.

### 2. The attribute vocabulary

Typed nodes are written with Djot attributes. The vocabulary:

| Attribute | Marks |
|---|---|
| `{.task}` | a task (state, dates) |
| `{.run}` | a code block that runs (§5) |
| `{.result}` | the output of a `{.run}` block, with provenance (§5) |
| `{.theorem}` | a statement |
| `{.proof}` | its proof |
| `{.lean}` | a block of Lean, checked by Lean (§4) |

Anything else is plain Djot and passes through untouched.

### 3. Reads and exports Markdown

nas **reads Markdown** into the model (what Markdown can express maps
onto the corresponding blocks) and **exports Markdown** from it, so an
`nmd` notebook can be shared with tools that only know Markdown. What
Markdown can't express — typed attributes, results' provenance — is
lost or downgraded on export; how exactly is decided with the
exporter.

### 4. Mathematics in three levels

1. **Markup** — the formula as written in the text (Djot's inline and
   display math).
2. **Notation** — how it looks, typeset with **Typst**.
3. **Meaning** — what it says, checked by **Lean**: a `{.lean}` block
   (linked to a `{.theorem}`/`{.proof}` by id) is sent to Lean, and
   a statement that Lean accepts carries a **"verified by Lean"
   mark**.

Each level is optional and builds on the one before: most formulas
only ever need the first two.

### 5. Code blocks that run, with provenance

A `{.run}` block can be run from nas. Its output becomes a
`{.result}` block linked to it by id, carrying **provenance**: what
ran (the block's content hash), with what (the interpreter or
command), when, and by whom (person or agent, as ADR 0005's
authorship and ADR 0009's evidence).

Running is a command with the `shell` effect, so it goes through
permission by effect like everything else (ADR 0006 §5): an agent
can't run a block nas's policy doesn't let it run.

## Open questions

- The file extension (`.nmd` is the working name).
- The exact syntax of task state and dates inside `{.task}`.
- How results are stored when large or binary (inline, or a file
  beside the notebook referenced by hash).
- How Typst and Lean are reached: libraries, or separate processes
  (Lean certainly is one), and whether rendered notation is shown in
  the terminal (needs terminal graphics, as in ADR 0020) or only on
  export.
- The Djot parser: jotdown (Rust) is the obvious candidate.

## Consequences

- Notebooks stay text: the journal, checkpoints, review and authorship
  work on them unchanged.
- nas carries a document model beside its plain-text buffers, and the
  two must stay in step as the text is edited.
- Typst and Lean become optional dependencies, needed only by the
  levels that use them.
- Syntax highlighting gets an `nmd` grammar (ADR 0010 §7).

## Out of scope

- A graphical notebook view; `nmd` is edited as text in nas.
- Running code in other people's notebooks without permission —
  covered by §5's effect.

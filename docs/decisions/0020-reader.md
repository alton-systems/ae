# 0020 — Reader (`nas-leitor`)

## Status

Proposed (2026-12-14). The decisions below were made by Gabriel; this
ADR records them before any code. Nothing is implemented yet.

## Context

nas is where text is written and reviewed; much of what feeds that
writing is read elsewhere — books, papers, specifications. Reading
them inside nas lets the same tools reach them: search, the command
palette, windows side by side with the text being written, and notes
that stay next to the source they're about.

Two formats cover most of it, and they are opposite in nature:

- **EPUB** is structured text: a zip of XHTML documents, with a
  package file (OPF) that lists them in reading order (the spine) and
  a navigation document for the table of contents. Its content is
  text first; how it looks is up to the reader.
- **PDF** is drawn pages: glyphs placed at positions, with no
  guarantee of reading order, paragraphs or even a text layer. Its
  content is how it looks; the text is a by-product.

A reader that treats both the same — converting everything to one
intermediate text format — loses what each format is good at: the
structure of an EPUB, or the layout of a PDF (formulas, tables,
figures, two-column papers).

## Decision

### 1. A piece of its own: `nas-leitor`

The reader is a separate crate, `nas-leitor`, not part of the editing
core. It opens a book or document as a read-only special buffer
(`*name*`, docs/keys.md §5.8), shown in a window like any other
buffer, next to the text being written. It never edits the file it
reads.

### 2. EPUB: read directly by its structure, no pandoc

`nas-leitor` reads the EPUB itself: the OPF package for the spine
(reading order) and metadata, the navigation document (or the EPUB 2
NCX) for the table of contents, and each XHTML content document,
turned into nas's own text with its structure kept — headings,
paragraphs, lists, emphasis, links, footnotes.

No pandoc, and no conversion step through another program. Pandoc is
a large external dependency for what is, in an EPUB, already
structured text; converting through Markdown would also flatten what
the reader needs to keep (the spine, anchors that links and notes
point at).

### 3. PDF: drawn pages via MuPDF, text underneath only for search and notes

A PDF is shown **as its pages, drawn** — the way it was laid out —
rendered with MuPDF, not reflowed into text. Reflowing a PDF breaks
formulas, tables, columns and figures, which are often why a PDF is
being read at all.

The text MuPDF extracts from each page is kept **underneath** the
drawn page, never shown in its place. It is used only for:

- **search** — a match is highlighted on the drawn page, at the
  position the text came from;
- **notes** — a note anchors to a text range on a page (§4).

**hayro**, a PDF renderer written in Rust, is the alternative if
MuPDF doesn't work out (licence, packaging, or the cost of a C
dependency). The rendering and text-extraction calls stay behind
`nas-leitor`'s own types, so the engine can change without touching
the rest of nas — the same isolation ADR 0001 asks of helix.

**Rendering runs in a separate helper process**, a "heavy" piece in
the sense of docs/decisions/0019-platform-of-pieces.md §1: a crash or
a slow page in the renderer never takes the editor with it.

**MuPDF lives only in that helper process, never linked into the nas
binary.** MuPDF is released under the AGPL-3.0 (or a commercial
licence). GPL-3.0 allows combining with AGPL-3.0 (ADR 0012), but the
combination then carries AGPL §13: whoever lets users interact with
it over a network must offer them its source. That would bind nas
itself the day it runs as a networked service (NAS Live). Kept in its
own process, MuPDF binds only the helper, not nas. If hayro (with a
permissive licence) turns out good enough, it removes the question
altogether and is preferred. Which one, and whether the process
boundary is clean enough for the AGPL, is checked before
implementing; `deny.toml` stays unchanged until then.

### 4. Notes in a separate layer

Notes never go into the book: the file stays exactly as it was. They
live in a layer of their own, stored by nas, anchored to a position
in the book:

- in an EPUB, a spine item and a position in its text;
- in a PDF, a page and a range of the extracted text (or a point on
  the page, where there is no text).

The anchor carries the book's content hash, so a note knows which
edition of the file it was written against. Notes are one of the
layers ADR 0023 §5 draws with a shared presentation.

### 5. OCR is out of the first scope

A scanned PDF with no text layer is shown as drawn pages, like any
other; search finds nothing in it and notes anchor to a point on the
page rather than to text. Recognizing text in images (OCR) is left
for later, in its own ADR if it comes.

## Open questions

- **How pages reach the terminal.** Drawn pages need a terminal
  graphics protocol (the Kitty graphics protocol, sixel, or similar).
  What nas shows where none is available — the extracted text, a
  message, or nothing — is not decided.
- **Where notes are stored** — per project, next to the history
  (ADR 0005 §5), or per user, so a book's notes follow it across
  projects.
- **MuPDF or hayro** (§3): to be checked before implementing — hayro's
  rendering quality, and, for MuPDF, that the helper process keeps
  the AGPL out of nas.
- **Crates for EPUB** (zip, XML/XHTML parsing) are chosen in the
  implementing PR.

## Consequences

- Reading becomes part of the workspace: a book beside the text, with
  search and notes, without leaving nas.
- Two rendering paths to maintain — text for EPUB, drawn pages for
  PDF — instead of one lossy conversion.
- The PDF path brings a helper process (with MuPDF, a native
  dependency) and a terminal-graphics requirement that the rest of nas
  doesn't have.
- Notes need a storage format and anchors that survive re-reading,
  defined with the first implementation.

## Out of scope

- Editing EPUB or PDF files.
- OCR (§5).
- Other formats (DjVu, CBZ, MOBI): MuPDF reads some of them, but
  supporting them is not decided here.

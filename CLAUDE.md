# CLAUDE.md — ae

Instruções para agentes (humanos ou IA) trabalhando neste repositório.

## O que é o ae

ae (pronounced "ash"), "Artificial Editing". The name is written "ae",
plain ASCII and always lowercase, even at the start of a sentence; the
ligature "æ" is only the mark, for the README header and the logo
(`docs/decisions/0024-the-name.md`). It was called nas until
2026-12-15, and the older ADRs still say so.

Editor de texto de terminal em que a IA é um usuário de primeira classe: ela
entende, usa e reescreve o próprio editor, com cada mudança tipada, permitida
e reversível. Ver `README.md` para os quatro pilares e o roadmap completo.

**Marco atual: "observação de agentes"
(`docs/decisions/0009-integracao-por-observacao.md`).** A fase 3 — "a IA
trabalha pelo ae" (`docs/decisions/0006-ia-trabalha-pelo-nas.md`), etapas
3a-3f — terminou no ponto de decisão que a própria ADR 0006 §7 previa: o
benchmark comparativo não justificou o `ae-mcp` como caminho obrigatório de
edição da IA (ADR 0009, "Contexto"). A ADR 0009 pivota a integração
principal pra **observação**: `ae hook` (`ae`, mais
`ae_history::Evidence`/`hook_pending` em `ae-history`) registra autoria,
checkpoint de sessão e alimenta a revisão a partir dos hooks do Claude Code,
sem exigir que o agente troque de ferramenta — ver `docs/observacao.md`. O
`ae-mcp` continua existindo, desligado por padrão, como capacidade opcional
(ADR 0009 §3); não é trabalho perdido, mas deixa de ser o que este projeto
investe em melhorar a seguir. Marco 1 (editor básico + modal do ae-keys) e
fase 2 (histórico com autoria, `docs/decisions/0005`) continuam prontos. Não
adiante trabalho de Lisp embutido ou ACP (ambos adiados, não cancelados,
pela ADR 0006, revisão da própria urgência deles na ADR 0009) a menos que
uma ADR própria decida o contrário.

## Decisões fixas (não reabrir sem discutir)

- **Linguagem:** Rust, edition 2024, definida uma vez em
  `[workspace.package]` no `Cargo.toml` raiz e herdada nas crates
  (`edition.workspace = true`, `rust-version.workspace = true`).
- **helix-core/helix-lsp/helix-loader como dependências git, fixadas numa tag
  de release** (atualmente `25.07.1`). Nunca usar `helix-term` ou
  `helix-view`. Isolar o uso dessas crates atrás dos nossos módulos — a API
  delas não é estável. Ver `docs/decisions/0001-helix-como-biblioteca.md`.
  `helix-stdx` (same tag) is also a direct dependency, only inside
  `ae-text`: it carries `regex-cursor`, the regex engine that matches
  straight over the rope, used by search and replace
  (`docs/decisions/0017-search-and-replace.md` §9).
- **Terminal:** `ratatui` + `crossterm`, com o protocolo de teclado do Kitty
  quando disponível e fallback quando não.
- **Assíncrono:** `tokio`. **Logs:** `tracing`, só em arquivo, nunca na tela
  do TUI. **Testes:** `cargo test` + `insta` para snapshots de tela.
- **Licença:** GPL-3.0-or-later no projeto inteiro. Dependências
  permissivas (MIT, Apache-2.0, BSD, MPL-2.0) são compatíveis;
  qualquer pacote que rode dentro do processo do ae precisa ser
  GPL-compatível — `cargo deny check licenses` (CI) falha se entrar
  uma dependência fora da lista permitida em `deny.toml`. Ver
  `docs/decisions/0012-licenca-gpl.md` (substitui a 0002) e
  `CONTRIBUTING.md` (DCO, sem CLA). CI checks what each crate declares
  (`.github/scripts/check-spdx.py`). Ashilla is MPL-2.0, in a repository
  of its own: never copy ae's code into it.
- **The key system is `zigen` (`crates/zigen`), a piece: data, no key
  logic.** The specification is `crates/zigen/SPEC.md` (roots and
  compounds, the rules, the whole table, what is missing), and
  `docs/keys.md` only points to it. The keymap is
  `crates/zigen/keymap/default.toml`, the palette's groups
  `crates/zigen/keymap/groups.toml`, what each key means on its own
  `crates/zigen/keymap/radicals.toml`. Read the specification before
  touching any of it, and change it first. The Emacs package
  [nas-keys](https://github.com/2gab/nas-keys) follows it, not the
  other way around (`docs/decisions/0004-especificacao-de-teclas-no-nas.md`).
- **`ae-keys` is only the key machine.** It takes a key system as input
  (`KeySystem::load`) and must work with any: shortcuts, states,
  prefixes, verbs, units and objects are declarative data, never
  spread through the Rust code, and `machine.rs` holds only generic
  logic, never a specific key. The one keymap it owns is
  `crates/ae-keys/keymap/emergency.toml`, used only when the key system
  fails to load (`docs/decisions/0019-platform-of-pieces.md`, amendment
  2026-12-16). See also `docs/decisions/0003-nas-keys-como-keymap.md`.
- **The light tier's language is Ashilla**
  (`docs/decisions/0025-ashilla-for-the-light-tier.md`): ae's own small
  Lisp VM, in safe Rust, with source files ending in `.ashl`. ae's own
  packages may run in-process; third-party packages go to the heavy
  tier until the ADR's decision 8 is met. The language and its VM
  live in [alton-systems/ashilla](https://github.com/alton-systems/ashilla)
  (std only, `#![forbid(unsafe_code)]`), a git dependency pinned to a
  commit; `docs/ashilla.md` describes ae as its host. **A change to the
  language lands there first, with its tests; then a PR here moves the
  `rev`.** To work on both at once, a local `[patch]` that is never
  committed (`CONTRIBUTING.md`, "Changing Ashilla"). Before writing
  `.ashl`, read that repository's `skills/ashilla/SKILL.md`. ae embeds it
  through `crates/ae/src/ashilla_host.rs`, the one place Ashilla meets
  ae's buffers, files and permissions; the `>(` line
  and `,` (in `.ashl` buffers and `*scratch*`) evaluate in your
  session's engine, and `init.ashl` (your commands, loaded on first
  need) runs in an engine of its own. Official packages ship in
  `crates/ae/packages/<name>/` (Ashilla source and a `package.toml`
  manifest) and load on first use; the first is `lines`
  (`move-line-down`/`move-line-up`). **Ashilla never depends on ae**: the
  editor's buffers, history and permissions come in through the host.
  Its own CI refuses any dependency.
- **The time is read in one place, `ae_history::clock`** (`now`,
  `system_now`, `now_unix`), so a test can set it (`SetClock`).
  `clippy.toml` refuses `Instant::now` and `SystemTime::now` anywhere
  else.
- **The fuzzer (`docs/fuzzing.md`)** runs the whole App at random and
  checks named invariants after every step; `cargo test` does a short
  pass and replays `crates/ae/src/app/fuzz/regressions/`. A bug it finds
  is committed with its regression file. Whatever gives ae something new
  to be in or to react to goes into its actions and invariants in the
  same pull request: a kind of input, a place for windows, a mode, an
  agent event, a list, a kind of notification, or any other new state.
- **Nothing visible comes from a `HashMap`'s order**, nor a `HashSet`'s:
  not the screen, the echo line, `*messages*`, a list, which of several
  errors is told, nor a file ae writes. Sort before showing, or use a
  `BTreeMap`; a `HashMap` is for looking up, counting and adding. The
  fuzzer's `same-run-twice` catches some of it, not all: give the order a
  test of its own.
- **Colours follow fossa, the family's design system**
  (`docs/decisions/0027-fossa.md`; the reference is `docs/fossa.md`).
  The roles are fixed and a theme changes only their values: a new
  colour in the interface is a `ui.*` scope with a role, never a value
  in the drawing code. Shape says the state, colour says who; `●` always
  means "to review", in its author's colour. It is adopted in stages
  (§5), each designed and approved before it's built.
- **What you ask an agent never leaves the machine.** `prompts.jsonl`
  (`ae_history::prompts`) is read by nothing that writes for someone
  else: no git note, no export
  (`docs/decisions/0009-integracao-por-observacao.md`, amendment of
  2026-12-25).
- **An option of `config.toml` is declared once**, in
  `crates/ae-config/src/spec.rs`, with its group and what it takes: that
  puts it on the config screen (`>config`, docs/config.md), which needs its
  `config-label-…` in both catalogs.
- **The modeline and the echo line don't repeat what their buffer shows.**
  A buffer declares it (`Segment`, `crates/ae/src/app.rs`; docs/fossa.md).
- **Output for programs is `--json`, with one set of rules**
  (`docs/json.md`, which has every shape): the same content as the text,
  written from the same value, with `"schema": 1`, stable names, always
  in English, and errors as JSON on stderr. A command that prints state
  has one, and a test compares it with its example there.
- **`git` is run in one place, `crates/ae/src/last_commit.rs`**: only to
  read, never the network, on a thread for the margin
  (`docs/decisions/0027-fossa.md`, amendment of 2026-12-24).
- **`tmux`, `kitty` and `i3-msg` are run in one place,
  `crates/ae/src/agent_terminal.rs`**: only to focus an agent's terminal
  (`@ a`), on a thread, with a timeout, never through a shell. Tests and
  the fuzzer use a fake (`docs/decisions/0009-integracao-por-observacao.md`,
  amendment of 2026-12-26 on the agent's terminal).
- **Names (`docs/decisions/0024-the-name.md`):** a piece is named for
  what it does, or has a proper name of its own; it never carries the
  editor's name. The `ae-` prefix on a crate means "internal part of
  the core", nothing else — `ae-syntax` and `ae-mcp` lose it when they
  become pieces. Every crate is `publish = false` for now.

## Estrutura do workspace

```
crates/
  ae/              # binário: interface ratatui/crossterm, loop de eventos; ae hook (ADR 0009 §5)
  ae-text/         # estado do editor: documentos, cursores, transações (usa helix-core)
  ae-keys/         # the key machine: runs a key system, translates the layout; emergency keys
  ae-history/      # histórico com autoria, journal, checkpoints (ADR 0005); nível de evidência (ADR 0009 §4)
  ae-commands/     # registro de comandos tipados — nome, args, efeito (ADR 0006 §1)
  ae-config/       # configuração em camadas: config.toml, keymap.toml (ADR 0007)
  ae-translations/ # catálogos de interface (Project Fluent), locale (ADR 0016)
  ae-mcp/          # adaptador MCP (rmcp isolado) sobre ae-commands; ae --mcp (ADR 0006 §3)
  zigen/           # the default key system, a piece (no ae- prefix): keymap, palette groups, radicals, SPEC.md
  ae-syntax/       # símbolos (ADR 0006 §8) e destaque de sintaxe (ADR 0010) via Tree-sitter (tree-house-bindings isolado)
docs/decisions/  # ADRs — uma nota curta por decisão importante
```

Ashilla, the light tier's Lisp (ADR 0025), is outside: [alton-systems/ashilla](https://github.com/alton-systems/ashilla).
ae's host for it is `crates/ae/src/ashilla_host.rs`.

`nas-lisp`/`nas-ai`, do roteiro original do README, ficam sem data —
a ADR 0006 adiou o Lisp embutido, não cancelou.

## Platform of pieces (`docs/decisions/0019-platform-of-pieces.md`)

ae is a minimal core (text and buffers, authored history, permission
by effect, command registry, key machine) plus pieces; everything
beyond the core is meant to become a package. From now on:

1. Every new feature goes through the command registry, with a
   contract (name, typed arguments, description) and a declared
   effect.
2. Features talk through commands and events, not by calling each
   other's code.
3. Keys, themes and strings stay data (keymap TOML, `theme.toml`, the
   Fluent catalogs).
4. Nothing touches the network without the `network` effect.

## Regras de trabalho

- **Uma etapa do roadmap por vez.** Ao fim de cada etapa: `cargo fmt`,
  `cargo clippy -- -D warnings`, `cargo test`, commits pequenos e
  descritivos, resumo curto do que mudou e como testar na mão — depois
  **parar e esperar o ok** antes da próxima etapa.
- **Cada etapa numa branch própria** (ex.: `etapa-5b`), terminando com
  um Pull Request aberto no GitHub com um resumo da etapa. Push na
  branch da etapa está liberado. **Nunca fazer push direto na `main`
  nem merge do próprio PR** — quem revisa e faz o merge é o autor. Essa
  regra vale pra toda mudança, inclusive de processo e documentação
  (como esta própria linha) — nenhuma exceção por ser "só" um ajuste
  pequeno.
- Antes de uma decisão grande que não esteja registrada (trocar uma
  biblioteca, mudar a estrutura de crates), parar e perguntar.
- Se uma API do `helix-core` (ou `helix-lsp`/`helix-loader`/`helix-stdx`) não estiver
  clara, ler o código-fonte da tag fixada em vez de adivinhar — essas crates
  não têm documentação estável.
- Preferir código legível e simples a código esperto. Sem abstrações
  antecipando marcos futuros.
- **A partir de `docs/decisions/0015-windows.md`:** all new code
  comments, test names, commit messages, PR descriptions, ADRs and
  docs are written in English. User-facing strings go through the
  translation catalogs (i18n, upcoming). Nothing already in the
  repository gets retranslated just to match.
- Before every commit, check the diff for new Portuguese comments or
  test names.
- **Never build in `/tmp`, nor write large files there**: on the
  author's machine it lives in RAM (16 GB in all), and filling it kills
  other programs. Use `target/`, or a folder under the project.
- Every commit is signed off (`git commit -s`, the DCO in
  `CONTRIBUTING.md`). CI refuses a pull request with one that isn't
  (`.github/scripts/check-signoff.py`).
- Manter este arquivo atualizado quando uma regra ou decisão mudar.

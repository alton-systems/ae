# 0013 — Linha de comando na paleta

## Status

Aceita e implementada.

## Contexto

A paleta de comandos (`Shift+Espaço`/`Espaço p`, docs/keys.md §5.9)
já lista e despacha qualquer ação do keymap sem argumento. Quando uma
ação pede um argumento — ir para uma linha, nomear um checkpoint,
escolher qual restaurar, buscar um texto —, selecionar na paleta
fechava a sobreposição e abria um prompt próprio (`PromptKind` em
`nas-term::app`): dois passos, dois lugares, em vez de um só, como o
minibuffer do Emacs resolve o mesmo problema.

O pedido original cobria mais terreno do que esta etapa decidiu
implementar — em particular, se a linha de comando deveria também
expor os comandos do registro tipado (`nas-commands` — `edit`,
`open_file`, `search` da ferramenta, `checkpoint_create`...), já que
ele existe desde a ADR 0006 §1 com nome, descrição e esquema de
argumento prontos pra um uso parecido (ADR 0006 §3, MCP). Ao investigar,
achamos duas fontes de metadados de comando sem nenhum ponto de
contato: `nas-keys::Keymap::catalog` (ações de teclado, nome
kebab-case, sem esquema de argumento tipado — um argumento, quando
existe, é um prompt ad hoc) e `nas-commands::Registry`/`CommandSpec`
(ferramentas de IA, nome `snake_case`, `args_schema` via `schemars`,
executadas contra um `Workspace` isolado — nunca os buffers reais que
o usuário vê no `nas-term`). Unificar as duas de verdade exigiria
decidir se o `nas-term` passa a manter seus buffers *dentro* de um
`nas_commands::Workspace` — um refactor bem maior que esta etapa, que
tocaria histórico e checkpoint automático de sessão já testados.
Ficou registrado como questão aberta na issue
[#52](https://github.com/alton-systems/nas/issues/52), não resolvida
aqui.

## Decisão

### 1. Escopo: só os quatro comandos que já tinham prompt

O modo de argumentos da linha de comando cobre, nesta etapa, só
`goto-line`, `checkpoint-new`, `checkpoint-restore` e `search` — os
quatro `PromptKind` de texto livre que já existiam antes da linha de
comando. `switch-buffer` e `history-delete` ficam de fora de
propósito (o segundo é uma confirmação destrutiva — digitar
"apagar" — não um argumento tipado comum); os comandos do registro
`nas-commands` nunca entram aqui, pelo motivo do Contexto.

A execução continua pelos mesmos métodos do `App` que o prompt
antigo já chamava (`goto_line`, `checkpoint_new`, `restore_checkpoint`;
`search` usa a mesma busca incremental de sempre) — nunca pelo
`nas_commands::Registry` (ADR 0009 §3: a integração principal do nas
com uma IA é observação, não um caminho de execução novo dentro do
`nas-term`).

### 2. `ArgKind`/`ArgSpec`: vocabulário tipado, em `nas-commands`

Pra declarar a assinatura desses quatro comandos (nome do argumento,
tipo, se é opcional) sem inventar uma segunda forma de esquema só pra
isso, `nas-commands` ganhou um módulo pequeno, só de dados:

```rust
pub enum ArgKind { Path, Checkpoint, Number, FreeText, Enum(&'static [&'static str]) }
pub struct ArgSpec { pub name: &'static str, pub kind: ArgKind, pub optional: bool }
```

Hoje só `nas-term` usa isto (uma tabela estática mapeando os quatro
nomes a um `&[ArgSpec]`, em `app.rs`) — nenhum `CommandSpec` do
registro declara uma assinatura ainda. `Path`/`Enum` ficam
declarados mas sem nenhuma lógica de completar: nenhum dos quatro
comandos desta etapa os usa, e escrever código de completar sem
nenhum consumidor seria especulativo. O ponto de existir já agora,
separado do `args_schema` (JSON Schema via `schemars`, pensado pro
MCP), é que o dia que a unificação da issue #52 acontecer, o
registro pode passar a declarar `ArgSpec` também, sem redesenhar o
tipo.

### 3. Renomear, não mascarar: `goto-line`/`search`

`prompt-goto-line`/`prompt-search` eram os únicos dois nomes de
`[commands]` que descreviam a **implementação** da tecla ("abre um
prompt"), não o que quem digita quer dizer — ruim pra aparecer como
nome de comando numa linha de comando. A correção é renomear os dois
no próprio catálogo (`Action::command_name()`, em `nas-keys`), não
esconder o nome feio atrás de um apelido: um apelido (§4) é visível e
aditivo, nunca pensado pra consertar um nome ruim.

O nome antigo continua aceito como valor de tecla num `keymap.toml`
de usuário (`nas_keys::parse_action`), pra não quebrar uma
configuração já escrita; `nas-config::keymap_layer::load_keymap`
avisa (nunca erro) quando o arquivo do usuário ainda usa um dos dois,
no mesmo balde de avisos consultivos que `theme.toml` já usa
(`Loaded::warnings`, mostrado por `nas --check-config` e na abertura
normal).

### 4. `[aliases]`: sinônimo visível, nunca substitui o nome

Um apelido (`[aliases]` em `keymap.toml`, docs/config.md) é um atalho
pra **achar e digitar** um comando mais rápido (`w` → `save`) — entra
na mesma busca aproximada que já olha nome e descrição, e a paleta
mostra os dois juntos ("salvar  ·  w"). Ele nunca substitui o nome
que a paleta mostra, busca por padrão ou grava no histórico (§5): um
rascunho anterior desta etapa tentou usar apelido também pra "limpar"
um nome feio — a mesma troca de exibição que o item 3 resolve
renomeando — e foi corrigido, porque isso faria `w = "save"` trocar
"save" por "w" em toda a paleta pra qualquer usuário que definisse
esse apelido, escondendo o nome real por baixo de um sinônimo que
deveria ser só aditivo.

`[aliases]` vem vazio em `default.toml` — nenhum apelido embutido.
Validado (`nas_keys::Keymap::resolve`): o alvo precisa ser um nome de
`[commands]` que exista; o nome do apelido em si não pode coincidir
com um nome de comando já existente (`search = "save"` deixaria
"search" ambíguo).

### 5. Histórico persistido e `Up`/`Down` com dois significados

Toda linha executada com sucesso no modo de argumentos
(`"{nome real} {argumento}"`, nunca o apelido digitado) entra num
histórico persistido por projeto (`command_line_history.json`, no
`history_dir` — mesmo princípio de `recent_files.json`). `Up`/`Down`
navegam esse histórico **só** no modo de argumentos; na busca por
nome (lista visível), continuam movendo a seleção — os dois modos
nunca competem pela mesma tecla ao mesmo tempo.

### 6. Prefixo `"("` reservado

Avaliar expressões Lisp/Steel dentro da linha de comando é natural
pro dia que o Steel existir (ADR 0007 §6), mas não cabe nesta etapa.
`"("` fica reservado só como **primeiro caractere da linha, com a
paleta ainda vazia** — onde uma expressão Steel começaria: digitá-lo
nesse ponto só mostra "avaliar expressões chega com o Steel" na echo
area, sem entrar na busca. No meio do nome já digitado, ou dentro de
um argumento (modo de argumentos, §1), `"("` é um caractere comum —
buscar `"fn foo("` ou nomear um checkpoint `"antes (v2)"` precisam
continuar funcionando; a reserva não pode confiscar o caractere pra
qualquer uso, só o único ponto em que ele teria outro significado.

## Consequências

- `nas-commands`: novo módulo `signature.rs` (`ArgKind`/`ArgSpec`),
  exportado em `lib.rs`. Nenhum `CommandSpec` existente muda.
- `nas-keys`: `Action::command_name()` renomeia `PromptGotoLine`/
  `PromptSearch` pra `"goto-line"`/`"search"`; `parse_action` aceita
  os dois nomes (novo e antigo); novo `Keymap::aliases` (+
  `CatalogEntry::aliases`, `Keymap::resolve_alias`), validado contra
  `[commands]`; dois `KeymapError` novos (`UnknownCommand`,
  `AliasShadowsCommand`); `keymap/default.toml` usa os nomes novos e
  ganha `[aliases]` vazia.
- `nas-config`: `keymap_layer::load_keymap` devolve avisos de nome
  antigo além do `Keymap` (mesma forma de `theme::load_theme`);
  `loader::load` propaga pra `Loaded::warnings`.
- `nas-term`: `Cargo.toml` promove `nas-commands` de dependência de
  teste pra dependência normal (precisa de `ArgKind`/`ArgSpec` em
  tempo de execução agora, não só nos testes). `palette::Palette`
  ganha `PaletteMode` (busca/argumentos), sem conhecer `ArgKind`;
  `app.rs` tem a tabela dos quatro comandos, a validação por tipo, o
  histórico persistido e a navegação por `Up`/`Down`; `ui.rs` desenha
  o modo de argumentos (assinatura + erro na mesma sobreposição) e os
  apelidos ao lado da descrição na lista.
- `docs/config.md` (`### Apelidos`, aviso de nome antigo) e
  `docs/keys.md` §5.9 documentam o comportamento novo.
- Issue [#52](https://github.com/alton-systems/nas/issues/52) registra
  a unificação `nas-keys`/`nas-commands` que esta etapa deliberadamente
  não resolve.

## Amendment (2026-12-15, the palette's list)

- **Only runnable commands.** The list used to hold every command name,
  objects included ("the current line"), with an empty key column. A
  pure object does nothing without a pending verb, so it's out. A
  runnable command without a key shows what to type on the command line
  instead (`> intro`).
- **Grouped by area.** The list followed the internal names, scattering
  related commands. It is now split into titled sections that follow the
  key classes (docs/keys.md §4 and §5.9), sorted by key inside each. The
  area of each command lives in `crates/nas-keys/keymap/groups.toml`,
  data apart from `default.toml`: remapping a key doesn't change what a
  command is about, so a user's `keymap.toml` has nothing to say there.
  A test requires every runnable command to be in exactly one group.

## Amendment (2026-12-21, `(` is for Ashilla)

The `(` prefix of §6 is reserved for **Ashilla** expressions, the
language [ADR 0025](0025-ashilla-for-the-light-tier.md) chose; read
"Lisp/Steel" and "Steel" in §6 as Ashilla. The notice now says
"evaluating expressions is coming with Ashilla" (catalog key
`command-line-ashilla-not-implemented`). When evaluation arrives, a
line is compiled by the package's own compiler as a new version of its
module, with exactly that package's authority (ADR 0025, decision 6).
The rule about where `(` is special is unchanged.

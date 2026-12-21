# 0014 — Linha de comando direta (`/`)

## Status

Aceita e implementada.

## Contexto

A ADR 0013 pôs um motor de argumentos dentro da paleta de comandos:
digitar o nome exato de `goto-line`/`checkpoint-new`/
`checkpoint-restore`/`search` seguido de espaço, dentro da paleta já
aberta (`Shift+Espaço`/`Espaço p`), entra num modo que valida por
tipo, completa por `Tab`, grava histórico e aceita apelido. Mas pra
quem já sabe o nome do comando, abrir a paleta de tela cheia só pra
digitar é dar uma volta — o mesmo problema que o `:` do Vim e o `M-x`
do Emacs resolvem com uma linha de entrada direta, sem sobrepor o
texto.

Esta etapa dá à linha de comando sua própria porta de entrada — a
tecla `/` abre uma linha na echo area (como um `Prompt` já faz hoje),
sem tela cheia — reaproveitando o mesmo motor de argumentos e o mesmo
histórico da ADR 0013, sem duplicar a lógica de tipo/validação/
completar. A paleta continua existindo do jeito que está, para
descobrir e navegar por uma lista.

## Decisão

### 1. Por que `/`

`:` já está reservado pela regra dos ideogramas (docs/keys.md §3,
regra 6) — no ABNT2, a tecla física que o qwerty chamaria de `:`
publica `Shift+ç`, e o `;` do qwerty publica `ç`; o par `;`/`:` em si
já significa "fim de linha" (`l`/`L`) no nas. `/` está livre nos dois
layouts — `[visual]`/`default.toml` não usa — e o diagrama ABNT2
(`layout.rs`) não precisa de nenhuma mudança (ver nota de layout,
abaixo). `Espaço f` (busca incremental pelo líder) não conflita: é um
propósito diferente, um movimento armado na hora, não uma linha de
comando com nome e argumento.

**Nota de layout (ABNT2):** a posição qwerty de `/` já traduz, no
ABNT2, pra `;` (`Layout::QWERTY_ABNT`, última coluna) — então a tecla
física `;` do ABNT2 **também** abre a linha de comando, além do `/`
físico dedicado do ABNT2 (uma tecla própria fora do grid de três
linhas do diagrama, perto do Shift direito, que por isso chega sem
tradução, já como `/`). As duas teclas físicas do ABNT2 convergem pro
mesmo `Key::char('/')` canônico — não é ambíguo, é o mecanismo de
tradução de layout já existente fazendo o que sempre fez; nenhuma
mudança em `layout.rs`.

### 2. `CommandArgs`: extraído de `app.rs`, reaproveitado pelos dois hosts

O motor de argumentos da ADR 0013 (tabela de assinatura, validação,
completar por tipo) vivia espalhado em `app.rs`, acoplado à paleta.
Esta etapa extrai pra `nas-term::command_line` um tipo sem UI,
`CommandArgs` (nome do comando + texto do argumento + validação/
assinatura/completar), usado tanto por `Palette::PaletteMode::
Arguments` (que passa a guardá-lo em vez de repetir `(String,
String)`) quanto pela `CommandLine` nova. Nenhum dos dois hosts sabe o
que é um `ArgKind` — isso continua sendo decisão de `app.rs`, que já
era dono de `PromptKind`/`confirm_prompt` antes da ADR 0013 existir.

### 3. Quatro sinais no primeiro caractere

Como primeiro caractere digitado, com o nome ainda vazio, decide o
submodo da linha — generalização da regra que a ADR 0013 já tinha
só pro `"("` da paleta (§6 daquela ADR):

| Sinal | Submodo | O que falta pra existir |
|---|---|---|
| (nome) | `Name` — busca/despacho por nome, igual à paleta | — |
| `(` | `Steel` — avaliar expressão | o Steel embutido (ADR 0007 §6) |
| `!` | `Shell` — comando externo, com proveniência | o executor de comandos (ADR 0006 §5) |
| `?` | `Ai` — "a tia" | já citada em docs/keys.md §6/§7 |

Nenhum dos três últimos faz algo hoje — só mostram o aviso fixo da
etapa, uma vez, ao entrar no submodo (a tecla seguinte não repete o
aviso, porque o texto interno já não está mais vazio). Em qualquer
outra posição — nome já começado, ou já dentro de um dos quatro
submodos — os três símbolos são caracteres comuns: buscar `fn foo(`
ou nomear um checkpoint `antes (v2)` continuam funcionando.

### 4. Nome exato sem argumento: sempre entra em `Arguments`, nunca reabre o prompt antigo

`Enter` depois de um nome exato (já resolvido por apelido):
- Com `ArgSpec` (`command_line_spec` acha algo): entra em modo de
  argumentos com `arg_input` vazio — mesmo resultado de ter digitado
  o espaço à mão, com a assinatura visível esperando o argumento.
  `/goto-line` (today `>goto-line` — see the split-key amendment
  below) + `Enter` nunca abre `PromptKind::GotoLine`.
- Sem `ArgSpec` (ex. `save`, `quit`): despacha direto, igual a
  selecionar esse nome na paleta sem argumento e apertar `Enter` já
  fazia (`execute_catalog_command`, extraído de
  `execute_palette_entry` pra servir aos dois caminhos).
- Nome que não bate com nada: mensagem de erro ("comando
  desconhecido: ...") na própria linha, sem fechar — mesmo padrão do
  erro de número inválido (ADR 0013 §1).

Esta decisão vale igual nos dois caminhos — a linha de comando direta
nunca se comporta diferente da paleta só porque chegou ao mesmo nome
por uma porta diferente.

### 5. `Esc` fecha tudo; histórico compartilhado

`Esc` sempre fecha a linha de comando inteira, em qualquer submodo —
mais simples que a paleta (que volta um nível): o pedido desta etapa
só precisa de "Esc fecha". `Backspace` no início de um `Arguments`
vazio volta pro modo de nome com o nome como texto — mesma UX de
`Palette::exit_arguments`, mesmo padrão aplicado a um tipo diferente.

`command_line_history`/`command_line_history_cursor` (persistidos em
`command_line_history.json`) passam a ser escritos e lidos pelos
**dois** caminhos: uma linha executada via `/` aparece no `Up`/`Down`
da paleta depois, e vice-versa — o histórico é do projeto, não de um
host específico.

### 6. Candidatos do `Tab` acima da linha, estilo Helix

A echo area (`ui::echo_area_lines`) já cresce pra mais de uma linha
quando a dica which-key não cabe numa só — a lista curta de
candidatos do `Tab` (modo `Name`, mais de um candidato, até 10) é só
mais linhas, **antes** da linha de entrada, que fica sempre por
último. `place_prompt_cursor` (que assume uma linha, pro `Prompt`)
ganha uma companheira, `place_command_line_cursor`, que mira a
**última** linha da área em vez de uma posição fixa.

Completar por prefixo usa `nucleo::AtomKind::Prefix` — a mesma crate
e configuração que `palette.rs`/`file_selector.rs` já usam pra busca
aproximada, só troca `Fuzzy` por `Prefix`, sem escrever um matcher à
mão.

## Consequências

- `nas-keys`: novo `Action::OpenCommandLine` (`"open-command-line"`),
  `/` em `[visual]`, descrição em `[commands]`.
- `nas-term`: novo módulo `command_line.rs` — `CommandArgs` (extraído
  e generalizado de `app.rs`) e `CommandLine`/`CommandLineMode`
  (`Name`/`Arguments`/`Steel`/`Shell`/`Ai`), sem UI nenhuma.
  `palette::PaletteMode::Arguments` passa a guardar `CommandArgs` em
  vez de repetir os dois campos. `app.rs` ganha `command_line:
  Option<CommandLine>`, `handle_command_line_key` (mesmo papel de
  `handle_palette_key`), e generaliza toda lógica que antes só
  conhecia `self.palette` (histórico, busca incremental, completar)
  pra ler de qualquer host ativo. `ui.rs` ganha o ramo de
  `echo_area_lines` e `place_command_line_cursor`.
- `docs/keys.md` §5.9 (renomeada "Paleta de comandos e linha de
  comando (Visual)") ganha a tecla `/`, a nota do ABNT2, a tabela dos
  quatro sinais e a nota de que os dois caminhos compartilham motor e
  histórico.
- Issue [#52](https://github.com/alton-systems/nas/issues/52)
  continua em aberto — nem a ADR 0013 nem esta decidem a unificação
  com `nas-commands::Registry`.

## Amendment (2026-12-13, split-key)

Decided by Gabriel, after testing the i3 alignment (docs/decisions/
0015-windows.md, i3 amendment): the direct command line's key moves
from `/` to `>`. `/` became the prefix for window splitting instead
(docs/decisions/0015-windows.md, split-key amendment) — in nas a new
window only ever comes from a split, so the direction radicals
needed that key more than the command line did. `>` reads as a
prompt, the same association the shell already gives it, and needs
no translation on ABNT2 (Shift+`.` is the same key on both layouts),
unlike `/`, whose two-physical-keys story above (§1, "Nota de
layout") no longer applies to the command line — it moves to
docs/keys.md §5.8, about the split prefix instead.

Everywhere else in this ADR — the argument engine, the shared
history, the aliases, the Tab-completion candidates — is unchanged;
only the key itself, and where its ABNT2 story is told, move.

## Amendment (2026-12-21, the `(` submode is `Ashilla`)

The `(` submode of §3 is named after the language
[ADR 0025](0025-ashilla-for-the-light-tier.md) chose: `Ashilla`, not
`Steel`, and "o Steel embutido" in that table is Ashilla. In the code,
`CommandLineMode::Steel` is now `CommandLineMode::Ashilla`
(`crates/ae/src/command_line.rs`), and the catalog key
`command-line-steel-not-implemented` is
`command-line-ashilla-not-implemented`. Nothing else in this ADR
changes.

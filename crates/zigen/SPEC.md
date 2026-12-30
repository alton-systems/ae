# As teclas do ae

Esta é a especificação do sistema de teclas do ae. A partir deste
documento, **a especificação vive aqui**, não no pacote de Emacs
[nas-keys](https://github.com/2gab/nas-keys) — ver
`docs/decisions/0004-especificacao-de-teclas-no-nas.md`. O nas-keys
continua existindo, mas passa a ser atualizado a partir deste arquivo,
não o contrário.

The key system is called **zigen** (字根, "character root"; the
[README](README.md) explains the name) and is a piece of its own, this
crate. It will move to its own repository. Paths in this document are
from the root of the ae repository.

The implementation is data, `crates/zigen/keymap/default.toml`. How a
state, a prefix, a verb and a unit work is the key machine's,
`crates/ae-keys/src/machine.rs`, which runs any key system. No key
should be hardcoded in Rust, except the few the core keeps so that ae
is never left without a way to type, cancel or quit
(`docs/decisions/0019-platform-of-pieces.md`, amendment 2026-12-16).

## 1. A ideia central

Na escrita chinesa, um ideograma é formado por **radicais**, partes
pequenas com significado próprio. Quem conhece os radicais entende um
ideograma que nunca viu.

O ae aplica isso ao teclado:

- **Cada tecla é um radical** com **um significado só**, que vale em
  qualquer contexto.
- **Combinar teclas forma compostos.** Quem conhece as peças entende a
  combinação sem decorar.
- **O modificador (Ctrl, Alt, Shift) define a classe** do significado,
  como o radical que indica se um ideograma fala de água ou de fogo.

Exemplo: `;` é "direita". `:` (Shift+`;`) é "o extremo da direita", o
fim da linha. `d` é "apagar". Logo, `d :` é "apagar até o fim da
linha", e ninguém precisa decorar isso — quem já sabe o que `;` e `:`
significam, e o que `d` significa, já sabe o que `d :` faz.

## 2. Glossário

- **Radical**: uma tecla com um significado fixo (ex.: `;` = direita).
- **Classe**: o que o modificador (ou a ausência dele) indica sobre
  *onde* o radical age — texto, intensidade, alternância (entre duas
  coisas) ou sistema (o editor como programa). Ver §3.
- **Verbo**: uma tecla que inicia uma ação sobre uma região de texto
  (`d` apagar, `c` copiar, `x` recortar). Espera um **objeto**, a
  menos que já exista uma seleção ativa.
- **Objeto**: o que vem depois de um verbo, definindo a região sobre a
  qual ele age — outro radical de movimento, o próprio verbo repetido,
  ou "o arquivo inteiro". Ver §4.3.
- **Unidade**: uma tecla que, sozinha, espera uma direção para
  completar um movimento maior que um caractere ou uma linha — `w`
  (palavra) e `W`, Shift+`w` (parágrafo, a mesma unidade intensificada
  pela regra 3). Funciona tanto sozinha (movimento puro)
  quanto depois de um verbo (formando um objeto composto, ex. `d w ;`).
- **Composto**: a sequência completa de teclas até ela resolver numa
  ação — `d ;`, `d w ;`, `g -`, `SPC f` são todos compostos.
- **Prefixo**: uma tecla que, sozinha, não faz nada e espera mais uma
  tecla pra escolher entre um conjunto fechado de ações — `g` (ir
  para) e `Espaço` (líder). A prefix may hold another prefix (`# q`,
  `| !`), but never open itself.
- **Frase**: uma sequência de compostos digitada no estado Sequential,
  mostrada antes de executar — é o que a IA vai propor, no marco 4.
- **Estado**: Insert, Visual, Sequential ou Review — ver §5.4 e §5.10.

## 3. As regras (o contrato do sistema)

1. **Um radical, um significado.** Se `k` é "para baixo", ele é "para
   baixo" sozinho, depois de um verbo, e em qualquer prefixo.
2. **O modificador define a classe.** A mesma tecla em outra classe
   mantém a ideia (a direção, por exemplo) e muda o "mundo" onde ela
   age: texto, alternância ou sistema.

   `Espaço` é o radical de **comando**: falar com o editor, em vez de
   escrever texto nele. Sozinho, abre o líder — um comando (`Espaço f`
   busca, por exemplo). Dobrado (`Espaço Espaço`), entra no
   Sequential — uma frase inteira de comandos. Com Alt (`Alt+Espaço`),
   alterna entre escrever texto e dar comandos (Insert ↔ Visual) — o
   exemplo central da classe alternar (§4). `Espaço t` fica reservado
   para falar com a IA (a "tia"). `* Space`, the list of commands,
   opens the palette (§5.9, §5.15).

   **`!` means not**, and negates what stands next to it. Before an
   action it negates the action (does the opposite): `! u` = redo. In
   the target position it negates the target (all but this one):
   `# q !` = close every window but this one. Each idea has one way
   in: there is no `# Q` beside `# q !`.

   **A doubled key means "this"**: `d d` is this line, `# q q` this
   window, `g g` the plain destination of "go". It never means "list";
   lists are the `*` radical (§5.15). `* *` and `? ?` aren't this rule:
   the second key keeps its own meaning, a list of lists, and asking
   about the asking.
3. **Shift intensifica.** Leva o significado ao extremo — tanto a
   *distância* de uma direção (`j` → `J`: um caractere → o início da
   linha) quanto o *tamanho* de uma unidade (`w` → `W`: palavra →
   parágrafo). As duas seguem a mesma escala, cada degrau maior que o
   anterior: caractere → palavra → parágrafo → extremos (linha/
   arquivo).
4. **Verbo + objeto.** Todo verbo aceita os mesmos objetos.
5. **Seleção primeiro.** Com uma seleção ativa, o verbo age nela na
   hora, sem pedir objeto.
6. **Posição antes de letra.** As teclas são definidas pela posição
   física no qwerty e traduzidas para o layout real. No ABNT2, o `;`
   do qwerty é o `ç`, e o `:` é `Shift+ç`.
   This is for bindings only: a character typed as text (in Insert, on
   a line, in a list's filter) goes in as the terminal sent it.
7. **Tudo é um comando com nome e descrição.** Toda ação tem um nome
   (usado no keymap) e uma descrição curta (usada nas dicas) — a
   chave `command-desc-<nome>` dos catálogos de interface
   (`crates/ae-translations/catalogs/`, docs/decisions/0016-i18n.md §2), não
   mais uma tabela `[commands]` em `default.toml`.
8. **Descobrível.** Depois de um verbo, de um prefixo ou de uma
   unidade, o editor mostra quais teclas podem vir em seguida e o que
   cada uma faz — na **echo area**, uma linha separada logo abaixo da
   barra de status, nunca na própria barra.

   A barra de status mostra só o estado **persistente** (estado
   modal, nome do buffer, `+`, os agentes, o que há a revisar, posição do
   cursor: docs/fossa.md, "The modeline") e nunca é
   substituída por nada — mensagens, prompts (buscar, abrir arquivo,
   ir para linha, nome do checkpoint, restaurar,
   confirmações) e a dica de tecla pendente são todos **passageiros**,
   e vivem só na echo area, por baixo. A echo area fica vazia (uma
   linha em branco) quando não há nada a dizer; uma mensagem some por
   conta própria depois de alguns segundos, ou na tecla seguinte,
   qualquer uma — nunca espera um Enter. Uma mensagem maior que a
   largura da tela é cortada com "…"; a versão inteira fica num
   histórico de mensagens consultável (como o `*Messages*` do Emacs).

   A dica em si segue o estilo *which-key*: cabendo numa linha só
   (`@  h revisar…  n novo checkpoint  …`, the keys so far and then each
   option, with `esc cancela` at the right end), é só isso;
   quando não cabe, a echo area **cresce temporariamente** — as teclas e o
   rótulo na primeira linha, as opções em colunas nas seguintes, sem
   cortar nenhuma — e volta a uma linha só na tecla seguinte (ou Esc).
   A destructive option comes last, in the colour of an error. What each
   symbol and colour says is in docs/fossa.md, "The echo line".

   Keys read one way wherever ae shows them (the hints, the lists'
   rows and footers, the answers of `?`, the start screen): lowercase
   names, `space`, `enter`, `esc`, `tab`, `shift+tab`, `pgdn`, `pgup`,
   `del`, the arrows as `←↑→↓`, and `alt+`/`ctrl+` before the key
   (`alt+#`, `ctrl+s`). The keymap's own spelling (`SPC`, `RET`,
   `<backtab>`) is only for the TOML files.

## 4. As classes

| Classe | Como se aciona | Significado | Estados em que vale |
|---|---|---|---|
| Texto | tecla sem modificador | mover e editar o texto | Visual |
| Intensidade | Shift | o mesmo significado, no extremo | Visual |
| Alternar | Alt | trocar entre duas coisas — texto e comando (`Alt+Espaço`), uma janela e outra, um buffer e o anterior (§5.8) | todos |
| Sistema | Ctrl | o editor como programa: arquivos, buffers, sessão | todos |
| Ir para | prefixo `g` | saltar para um destino | Visual |
| Líder | prefixo `Espaço` | comandos de alto nível sobre o texto | Visual |
| Windows | prefix `#` (`Alt+#` from any state) | the window itself: zoom, close, resize (§5.8) | Visual (`Alt+#`: all) |
| Lists | prefix `*` (`Alt+*` from any state) | open a list to pick from or read (§5.15) | Visual (`Alt+*`: all) |
| Ask | `?` before any keys | what the keys mean, without running them (§5.16) | Visual |
| Evaluate | prefix `,` | evaluate Ashilla in the buffer (§5.17) | Visual |
| Time | prefix `@` (`Alt+@` from any state) | history, checkpoints and the review: the text at a point in time (§5.14) | Visual (`Alt+@`: all) |

Para decidir onde uma ação nova entra: mexe no **texto**, sem
modificador; **alterna** entre duas coisas, Alt; mexe no **editor como
programa**, Ctrl; é um **comando de alto nível**, líder.

Some radicals are symbols, chosen for what they look like or already
mean elsewhere. Each keeps its meaning inside every prefix:

| Key | Meaning | Where |
|---|---|---|
| `-` | the line | `- k`, `- Enter`, `d -`, `g -`, `/ -`, `@ -` |
| `p` | the page, what fits on the screen | `p k`, `P k` (§5.1) |
| `*` | a list | `* Space`, `* b`, … (§5.15) |
| `!` | not (§3): before an action, its opposite; in the target position, all but this one | `! u`, `! U` (§5.2), `! >` (§5.18), `# ! q` (reserved, §6); `# q !` (§5.8), `\| !` (§5.12) |
| `#` | windows (a screen cut into panes) | §5.8 |
| `/` | split | §5.8, `\| /` |
| `\|` | cursors and selections | §5.12 |
| `@` | a point in time | §5.14, `* @` |
| `>` | the command line and its area | §5.9, `* >` |
| `?` | ask: what is this? | §5.16 |
| `,` | evaluate (in Lisp's quasiquote, a comma means "evaluate this"); no Shift on either layout | §5.17 |

The meanings are data too, `crates/zigen/keymap/radicals.toml`: what
`? d -` answers with (§5.16). A key used in the keymap without an entry
there fails a test.

The exception is `# +` / `# -`: next to `+`, `-` is "less", not the
line.

## 5. A especificação completa das teclas

As teclas abaixo estão na posição qwerty. Onde nada é dito, o
comportamento é o que `default.toml` implementa.

### 5.1 Movimentos (estado Visual)

| Teclas | Movimento |
|---|---|
| `j` / `;` | caractere anterior / próximo |
| `k` / `l` | próxima linha / linha anterior |
| `J` / `:` | início / fim da linha |
| `K` / `L` | fim / início do arquivo |
| `w j` / `w ;` | palavra anterior / próxima palavra |
| `W k` / `W l` | próximo parágrafo / parágrafo anterior |
| `p k` / `p l` | half a screen down / up; the prefix re-arms (`p k k`) |
| `P k` / `P l`, `Page Down` / `Page Up` | a full screen down / up; `P` re-arms too |
| `Tab` / `Shift+Tab` | the next / previous match of the last search (`Space f`, `>search`) |

`w` é um radical de unidade: sozinho, não faz nada e espera uma
direção. `W` (Shift+`w`) é a mesma unidade, intensificada pela regra 3
— parágrafo em vez de palavra, a próxima escala. Uma direção sem
sentido para a unidade (ex.: `w k`) não faz nada — a unidade é
cancelada, como um prefixo.

**Com a quebra de linha visual ligada** (`wrap`/`/ -`,
docs/decisions/0011-quebra-de-linha.md §4), `k`/`l` (`move-down`/
`move-up`) andam por linha **visual**, não lógica — como `gj`/`gk` do
Vim: o natural pra ler um parágrafo quebrado em várias linhas da tela.
`J`/`:` (início/fim de linha) e `K`/`L` (início/fim do arquivo)
continuam pela linha **lógica**, sem mudança nenhuma. A barra de
status sempre mostra linha:coluna **lógicas**, quebra ligada ou não.
Sem a quebra ligada, `k`/`l` continuam exatamente como antes desta
ADR.

**Pages.** `p` is the page, and Shift takes it to the full screen
(rule 3). Both re-arm after `k` and `l`, as `# +` does (§5.8): `p k k k`
goes down a screen and a half, `P k k` two screens, and any other key
leaves the prefix and runs as usual. The view and the cursor move
together, by the same number of rows on the screen, keeping the
column; the view stops when the last line is at the bottom, and the
cursor goes on to the end of the text. `Page Down` and `Page Up` are the
same full-screen actions, in `[universal]`, so they work from every
state. How tall a screen is only the terminal knows: the key system
names the action, and `ae` does the counting.

**The matches of a search.** `Tab` goes to the next match after the
cursor and `Shift+Tab` to the one before, wrapping around at the ends,
until another search. With a selection being marked, it extends to the
match, like any move. Nothing searched yet, or no match left: the echo
area says so. They aren't objects: `d Tab` is nothing.

### 5.2 Verbos e ações (estado Visual)

| Tecla | Significado | Sem seleção | Com seleção |
|---|---|---|---|
| `d` | apagar | espera um objeto | apaga a seleção |
| `c` | copiar | espera um objeto | copia a seleção |
| `x` | recortar | espera um objeto | recorta a seleção |
| `s` | selecionar | marca o início da seleção; mover estende | marca de novo no cursor |
| `S` | selecionar tudo | | |
| `y` | colar | age na hora | substitui a seleção |
| `u` | undo one edit | acts at once | |
| `U` | undo back to the last save (or load) | acts at once | |
| `! u` | redo the last edit undone | acts at once | |
| `! U` | redo everything undone | acts at once | |
| `! >` | dismiss the notifications (§5.18): not messages, `>` being their area as in `* >` | acts at once | |
| `- k` / `- l` | move the line down / up | the current line | the lines the selection touches |
| `- Enter` / `- Shift+Enter` | open a new line below / above, and enter Insert | acts at once | |
| `.` | repetir | repete o último **composto que alterou o texto** (ex.: `d w ;`) na posição atual do cursor | |

Depois de um verbo agir sobre uma seleção, a seleção é desfeita.

Com um objeto (não uma seleção), `d` e `x` sempre copiam a região pra
área de transferência antes de apagar — como `kill-line`/`kill-word`
no Emacs. Já `d`/`x` **com uma seleção** não copiam
(`DeleteSelection`) — só `x` com seleção copia (`Cut`); a tabela acima
reflete essa diferença: a célula "com seleção" de `d` não fala de área
de transferência, a de `x` fala ("recorta").

**Undo and redo** (`u`, and Shift takes it to the extreme, rule 3; `!`
is not, §3: before an action it does the opposite). Redo is linear: an edit made after
an undo drops what was undone. `U` needs the saved text to be behind:
with nothing edited since, or with the save itself undone, it says so
and changes nothing. `U` and `! U` are one change in the authored
history each, whatever they cross; a redo is recorded with the author of
the edit it brings back, which for a change reloaded from the disk isn't
you. So `! U` across edits by different authors records one change for
each run. `+` in the status line means "differs from the last save or load": going back
to that text, by `u`, `U` or a redo, clears it.

**The line** (`-`). `- k` and `- l` re-arm the prefix: `- k k k` moves
the line three down. A selection takes along every line it touches,
except one it stops right at the start of, and stays selected. With
several cursors each one's line moves, and neighbours move as one block;
a block already at the edge of the file stays. Each step is one undo.
`- Enter` gives each cursor a new line.

**`Shift+Enter`** only arrives where the terminal reports it, through
the Kitty keyboard protocol, like `Ctrl+Enter` (§5.7). Elsewhere it is
the same byte as `Enter`, so `- Shift+Enter` opens the line below. It
is written `S-RET` in the keymap, and any table that doesn't bind it
takes it as `Enter`.

### 5.3 Objetos (o que vem depois de um verbo)

| Objeto | Região |
|---|---|
| qualquer movimento **horizontal** (`j`, `;`, `J`, `:`, `w j`, `w ;`) | do cursor até o destino do movimento, por caractere. Pra frente, o caractere de destino **não** entra: `d ;` apaga exatamente um caractere; `d w ;` apaga até o início da próxima palavra; `d :` apaga até o fim da linha, sem a quebra de linha |
| qualquer movimento **vertical** (`k`, `l`, `K`, `L`, `W k`, `W l`) | por linha: linhas inteiras, da linha do cursor até a linha de destino, inclusive. `d k` apaga a linha atual e a de baixo; `d K` apaga da linha atual até o fim do arquivo |
| `-` (`d -`, `c -`, `x -`), or the verb doubled (`d d`, `c c`, `x x`) | a linha atual inteira, com a quebra de linha. `-` is the line radical, data in `[objects.line]`; the doubled verb is "this" (§3), part of the grammar |
| `a` | o arquivo inteiro. `d a` e `x a` pedem confirmação (a mesma combinação repetida confirma) e, como qualquer outro objeto de `d`/`x`, copiam o conteúdo pra área de transferência antes de apagar |

Uma tecla que não é objeto válido depois de um verbo **não executa
nada**: o editor mostra a dica dos objetos possíveis e **continua
esperando** — ao contrário de um prefixo (§5.5/§5.6), que cancela numa
tecla inválida, um verbo pendente persiste até um objeto válido ou
`Esc`. O mesmo vale pra uma unidade já iniciada por um verbo (`d w` à
espera de `j`/`;`): ainda estamos resolvendo o objeto do verbo. Uma
unidade **sozinha** (sem verbo, §5.1) cancela numa direção inválida,
como um prefixo — não há verbo em jogo. `Esc` cancela qualquer verbo,
prefixo ou unidade pendente, em qualquer um dos dois casos. Sem nada
pendente, `Esc` desfaz uma seleção ativa, sem apagar nada; sem
pendente nem seleção, não faz nada — um cancelamento de cada vez.
With several cursors (§5.12) the cascade gains one step: with
nothing pending, `Esc` first goes back to the primary cursor alone,
keeping its selection; the next `Esc` clears that selection.

Os objetos horizontal e vertical não são declarados numa tabela
separada — são **derivados** das próprias ações de movimento já
ligadas em `[visual]` (§5.1): cada movimento diz, em `machine.rs`, se
é horizontal ou vertical, e a mesma tecla que já move o cursor assim
também serve de objeto. Mudar a tecla de `j`/`;`/`J`/`:`/`k`/`l`/`K`/`L`
em `[visual]` muda o objeto correspondente automaticamente, sem editar
dois lugares.

### 5.4 Estados

| Tecla | Efeito |
|---|---|
| `Enter` (Visual) | entra no Insert |
| `Alt+Espaço` | alterna entre Insert e Visual — o exemplo central da classe alternar (§4), acessível em qualquer estado |
| `Espaço Espaço` | entra no Sequential |
| `Enter` / `Esc` / `Backspace` (Sequential) | executa a frase / cancela / apaga a última tecla |

### 5.5 Prefixo `g` (ir para)

| Teclas | Destino |
|---|---|
| `g g` | início do arquivo |
| `g -` | a line (asks for its number) |
| `g h` | o trecho atual, na revisão — "ir para" (`g`) o lugar d`o` trecho (`h`, docs/decisions/0008-modo-de-revisao.md §4); global, mas sem efeito fora da revisão (não há trecho atual) |
| `g c` | uma posição em caracteres (reservado, não implementado) |
| `g f` | a definição de uma função (reservado, depende de LSP) |

### 5.6 Prefixo `Espaço` (líder)

| Teclas | Ação |
|---|---|
| `Espaço f` | buscar |
| `Espaço r` | search and replace, with a live preview (§5.11) |
| `Espaço Espaço` | entrar no Sequential |

Os movimentos por palavra e parágrafo **não** ficam no líder — são a
unidade `w`/`W` (§5.1).

### 5.7 Classe sistema (Ctrl, em todos os estados)

| Atalho | Ação |
|---|---|
| `Ctrl+s` / `Ctrl+Enter` | salvar |
| `Ctrl+q` | sair do editor (pergunta se houver alterações não salvas, em qualquer buffer) |
| `Ctrl+o` | seletor de arquivos: abre num buffer novo, ou troca pro já aberto |
| `Ctrl+r` | recarregar o buffer atual a partir do disco (pergunta se tiver alterações não salvas) |

**`Ctrl+Enter`** only arrives where the terminal reports it, through
the Kitty keyboard protocol. Elsewhere the terminal sends the same
byte for it as for `Enter`, so ae sees a plain `Enter`: in Insert that
is a new line, not a save. `Ctrl+s` works everywhere, and is the key
the palette shows.

**A folder that doesn't exist.** Opening a file in one (a path in a
worktree that was removed, for example) says so on the echo line and
shows an empty buffer. Saving it asks whether to create the folder,
with those above it, `[y/N]`: only a yes does, and `Enter` alone is a
no. ae never creates a folder for your file without asking.

**Closing a buffer has no key.** `close-buffer` is in the palette and
on the command line (`>close-buffer`). It asks if there are unsaved
changes; running it again on the same buffer closes. `Delete` in the
buffer list (§5.8) closes one too. A window that showed the buffer goes
back to its previous one; closing the last real buffer brings back
`*intro*` (§5.13), or an empty `[no name]` with `start_screen` off.

`o` and `b` are no longer Visual commands. Opening a file is the
editor acting as a *program*, so it's `Ctrl+o`; switching buffers only
alternates what a window shows, so it's the alternate class, `Alt+b`
(§5.8), and the list of them is a list, `* b` (§5.15). Open, save and
reload stay Ctrl.

**`Ctrl+o` — seletor de arquivos.** Em vez de um prompt de caminho,
abre a lista de arquivos do projeto, na caixa de todas as listas
(§5.15) (mesma interação da paleta de comandos, §5.9: `↑`/`↓` movem a
seleção dando a volta nas duas pontas, `Enter` abre o item
selecionado, `Esc` cancela, qualquer caractere normal entra na busca
aproximada). A busca vale pelo nome do arquivo e pelo caminho inteiro,
com o nome pesando mais — um arquivo cujo nome bate melhor fica acima
de outro que só bate em algum componente do diretório. Com a busca
vazia, a lista mostra primeiro os buffers já abertos, depois os
arquivos abertos recentemente (lista persistida por projeto), e só
depois o resto — que vai sendo preenchido por uma varredura do disco
rodando numa thread separada (respeita `.gitignore`, sempre ignora
`.git/` e `target/`), entregue aos poucos conforme é encontrada, pra
nunca travar a tela mesmo num repositório grande. Se o texto digitado
parecer um caminho (começa com `~`, ou tem uma `/` em algum lugar) e
não bater em nenhum arquivo da lista, `Enter` abre ou cria esse
caminho direto, como um `Ctrl+o` de digitar o caminho à mão sempre
fez.

`Ctrl+r` também resolve uma mudança externa detectada (o arquivo
mudou no disco desde a última leitura/escrita do ae — `git
checkout`, um formatador rodando fora do ae, outro programa editando
o mesmo arquivo). A buffer with no edits of yours reloads by itself. With
them, a notification says so (§5.18), and `Ctrl+r` é quem recarrega de propósito. `Ctrl+s` nunca
sobrescreve uma mudança externa sem perguntar — pede a mesma
confirmação (repetir a tecla) de `Ctrl+q`. Ver
docs/decisions/0005-historico-com-autoria.md §1.

Esta tabela é dados: vive em `[system]`, em `default.toml`; a
descrição de cada comando vem do catálogo de interface
(`command-desc-<nome>`, docs/decisions/0016-i18n.md §2). `ae`
só sabe perguntar `Machine::system_action(tecla)` — nenhum atalho
desta classe está escrito direto no código do ae.

The history and checkpoint keys used to be a `Ctrl+t` prefix here.
They moved to the `@` prefix (§5.14, 2026-12-14); `Ctrl+t` now does
nothing.

Não use combinações de Ctrl que cheguem iguais a outras teclas no
terminal: `Ctrl+i` (Tab), `Ctrl+m` e `Ctrl+j` (Enter), `Ctrl+[` (Esc),
`Ctrl+h` (Backspace em alguns terminais).

Window management isn't this class either: Ctrl is the editor as a
program. It is the `#` prefix and the Alt keys, §5.8.

### 5.8 Classe alternar (Alt, em todos os estados)

Alt é a classe de **alternar entre duas coisas** — não só janelas.
`Alt+Espaço` (§5.4) é o exemplo central: alterna entre escrever texto
e dar comandos. Every key here works the same from Insert, Visual and
Review. They live in `[universal]`, so someone whose window manager
already takes Alt can remap them all (docs/config.md).

| Shortcut | Action | Why this key |
|---|---|---|
| `Alt+Space` | Insert ↔ Visual (text ↔ command) — in `[insert]`/`[visual]`, not `[universal]`: where it goes depends on the state | — |
| `Alt+j` / `Alt+;` / `Alt+k` / `Alt+l` | go to the window on the left / right / below / above | the direction radicals (§1), as in i3 |
| `Alt++` / `Alt+-` | grow / shrink the active window, the same as `# +` / `# -` | more, less |
| `Alt+b` | `switch-buffer`: the window's previous **b**uffer — press again to go back (a toggle, like Vim's `Ctrl+^`) | alternating between two buffers is this class's idea |
| `Alt+#` | the windows prefix (below) | the Alt form opens the same prefix from Insert |
| `Alt+/` | the split prefix (below); `Alt+/ -` toggles the wrap | the same |
| `Alt+@` | the time prefix (§5.14) | the same |
| `Alt+*` | the list prefix (§5.15): `Alt+* b` is the buffer list, from Insert too | the same |
| `Alt+y` | paste: in the buffer, as `y`, from Insert too; in a text line (the `>` line, search, replace, the lists' filters), ae's own clipboard, what `c` or `x` copied (§5.9) | `y` is paste; the Alt form works anywhere |

`Alt+Shift+j`/`;`/`k`/`l` ficam deliberadamente sem ação — reservadas
pra um futuro "mover janela", como no i3 (docs/decisions/
0015-windows.md, emenda i3).

**Windows prefix (`#`):** what acts on the window itself. `#` in
Visual and Review, `Alt+#` from any state. It lives in
`[prefixes.windows]` (docs/decisions/0015-windows.md, zigen
amendment):

| Keys | Action | Why this key |
|---|---|---|
| `# Enter` | **zoom** the active window (full screen; again restores the layout and its proportions) | `Enter` goes into what is here |
| `# q` + `j` `;` `k` `l` or `1`–`9` | close another window (the close prefix, below) | **q**uit, as in `Ctrl+q` |
| `# q q` | close this window (its buffer stays open); in one ae opened a buffer in, undo that (below) | doubled = "this" (§3) |
| `# 1`–`# 9` | go to the window showing that number | the number is the window's name |
| `# q !` | close every window but this one (the close prefix, below) | `!` in the target position: not this one (§3) |
| `# ! q` | reopen the last closed window — reserved, not implemented (§6) | `!` before the action: not close |
| `# =` | equalize every window's size | `=` |
| `# /` | flip the axis of the split that directly holds the active window (side by side ↔ stacked) | `/` is split |
| `# +` / `# -` | grow / shrink the active window | more, less |
| `# s` | show or hide the **s**cratchpad (below); with several buffers there, the next one each time | used all the time, so one key after `#` |
| `# S` | send this window's buffer to the scratchpad | Shift takes `s` further (§3): not a look at it, but into it |
| `# ! S` | bring the scratchpad's buffer back to a window | `!` before the action: not send |

`# +` and `# -` **re-arm** the prefix, as `| k` does (§5.12):
`# + + +` grows three steps. The first key after `#` sees the whole
table; once re-armed only `+` and `-` stay in it, and any other key
leaves the prefix and runs as usual. `Esc` only leaves it.

Growing moves the border of the split that directly holds the active
window, whatever its axis; with a single window there is nothing to
move. There is no resize mode any more. Its four commands
(`resize-grow-width`, `resize-shrink-width`, `resize-grow-height`,
`resize-shrink-height`), which pick the axis and can reach an outer
split, stay in the palette and on the command line, without a key, and
say so when there is no border on that axis.

**What ae opened** (the review, `*messages*`, `*help*`...) goes where a
`[[window_rule]]` says (docs/config.md, "Window rules"), and closing the
window with `# q q` undoes that: a window made for the buffer goes, and
focus goes back to the window you came from; the active window, where a
rule reused it, shows again the buffer it had, where you were in it. The
next `# q q` is an ordinary close. Choosing another buffer there (`* b`,
`Alt+b`, `Ctrl+o`) makes the window an ordinary one.

A rule can also put a buffer in a **side column**, on the left or right
edge. It has a number and `Alt+j`/`Alt+;` reach it, like any window, but
it isn't one of the splits: `/` and a direction, `# /`, `# +`, `# -` and
`# q !` don't work from it, and say so.

**The scratchpad** holds buffers outside the layout, for a note or
`*scratch*` beside the code
(docs/decisions/0026-placement-notifications-scratchpad.md §4). Each has
a window of its own that floats over the others, centred, and waits
hidden with its cursors and scroll:

- `# s` shows it, and goes to it. From another window it goes back to
  the one on screen; from the scratchpad itself, it hides it, and focus
  goes back to the window you came from. With several buffers, the one
  just hidden goes to the end of the line, so the next `# s` shows the
  next one. One at a time is on screen; `* #` lists them all, and
  `Enter` there shows that one.
- `# S` sends the active window's buffer there, hidden; the window
  stays, with the buffer it showed before. It is the next one `# s`
  shows. The review can't go there: hiding it would leave its session
  undecided.
- `# ! S` brings the buffer, seen as it is, to the window you came from,
  and takes it out of the scratchpad.

It stays on screen, dimmed, when the focus leaves it. The buffer stays
open while hidden, in `* b`, with `# s` in the keys' column. `# q q`
takes it out of the scratchpad, and it stays open; closing the buffer
closes its window there too.

**From a floating window** (the scratchpad's, or one a rule made
`float`), which isn't in the layout:

| Keys | What they do |
|---|---|
| `Alt+j` `;` `k` `l` | go to the nearest window that way, from the centre of the box; with none that way, back to the window you came from. It stays on screen |
| `# q j` `;` `k` `l` | close the window that way, by the same measure |
| `# 1`–`# 9`, `# q 1`–`9` | floating windows on screen are numbered after the others |
| `# Enter` | zooms it, as any window |
| `# +` / `# -` | grow / shrink its width and height, 5 points of the windows' area each, between 20 and 100 |
| `# =` | equalizes the splits, as always |
| `/` and a direction, `# /`, `# q !` | refused, with a message |

No direction leads to a floating window: `# s` or its number does.
`# q !` from another window closes the floating windows a rule opened,
and hides the scratchpad without emptying it. On a screen under 60
columns or 15 rows, a floating window takes the whole windows' area.

Right after `#`, every window shows its number, the same one `# q`
shows (below); `# 2` goes there. A lone window shows none: there is
nothing to pick, and the label would only hide its text. The numbers go away once the prefix is
re-armed, when the digits no longer mean anything. With no window of
that number, the echo area says so. Going to a window ends the zoom,
like any change of focus.

A nova janela sempre fica com o mesmo cursor/rolagem da janela que a
originou — editar depois em qualquer uma das duas não desloca o
cursor da outra errado: a outra janela mapeia sua posição através da
edição (`Cursor::after_change`), não refaz a edição do zero.

**Prefixo `/` ("dividir"):** divide a janela ativa, criando a nova à
esquerda/direita/embaixo/acima e dando foco a ela. Vive em
`[prefixes.split]`, com os mesmos radicais direcionais de sempre:

| Tecla | Ação |
|---|---|
| `j` | dividir à esquerda |
| `;` | dividir à direita |
| `k` | dividir embaixo |
| `l` | dividir acima |
| `-` | toggle the visual line wrap, in this buffer only (docs/decisions/0011-quebra-de-linha.md §1): it splits a long line to fit the window |

`Alt+/`, em `[universal]`, abre o mesmo prefixo — assim dividir
funciona também a partir do Insert, sem sair dele primeiro. `Esc`
cancela, como qualquer outro prefixo (§3, regra 4).

No ABNT2, a posição qwerty de `/` traduz pra `;` (regra 6, acima) —
então `;` **também** abre o prefixo dividir, além do `/` físico
dedicado do ABNT2 (uma tecla própria fora do grid de três linhas do
diagrama, perto do Shift direito, que por isso chega sem tradução,
já como `/`). As duas teclas físicas do ABNT2 convergem pro mesmo
`Key::char('/')` canônico — não é ambíguo, são duas teclas diferentes
levando ao mesmo lugar.

Qualquer uma das quatro direções de divisão (`/ j`/`;`/`k`/`l`, ou
`Alt+/` do Insert) com a janela de revisão ativa é recusada (com
aviso na echo area, não um erro silencioso) — a revisão só é
interativa como uma única janela (§5.10), então dividi-la deixaria um
segundo lado mostrando o mesmo buffer somente-leitura sem como
conduzir a sessão por ali. Mover o foco, dividir, fechar a janela
ativa ou abrir a revisão primeiro tira do zoom, se estiver nele — o
zoom nunca sobrevive a uma dessas quatro ações.

**Close prefix (`# q`):** closes a window other than the active
one, **focus staying where it is** (docs/decisions/0015-windows.md,
close-prefix amendment). It lives in `[prefixes.close]`, opened by `q`
in `[prefixes.windows]`, so `Alt+# q` reaches it from Insert:

| Key | Action |
|---|---|
| `j` / `;` / `k` / `l` | close the window to the left / right / below / above; with no window that way, a short message, and the prefix is gone |
| `1`–`9` | close the window showing that number |
| `q` | close this window |
| `!` | close every other window: not this one (§3). Buffers stay open |

While the prefix is pending, every window shows its number large in
its centre, like tmux's `display-panes`. The numbers follow the
layout, left to right and top to bottom, so the same layout always
gets the same numbers. The active window's own number closes it,
the same as `# q q`. `Esc` cancels; any other key cancels
without running. The digits mean something only after `#` and `# q`, so
they never meet `Alt+1`…`Alt+9`, reserved for workspaces. A prefix
shows the labels because it binds a number (`close-window-<n>`,
`focus-window-<n>`), not because of its name — the hint leaves the
numbers out, since the windows label themselves.

The rules of `# q q` hold for every one of them: the last window is never
closed; closing the review window ends the review session; closing
any window ends the zoom; a window's buffer stays open, and its
cursors (§5.12) go with it.

These keys are data, like any other table of the keymap: the palette
(§5.9) shows them, and a `keymap.toml` can remap or remove each one
(docs/config.md). Só `Backspace`/`Delete`/setas/`Tab` continuam fixos
— não são comandos com nome, são o próprio editor de texto de base,
sem o que uma tabela ou a paleta mostrariam.

**Buffers, Emacs-style.** Switching buffers is the alternate class
(it was `Ctrl+b` until §10's open decision was settled; `Ctrl+b` is
also tmux's default prefix, so inside tmux it never reached ae):

- `Alt+b` (`switch-buffer`) goes to the active window's previous
  buffer; pressing it again comes back: Alt alternates between two, so
  the command that switches is this one, not the list. Each window remembers its own
  previous buffer; with none yet, a short message says so.
- `* b` (`list-buffers`, §5.15) opens the buffer list, in the file
  selector's picker (`Ctrl+o`): every open buffer, most recently used
  first (the active window's own buffer on top, the selection starting
  on the one before it); typing filters, fuzzy, the file name weighing
  more than its directory; `Tab` completes the query to the selected
  name; `Enter` switches the active window to it; `Esc` cancels.
  `Delete` closes the highlighted buffer, whichever window shows it, and
  the list stays open. With unsaved changes it asks first, like
  `close-buffer`: `Delete` again on the same buffer closes it, and any
  other key is a no. `Backspace` only edits the query.
  `[+]` marks unsaved changes; special buffers are dimmed. With more
  than one window, a buffer on screen shows the keys that go to its
  window, by the number `#` puts on it: `# 2`, or `# 1 # 3` for one in
  two windows. One hidden in the scratchpad shows `# s`.
- **Special buffers.** Everything that isn't a file is a named special
  buffer, read-only, shown as `*name*` in the status line and the
  list: `*intro*` (§5.13), `*review*` (§5.10), `*sponsor*`,
  `*messages*` (`* >`), `*help*` (§5.16), `*config*` (§5.13). They're listed and switched to like any
  buffer. Switching away from the review's own window ends the review
  session, as `Ctrl+o` and `>close-buffer` from it do.

### 5.9 Paleta de comandos e linha de comando (Visual)

| Atalho | Ação |
|---|---|
| `* Space` | `list-commands`: the list of commands (§5.15), the palette |
| `>` | abre a linha de comando direta — uma linha na echo area, sem tela cheia (ver abaixo) |

The list is every command that can run on its own, with the user's
keymap applied — not only the ones with a key. Pure objects ("the
current line", "up to here") aren't listed: they only complete a
pending verb. A command without a key, by default (`intro`) or because
the user removed it in `keymap.toml` (`key = false`, docs/config.md),
shows its command-line form in the key column (`> intro`), and `Enter`
runs it directly. A destructive command (e.g. deleting the project's
history) uses the error colour, with a `!` prefix.

**Order.** With an empty search, the commands used lately come first,
then one titled section per area, following the classes of §4:
movement, editing, selections (`|`), windows (`#`, `/` and Alt),
buffers and files (Ctrl, `Alt+b`, `* b`), history and review (`@`, and
their lists in `*`), system. Inside a section they are sorted by key, with the ones without
a key last. Which area a command belongs to is data:
`crates/zigen/keymap/groups.toml`. A search has no sections; the best
match comes first, and a name typed in full before any other.

The area is said once. Without a search the section's title says it,
and the rows leave it out; the recent ones keep it, since they come
from different areas. With a search there are no titles, and every
row shows its area, dimmed.

Com a paleta aberta: `↑`/`↓` movem a seleção na lista (dando a volta
nas duas pontas), `Enter` executa o comando selecionado — com atalho,
exatamente como apertar a tecla dele, incluindo abrir um prompt se o
comando pedir algo (ex.: "ir para uma linha") ou armar um verbo/
unidade pendente que uma tecla seguinte completa normalmente (e que
`.` continua repetindo depois, como sempre) — e `Esc` fecha sem
executar nada. Qualquer outra tecla normal entra na busca (aproximada,
por nome ou descrição, sem diferenciar acentos nem maiúsculas);
nenhuma tecla chega à máquina modal enquanto a paleta está ativa, do
mesmo jeito que um prompt (regra 8, "a dica which-key segue a mesma
ideia de camada por cima da barra de status").

**A mesma paleta também é a linha de comando**
(docs/decisions/0013-linha-de-comando.md) — como o minibuffer do
Emacs: um lugar só pra descobrir (a busca de cima) e pra digitar
direto. Só os comandos que já tinham um prompt próprio antes disto
existir pedem argumento assim: `goto-line` (ir para uma linha),
`checkpoint-new` (criar um checkpoint, pelo nome), `checkpoint-restore`
(restaurar, pelo nome ou trecho dele) e `search` (buscar um texto).
Since docs/decisions/0017-search-and-replace.md, `replace` takes one
too: a sed-style expression (§5.11).
Os comandos do registro de IA (`ae-commands` — `edit`, `open_file`,
`search` da ferramenta, não o `search` daqui...) nunca aparecem na
linha de comando: os argumentos deles são pensados pra um agente, não
pra quem digita.

Digitar o nome exato de um desses quatro comandos seguido de um
espaço entra em **modo de argumentos**: a lista desaparece, e a linha
passa a mostrar `comando argumento`, com uma segunda linha logo
abaixo (a mesma área que mostraria o resto da dica which-key) com a
assinatura — nome e tipo do argumento (ex.: "linha: número"). `Tab`,
nesse modo, completa pelo tipo: só `checkpoint` tem de onde completar
hoje (cicla pelos nomes de checkpoint que batem com o que já foi
digitado); número e texto livre não têm nada pra completar. `Enter`
valida e executa — um argumento inválido (ex.: `goto-line` com um
texto que não é número) mostra o erro na mesma linha, **sem fechar a
paleta**, pra corrigir ali mesmo; `Esc` fecha sem executar nada, como
sempre.

Ainda na busca por nome (lista visível, antes do espaço), `Tab`
completa o nome **selecionado** e já entra em modo de argumentos
direto, se ele pedir algum — não precisa terminar de digitar o nome
nem apertar espaço à mão (`"goto"` + `Tab` já entra em modo de
argumentos pra `goto-line`).

`↑`/`↓` significam coisas diferentes nos dois modos, sem conflito:
na busca por nome (lista visível), continuam movendo a seleção; no
modo de argumentos (sem lista), navegam um **histórico persistido**
das linhas já executadas neste projeto (mais recente primeiro — o
mesmo princípio de `recent_files.json`, docs/config.md), como o
histórico de um shell.

**Apelidos** — `[aliases]` em `keymap.toml` (docs/config.md) — são
sinônimos curtos pra achar/digitar um comando (ex.: `w` pra `save`):
entram na mesma busca aproximada (por nome, descrição **e**
apelido), e a lista mostra os dois juntos ("salvar  ·  w"), nunca o
apelido no lugar do nome real — que é sempre o que a paleta grava no
histórico e o que de fato executa. One comes built in: `dnd`, for
`do-not-disturb` (§5.18). Yours add to it.

`"("` as the **first character, with the palette still empty**, starts
an Ashilla expression (docs/ashilla.md): the palette closes and the
direct command line below opens with `(` already typed, where `Enter`
evaluates it. No meio de um nome já digitado, ou dentro de um argumento, é
um caractere comum — buscar `"fn foo("` ou nomear um checkpoint
`"antes (v2)"` funcionam normalmente.

**`>` é a linha de comando direta**
(docs/decisions/0014-linha-de-comando-direta.md, emenda da tecla de
divisão) — como o `:` do Vim ou o `M-x` do Emacs: uma linha na echo
area, sem tela cheia (o texto do buffer continua visível por cima),
pra quem já sabe o nome do comando e não quer abrir a paleta só pra
digitar. Reaproveita o **mesmo motor de argumentos e o mesmo
histórico persistido** da paleta (§5.9 acima) — uma linha executada
por um caminho aparece no `Up`/`Down` do outro, e o apelido do
usuário (`[aliases]`) funciona igual nos dois. Tudo que a paleta já
faz no modo de argumentos (Tab completa por tipo, Enter valida e
despacha, um erro aparece ali mesmo sem fechar) vale igual aqui.

Era `/` antes da emenda da tecla de divisão (docs/decisions/
0015-windows.md) — essa tecla virou o prefixo "dividir" (§5.8), e
`>` lê como um prompt. `>` é o mesmo caractere em qwerty e ABNT2
(Shift+`.` nos dois, nenhuma tradução envolvida) — sem a história de
duas teclas físicas que `/` tinha (ver §5.8 agora).

**Pasting into a text line.** `Alt+y` pastes ae's own clipboard (what
`c` or `x` copied) into the open text line: the `>` line, the palette,
search, replace and the lists' filters; the terminal's paste (bracketed
paste) goes there too, never into the buffer behind it. A text line is
one line: a line break pasted into it is a space, except in search and
replace, which look for the text as it is. The text lines take their
keys before the key machine does, so they ask it what `Alt+y` means in
`[universal]`: a remap follows.

Pasting several lines into the `>(` line (or into the empty `>` line or
palette, when the text starts with `(`) evaluates each expression in
order, in your session's engine; it shows the last value, and stops at
the first error, saying which expression failed ("expression 2 of 3,
`(car n)`: ...").

The line is drawn with a space after the prompt (`> buffer`, `> (`,
`> !`, `> ?`). It is display only: not typed, not stored in the history.

O primeiro caractere digitado, com a linha ainda vazia, decide entre
quatro sinais:

| Sinal | Entra em | O que falta pra existir |
|---|---|---|
| (nome de comando) | busca/despacho por nome — igual à paleta, sem lista: `Tab` completa por prefixo contra o catálogo (nome e apelido); um candidato só completa direto, mais de um mostra a lista curta acima da linha (estilo Helix) | — |
| `(` | evaluate an Ashilla expression in your session (docs/ashilla.md, "The `>(` line"): `Enter` evaluates it, and the value goes to the echo area, or to `*ashilla*` when it doesn't fit | — |
| `!` | um comando externo, com proveniência | o executor de comandos com proveniência (docs/decisions/0006-ia-trabalha-pelo-nas.md §5) |
| `?` | "a tia" | ainda não existe (citada em §6/§7). Only here, as `>?`: in Visual `?` asks what keys mean (§5.16) |

`!` and `?` only show their fixed notice, once, on entering the
submode; no key after it repeats it. Em qualquer outra
posição (nome já começado, ou já dentro de um dos quatro submodos),
os três símbolos são caracteres comuns — mesma regra do `"("` da
paleta, generalizada pros três.

Um nome exato (já resolvido por apelido) seguido de `Enter`, sem
espaço nenhum digitado: se o comando pede argumento, entra em modo de
argumentos com o campo vazio — a assinatura aparece esperando o
argumento, **nunca** abre o prompt antigo (`@ n`/`g -`/etc. de
antes da paleta existir). Se não pede argumento, despacha direto —
mesmo resultado de selecionar esse nome na paleta sem argumento e
apertar `Enter`. Um nome que não bate com nada mostra "comando
desconhecido: ..." na própria linha, sem fechar.

`Esc` sempre fecha a linha de comando inteira, em qualquer um dos
quatro submodos — mais simples que a paleta (que volta um nível pra
dentro da busca).

### 5.10 Estado `Review` — o modo de revisão

Primeiro estado além de Insert/Visual/Sequential (§2/§5.4) — um
buffer somente leitura com os trechos alterados de uma sessão de IA
(ou de outro checkpoint escolhido), um por arquivo tocado
(docs/decisions/0008-modo-de-revisao.md). Aberto por `@ h`
(§5.14) ou `* h` (§5.15), nunca por uma tecla do próprio Visual, numa janela
nova ao lado da ativa (docs/decisions/0015-windows.md §5) — não mais
substituindo o buffer da janela ativa. That is the built-in rule; a
`[[window_rule]]` of yours can put it elsewhere (docs/config.md, "Window
rules").

**O estado modal segue o foco.** `Review` só vale enquanto a janela
da revisão é a ativa: mudar o foco pra ela (`@ h`, ou
`Alt+direção` indo até ela) entra em `Review`; sair da janela da
revisão por qualquer um desses mesmos caminhos volta pro `Visual`. As
teclas da tabela abaixo (aceitar/rejeitar/navegar por trecho) só
fazem algo com a janela de revisão ativa — na janela do código ao
lado, as mesmas teclas valem como `[visual]` normalmente. Fechar essa
janela (`Esc`, `# q q`, ou `# q !` a partir de outra janela) encerra
a sessão.

**Mecanismo: uma camada sobre o `[visual]` resolvido, não uma cópia
dele.** `[review]`, em `default.toml`, só declara o que é novo pra
este estado; o que ela **não** menciona cai no `[visual]` já
resolvido — com o `keymap.toml` do usuário por cima, não o
`default.toml` cru. Isso é o que faz um movimento remapeado pelo
usuário (`j`/`k`/`l`/`;`/`J`/`:`/`K`/`L`, docs/config.md) continuar
valendo dentro da revisão sem que `[review]` precise saber que foi
remapeado.

Dessa queda ficam de fora, **bloqueadas por nome de ação** (nunca por
tecla física — um movimento ou verbo remapeado continua bloqueado
pelo nome, não pela tecla original): qualquer verbo
(`delete`/`copy`/`cut`), `start-selection`, `select-all`, `paste`,
`repeat`, the undo family and the line keys (§5.2) — nenhum faz sentido num buffer que não se edita. Uma tecla
bloqueada avisa na echo area, nunca falha em silêncio.

| Teclas | Ação | Por quê, contra as regras do §3 |
|---|---|---|
| `h k` / `h l` | próximo / trecho anterior | `h` é uma unidade nova — "trecho alterado" — no mesmo mecanismo de `w`/`W` (§5.1): a direção usa as mesmas teclas que já significam "abaixo"/"acima", igual a `W k`/`W l` pra parágrafo; nenhum radical de movimento é redefinido (regra 1) |
| `H k` / `H l` | próximo / arquivo anterior | `H` (Shift de `h`) escala trecho → arquivo — regra 3, o mesmo salto de escala que leva palavra a parágrafo; só existe em `[review]`, porque "mais de um arquivo" só faz sentido aqui |
| `Enter` | aceita o trecho sob o cursor (marca como revisado, persiste) | reaproveita o que `Enter` já significa em todo outro estado — avançar/confirmar o que está pendente (Visual: entra no Insert; Sequential: executa a frase) |
| `u` | rejeita o trecho sob o cursor (desfaz, só no arquivo real, se o texto ainda for o que a IA deixou) | não é uma tecla nova: é o `u` de sempre (desfazer), com o alvo "o trecho atual" em vez de "a última transação" — mesmo significado, alvo diferente |
| `a` / `U` | accept / reject every hunk left | `a` is "all", as in `d a`; Shift takes `u` to the extreme (rule 3). The same two as in the replace prompt's step-through (§5.11) |
| `g h` | manda o trecho sob o cursor pra janela irmã (arquivo real, na linha certa), sem sair da revisão | vive em `[prefixes.go]` (§5.5), não em `[review]` — compõe "ir para" (`g`) com "trecho" (`h`), por isso continua global, inclusive fora da janela de revisão |
| `Esc` | sai da revisão, volta pro Visual | um degrau a mais na mesma cascata de `Esc` de sempre (cancela pendente; sem pendente, desfaz seleção; sem seleção, isto) |

`h` fica fixado como um radical do ae **inteiro**, não só da
revisão — "trecho alterado" — mesmo que hoje só `[review]` de fato
ligue algo a ele (ver §6). `H` não generaliza: "o próximo arquivo" só
faz sentido com mais de um arquivo em jogo, o que só a revisão tem.

**Depois de `u` com sucesso, a echo area diz se a rejeição já está no
disco ou só pendente** — nunca uma mensagem genérica: "Trecho
rejeitado e salvo." quando não havia buffer aberto pro arquivo (um é
aberto só pra isto e salvo na hora); "Trecho rejeitado; arquivo com
alterações não salvas." quando já havia um buffer aberto (a rejeição
entra ali, sem salvar sozinho — o usuário decide quando salvar, como
qualquer outra edição dele).

**`a` and `U`** act on the hunks not decided yet; the accepted ones
stay accepted. `U` makes one change per file (one undo step), with the
checks of `u`: a hunk whose text isn't what was left is refused, with
its whole group, and the others go on. The echo area counts what was
rejected, names the files left with unsaved changes, and says what was
refused and where.

**Grouped hunks** (docs/decisions/0017-search-and-replace.md §7): the
hunks of one multi-region edit — a replace, or the undo of one, by you
or by the AI through the `replace` tool — show together under a single
header ("replace 'foo' → 'bar' · 12 matches · author"), each with a
short "· line N" line of its own. The keys don't change, only their
target: with the cursor anywhere in the group (header or any of its
hunks), `Enter` accepts the whole group and `u` restores the whole
group as one change (one undo step in the file), refusing all of it if
any one hunk no longer is exactly what was left; `h k`/`h l` stop once
per group, at its header. `g h` still goes to the hunk under the
cursor (on the header, the group's first). A hunk that the group's edit shares with other edits (you
typed in a replaced line) stays on its own, outside the group.

**Um trecho pode ser "arquivo removido"** — o arquivo existia no
checkpoint e não existe mais (nem buffer, nem disco): aparece como um
trecho só, com o conteúdo antigo inteiro do lado `-`. `Enter` aceita
normalmente; `u` recria o arquivo com o conteúdo do checkpoint (mesma
mensagem salvo/pendente acima); `g h` não tem arquivo real pra abrir
— avisa em vez de abrir um buffer vazio numa linha que não existe.

A dica which-key de `[review]` é **persistente** na echo area
enquanto o estado for `Review` — ao contrário da dica de um
verbo/prefixo/unidade pendente (regra 8), que só aparece até a tecla
seguinte. A barra de status mostra `REVISÃO` no lugar de `VISUAL`/
`INSERIR`.

**When nothing is left.** Once every hunk was dealt with in this review
session, the summary says what was decided ("1 hunk accepted, 2
rejected — nothing left to review") instead of counting what remains.
Accepted hunks stay listed and can still be rejected; with no hunk
listed at all, the hint offers only `Esc`.

A paleta de comandos (§5.9) passa a filtrar pelo estado atual: os
comandos que só existem em `[review]` (aceitar, navegar por trecho/
arquivo) só aparecem na paleta dentro da revisão — fora dela não há
trecho nenhum pra agir sobre. `goto-hunk` (`g h`), por viver em
`[prefixes.go]`, continua global, em qualquer estado.

**Relação com a issue #9** (modos: contexto + capacidades): o
mecanismo de camada acima — `[review]` consultada primeiro, bloqueio
por nome de ação, o resto cai no keymap resolvido — é o primeiro
código real de "uma camada de teclas sobre outra" no ae, não só uma
analogia. Não generaliza (só existe esta camada, o bloqueio é uma
lista fixa em Rust, não há resolução de conflito) — isso fica pra
quando a issue #9 chegar, trocando esta camada única por N camadas
declaradas como dados.

### 5.11 Search and replace (`Space r`)

`Space r` (and the palette's `replace`, and `>replace`) opens a
two-field prompt in the echo area — search, then replacement — with a
live preview over the active window: each match's old text struck
through and dim, the new text right after it, the current match
highlighted, and "3 of 12" on the prompt's first line. Nothing touches
the buffer until you confirm, and `Esc` at any point leaves it
untouched. With a selection, only the selection is searched ("in
selection"). The read-only review buffer refuses it. A replace is
**one** change: one undo step, one journal group, whether every match
or only the accepted ones. The full design is
docs/decisions/0017-search-and-replace.md.

Like a prompt, it swallows every key: nothing reaches the modal
machine while it's open, so its Alt keys can't collide with
`[universal]`. Every key below except `Esc` and `Backspace` lives in a keymap
table — `[replace]` for the fields, `[replace_step]` for the confirm
step — and can be remapped in `keymap.toml` (docs/config.md).

**The fields (`[replace]`):**

| Key | Effect |
|---|---|
| characters / `Backspace` | edit the focused field; the preview follows |
| `Tab` / `Shift+Tab` | switch field |
| `Enter` in search | move to the replacement |
| `Enter` in replacement | replace every match |
| `Alt+Enter` | step through the matches one by one (below) |
| `Alt+r` | toggle regex (`$1`, `${name}`, `$$`, `\n` in the replacement) — VS Code's key, like the two below |
| `Alt+c` | case: smart → exact → ignore |
| `Alt+w` | toggle whole word — `w` is already ae's "word" unit |
| `Up` / `Down` | past queries, per project |
| `Esc` | cancel |

Before the replacement field is reached, matches are only
highlighted. No matches, or an invalid regex, show on the first line
in the warning/error color, and `Enter` stays in the prompt.

**The confirm step (`[replace_step]`)** — bare keys, like `[review]`,
on purpose with the same radicals, starting at the first match at or
after the cursor:

| Key | Effect |
|---|---|
| `Enter` | accept this match, go to the next undecided one |
| `u` | skip this match, go to the next undecided one |
| `k` / `l` | next / previous match without deciding |
| `a` | accept every undecided match and apply (`a` = "whole") |
| `U` | skip every undecided match and apply what was accepted (Shift intensifies `u`) |
| `Tab` | back to the fields; the decisions are kept if the query doesn't change |
| `Esc` | cancel everything |

When no undecided match is left, the accepted ones are applied
together. Accepted matches show only the new text, skipped ones only
the old.

**`>replace /pattern/replacement/flags`** — the same thing from the
command line (§5.9), sed-style: any delimiter, `\` escapes it; flags
`r` regex, `c` exact case, `i` ignore case, `w` whole word. The
preview follows what's typed; `Enter` replaces every match. With no
argument, `Enter` opens the `Space r` prompt.

### 5.12 Multiple selections (prefix `|`)

`|` is the selections prefix (docs/decisions/0018-multiple-selections.md):
it looks like a text cursor, the way `/` looks like a cut (§5.8). On
ABNT2 it is Shift + the key left of `Z`; it is in neither layout
diagram, so the qwerty-abnt translation leaves it alone, and it
arrives as plain text under both the Kitty protocol and the legacy
encoding.
It re-arms, like the windows prefix (§5.8)
(`"|" = { prefix = "selections", rearm = ["k", "l", "TAB", "j", ";"] }`):
after one of the keys that create or move cursors (`k l Tab j ;`), the
prefix stays armed, so `| k k k` adds three cursors. The first key
after `|` sees the whole table — an unknown one cancels, like any
prefix. Once re-armed, only those five keys stay in the prefix (the
which-key hint lists only them); any other key disarms it **and runs
as usual**: `| k k d w ;` deletes a word at three cursors, `| k k u`
undoes, `| k k Enter` enters Insert at three cursors. So `| u` removes
the primary only right after `|`. `Esc` only disarms it.

| Keys | Action |
|---|---|
| `\| k` | a new cursor one line below the primary, in the same column; it becomes the primary |
| `\| l` | the same, one line above |
| `\| Tab` | with no selection: every cursor selects the word under it. With one: the next occurrence of the primary's text (whole word when the selection is exactly a word, case-sensitive, wrapping around) is added as the new primary |
| `\| ;` / `\| j` | the primary moves to the next / previous selection, wrapping around |
| `\| u` | drops the primary selection; the next one becomes the primary |
| `\| a` | every occurrence of the primary's text — its selection, or the word under it — becomes a selection (whole word when the text is one, case-sensitive); the primary stays on its own |
| `\| f` | a prompt for a pattern: every match inside the selections (with none, in the whole buffer) becomes a selection; empty matches are left out |
| `\| /` | each selection becomes one selection per line it covers, line endings left out; lines it only crosses with nothing on them give none |
| `\| !` | inverts: everything the selections leave out becomes the selections |
| `\| Enter` / `\| U` | a prompt for a pattern: keep / discard the selections that contain a match. Needs selections; never leaves zero — then the prompt says so and stays open |

`| !` needs selections, and refuses when they cover the whole text.

The prompts of `| f`, `| Enter` and `| U` are the `Space r` prompt
(§5.11) with only the search field: the same `Alt+r` / `Alt+c` /
`Alt+w` options, the same history (`↑`/`↓`), and the matches
highlighted as the pattern is typed. The first line says what
`Enter` would do — `3 selections`, `keeps 2 of 3`, `removes 1 of 3`.
`Enter` does it; `Esc` puts every selection back. No command makes
more than **10,000** selections: past that it is refused, nothing
changes, and the echo area asks to narrow the selection first;
`| k`, `| l` and `| Tab` stop at the cap the same way.

`k`/`l` keep their meaning (down/up), `;`/`j` theirs (forward/back),
`Tab` goes to the next one, `a` is "all" as in `d a`, and `u` rejects,
as in the review: `| u` drops one selection, and Shift takes it to every
one that matches, `| U`. `!` is not, in the target position (§3): what isn't selected. The
primary is the one the view follows and the terminal cursor shows; the
others draw with
`ui.selection.secondary` (a muted background, not an underline —
underline means a link, and later a diagnostic) and
`ui.cursor.secondary`. The status line shows `N sel` while there is
more than one.

With several cursors, everything acts at each of them as **one
transaction**: moves, typing, `Backspace`/`Delete`, the verbs on a
selection or an object (`d w ;` deletes a word at each cursor), `y`
and `u`. `u` undoes the whole edit and puts back every cursor it was
made from. `c`/`x` keep one register part per selection; `y` gives
each cursor its own part when the counts match, and the whole text
(joined with newlines) at every cursor otherwise. A paste is one undo
step — with one cursor too. Typing with several cursors journals as
one group per session (until the cursors collapse or an undo), so
the review shows it as one block. `S` and `d a`/`c a`/`x a`
work on the primary alone. `Space r` over several selections searches each one on its own —
a match never crosses from one into the next — and its options line
says `in N selections`; a confirmed replace leaves one cursor. In
the review, `|` is blocked, like every key that edits the text.

### 5.13 Start screen

When ae opens with no file, it opens on `*intro*`, a special
read-only buffer (§5.8) with the start screen drawn over it, in the
spirit of Vim's intro screen: line 1 with the cursor, `~` on the empty
lines, the status line as usual (`*intro*`), and a block of plain text
in the middle — no backgrounds, boxes or headings:

```
                       ae

                  version 0.1.0
                     by 2gab
          ae is free software, GPL-3.0

             Sponsor ae development!
   type  >sponsor<Enter>  to support ae

   type  Ctrl+o           to open a file
   type  * Space          for all commands
   type  >                for the command line
   type  >scratch<Enter>  to try Ashilla
   type  / ç              to split the window
   type  @ h              to review AI changes
   type  Ctrl+q           to quit

    ● 394 hunks to review · 12 by claude-code
```

- The header lines are centered one by one; the "type" lines share
  one width and are centered as a block, so their three columns line
  up. The key column is as wide as the longest key plus two spaces.
- **Keys come from the keymap** (`Machine::command_catalog`), so a
  remap shows on the screen, and under `qwerty-abnt` the ABNT2 key
  shows (`ç`, not `;`). A key that the layout types as itself shows
  as itself: ABNT2's dedicated `/` key opens the split prefix (§5.8),
  so the screen reads `/ ç` rather than `; ç` — and so do the command
  palette and the which-key hints (`Machine::display_key`). A command left without
  a key drops its line.
- **The live line**, in the colour of whoever wrote the hunks, shows only while there
  are hunks with no accept/reject mark since the review checkpoint: the
  same checkpoint and hunks `@ h` opens on (§5.10), your own edits
  aside. It names the agent only for what is known to be the agent's:
  "● 394 hunks to review · 12 by claude-code"; "● claude-code · 3 hunks
  to review" when all of them are; "● 394 hunks to review" when none is
  (they came from a `git pull`, say). With nothing pending it isn't
  drawn at all. It refreshes on the idle tick when the journal
  changes.
- The screen is drawn in any window that shows `*intro*`. Keys do
  what they always do there: `Ctrl+o` opens a file in the window,
  `Alt+b`/`* b` switch away, and `*intro*` stays in the buffer
  list.
- **Start a new text:** entering Insert on `*intro*` (`Enter`,
  `Alt+Space`) opens a new empty `[no name]` buffer in the window,
  already in Insert; a paste does the same, with the pasted text. Its
  history key is the unnamed buffer's, as before.
- Never shown when a file is given on the command line, nor with the
  `start_screen` option off (docs/config.md) — ae then opens on the
  file, or on an empty `[no name]`.
- **Back to it:** `intro` (palette or `>intro`, no key), like Vim's
  `:intro`, switches the window to `*intro*`, creating it if it was
  closed. It also comes back by itself when closing the last real
  buffer (`>close-buffer`) leaves only special buffers, unless `start_screen`
  is off or it was `*intro*` itself being closed.
- In a terminal too small for the block, only the title and the version
  show.

`sponsor` (palette or `>sponsor`, no key) opens `*sponsor*`, a
read-only page, "How to support ae": star the repository, report problems and
suggest ideas, contribute code, and "sponsorship is coming soon". Like
every read-only buffer ae generates, it refuses edits ("This buffer
is read-only"), never shows `+`, and is drawn as plain text — only
the review buffer is drawn as a diff. Its
URL lives in one constant (`SUPPORT_URL`, `crates/ae/src/
sponsor.rs`), so it can later point to GitHub Sponsors.

`config` (palette or `>config`, no key) opens `*config*`: every option of
`config.toml`, with your file in a window beside it (docs/config.md, "The
config screen"). It is read-only as the others, and on it:

| Key | Does |
|---|---|
| `Enter` | changes the option under the cursor: toggles it, opens its values, or starts typing its number. On an option the project sets, or while a config file has an error, goes to that line |
| `u` | undoes the last change the screen wrote |
| up, down | go from option to option |

The other keys do what they always do. While a number is typed, digits and
`Backspace` edit it, `Enter` writes it and `Esc` leaves it as it was. In the
list of an option that holds several values, `Space` marks and unmarks.

### 5.14 Time (prefix `@`)

`@` is the time prefix: the authored history, checkpoints and the
review (docs/decisions/0005-historico-com-autoria.md,
0008-modo-de-revisao.md). It reads as "at a point in time", the
meaning it has in git's reflog syntax (`HEAD@{1}`, `@{yesterday}`),
and it joins ae's symbol family (§4).

`@` opens it in Visual and Review; `Alt+@` (`[universal]`) opens the
same prefix from any state, Insert included, the way `Alt+/` opens the
split prefix. In Insert a bare `@` is text.

| Keys | Action | Why this key |
|---|---|---|
| `@ n` | new named checkpoint of the project | **n**ew |
| `@ =` | diff between the two most recent checkpoints | `=` compares |
| `@ r` | restore a checkpoint | **r**estore |
| `@ -` | authorship — the current file's edit history (blame) | the line: who wrote it, and when |
| `@ h` | review — opens in a new window beside the active one, on the default checkpoint (§5.10); with one open, only focuses it | `h` is the changed hunk (§5.10) |
| `@ a` | `go-to-agent`: the terminal of the agent that waits for you (§5.18) | **a**gent; under `@`, with the review, is what an agent leaves for you |
| `@ z` | delete the project's history (asks for the confirmation word) | rare and destructive, far from the rest; the hint and the palette show it apart, in the alarm colour |

`a` alone means "all" (`g a`, `| a`), and there is no all of a point in
time: under `@`, and only there, it is the agent, as `r` is "replace" only
after `Space`.

The checkpoint list (`* @`) and the list of checkpoints to review from
(`* h`) are lists: §5.15.

Times are shown in the system's time zone. An automatic checkpoint is
labelled in the interface's language from what it is ("before the
claude-code session", "before restoring X"), never from stored text;
`@ r` finds one by its label, by its time as listed or by id.

The table is data, `[prefixes.time]` in `default.toml`. Its commands
stay system commands (`SystemAction`), named from a modal prefix; `z`
is declared `{ action = "history-delete", destructive = true }`. A key
outside the table cancels, like any prefix (§3, rule 4).

**How `@` arrives.** On US and ABNT2 alike `@` is Shift+2, on the
number row, outside the layout diagrams: the qwerty-abnt translation
leaves it alone. A bare `@` is plain text under every encoding. For
`Alt+@`, ae asks the Kitty keyboard protocol for
`REPORT_ALTERNATE_KEYS` as well as `DISAMBIGUATE_ESCAPE_CODES`: an
Alt+Shift combo then comes with the layout's shifted character, so
`Alt+Shift+2` is `Alt+@`, not `Alt+2`. A legacy terminal (tmux without
the protocol) sends `ESC @`, which is `Alt+@` too. The terminal tests
are in `crates/ae/src/key_encoding_tests.rs`. `Alt+#` (Shift+3) and
`Alt++` (Shift+`=`) arrive the same way.

### 5.15 Lists (prefix `*`)

`*` (Shift+8) is the list radical: a star already stands for "all of
them" in a file pattern. Each key after it is the radical of what is
listed. It lives in `[prefixes.list]`, in Visual and Review; `Alt+*`
(`[universal]`) opens the same prefix from any state, Insert included.

| Keys | Command | List | Why this key |
|---|---|---|---|
| `* Space` | `list-commands` | every command: the palette (§5.9) | `Space` is command |
| `* @` | `list-checkpoints` | the checkpoints, newest first: `Enter` compares the selected one with now, as text to read; `Alt+Enter` restores it (as `@ r`: it asks first over unsaved changes, and the restore is in the history, so it can be undone) | `@` is time |
| `* >` | `list-messages` | the messages: what the echo area showed and the notifications (§5.18), in the read-only `*messages*` buffer, newest first, in the window along the bottom | `>` is that area's prompt |
| `* h` | `list-hunks` | the same checkpoints, to review from: `Enter` opens the review (§5.10) | `h` is the changed hunk |
| `* b` | `list-buffers` | the open buffers (§5.8), with the keys that go to the ones on screen: `# 2` | **b**uffer, as in `Alt+b` |
| `* #` | `list-windows` | the open windows, by number (§5.8), then the ones hidden in the scratchpad; `Enter` goes to one | `#` is windows |
| `* *` | `list-lists` | the lists: every other key of this table; `Enter` opens one | `*` is list |

**Names.** Every list's command is `list-` and what it lists, and the
key after `*` is that thing's radical: `* b` is `list-buffers`, `* *`
`list-lists`. A command that opens a list is never named for what you
might do in it (switch, review, open).

**Former names.** Until 2026-12-22 some of these had other names:
`open-command-palette`, `checkpoint-list`, `message-history`,
`review-open-picker`, `switch-buffer` (the buffer list), and
`previous-buffer` (`Alt+b`). The key system lists them in
`[former-names]`, former name → command: typed on the `>` line they
still run the command, for now, but the palette doesn't show them,
search doesn't find them, and they aren't aliases (`[aliases]`, §5.9).
`switch-buffer` now names `Alt+b`'s command, so it is no former name:
the new meaning wins.

In a user's `keymap.toml` (docs/config.md) a former name keeps working
too: ae reads it as the command's name now, and says so once in the
echo area, naming the new one. A user's binding to `switch-buffer`
takes its new meaning, `Alt+b`'s command, and ae says so once, the
first time: "switch-buffer now switches to the previous buffer; the
list is list-buffers".

`* *` isn't a table of its own: it shows whatever else the prefix that
holds `list-lists` binds, so a list added or remapped in
`[prefixes.list]` is in it.

They are all drawn by the same view and move the same way: the arrows
choose, going around at the ends, typing filters where there is
something to filter, `Enter` picks and `Esc` closes.

Each list is named the same in `* *` and in the title of its box, where it has one:
commands, buffers, windows, checkpoints, messages, review.

**The box.** A list floats over the text in a box of box-drawing
characters, centred, about 60% of the screen's width (60 to 100
columns) and as high as what it has when it opens, up to 60% of the
screen's, which one with a preview always takes; neither typing nor
moving changes that. The text behind it stays, the
same characters in a dimmed colour, and the windows don't move; `Esc`
leaves the screen as it was. The list's name and its count (`87`, or
`9 of 87` while a filter hides some) are in the bar on top. Under it,
where there is something to type, the prompt: `›` and the filter. Then
the rows, the list's own keys, or a question about the list in their
place, and, where a command does the same as choosing the selected item,
that command as the `>` line takes it: `= >review-open`. A row is what
the item is, the letters the filter matched in the cursor's colour; the
palette adds its keys on the right, and the command's area, dimmed, where
no section title says it (§5.9). The selected row is light, with
everything on it in dark ink ([docs/fossa.md](../../docs/fossa.md)). A
list whose items have something to show has a
preview on the right: the checkpoints (`* @`, `* h`) show who made
each one, the files changed since and the first hunk in the
authorship colours. A terminal under 60
columns or 15 rows gets the same parts over the whole screen instead.
Every colour is a `ui.*` scope of the
theme (docs/config.md).

A text to read, like the comparison `* @` opens or `@ =`, scrolls with the keys that
move down and up in `[visual]`, `k` and `l` by default, and with the
arrows. A remap of those keys applies there too. Any other key closes
it.

`Alt+*` (Shift+8 on both layouts) arrives like `Alt+@` (§5.14).

### 5.16 Help (`?`)

`?` asks. In Visual and Review it takes the keys that follow and
explains them instead of running them:

| Keys | Answer |
|---|---|
| `?` + any keys | what they do together, then what each key means |
| `? Space` | pick a command: its description, its keys and its declared effect (`Space` is command) |
| `? ?` | this document, read-only, in the `*help*` buffer (asking about the asking) |

`F1`, from any state, and `>help` open the same document as `? ?`.

`? d -` answers

```
d - delete the current line · d delete (verb) · - line
```

The keys are read as they would run from the current state, with the
user's keymap: `?` waits while they are incomplete, showing what can
follow, like a pending prefix (the windows' numbers too), and answers as soon as they resolve or
can't. A combination that does nothing says so, and still says what
each key means. A system key works too: `? Ctrl+s` explains it and
saves nothing. `Esc` leaves without asking. The answer stays in the
echo area, which grows to hold it, until the next key; one that would
take more than 3 lines goes to the read-only `*answer*` buffer, in the
window along the bottom that `*messages*` uses too, and the focus stays
where it was.

What each key means is this key system's, not ae's:
`crates/zigen/keymap/radicals.toml` names the meaning of each key and
the few places where it is another one (`-` is "less" in `#`; a doubled
key is "this"; `!` is "not this one" after `# q` and `|`).

`!` reads in both of its positions (§3):

```
# ! q  reopen the last closed window (reserved) · # windows · ! not: the opposite of the action after it · q close
# q !  close the other windows · # windows · q close · ! not this one: the others
```

A reserved key (§6) answers with what it is held for, marked
reserved; pressing it only says it isn't done yet. The texts are the catalog keys `radical-<name>`. Shift
isn't in the table unless it changes the meaning: `J` is `j`, taken to
the extreme (rule 3). Alt and Ctrl are named by their class (§4).

`? Space` and `? ?` are data, `[explain]` in `default.toml`, read only
for the first key after `?`. That is their price: the keys under `Space`
can't be asked about as `? Space f`; `? Space` and the command's name
answer that. In Insert `?` is text.

### 5.17 Evaluate (prefix `,`)

Approved 21/12/2026, to be reviewed after use. `,` evaluates Ashilla
in the buffer, as `C-x C-e` does in Emacs: in Lisp's quasiquote a
comma means "evaluate this". It needs no Shift on qwerty or ABNT2.

| Keys | Evaluates |
|---|---|
| `, ,` | the expression at the cursor (doubled is "this", §3): the innermost list around it, or the list just before it, or the word there |
| `, a` | the whole buffer (`a` is "all", as after a verb) |
| `,` with a selection | the selection, at once, as a verb acts on one |

The selection case is data: `"," = { prefix = "evaluate", selection =
"evaluate-selection" }`. A prefix with `selection` runs that command
instead of opening when there is a selection, the way `d`, `c` and `x`
act on one.

It works in `.ashl` buffers and in `*scratch*` (`>scratch`, a
buffer to try Ashilla in); anywhere else it says so. As in Emacs,
`*scratch*` is there from startup, in the buffer list (`* b`) beside
`*intro*`, which stays the start screen; it holds one comment line,
";; scratch: Ashilla that isn't saved. Type an expression and press
, ,", and is never saved. The `scratch_at_start` option
(docs/config.md) turns that off; `>scratch` still opens it, in the scratchpad (§5.8),
where `# s` hides and shows it. It runs in your
session's engine, the same one as the `>(` line, with its capabilities
and limits (docs/ashilla.md). The value shows dimmed at the end of the
line where the expression ends (`⇒ value`) until the next edit, and in
the echo area; one too long for it goes to `*ashilla*`, in the window
along the bottom, and the focus stays where it was. An error is a
message.

`(` is not a radical. It opens the `>(` line (§5.9), and is kept only as
the object "parentheses" for the reserved `i`/`o` objects (§6),
`d i (`.

### 5.18 Notifications

docs/decisions/0026-placement-notifications-scratchpad.md §3. The answer
to a key goes to the echo area (rule 8). What happened on its own is a
**notification**: a box in the top-right corner, with who says it, when,
and the key that acts on it. It has no focus and takes no key: the key it
shows is a normal command, which works with or without it.

An **info** leaves by itself, on the time its bottom border shows. An
**alarm** (`▲`) stays until seen: its command ran, `* >` was opened, or
`! >` dismissed it. When the cursor is under the notifications, they move
to the bottom-right corner. On a terminal too small for boxes, one is a
line in the echo area, while that has nothing else to say.

| Keys | Command | What it does |
|---|---|---|
| `* >` | `list-messages` | every message and notification, with its time and source; `▲` marks an alarm, `◆` an agent, and what you hadn't seen stands out |
| `! >` | `dismiss-notifications` | puts away what is on the screen |
| `@ a` | `go-to-agent` | focuses the terminal of the agent the notification is about; with several, the one that came last. In `*messages*`, the one of the cursor's row. With no notification there, the agent that waits |
| none | `do-not-disturb`, alias `dnd` | on, nothing pops up; everything still goes to `* >` |

`>dnd` turns do not disturb on, and off again. `>dnd 30m` turns it on for
that long (`90s`, `2h`, `1h30m`), and again sets a new end. It lasts for
the session. While it is on, the active window's status line shows `dnd`,
with how many alarms it holds: `dnd 2`. They show when it ends; infos that
passed don't. The `notification_allow` option (docs/config.md) lists who
gets through anyway.

While the terminal is out of focus, a notification also goes to the
desktop, in Kitty (docs/config.md, "Desktop notifications").

## 6. Teclas reservadas (não implementadas)

| Teclas | Reservadas para |
|---|---|
| `i` / `o` | objetos "dentro de" e "em volta de" (como o `i"` e o `a(` do Vim); `(` will be the object "parentheses" there (`d i (`), never a radical (§5.17) |
| `h k` / `h l` | em buffers comuns (fora da revisão): um futuro "próxima/anterior mudança" — `h` já significa "trecho alterado" (§5.10), contra o checkpoint mais recente, presumivelmente; não decidido, só reservado |
| números `0`–`9` | contagem antes de um comando (ex.: `3 w ;`) |
| `m` | prefixo livre para atalhos do próprio usuário, vazio por padrão |
| `g c` | ir para uma posição em caracteres |
| `g f` | ir para a definição de uma função (LSP) |
| `Espaço t` | falar com a IA (a "tia") |
| `* .` | the command history (planned 21/12/2026): the commands that ran, yours and an agent's, with author and effect; `Enter` runs one again. `.` is repeat, so `* .` reads as "the list of what can be repeated". Not in the keymap yet, and not to be used for anything else |
| `Alt+1` … `Alt+9` | workspaces (a later feature); the bare digits after `#` and `# q` are windows and never collide with these |
| `# ! q` | reopen the last closed window: not close (§3). Unlike the rest of this table it is in the keymap, `{ reserved = "reopen-window" }` in `[prefixes.windows-not]`, so the hint after `# !` and `? # ! q` show it, marked reserved |

## 7. O que não está implementado, e por quê

- **`Espaço t` (falar com a IA):** não há IA integrada neste marco
  (ver README, Marco 4) — não tem pra onde apontar ainda.
- **`g c` / `g f`:** `g c` (posição em caracteres) não tem um caso de
  uso claro ainda; `g f` depende de um cliente LSP, que não existe
  neste marco.
- **Objetos "dentro de"/"em volta de" (`i`/`o`) e contagem numérica:**
  reservados deliberadamente — ver §6. Adicioná-los aumentaria a
  gramática do verbo+objeto sem necessidade comprovada ainda.

## 8. O que aprendemos com cada referência

- **Vim:** a gramática verbo + movimento (`d` + `w` = apagar uma
  palavra) é a ideia central deste redesenho — um pequeno número de
  verbos que aceitam o mesmo conjunto de movimentos como objeto, em
  vez de um atalho por combinação. `.` (repetir o último comando que
  alterou o texto) vem de lá também.
- **Emacs:** comandos com nome e docstring (regra 7), prefixos de duas
  teclas (`C-x` no Emacs real; `g`/Espaço aqui) e `C-g` como cancelar
  universal — nosso `Esc` cancela verbo, prefixo, unidade ou (sem nada
  pendente) uma seleção ativa, do mesmo jeito. `kill-line`/`kill-ring`
  também inspiram "apagar copia pra área de transferência".
- **VS Code:** a paleta de comandos (todo comando é descobrível por
  nome, não só por atalho) e atalhos que mudam de significado por
  contexto — aqui, o contexto é o estado (Visual/Insert/Sequential) e
  o que está pendente (verbo, prefixo, unidade).
- **xah-fly-keys:** teclas posicionadas por frequência de uso real
  (não pela ordem alfabética do nome em inglês) e `Espaço` como tecla
  líder acessível com o polegar — os dois já eram verdade no nas-keys
  antes deste redesenho, e continuam.

## 9. Como alterar este sistema

1. **Mude primeiro este documento (`crates/zigen/SPEC.md`).** Se a mudança
   quebra uma regra da §3, pare e pense de novo — as regras existem
   pra manter o sistema previsível.
2. **Depois, `crates/zigen/keymap/default.toml`** — a tecla, o
   objeto ou o prefixo novo. Um movimento horizontal ou vertical novo
   só precisa de uma linha em `[visual]`: o objeto correspondente é
   derivado dali (§5.3), não se declara separado.
3. Se a mudança precisar de lógica nova (não só de dados), ela vai em
   `crates/ae-keys/src/machine.rs` — só se for genérica (vale pra
   qualquer verbo/unidade/prefixo), nunca uma tecla específica
   hardcoded. Um nome de ação/verbo/unidade/objeto/comando de sistema
   novo entra na lista de `all_command_names` (ADR 0016 §2), com a
   descrição em inglês na chave `command-desc-<nome>` de
   `crates/ae-translations/catalogs/en.ftl` (pt-BR fica a cargo de quem
   traduzir, não bloqueia o PR).
   A command that runs on its own also goes in one group of
   `crates/zigen/keymap/groups.toml`, the palette's section (§5.9).
   A key used for the first time also needs its meaning in
   `crates/zigen/keymap/radicals.toml` (§5.16).
4. **Mantenha os testes passando** (`cargo test -p ae-keys`) e cubra
   o comportamento novo com um teste. Se o comportamento de uma tecla
   existente mudar, ajuste o teste correspondente e explique por quê
   no commit.
5. Se a mudança afeta `ae` (uma ação nova que precisa de um
   método do `Document`, por exemplo), ela só deveria mexer em
   `crates/ae/src/app.rs` — nunca direto em `ae-keys` nem em
   `ae-text`, que não se conhecem.

## 10. Decisões em aberto

- ~~**`Ctrl+b` (trocar de buffer) talvez pertença à classe
  alternar.**~~ Decided (2026-12-14): it does. `Alt+b` goes to the
  window's previous buffer, `* b` opens the buffer list, and
  `Ctrl+b` is gone — it is also tmux's default prefix, so inside tmux
  it never reached ae. See §5.8, "Buffers, Emacs-style", and
  docs/decisions/0015-windows.md, buffers amendment.

# Configuração do ae

Esta é a referência da configuração em camadas do ae — a decisão
está em `docs/decisions/0007-configuracao-em-camadas.md`; este
documento é só a implementação em dados (camada 1: `config.toml` e
`keymap.toml`), não as razões por trás dela.

Sem nenhum arquivo de configuração, o ae se comporta exatamente como
hoje — nada muda até você criar um dos arquivos abaixo.

## Onde os arquivos ficam

```
$XDG_CONFIG_HOME/ae/config.toml    # opções de comportamento, usuário
$XDG_CONFIG_HOME/ae/keymap.toml    # atalhos, usuário
$XDG_CONFIG_HOME/ae/theme.toml     # destaque de sintaxe, usuário
$XDG_CONFIG_HOME/ae/init.ashl      # your own commands, in Ashilla (below)
<raiz-do-projeto>/.ae/config.toml  # opções de comportamento, projeto (restrito)
```

`$XDG_CONFIG_HOME` é `~/.config` quando a variável não está definida
— mesmo fallback manual que `AE_KEYBOARD_LAYOUT` e o histórico
(`$XDG_STATE_HOME`) já usam. A raiz do projeto é a mesma que o
histórico já identifica: a raiz do repositório Git, se houver um, ou
o diretório onde o ae foi iniciado.

**Não existe `keymap.toml` nem `theme.toml` de projeto.** Atalhos e
destaque de sintaxe são seus, não do código que você está editando.
Nor is there a project `init.ashl`: a project can't run code in ae.

## Ordem de prioridade

```
padrão do ae  <  usuário  <  projeto  <  sessão (ainda não implementada)
```

Cada camada só sobrescreve as opções que ela declara; o resto
continua valendo da camada anterior. Um `.ae/config.toml` com
`tab_width = 2` muda só o `tab_width` — qualquer outra opção que o
seu `~/.config/ae/config.toml` tenha definido continua valendo.

## Configuração recuperável

Cada camada é lida e validada **por inteiro e separadamente** antes
de qualquer valor ser aplicado:

- `config.toml`/`keymap.toml`/`theme.toml` do usuário são a única
  camada de verdade que a abertura normal do ae tem. Se qualquer um
  dos três tiver um erro, **nada** é aplicado — a configuração em uso
  continua a mesma de antes (na abertura, o padrão embutido do ae) —
  e o(s) erro(s) aparece(m) na echo area, com arquivo, linha e coluna
  quando fizer sentido.
- `.ae/config.toml` (projeto) é **isolado**: um erro nele nunca
  descarta a configuração do usuário. Só a camada de projeto é
  ignorada (fica valendo padrão + usuário); o erro ainda aparece na
  echo area, pra você saber que ela não foi aplicada.
- **O ae abre normalmente mesmo assim**, nos dois casos. Um erro de
  configuração nunca é motivo pra recusar abrir.

## `config.toml`

### Opções

| Opção | Tipo | Padrão | Vale no projeto? | O que faz |
|---|---|---|---|---|
| `keyboard_layout` | `"qwerty"` \| `"qwerty-abnt"` | `"qwerty"` | não | Layout físico do teclado — mesma opção que a variável de ambiente `AE_KEYBOARD_LAYOUT` já controla. Se a variável estiver definida, ela vence (é uma troca rápida, só desta sessão); sem ela, vale o que `config.toml` disser. |
| `tab_width` | inteiro, 1 a 16 | `4` | **sim** | Quantas colunas `Tab` insere, quando `indent_with_spaces` for `true`. Com `indent_with_spaces = false` (o padrão), esta opção não tem efeito — `Tab` insere um caractere de tabulação, não espaços. |
| `indent_with_spaces` | booleano | `false` | **sim** | Se `Tab` insere `tab_width` espaços (`true`) ou um caractere de tabulação (`false`, o que o ae já fazia antes desta opção existir). |
| `line_numbers` | booleano | `true` | não | Se a régua de números de linha aparece à esquerda do texto. The margin's marks (docs/fossa.md) stay either way. |
| `syntax` | booleano | `true` | não | Se o destaque de sintaxe (`theme.toml`, abaixo) é aplicado. Desligada, nenhuma extensão destaca nada. |
| `theme` | `"fossa"` \| `"fossa-matrix"` | `"fossa"` | no | The built-in theme: `fossa-matrix` has the code all in aqua (docs/fossa.md, "The code"). Your `theme.toml`, if there is one, goes over it. |
| `wrap` | `"auto"` \| `"on"` \| `"off"` | `"auto"` | não | Quebra de linha visual (docs/decisions/0011-quebra-de-linha.md) — `"auto"` liga em `.md`/`.txt`, desliga no resto; `"on"`/`"off"` forçam um lado em qualquer arquivo. `/ -` (ver `crates/zigen/SPEC.md`) liga/desliga por cima disto, só na sessão atual. |
| `language` | `"en"` \| `"pt-BR"` | nenhum (usa o locale do sistema, depois inglês) | não | Catálogo de mensagens da interface (docs/decisions/0016-i18n.md). Without this option, ae reads the system locale from `LC_ALL`, then `LC_MESSAGES`, then `LANG` (the first one set and not empty); if none is set, or the one found names no catalog, English. Diferente das outras opções, um valor aqui precisa ser exatamente um dos catálogos existentes — não há "valor desconhecido cai no padrão em silêncio" pra esta, porque é o usuário escrevendo, não o sistema detectando. |
| `dim_inactive_windows` | booleano | `true` | não | Se o texto, o destaque de sintaxe e a régua de uma janela inativa aparecem apagados, pra deixar óbvio qual janela está ativa com várias abertas (docs/decisions/0015-windows.md, emenda de estilo da janela ativa). The modeline doesn't depend on it: only the active window's has the mode's block (docs/fossa.md, "The modeline"). |
| `start_screen` | boolean | `true` | no | Whether ae opens on the start screen when no file is given on the command line (crates/zigen/SPEC.md §5.13). Off, ae opens straight on the empty buffer. |
| `[[window_rule]]` | array of tables | the built-in rules | no | Where a buffer that ae opens goes: beside, below, in a column on the edge, floating, in the scratchpad, in the active window. See "Window rules" below. |
| `scratch_at_start` | boolean | `true` | no | Whether `*scratch*`, the buffer to try Ashilla in, exists from startup, as in Emacs, in the buffer list (`* b`) behind what ae opened on (crates/zigen/SPEC.md §5.17). Off, it exists only once `>scratch` opens it. Either way `>scratch` shows it in the scratchpad, by the built-in rule. |
| `notification_seconds` | integer, 1 to 60 | `5` | no | How long an info notification stays on the screen, in seconds (an alarm stays until you see it) |
| `notification_allow` | list of strings | `[]` | no | The sources whose notifications get through `do-not-disturb` (alias `dnd`), as their title shows them: `["claude-code", "disk"]` |
| `desktop_notifications` | `"auto"` \| `"on"` \| `"off"` | `"auto"` | no | Whether notifications also go to the desktop while the terminal is out of focus. `"auto"`: when ae runs in Kitty. See "Desktop notifications" below. |
| `modeline_arrow` | `"auto"` \| `"on"` \| `"off"` | `"auto"` | no | Whether the modeline's blocks end in an arrow (docs/fossa.md, "The modeline"). The arrows are the Powerline glyphs U+E0B0 and U+E0B2, which the font must have, or the terminal draw. `"auto"`: in Kitty, which draws them itself (`KITTY_WINDOW_ID` is set, or `TERM` is `xterm-kitty`). Off, the same blocks have straight edges. |
| `spinner` | boolean | `true` | no | Whether the modeline's sign of an agent at work moves, about eight times a second. Off, or with the terminal out of focus, it stands still (`⣿`). |
| `record_prompts` | boolean | `true` | no | Whether ae keeps the text of what you ask an agent, in the project's local history, so that a hunk can say which request made it (docs/observacao.md, "`prompts.jsonl`"). Off, it keeps only that there was a request, and when. It counts from the next prompt, with no need to open anything again; what was kept before stays. While `config.toml` has an error, no text is kept: it may say `false`. |
| `scratchpad_width`, `scratchpad_height` | integer, 20 to 100 | `60` | no | The size a floating window opens with, the scratchpad's (`# s`, crates/zigen/SPEC.md §5.8) or a rule's `float`, in percent of the windows' area. `# +` and `# -` resize one that is open; a new value here is for the next to open |

`keyboard_layout`, `line_numbers`, `syntax`, `theme`, `wrap`, `language`,
`dim_inactive_windows`, `start_screen`, `scratch_at_start`,
`notification_seconds`, `notification_allow`, `desktop_notifications`,
`modeline_arrow`, `spinner`, `record_prompts`,
`scratchpad_width`, `scratchpad_height` e `[[window_rule]]` não valem em
`.ae/config.toml` (ver "Projeto é restrito" abaixo) — são sobre
quem está editando, não sobre o projeto.

### The config screen

`>config` opens `*config*`, with every option above, and your
`config.toml` in a window beside it (the built-in rule for the buffer
`config.toml`; with no room beside, only the screen opens). Closing the
screen closes the file's window too.

A row has the option's name in your language, its key, and its value, in
bold when it isn't the default. At the right, where a value that isn't the
default comes from: `yours :6`, with the line. One the project's file sets
always says so, `project :2`. In a narrow window the keys go.

`Enter` changes the option under the cursor:

| The option is | `Enter` |
|---|---|
| a boolean | toggles it |
| one of a few values | opens them, on the one after the current. The last line of the list is what `Enter` will write, and where |
| a number | types over it in the row. `Enter` again writes it, if it is in the option's range; `Esc` leaves it |
| a list (`notification_allow`) | opens the agents ae knows; `Space` marks and unmarks, `Enter` writes |

The change is saved at once in **your** file and takes effect as if you had
saved it by hand; `u` on the screen undoes it. Only the value changes: your
comments, spacing, quotes and line endings stay. An option that wasn't in
the file goes after the last plain one, before the first `[[window_rule]]`.
The screen writes nothing while your file has changes you didn't save, and
undoes nothing if the file was changed since.

It works the other way too: while the screen is open, a config file saved
in ae or changed by anything else is read again, and the screen follows. ae
looks at the disk every few seconds, and when the terminal gets the focus.

**The project's options.** Yours has no effect on one the project's
`.ae/config.toml` sets, so `Enter` there opens the project's file at its
line and writes nothing. That file is shown under yours.

**An error** in a config file is at the top of the screen, and at its line.
ae goes on with the last configuration that worked, which the screen shows
dimmed; nothing can be changed there until it's fixed, and `Enter` goes to
the line.

`keymap.toml`, `theme.toml` and `[[window_rule]]` aren't on the screen. What
only matters when ae opens (`start_screen`, `scratch_at_start`) counts from
the next time, and `AE_KEYBOARD_LAYOUT` still wins over `keyboard_layout`.

### Window rules

A `[[window_rule]]` says where a buffer **a command opens** goes: the
review, `*messages*`, `*help*`, a package's own. The buffers you choose
yourself (`* b`, `Alt+b`, `Ctrl+o`) open in the active window, and no
rule runs.

```toml
# The review under the code, instead of beside it.
[[window_rule]]
buffer = "*review*"
open = "below"
size = 40

# The help in a column on the right.
[[window_rule]]
buffer = "*help*"
open = "side"
edge = "right"
columns = 80

# Whatever a package opens floats, unless a rule above names it.
[[window_rule]]
kind = "package"
open = "float"
width = 70
height = 50
```

| Field | Value | For |
|---|---|---|
| `buffer` | the buffer's name, as shown: `"*review*"`; or `"config.toml"`, your file beside the config screen | matching; exactly one of `buffer` and `kind` |
| `kind` | `"review"`, `"output"` (`*messages*`, `*ashilla*`, `*answer*`), `"page"` (`*intro*`, `*help*`, `*sponsor*`, `*config*`), `"file"` (`config.toml`, opened by `>config`), `"scratch"`, `"package"` | matching |
| `open` | `"here"`, `"right"`, `"left"`, `"below"`, `"above"`, `"side"`, `"float"`, `"scratchpad"` | required |
| `size` | 10 to 90, percent of the window it splits; default 50 | `right`, `left`, `below`, `above` |
| `edge` | `"left"` or `"right"` | required by `side` |
| `columns` | 10 to 200; default 40 | `side` |
| `width`, `height` | 20 to 100, percent of the windows' area; default `scratchpad_width` and `scratchpad_height` | `float`, `scratchpad` |
| `share` | a name: rules with the same one use the same window | `right`, `left`, `below`, `above` |
| `focus` | boolean, default `true`: whether opening goes there | all but `here`, `float` and `scratchpad`, which always do |

The first rule that matches wins: yours, in the order you wrote them;
then what a package suggests for the buffer named after it
(docs/ashilla.md, "The manifest"); then the built-in ones, in
[`crates/ae-config/window-rules.toml`](../crates/ae-config/window-rules.toml).
A buffer no rule names opens in the active window. Put the exception
first; `ae --check-config` warns about a rule that can never match.

In TOML, plain options must come before the first `[[window_rule]]`:
after it, they belong to the rule.

**The places:**

- **`here`**: the active window shows it.
- **`right`, `left`, `below`, `above`**: splits the active window. If
  either half would have under 20 columns or 5 rows, it opens `here`.
- **`side`**: a column on the edge of the screen, as tall as the
  windows' area. It isn't one of the splits, so growing, flipping and
  equalizing them don't touch it. There is one per edge, and a second
  buffer for the same edge takes its place. If it would leave the splits
  under 40 columns, it opens as a split on that side.
- **`float`**: a window over the others, centred, on screen until you
  close it.
- **`scratchpad`**: the same, in the scratchpad, where `# s` hides and
  shows it (crates/zigen/SPEC.md §5.8). It takes the place of the one on
  screen. The review can't go there; it can `float`.

A buffer already on screen isn't opened twice: the rule's `focus`
decides whether you go to it. One the scratchpad holds shows there,
whatever its rule. From a side column or a floating window, a split
divides the window you came from.

**Closing** what a rule opened undoes it. `# q q` (or `Esc` in the
review) removes a window the rule created, whatever it shows by then,
and goes back to the window you came from. A window the rule reused
(`here`) gives back the buffer it had, with the cursor and scroll this window
had in it when the rule took it (another window may have moved since), and
stays; `# q q` again is an ordinary close. From one read-only page to
the next, what comes back is what you had before the first.

Once you choose another buffer in such a window, it is yours: no rule
replaces what you put there.

### Desktop notifications

While the terminal is out of focus, what ae notifies also goes to the
desktop, through Kitty's own notifications (OSC 99). Clicking one goes
to ae's window, and seeing it in ae closes it on the desktop.
`do-not-disturb` silences both.

The title is who tells, after the same mark as on the screen: `◆` an
agent, `▲` an alarm, `✗` an error, nothing for background work. ae also
says how long it stays: `notification_seconds` for one that leaves by
itself, and no limit for an alarm. The desktop may have a rule of its own.
For dunst in fossa's colours, see "The terminal in fossa" below.

`"auto"` looks for `KITTY_WINDOW_ID`. Inside tmux that variable comes
from where the tmux server started, and over SSH it doesn't come at all:
`"on"` and `"off"` settle it.

**Inside tmux** (3.3 or later) it needs this in `tmux.conf`:

```tmux
set -g allow-passthrough on
set -g focus-events on     # then detach and attach again
```

Without `focus-events`, ae never learns that it lost the focus, and
sends nothing. With `allow-passthrough on`, tmux passes a notification
on only while ae's pane is visible: from a tmux window you aren't looking
at it is dropped, and ae can't tell. `set -g allow-passthrough all`
covers that case, and lets any program in a hidden pane write to the
terminal in the same way.

### Projeto é restrito

`.ae/config.toml`, na raiz do projeto, é pra combinar convenções de
formatação entre quem edita o mesmo código — nunca pra mudar como o
ae se comporta como programa:

- nunca executa código — é só dados, como o resto;
- só aceita as opções marcadas "sim" na tabela acima; qualquer outra
  é um **erro de validação** (o arquivo inteiro falha a carregar),
  não um valor ignorado em silêncio;
- nunca muda teclas, permissões ou integrações — não existe
  `keymap.toml` de projeto.

### Erros

Uma chave desconhecida ou um valor fora do esperado aponta o arquivo,
a linha e a coluna, e sugere o nome certo quando for parecido:

```
/home/alguem/.config/ae/config.toml:2:1: chave desconhecida: "tabwidth" (você quis dizer "tab_width"?)
```

Uma opção fora do permitido em `.ae/config.toml`:

```
projeto/.ae/config.toml:1:1: a opção "line_numbers" só vale na configuração do usuário, não no projeto
```

### Exemplo

```toml
# ~/.config/ae/config.toml
keyboard_layout = "qwerty-abnt"
tab_width = 2
indent_with_spaces = true
line_numbers = true
wrap = "on"
```

```toml
# <projeto>/.ae/config.toml — só as opções marcadas "sim" valem aqui
tab_width = 2
indent_with_spaces = true
```

## `keymap.toml`

Aplicado **por cima** de `crates/zigen/keymap/default.toml` —
você só escreve as diferenças, nunca o keymap inteiro. O merge é por
tabela: `[visual]`, `[prefixes.go]`, `[system]`, `[prefixes.time]`,
`[universal]` etc. se combinam uma a uma com a tabela correspondente do
padrão. `[universal]` is the Alt class, what works from every state:
moving between windows, the previous buffer, the Alt form of the `#`,
`/`, `@` and `*` prefixes, and `F1`. The other window keys are
`[prefixes.windows]`, `[prefixes.close]` and `[prefixes.split]`; see
`crates/zigen/SPEC.md` §5.8. Someone whose window manager already takes
Alt can remap them:

```toml
[universal]
"M-b" = false              # Alt+b no longer goes to the previous buffer
"M-z" = "zoom-window"      # Alt+z zooms, as "# Enter" does
```

A prefix can hold another one (`q = { prefix = "close" }` in
`[prefixes.windows]` is `# q`). One that leads back to itself is an
error.

`Page Down` and `Page Up` are `<pagedown>` and `<pageup>` in
`[universal]`. `Shift+Enter` is `S-RET`; it only arrives where the
terminal reports it, and a table that doesn't bind it takes it as `RET`.

```toml
[universal]
"<pagedown>" = "half-page-down"   # half a screen, as "p k"
```

`F1` is `<f1>`, also in `[universal]`; `<f1>` to `<f12>` can be bound in
any table.

The lists are `[prefixes.list]` (crates/zigen/SPEC.md §5.15). `* *`
(`list-lists`) shows whatever else that table binds, so a list you add
there is in it. `# 1` to `# 9` are `focus-window-1` to `focus-window-9`
in `[prefixes.windows]`; a prefix that binds one, or a
`close-window-<n>`, shows the numbers on the windows.

`?` is `explain-keys` in `[visual]`: the keys after it are explained,
with your keymap, instead of run (crates/zigen/SPEC.md §5.16).
`[explain]` is what the first key after it opens instead, by default
`SPC = "help-command"` and `"?" = "help"`. Its values are commands of the
kind `[system]` takes; any other is an error:

```toml
[explain]
SPC = false        # "? Space f" now explains "Space f"
"h" = "help"       # the manual is "? h" too
```

What each key means on its own comes with the key system
(`crates/zigen/keymap/radicals.toml`), not from `keymap.toml`: a key you
bind that the table doesn't have is explained by what it runs alone.

`[replace]` and `[replace_step]` are the keys of the search-and-replace
prompt (`Space r`, docs/decisions/0017-search-and-replace.md §1): the
first for its two fields (Tab, Enter, Alt+Enter, the Alt toggles,
Up/Down history), the second for the step-through confirm step (the
same radicals as `[review]`). Their values are the `replace-*` action
names from `default.toml`; an action put in the wrong one of the two
tables is a validation error. `Esc` and `Backspace` are fixed and
can't be remapped there, so the prompt always has a way out:

```toml
[replace]
"M-r" = false                    # Alt+r no longer toggles regex
"M-x" = "replace-toggle-regex"   # Alt+x does
```

### Sobrescrever um atalho

Redeclare a tecla com o valor novo — mesmo formato de
`default.toml` (ver `crates/zigen/SPEC.md`):

```toml
[visual]
j = "move-right"   # "j" passa a mover pra direita, em vez de esquerda
```

### Remover um atalho

Uma chave com o valor **`false`** remove o que o padrão declarava
pra aquela tecla, em vez de substituir por outra coisa:

```toml
[visual]
j = false   # "j" não faz mais nada em Visual
```

Isso vale em qualquer tabela de atalhos, incluindo dentro de um
prefixo:

```toml
[prefixes.go]
g = false   # "g g" (início do arquivo) deixa de existir
```

### Validação

Depois do merge, vale a mesma validação que o `default.toml`
embutido já passa: toda tecla precisa ter um formato reconhecido
(ver `crates/zigen/SPEC.md` §2), e todo comando citado (ação, verbo, unidade,
prefixo) precisa existir. Um comando inexistente:

```
/home/alguem/.config/ae/keymap.toml: ação desconhecida no keymap: "voar"
```

Dois nomes de ação descontinuados ainda são aceitos, por
compatibilidade — `prompt-goto-line`/`prompt-search`, renomeados pra
`goto-line`/`search` (docs/decisions/0013-linha-de-comando.md) — mas
`ae --check-config` (e a abertura normal) avisa, sem recusar:

```
/home/alguem/.config/ae/keymap.toml: nome antigo "prompt-goto-line", use "goto-line"
```

### `[commands]` não é mais lido daqui

Até a ADR 0016, `[commands]` dava uma descrição curta pra cada nome
de comando — hoje essa descrição vem do catálogo de interface
(`~/.config/ae/i18n/<idioma>.ftl`, ver "Catálogos de interface
(i18n)", abaixo), não mais do `keymap.toml`. Uma tabela `[commands]`
deixada aqui por um `keymap.toml` antigo não tem efeito nenhum
(não é mais lida ao montar o keymap) — só gera um aviso, nunca um
erro:

```
/home/alguem/.config/ae/keymap.toml: [commands] não é mais lido daqui — descrições de comando agora vêm de ~/.config/ae/i18n/<idioma>.ftl (docs/decisions/0016-i18n.md)
```

### `[system_prefixes]` is no longer read

The history keys moved from the `Ctrl+t` prefix to `@`
(`[prefixes.time]`, crates/zigen/SPEC.md §5.14). A `[system_prefixes]` table
left in an old `keymap.toml` has no effect, and only warns:

```
/home/alguem/.config/ae/keymap.toml: [system_prefixes] is no longer read — the history keys moved from Ctrl+t to [prefixes.time], opened by "@" (docs/keys.md §5.14)
```

To change a history key now, write it in `[prefixes.time]`.

### `[resize]` is no longer read

The resize mode (`Alt+r`) is gone: `# +` and `# -` grow and shrink the
window (`[prefixes.windows]`, crates/zigen/SPEC.md §5.8). A `[resize]`
table left in an old `keymap.toml` has no effect, and only warns. A
key bound to `enter-resize` is an error, like any unknown command. To
move one axis only, bind `resize-grow-width`, `resize-shrink-width`,
`resize-grow-height` or `resize-shrink-height` to a key of your own.

### Emergency keys

If the key system itself doesn't load, ae opens on a few built-in keys
and says so: `Enter` writes, `Esc` stops, `p` opens the palette and `>`
the command line, `Ctrl+s` saves, `Ctrl+q` quits, and the arrows and
`Backspace` work as always, as do `Page Down` and `Page Up`. `keymap.toml` isn't read then. An error in
your own `keymap.toml` never leads here: ae uses the default keys.

### Apelidos (`[aliases]`)

A linha de comando da paleta (docs/decisions/0013-linha-de-comando.md,
crates/zigen/SPEC.md §5.9) aceita apelidos — sinônimos curtos pra buscar e
digitar um nome de comando. Vazio por padrão: nenhum apelido vem
embutido, só o que você definir aqui.

```toml
[aliases]
w = "save"   # digitar "w" na linha de comando acha/executa "save"
```

**Um apelido nunca substitui o nome** — é só mais um jeito de achar o
mesmo comando. A paleta sempre mostra e grava o nome real
(`"save"`), com o(s) apelido(s) ao lado (`"salvar  ·  w"`), nunca o
apelido no lugar dele; se você quer mesmo trocar como um comando
aparece, é porque o nome em si tem um problema — como `prompt-goto-
line`/`prompt-search`, renomeados pra `goto-line`/`search` na própria
ADR 0013, não escondidos atrás de um apelido.

O nome do apelido não pode coincidir com um nome de comando que já
existe (ficaria ambíguo); o alvo precisa ser um nome que exista.
Removido com `chave = false`, como qualquer outro atalho:

```
/home/alguem/.config/ae/keymap.toml: [aliases] não pode usar "search": já é o nome de um comando existente
```

**Former names.** Some commands were renamed on 2026-12-22, so that
every list is `list-` and what it lists (`list-buffers` for `* b`,
`list-commands` for `* Space`) and `Alt+b` is `switch-buffer`
(crates/zigen/SPEC.md §5.15). The old names, in the key system's
`[former-names]`, still run on the `>` line for now; the palette
doesn't show them.

In your `keymap.toml` a former name keeps working too: ae binds the
command's new name, and says so in the echo area each time it starts,
once for each name, naming the new one:

```
Config warning(s) — ~/.config/ae/keymap.toml: old name previous-buffer, use switch-buffer
```

`switch-buffer` was the buffer list, and is now `Alt+b`'s command:
switch to the previous buffer, and back. A binding to it in your
`keymap.toml` takes the new meaning, and ae says so once, the first
time it starts with it; bind the list with `list-buffers`.

```
Config warning(s) — ~/.config/ae/keymap.toml: switch-buffer now switches to the previous buffer; the list is list-buffers
```

ae remembers it told you in `told.json`, in its state directory
(`~/.local/state/ae/`); `ae --check-config` tells it every time.

### Exemplo

```toml
# ~/.config/ae/keymap.toml
[visual]
j = false            # desliga "j" (mover à esquerda)
z = "move-left"      # e liga no lugar dele

[prefixes.list]
">" = false          # desliga * > (histórico de mensagens)

[aliases]
w = "save"           # "w" na linha de comando acha/executa "save"
```

## `theme.toml`

Destaque de sintaxe (`docs/decisions/0010-destaque-de-sintaxe.md`) e as
cores da interface — um mapa escopo → estilo, aplicado **por cima** do
tema embutido "fossa", **campo a campo**: uma tabela só com `fg` troca
a cor e mantém qualquer `bold`/`italic`/`underline` que o padrão já
declarava pra aquele escopo. Your `theme.toml` still overrides any field
of any scope.

fossa is the family's design system and its palette: what each colour
means is in [fossa.md](fossa.md).

### Escopos e o tema "fossa" (padrão)

| Escopo | Estilo padrão | Onde aparece |
|---|---|---|
| `text` | `fg = "#D6E4EA"` | Texto normal — função, variável, o resto |
| `comment` | `fg = "#7A8995"`, `italic` | Comentário (Rust, TOML) |
| `keyword` | `fg = "#5EEAD4"`, `bold` | Palavra-chave (Rust) |
| `string` | `fg = "#8FCFC5"` | String (Rust, TOML) |
| `number` | `fg = "#CCFBF1"`, `bold` | Número (Rust, TOML) |
| `constant` | `fg = "#CCFBF1"`, `bold` | A boolean (Rust, TOML), a constant (Rust: a name in capitals, or declared as one) |
| `type` | `fg = "#A7F3E4"` | A type or a constructor, where it is used (Rust: any other name that starts with a capital) |
| `definition` | `fg = "#E6FFFA"`, `bold` | The name of a function, a macro or a type, where it is defined (Rust) |
| `punctuation` | `fg = "#8A9BA6"` | Brackets and separators (Rust, TOML) |
| `operator` | `fg = "#8A9BA6"` | `=` (Rust, TOML), `+`, `->`, `?` (Rust) |
| `builtin` | `fg = "#8A9BA6"` | `self` (Rust) |
| `heading` | `bold` | Título (Markdown) |
| `code` | `fg = "#8FCFC5"` | Bloco/span de código (Markdown) |
| `link` | `underline` | Link (Markdown) |
| `"ui.replace.new"` | `fg = "#86EFAC"`, `bold` | The replacement text the replace preview shows (docs/decisions/0017-search-and-replace.md §4) |
| `"ui.replace.current"` | `fg = "#D6E4EA"`, `bg = "#134E4A"` | The match the replace prompt is on |
| `"ui.selection"` | `fg = "#D6E4EA"`, `bg = "#23384A"` | The primary selection (docs/decisions/0018-multiple-selections.md §5) |
| `"ui.selection.secondary"` | `fg = "#D6E4EA"`, `bg = "#192A38"` | Every other selection — a darker background, never underline (that means a link) |
| `"ui.cursor.secondary"` | `fg = "#0A0F14"`, `bg = "#2DD4BF"` | Every cursor but the primary, one cell at its head |
| `"ui.cursor"` | `fg = "#2DD4BF"`, `bold` | The lists' accent: the filter's `›`, the letters it matched, the `>` of the `=` line. In the echo line, the `>` and a pending prefix; in the modeline, the `+` |
| `"ui.cursor.line"` | `fg = "#26323C"` | The background of the cursor's line. `fg` is drawn faint; a `bg` is drawn as it is, and `fg = "none"` turns it off |
| `"ui.margin"` | `fg = "#71808B"` | The line numbers and an external change's `┆`. On the cursor's line, `ui.label` takes its place |
| `"ui.margin.current"` | `fg = "#D6E4EA"`, `bold` | The number of the cursor's line |
| `"ui.label"` | `fg = "#8A9BA6"` | What a key does and a prompt's label, in the echo line; the time in the line's label; the branch, an idle agent and the position in the modeline |
| `"ui.modeline"` | `fg = "#D6E4EA"`, `bg = "#0F1419"` | The active window's modeline (docs/fossa.md), and the file's name on it |
| `"ui.modeline.inactive"` | `fg = "#71808B"`, `bg = "#0F1419"` | Any other window's |
| `"ui.modeline.mode"` | `fg = "#0A0F14"`, `bg = "#2DD4BF"`, `bold` | The mode's block |
| `"ui.modeline.chip"` | `bg = "#1A2229"` | The background of the segments |
| `"ui.modeline.agent"` | `fg = "#0A0F14"`, `bg = "#D49A4A"` | The block of an agent that asks for permission |
| `"ui.modeline.error"` | `fg = "#0A0F14"`, `bg = "#EF4444"` | The block of an agent that stopped on an error |
| `"ui.backdrop"` | `fg = "#26323C"` | The text behind an open list (its characters stay, in this style alone) |
| `"ui.list"` | `fg = "#D6E4EA"`, `bg = "#0F1419"` | The box of the lists, the notifications and the floating windows: its text and its background |
| `"ui.list.bar"` | `fg = "#0A0F14"`, `bg = "#2DD4BF"`, `bold` | An open list's top row: its name and its count |
| `"ui.list.frame"` | `fg = "#2DD4BF"` | The lines around an open list |
| `"ui.list.border"` | `fg = "#26323C"` | The lines inside a list, and those around the other boxes: the review's, the floating windows, a notification of background work; the time that passed on any notification |
| `"ui.list.title"` | `fg = "#D6E4EA"`, `bold` | The name on the other boxes |
| `"ui.list.dim"` | `fg = "#71808B"` | A command's area, a section's title, a checkpoint's time, a file's folder, the empty filter |
| `"ui.list.key"` | `fg = "#D6E4EA"`, `bold` | Keys: a command's on the right, the list's own on its last line, those of the hints in the echo area |
| `"ui.list.selected"` | `fg = "#0A0F14"`, `bg = "#F5C26B"` | The selected row |
| `"ui.state.ai"` | `fg = "#D49A4A"` | A state of the AI's: an agent at work in the modeline, one that waits for you in the echo line. Who wrote something is `ui.author.agent` |
| `"ui.state.ok"` | `fg = "#86EFAC"` | The `✓` of what was done |
| `"ui.state.error"` | `fg = "#EF4444"` | An error and its `✗`, a destructive command, a question about a list. Its old name, `ui.state.alarm`, still works |
| `"ui.state.attention"` | `fg = "#A78BFA"` | Something that needs you and isn't an error: a search with no match, `dnd` in the modeline |
| `"ui.diff.added"` | `fg = "#86EFAC"` | An added line, in the review and in a preview |
| `"ui.diff.ai"` | `fg = "#D49A4A"` | A line the AI added, in a preview |
| `"ui.diff.removed"` | `fg = "#EF4444"` | A removed line, in the review and in a preview |
| `"ui.notice"` | `fg = "#8A9BA6"` | The name on a notification of background work |
| `"ui.notice.ai"` | `fg = "#D49A4A"` | An AI agent's notification: its lines, its `◆` and name, the time left |
| `"ui.notice.alarm"` | `fg = "#A78BFA"` | An alarm: its lines, its `▲` and name |
| `"ui.notice.error"` | `fg = "#EF4444"` | Something that went wrong: its lines, its `✗` and name |
| `"ui.author.you"` | `fg = "#2DD4BF"` | You, as the author: a checkpoint, an edit, a change in the margin |
| `"ui.author.agent"` | `fg = "#D49A4A"` | An AI agent as the author: a checkpoint, an edit, the margin and its label, the start screen's `●` |
| `"ui.author.other"` | `fg = "#6EA8FF"` | Another person as the author. Nothing tells one apart yet |
| `"ui.author.external"` | `fg = "#8A9BA6"` | An author from outside ae or unknown: a checkpoint, an edit, the margin's `●`; mixed, only on the start screen |

The `ui.*` scopes style interface marks drawn over the text, not
syntax. Write them as quoted keys (`["ui.replace.new"]`): a bare
dotted key would be a nested TOML table.

Cada campo de um estilo é um destes quatro: `fg` (texto no formato
`"#RRGGBB"`), `bold`, `italic`, `underline` (os três últimos,
booleanos). A fifth, `reverse` (boolean, swaps foreground and
background), was added for `ui.replace.current`; it works in any
scope. A sixth, `bg` (`"#RRGGBB"`, the background), was added for
`ui.selection.secondary`; it also works in any scope, and a reserved
state colour there warns like one in `fg`. `fg` and
`bg` also take `"none"`: the terminal's own colour, where fossa sets
one. Um escopo ou campo fora dessa lista é um **erro de
validação** (o arquivo inteiro falha a carregar), não um valor
ignorado em silêncio.

In a list, when `ui.list.selected` is a light `bg` with a darker `fg`, as
in fossa, everything on that row takes that `fg`. On a dark `bg` each
piece keeps its own colour. So set both fields when you change that row.

### Cores reservadas pra estado

Five colours each say something, and never appear in the default theme's
syntax: `#D49A4A` (an AI agent), `#6EA8FF` (another person), `#86EFAC`
(added, ok), `#EF4444` (error) and `#A78BFA` (needs you). The scopes that
show those states use them by default, and never warn: `ui.state.*`,
`ui.notice*`, `ui.diff.*`, `ui.author.*` and `ui.replace.new`.
Um
`theme.toml` seu pode usá-las — não é proibido — mas `ae
--check-config` e a abertura normal avisam (aviso, nunca erro):

```
/home/alguem/.config/ae/theme.toml: o escopo "comment" do tema usa uma cor reservada pra estado (#6EA8FF) — ver docs/decisions/0010-destaque-de-sintaxe.md §4
```

### The "console" theme

ae's theme before fossa is in the repository, as a `theme.toml`:

```sh
mkdir -p ~/.config/ae
cp contrib/themes/console.toml ~/.config/ae/theme.toml
```

Delete `~/.config/ae/theme.toml` to go back to fossa.

### The terminal in fossa

ae doesn't paint the background: it keeps the terminal's.
`contrib/themes/fossa/` gives the terminal itself fossa's background
and colours.

**Kitty:** in `~/.config/kitty/kitty.conf`, with the path of your copy of
the repository,

```
include /path/to/ae/contrib/themes/fossa/kitty.conf
```

then reload it with `Ctrl+Shift+F5`. To see it in one window without
changing your configuration:

```sh
kitty --config ~/.config/kitty/kitty.conf \
      --config /path/to/ae/contrib/themes/fossa/kitty.conf ae
```

**fossa-matrix** was drawn on a darker background. For it, add
`background #060b0d` after the `include`.

**dunst** (1.12 or later), for the desktop's notifications:

```sh
cp contrib/themes/fossa/dunstrc ~/.config/dunst/dunstrc
```

then restart it (`dunstctl reload` from 1.12 on). The frame has the
colour of who tells: an agent, an alarm, an error, or `line` for the rest.
A click goes to ae: the file sets `mouse_left_click`, because dunst's own
default only closes the notification. If you already have a `dunstrc`, copy
only the three rules at the end, `[ae_agent]`, `[ae_alarm]` and
`[ae_error]`, and that line.

**Anything else:** `base16-fossa.yaml` is a
[base16](https://github.com/tinted-theming/home) scheme, for a base16
builder or a program that reads one. Its slots for code are the default
theme's colours. `base08` stays the error's red: base16 uses it for
variables, but also for errors and removed lines.

**The old name:** fossa was called abissal until 2026-12-24. The old name
is an alias that loads fossa: a `kitty.conf` that includes
`contrib/themes/abissal/kitty.conf` keeps working. Only that path needs
it: the option `theme` knows only the two names above. The base16 scheme has no
alias: `base16-abissal.yaml` is now `contrib/themes/fossa/base16-fossa.yaml`.

### Exemplo

```toml
# ~/.config/ae/theme.toml
[comment]
fg = "#5C6370"   # só a cor muda — continua itálico, do padrão

[heading]
bold = true
underline = true   # título de Markdown também sublinhado
```

**Não existe `theme.toml` de projeto** — mesma razão de não existir
`keymap.toml` de projeto (ver "Onde os arquivos ficam", acima).

## Catálogos de interface (i18n)

As mensagens da interface (echo area, paleta, `--check-config`...)
vêm de um catálogo Fluent embutido no binário — inglês (referência) e
pt-BR, hoje (docs/decisions/0016-i18n.md). Which one is used: the
`language` option above; otherwise the system locale from `LC_ALL`,
then `LC_MESSAGES`, then `LANG`; otherwise English.

Pra sobrescrever uma mensagem individual sem esperar um PR no ae,
`~/.config/ae/i18n/<idioma>.ftl` (mesma pasta de `config.toml`) some
por cima do catálogo embutido daquele idioma — uma chave que o seu
arquivo não mencionar continua vindo do catálogo embutido:

```ftl
# ~/.config/ae/i18n/en.ftl
window-close-only-window = Nothing else to close.
```

Hoje passam por este catálogo as duas mensagens de janela (`Ctrl+w`,
docs/decisions/0015-windows.md §3) e a descrição curta de cada
comando (`command-desc-<nome>`, crates/zigen/SPEC.md regra 7, usada nas
dicas which-key e na paleta) — o resto da interface ainda está em
português, direto no código, migrando em PRs seguintes (ADR 0016).
Pra sobrescrever a descrição de um comando (ex.: "delete" pra algo
mais claro pra você), é aqui — `~/.config/ae/i18n/<idioma>.ftl` —
não mais em `keymap.toml`:

```ftl
# ~/.config/ae/i18n/en.ftl
command-desc-delete = remove selection
```

## Recarregar

Salvar `config.toml`, `keymap.toml` ou `theme.toml` de dentro do
próprio ae recarrega as três camadas de dados automaticamente — a
mesma regra de tudo ou nada: se o que você acabou de salvar (ou
qualquer outra camada) tiver um erro, a configuração em uso **não
muda**, e o erro aparece na echo area; sem erro, a configuração nova
(keymap e/ou tema, o que tiver mudado) entra em vigor na hora, sem
precisar reiniciar o ae. While `*config*` is open, the same happens when
anything else changes those files ("The config screen", above).

## `init.ashl`

Your own configuration in Ashilla, ae's small Lisp
(docs/decisions/0025-ashilla-for-the-light-tier.md). It defines
commands that enter ae's catalog, with a description and their
declared effects: they appear in the palette (`* Space`), under "Yours
(init.ashl)", on the `>` line, and in `? Space`. How to write one is in
[docs/ashilla.md](ashilla.md), "init.ashl".

It is not read when ae starts: it loads the first time something needs
its commands (the palette, `? Space`, a name on the `>` line). Unlike
the TOML layers, it isn't all or nothing with them: an error in
`init.ashl` is a message in the echo area, ae runs on without your
commands, and the rest of the configuration is untouched. Saving it
from ae loads it again. `ae --no-config` doesn't read it.

## Coming from nas

The editor was called nas until 2026-12-15. The first time `ae` runs,
`~/.config/nas/`, `~/.local/state/nas/` and the project's `.nas/` are
renamed to `~/.config/ae/`, `~/.local/state/ae/` and `.ae/`, and the
echo area says so once. If both the old and the new exist, the new one
is used, neither is touched, and it warns once. `ae hook`, `ae --mcp`
and `--no-config` move only the history; what nobody saw happen is
told the next time the editor opens.

`NAS_KEYBOARD_LAYOUT` still works for now, with a one-time warning;
the new name wins.

## `ae --check-config`

Valida `config.toml`/`keymap.toml`/`theme.toml` (usuário e, se você
estiver numa raiz de projeto, `.ae/config.toml`) sem abrir nenhum
terminal — imprime os erros, se houver, e sai com um código
diferente de zero. Avisos (como o de cor reservada, acima) aparecem
mesmo numa configuração válida, sem mudar o código de saída:

```sh
$ ae --check-config
Configuração válida.
$ echo $?
0

$ ae --check-config
/home/alguem/.config/ae/config.toml:3:13: tab_width: esperava um número entre 1 e 16, recebeu 99
$ echo $?
1

$ ae --check-config
Configuração válida.
/home/alguem/.config/ae/theme.toml: o escopo "comment" do tema usa uma cor reservada pra estado (#6EA8FF) — ver docs/decisions/0010-destaque-de-sintaxe.md §4
$ echo $?
0
```

Útil pra checar antes de editar na mão (ou num hook de pre-commit,
se você versiona sua configuração).

## `ae --no-config`

Abre ignorando `config.toml`, `keymap.toml`, `theme.toml`,
`init.ashl`, `.ae/config.toml` e a pasta de sobrescrita `i18n/` por completo — só
o padrão embutido do ae (inglês, no caso do catálogo de interface),
como se nenhum arquivo de configuração existisse. Nenhum deles é
lido, nem validado.

É a saída pra quando a própria configuração deixa o ae inutilizável
— um `keymap.toml` que desligou o atalho que você precisava pra
corrigir o `keymap.toml`, por exemplo. Com `--no-config`, você abre
no padrão, corrige o arquivo com os atalhos de sempre, e na próxima
vez abre normalmente:

```sh
ae --no-config ~/.config/ae/keymap.toml
```

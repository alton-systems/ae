# Observação de agentes no ae

Referência de `ae hook` — a decisão está em
`docs/decisions/0009-integracao-por-observacao.md` (§4, §5); este
documento é só como configurar o que já existe e como conferir que
está funcionando, não as razões por trás.

**Nesta etapa (PR 2 de 2)**: só o Claude Code tem adaptador, só os
eventos abaixo, e só os níveis de certeza "confirmada" e
"desconhecida" (ADR 0009 §4 — "inferida" fica para depois).

## Instalando com `ae hooks install`

```sh
ae hooks install
```

Descobre a raiz do projeto (a mesma lógica de `ProjectId::discover`
usada pelo resto do ae) e grava os eventos abaixo — sempre
juntos, nunca um sem o outro (o motivo está mais abaixo) — em `.claude/settings.local.json` (pessoal, fora do
Git — o padrão). O comando gravado usa o caminho absoluto do binário
atual (`std::env::current_exe`, canonicalizado), nunca só `ae` —
não depende do `PATH` de quem rodar o hook depois. O caminho é
escapado com aspas simples de shell, pra funcionar mesmo se tiver um
espaço; instalações antigas (sem aspas) continuam reconhecidas, e
`install` as atualiza pra forma com aspas.

- `--shared` grava em `.claude/settings.json` (versionado) em vez do
  arquivo pessoal — só se você quiser que todo mundo que clonar o
  projeto tenha a observação, sabendo que o hook vai falhar
  silenciosamente (nunca bloqueando a edição, "falhar aberto" abaixo)
  em qualquer máquina sem `ae` no mesmo caminho.
- `--user` grava em `~/.claude/settings.json` (fora do projeto,
  "sempre, em todo projeto") em vez dos dois arquivos de projeto. With
  `CLAUDE_CONFIG_DIR` set, it is `settings.json` in that folder; see
  below.
- `--yes` pula a confirmação — sem ela, o comando mostra o diff do
  arquivo (antes/depois) e pergunta `[s/N]`; sem terminal interativo
  e sem `--yes`, não grava nada e sai com código de saída diferente
  de zero.

A escrita é sempre um merge, nunca uma sobrescrita — qualquer outro
hook, `permissions`, ou o que mais já estiver no arquivo continua lá.
Rodar `install` de novo é idempotente (não duplica nada); se os
hooks já existirem apontando pra outro caminho de binário (a máquina
mudou, ou o binário foi movido), `install` atualiza o caminho gravado
em vez de acrescentar uma segunda entrada. Se o `matcher` do grupo que
já tem a entrada do ae divergir do esperado, `install` também o
corrige — só nesse grupo, nunca no de outra ferramenta, mesmo que
compartilhe o mesmo evento. Um JSON já inválido no arquivo nunca é
tocado — o comando explica o erro e sai com código diferente de zero.

Hooks installed before 2026-12-26 lack `PermissionRequest`: run `ae hooks
install` again, or ae doesn't say which tool a permission is for. Those
from before 2026-12-25 also lack `UserPromptSubmit` and
`PostToolUseFailure`, and their `PostToolUse` sees only the tools that
edit. ae says so once per project, and `ae
hooks status` lists what is missing. Until then an agent is at work only
from its first edit, and no request is kept. Those from before 2026-12-23
have only `SessionStart`, `PreToolUse` and `PostToolUse`: ae also takes 30
seconds without a new edit for the end of a turn, and can't tell when the
agent stops on an error or waits.

If ae's `PostToolUse` shares its group with another tool's hook, `install`
moves ae's to a group of its own: the other one keeps its matcher.

Entries that still call `nas hook`, from before the editor was renamed
(`docs/decisions/0024-the-name.md`), show as outdated in `status`.
`install` makes them call `ae hook` in all three files below, whatever
scope was asked for, each with its own diff and confirmation.

`ae hooks uninstall` (com as mesmas flags de escopo) remove só as
entradas do ae, com o mesmo diff e confirmação — nunca os hooks de
outra ferramenta no mesmo arquivo, mesmo que compartilhem o mesmo
`matcher`.

`ae hooks status` first says which folder is Claude Code's (below).
Depois mostra, para os três arquivos possíveis
(`.claude/settings.local.json`, `.claude/settings.json` e o
`settings.json` dessa pasta), se cada um existe, se tem os hooks do
ae, se o caminho gravado confere com o binário atual e se esse
binário ainda existe — e quantos registros pendentes (`hook_pending/`)
um `PreToolUse` sem `PostToolUse` ainda deixou em aberto.

**Claude Code's folder** is `~/.claude`, or what `CLAUDE_CONFIG_DIR` says
when it is set and not empty, as Claude Code itself does. `install`,
`uninstall`, `status` and the editor all follow it, each from its own
environment. So if you set it only for Claude Code (`CLAUDE_CONFIG_DIR=…
claude`) and install with `--user`, set it for ae too:

```sh
CLAUDE_CONFIG_DIR=$HOME/.claude-two ae hooks install --user
CLAUDE_CONFIG_DIR=$HOME/.claude-two ae hooks status
CLAUDE_CONFIG_DIR=$HOME/.claude-two ae
```

The project's two files don't depend on it.

**O Claude Code só lê os hooks no início da sessão** — depois de rodar
`ae hooks install` (ou `uninstall`), abra uma sessão nova para que a
mudança valha; uma sessão já aberta continua com a configuração de
hooks de quando começou.

## Output for programs

`ae hooks status --json` says the same as `ae hooks status`, for a
program to read:

```json
{
  "user_folder": { "path": "/home/you/.claude", "from": "default" },
  "files": [
    {
      "scope": "personal",
      "path": "/home/you/project/.claude/settings.local.json",
      "state": "installed",
      "events": [
        {
          "name": "SessionStart",
          "state": "installed",
          "path_matches": true,
          "binary_exists": true
        }
      ]
    }
  ],
  "pending": 0
}
```

| Field | What it is |
|---|---|
| `user_folder.path` | Claude Code's folder |
| `user_folder.from` | `CLAUDE_CONFIG_DIR`, or `default` if it isn't set |
| `files` | always three, in this order of `scope`: `personal`, `shared`, `user` |
| `files[].path` | the file, whether it exists or not |
| `files[].state` | `installed` (some of ae's hooks are there), `no-ae-hooks`, `not-found`, `invalid-json`, `unexpected-structure` |
| `files[].events` | with `installed`, every event ae installs; otherwise empty |
| `files[].events[].name` | the event, as Claude Code calls it |
| `files[].events[].state` | `installed`, `missing`, or `outdated` (it still calls `nas hook`) |
| `files[].events[].path_matches` | the hook calls the `ae` that is running; `null` unless `installed` |
| `files[].events[].binary_exists` | the binary the hook calls exists; `null` unless `installed` |
| `pending` | how many records a `PreToolUse` left with no `PostToolUse` |

### The rules of `--json`

This is ae's first output for programs. Every command that gets a
`--json` follows the same rules:

1. **It says what the text says**, no more and no less. Both are written
   from the same value in the code, so one can't change alone.
2. **One JSON object, alone on stdout.** Warnings and errors go to stderr,
   as with the text.
3. **Names are stable.** Fields are in `snake_case` and states in
   `kebab-case`, in English whatever the interface's language is. A name
   that exists isn't renamed or removed, and doesn't change its meaning or
   type; a new one may appear, so a program ignores those it doesn't know.
4. **A field is always there.** One that doesn't apply is `null`, and a
   list with nothing in it is `[]`.
5. **The exit code is the text's.** `--json` never changes it. A command
   that fails before it has anything to say prints nothing on stdout.
6. **Its fields are documented** beside the command, and a snapshot test
   holds them. Order and spacing aren't part of it.

## Configurando os hooks à mão (referência)

`ae hooks install` é a forma recomendada — o que segue é só
referência, pra quem quiser entender (ou reproduzir) o que o comando
grava, ou configurar manualmente numa máquina sem `ae hooks install`
disponível (uma versão mais antiga do binário, por exemplo).

Os hooks são configurados numa chave `hooks` dentro de
`.claude/settings.local.json` (pessoal, fora do Git — recomendado) ou
`.claude/settings.json` (versionado; só se você quiser que todo mundo
que clonar o projeto tenha a observação, e souber que o hook vai
falhar silenciosamente — nunca bloqueando a edição, ver "falhar
aberto" abaixo — em qualquer máquina sem `ae` no mesmo caminho).

Descubra o caminho absoluto do binário instalado nesta máquina:

```sh
which ae
```

E grave os eventos **juntos** em `.claude/settings.local.json`
(crie o arquivo se ainda não existir), substituindo
`/caminho/para/ae` pelo que `which ae` imprimiu:

```json
{
  "hooks": {
    "SessionStart": [
      {
        "hooks": [
          { "type": "command", "command": "/caminho/para/ae hook session-start" }
        ]
      }
    ],
    "UserPromptSubmit": [
      {
        "hooks": [
          { "type": "command", "command": "/caminho/para/ae hook user-prompt-submit" }
        ]
      }
    ],
    "PreToolUse": [
      {
        "matcher": "Edit|Write|MultiEdit|NotebookEdit",
        "hooks": [
          { "type": "command", "command": "/caminho/para/ae hook pre-tool-use" }
        ]
      }
    ],
    "PostToolUse": [
      {
        "hooks": [
          { "type": "command", "command": "/caminho/para/ae hook post-tool-use" }
        ]
      }
    ],
    "PostToolUseFailure": [
      {
        "hooks": [
          { "type": "command", "command": "/caminho/para/ae hook post-tool-use-failure" }
        ]
      }
    ],
    "Stop": [
      {
        "hooks": [
          { "type": "command", "command": "/caminho/para/ae hook stop" }
        ]
      }
    ],
    "StopFailure": [
      {
        "hooks": [
          { "type": "command", "command": "/caminho/para/ae hook stop-failure" }
        ]
      }
    ],
    "Interrupt": [
      {
        "hooks": [
          { "type": "command", "command": "/caminho/para/ae hook interrupt" }
        ]
      }
    ],
    "PermissionRequest": [
      {
        "hooks": [
          { "type": "command", "command": "/caminho/para/ae hook permission-request" }
        ]
      }
    ],
    "Notification": [
      {
        "matcher": "permission_prompt|idle_prompt|elicitation_dialog|elicitation_url_dialog|agent_needs_input",
        "hooks": [
          { "type": "command", "command": "/caminho/para/ae hook notification" }
        ]
      }
    ],
    "SessionEnd": [
      {
        "hooks": [
          { "type": "command", "command": "/caminho/para/ae hook session-end" }
        ]
      }
    ]
  }
}
```

**Instale todos juntos, nunca só `PostToolUse` sozinho** — sem o
`PreToolUse` correspondente, toda edição do agente perde o "antes"
que confirma a autoria e cai para desconhecida (ADR 0009 §5).

Nenhum dos dois arquivos de configuração acima é o mesmo que
`~/.claude/settings.json` (fora do projeto, instalação pessoal
"sempre, em todo projeto") — essa terceira opção está fora do escopo
desta etapa.

## O que cada evento faz

- **`SessionStart`**: cria o checkpoint "before the claude-code
  session" — o mesmo que `@ h` usa como "antes" padrão na
  revisão (ADR 0008 §1). Idempotente por sessão: retomar a mesma
  sessão não duplica o checkpoint. A new session that starts with
  nothing changed since the last one's checkpoint shares it instead of
  creating an identical one (ADR 0009, 2026-12-15 amendment). Também apaga, em `hook_pending/`,
  todo registro pendente com mais de 24h (pela `mtime`) — o "antes" de
  um `PreToolUse` cujo `PostToolUse` nunca chegou a rodar (edição
  recusada ou negada pelo usuário, no Claude Code).
- **`PreToolUse`**/**`PostToolUse`** (`Edit`, `Write`, `MultiEdit`,
  `NotebookEdit`): o par confirma a autoria de uma edição do agente —
  o conteúdo de antes (capturado no `PreToolUse`) e o de depois (lido
  no `PostToolUse`) bracketam exatamente a mudança, pelo mesmo
  `tool_use_id` nos dois. Sem o par completo, a mudança cai para
  `Author::External`, desconhecida — nunca atribuída ao agente sem
  essa prova (ADR 0009 §4). `NotebookEdit` manda o arquivo em
  `tool_input.notebook_path`, não `tool_input.file_path` como as
  outras três — o hook aceita os dois nomes.
  `PostToolUse` runs after every other tool too, and then only tells that
  the agent went on.
- **`UserPromptSubmit`**: the agent got a prompt and is at work. What you
  asked is kept in `prompts.jsonl`, below. It prints nothing, ever:
  Claude Code would add it to your prompt.
- **`PostToolUseFailure`**: a tool failed, a command that exits with an
  error for example. Claude Code sends this one instead of `PostToolUse`.
- **`Stop`**: the turn ended. If it edited files, ae notifies, under the
  agent's name: "finished · ● 6 hunks", with the hunks of those files
  still to review, or "finished · 4 files changed" with none.
- **`StopFailure`**: the turn ended on an API error: "stopped: rate
  limit", which stays until the same session does something else. Its edits count in the next turn's notification.
- **`Interrupt`** (Claude Code 2.1.335 and later): the turn was stopped.
  If you did it, ae says nothing; if another session or a hook did,
  "was stopped by a hook".
- **`Notification`**, only of the types that wait for an answer (the
  matcher above): "asks for permission" or "is waiting for you", and that
  you answer in its own terminal, until the same session goes on. While
  the notification is on the screen, the echo line doesn't say it too. After a
  minute it says for how long. For a permission it says which tool, "asks
  for permission to run Bash", from the `PermissionRequest` before it.
- **`PermissionRequest`**: only keeps the tool's name, for the
  `Notification` that comes about 6 seconds later without one. It answers
  nothing: it prints nothing and exits 0, so Claude Code asks you as it
  would without ae. By itself it changes nothing on the screen, not even
  what the modeline says of the agent. If several are open at once for
  different tools, the notification names none: nothing says which one
  the agent is showing.
- **`SessionEnd`**: the session ended. Until then, pruning never takes
  the session's checkpoint; a session that died without it counts as
  open for 24 hours more.

## Pruning

Once a day at most, a `SessionStart` also starts `ae history prune`:
of the automatic checkpoints it leaves the 20 newest, and fewer if they
take over 500 MiB; never a named one, nor that of a session still open.
Texts nothing uses any more go with them, and the journal's entries from
before the oldest checkpoint, except what you had typed and not saved.
It runs on its own; the agent doesn't wait for it.

ae says it in one line of `* >`, already read, if it was open. To prune
now, run `ae history prune` in the project.

An ae that was already open when you updated to this version has to be
closed and opened again: after a pruning, what you type in the old one
isn't recorded in the history.

## `agent_events.jsonl`

Each of these events is a line in `agent_events.jsonl`, in the
project's history folder: when, which agent, which session, which event,
for an error its kind (`rate_limit`), for an interruption who made
it (`user`, `session` or `system`), and for a notification which one it
was (`permission_prompt`), and for a `PermissionRequest` the tool's name.
All but a tool's events also say which terminal the agent is in, below.
**Nothing that was said is
in it**: no message, no error details, no text of the agent's. ae reads
the file every 3 seconds, and tells only what came after it opened.
`SessionStart` drops what is older than a day.

### What the modeline knows of an agent

The modeline (docs/fossa.md) shows each agent with a session open in this
project, and its state comes from these events alone:

- **at work**: from your prompt until `Stop`, `StopFailure`, `Interrupt`,
  `Notification` or `SessionEnd`. A turn whose session died without
  saying so is given up after 10 minutes with no event, or after 30
  seconds if the `Stop` hook isn't installed. One command that takes
  longer than 10 minutes looks the same, until it ends.
- **asks**: from a `Notification` until the session's next event.
  `idle_prompt` doesn't count: the agent finished, and nothing holds it.
  Claude Code sends it about 6 seconds after it asks, and nothing when
  you answer. Allow a command, and the next event is that the command
  **ended**: while a long one runs, ae still says that the agent asks.
  Refuse it, and `Interrupt` comes at once. When several tools run at the
  same time, the first to end takes "asks" away, even if another is still
  waiting for you: no event says which tool a question is about.
- **stopped on an error**: from `StopFailure` until the session goes on.
  If the session ends there, until the agent's next one starts.
- **idle**: a session open, and nothing else known.

Several sessions of an agent are one name, with the state that most
needs you. A session with no event for 24 hours isn't shown.

### Going to an agent's terminal

`@ a` (`>go-to-agent`) focuses the terminal of the agent that a
notification is about, where you answer it. ae never answers for you. With
several, it is the one whose notification came last; in `*messages*` (`* >`),
the one of the cursor's row; with no notification on the screen, the agent
that waits.

Claude Code gives its hooks the environment it was started with. The hook
keeps five variables of it, under `terminal`, and only when they look as
they should; nothing else of the environment is read:

| Variable | Kept as | Example |
|---|---|---|
| `TMUX` | `tmux` | `/tmp/tmux-1000/default,4242,0` |
| `TMUX_PANE` | `tmux_pane` | `%3` |
| `KITTY_LISTEN_ON` | `kitty_listen_on` | `unix:/tmp/kitty-4242` |
| `KITTY_WINDOW_ID` | `kitty_window_id` | `7` |
| `WINDOWID` | `window_id` | `41943054` |

ae goes from the inside out, with what the session's last event that has
them says:

1. **tmux**: `select-window` and `select-pane`. If ae is in the same tmux
   server, `switch-client` too, and that is all. If it isn't, the pane is
   ready, and the window it is in is still to be found.
2. **Kitty**: `kitty @ --to <socket> focus-window --match id:<id>`. Only
   with a socket (`allow_remote_control yes` and `listen_on` in
   `kitty.conf`): without one, `kitty @` talks through the terminal it is
   in, which is ae's.
3. **i3**: `i3-msg '[id="<window>"] focus'`, which also goes to its
   workspace. It runs even when Kitty did its part, because i3 may only
   mark as urgent a window that another program focuses.

Each program gets half a second, and ae goes on meanwhile. When neither
switching in tmux, nor Kitty, nor i3 did it, the echo line says that ae
doesn't know where that agent's terminal is, and the notification stays.

A tmux session attached again from another window keeps the `WINDOWID` of
the first one: outside that tmux, ae may then go to the old window.

## `prompts.jsonl`

What you ask an agent, one line per prompt, in the project's history
folder (`~/.local/state/ae/`), readable only by you: when, which agent and
session, the turn (Claude Code's `prompt_id`), the text, and where the
agent's own transcript of the session is. Each edit in the journal has the
turn it was made in and the call of the tool that made it
(`tool_use_id`), so a hunk can say which request it came from. Nothing in
ae shows it yet.

**It never leaves the machine.** It isn't part of any export, nor of the
git notes planned in `docs/decisions/0023-authorship-beyond-the-commit.md`,
whatever they come to have.

- `record_prompts = false` in your `config.toml` (docs/config.md) keeps the
  line and not the text. A project's `.ae/config.toml` can't change it.
- A prompt you send while the agent works joins the turn it is in. An edit
  answers the ones its turn had by then.
- Claude Code also sends itself prompts, when a command or an agent it left
  running ends. Those are kept without the text, which isn't yours, and
  the edits of that turn answer your last request.
- Pruning drops the prompts from before the oldest checkpoint that no edit
  still in the journal answers. Deleting the project's history deletes
  them all.
- An agent's edit you undo and redo in ae is still the agent's, and no
  longer says which request it came from.

## What Claude Code sends

Looked at in Claude Code 2.1.358, on 2026-12-25, with a hook on every event
that wrote down what it got. All of them have `session_id`,
`transcript_path`, `cwd` and `hook_event_name`.

| Hook | When | Also has |
|---|---|---|
| `SessionStart` | it opens | `source`; no `prompt_id` |
| `UserPromptSubmit` | at `Enter`, before the model gets it | `prompt_id`, `prompt`, `permission_mode` |
| `PreToolUse` | before the permission is asked | `prompt_id`, `tool_name`, `tool_input`, `tool_use_id` |
| `PermissionRequest` | at once, with the question (ae keeps only the tool's name) | `prompt_id`, `tool_name`, `tool_input`; no `tool_use_id` |
| `Notification` | about 6 s after the question | `prompt_id`, `notification_type`, `message`; not which tool |
| `PostToolUse` | the tool ended | as `PreToolUse`, with `tool_response`, `duration_ms` |
| `PostToolUseFailure` | it ended with an error; no `PostToolUse` then | as `PreToolUse`, with `error`, `is_interrupt`, `duration_ms` |
| `Interrupt` | at `Esc`, or a permission refused with it | `prompt_id`, `source`, `reason` (`stop`, `permission_denied`) |
| `Stop` | the turn ended | `prompt_id`, `last_assistant_message` |
| `SessionEnd` | it closes | `prompt_id`, `reason` |

- `prompt_id` is the turn's: the same in all its events, in those of the
  agents it starts (which have an `agent_id` too), and in a prompt sent
  while it works.
- A slash command comes as you typed it (`/fruit bye`), not expanded.
- A command you run yourself with `!` ends in a `Stop` whose `prompt_id` no
  `UserPromptSubmit` had.
- When something left running in the background ends, a
  `UserPromptSubmit` comes with a new `prompt_id` and a `prompt` that
  starts with `<task-notification>`. No field says that it isn't yours.

## Chave de histórico: caminho canônico

Toda chave de arquivo que o `ae hook` grava (journal, `last_save`,
`originals`) é o caminho **canônico absoluto** — segue links
simbólicos e normaliza `..`, mesmo pra um caminho que ainda não existe
(o `Write` de um arquivo novo). O `ae` usa a mesma regra pra
achar um buffer já aberto a partir dessa chave (revisar um trecho da
IA, restaurar um checkpoint, ou reabrir o mesmo arquivo por outro
caminho) — sem isto, abrir um arquivo por um caminho relativo ou que
atravessa um link simbólico faria o `ae` não reconhecer o seu
próprio buffer como o mesmo arquivo que o hook (ou um checkpoint)
já conhecia.

Histórico gravado **antes** desta correção pode ter entradas com a
chave antiga (o caminho como foi digitado, não canonicalizado). Não
há migração: essas entradas continuam legíveis (`@ -`/`@ h`
ainda leem o journal inteiro), só não se juntam automaticamente a uma
entrada nova do mesmo arquivo gravada com a chave canônica — na
prática, isso só importa pra um projeto cujo caminho (ou o de algum
arquivo aberto nele) envolvia um link simbólico ou um caminho relativo
distinto antes desta etapa.

### Chave inválida pra este projeto (bug "chaves legadas")

Uma chave relativa (do parágrafo acima) ou um caminho absoluto de um
arquivo fora da raiz do projeto (um arquivo de outro projeto aberto na
mesma sessão do `ae`) nunca é uma chave **válida** pra este
projeto — `ae_history::is_valid_project_key` é a regra única: só um
caminho absoluto dentro da raiz canônica do projeto conta. O
checkpoint de sessão (`ae hook session-start`, e o equivalente em
`ae-commands`), a revisão (`@ h`) e restaurar um checkpoint
(`@ r`) ignoram (nunca apagam) uma chave assim — sem isto, ela
apareceria em toda revisão deste projeto como "arquivo removido", e
aceitar ou rejeitar esse trecho recriaria um arquivo no lugar errado.

`ae history prune-keys` lista as chaves inválidas já gravadas em
`originals/`/`last_saves/` deste projeto, com o motivo (`relativa` ou
`fora da raiz`), e remove (com confirmação `[s/N]`; `--yes` pula) só
esses dois registros — nunca o `journal.jsonl` nem os objetos
guardados (a história, incluindo a autoria dessas entradas, continua
legível por `@ -`). Não migra uma chave relativa pra canônica
automaticamente, mesmo que o arquivo exista de forma inequívoca sob a
raiz — só lista o motivo; quem decide se aquele arquivo deveria voltar
a ser rastreado é quem roda o comando, editando-o de novo.

## Falhar aberto e rápido

`ae hook` nunca impede uma edição do agente: sempre termina com
código de saída 0, nada no stdout, e espera a trava do histórico só
por um tempo curto antes de desistir (a mudança cai para desconhecida
nesse caso, como qualquer par incompleto). Erros só vão para o log de
arquivo que `ae`/`ae --mcp` já usam (nunca para a tela, nunca
para o stdout do hook) — ver o caminho impresso por `ae` ao abrir, ou
`~/.local/state/ae/` se precisar achar o log fora de uma sessão
aberta.

## Lista de verificação manual (com uma sessão real do Claude Code)

1. Com `ae` já compilado (`cargo build --release`), rode
   `ae hooks install --yes` num projeto de teste — confira que
   `ae hooks status` mostra todos os eventos com "caminho confere" e
   "binário existe".
2. Abra uma sessão do Claude Code nesse projeto e peça para ele editar
   (ou criar) um arquivo de texto qualquer — qualquer pedido que use
   `Edit`/`Write` serve.
3. Abra `ae` no mesmo projeto, abra o arquivo que o agente tocou, e
   pressione `@ -` — a edição do agente deve aparecer na lista,
   com o autor `IA (claude-code, sessão <algo>)` e o nível
   `[confirmada]` ao lado.
4. Pressione `@ h` para abrir a revisão — o cabeçalho do trecho
   editado pelo agente deve mostrar a mesma autoria confirmada.
5. Peça para o agente editar o mesmo arquivo de novo; entre as duas
   edições, mude o arquivo você mesmo por fora do Claude Code (por
   exemplo, com `echo texto >> arquivo` no terminal). A edição do meio
   deve aparecer em `@ -` como `externo`, com o nível
   `[desconhecida]` — nunca como `IA`.
6. `@ r` com o id do checkpoint "before the claude-code session"
   (visível em `* @`) deve desfazer o que o agente fez na
   sessão.
7. Com a revisão ainda aberta (`@ h`), peça para o agente editar
   mais um arquivo (ou o mesmo, noutro trecho) sem fechá-la. Em
   poucos segundos — o mesmo intervalo da checagem de mudança externa
   — o novo trecho deve aparecer sozinho, com uma mensagem como
   "revisão atualizada: +1 trecho(s)" na barra de status, sem perder
   o trecho (nem a posição do cursor) em que você já estava.
8. Ask the agent for a command that needs your permission, and go to ae on
   another workspace. About ten seconds later the notification comes, with
   `@ a` in its corner: `@ a` goes to the agent's terminal.

## Revisão viva

Enquanto `@ h`/`* h` está aberta, o `ae` confere
periodicamente (mesmo laço e intervalo de `check_external_changes`,
`main.rs::EXTERNAL_CHANGE_CHECK_INTERVAL`) se `journal.jsonl` mudou
desde a última vez que os trechos foram montados — um `stat`, barato;
só remonta de verdade se `mtime`/tamanho mudaram. Isso cobre o caso
comum desta ADR: uma sessão do Claude Code (via `ae hook`, rodando
num processo separado) continuar editando o projeto enquanto alguém
revisa o que ela já fez. Sem isto, a revisão ficava presa no instante
em que foi aberta — só um `Esc`/`@ h` de novo mostraria o
trabalho mais recente.

A remontagem preserva a posição do cursor pelo `hunk_hash` do trecho
atual (ADR 0008 §5) — se ele ainda existir, o cursor continua ali,
mesmo que o trecho tenha mudado de índice na lista; se ele sumiu
(porque o histórico deixou de diferir naquele ponto), o cursor fica no
trecho que ocupa a mesma posição na lista nova, uma aproximação
razoável de "o próximo mais próximo". Decisões já marcadas (aceitar/
rejeitar) continuam valendo — elas são persistidas por `hunk_hash`,
não por posição. A checagem só acontece entre teclas (quando `poll`
não recebeu nenhum evento a tempo), nunca no meio de aceitar/rejeitar
um trecho.

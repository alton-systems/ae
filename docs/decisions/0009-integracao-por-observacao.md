# 0009 — integração por observação

## Status

Proposta — aguardando aprovação. Nada implementado; nenhum PR de
código abre a partir desta ADR até ela ser aceita.

## Contexto

A ADR 0006 §7 fixou, antes de rodar qualquer coisa, dois critérios
de decisão pro teste comparativo (`docs/benchmark-fase3.md`): o
cenário B (nas obrigatório) precisava de taxa de sucesso igual ou
maior que o cenário A (Claude Code normal) **e** no máximo 25% a
mais de tokens no total; o cenário C (nas oferecido, não obrigado)
tinha o mesmo critério de sucesso, com uma barra mais apertada de
tokens — no máximo 10% a mais.

**A bateria que decide (`docs/benchmark-fase3.md` §12, 45 rodadas,
rodada em 2026-11-30) não passou em nenhum dos dois:**

- **B × A: +64,7%** de tokens no total (B = 17 921 985, A =
  10 882 492) — bem acima do limite de 25%.
- **C × A: +21,9%** de tokens no total (C = 13 263 431, A =
  10 882 492) — acima do limite de 10%, mesmo sendo a configuração
  "sem obrigar nada".
- **Sucesso equivalente nos três cenários**: as tarefas 01-04
  (verificação mecânica, `cargo test --workspace`) deram 15/15 nos
  três. Na tarefa 05 (explicar, avaliação às cegas), B e C deram
  15/15 "pelo menos 4 de 5"; A deu 14/15 — uma única rodada (05/A/1)
  ficou em 3,5, dentro da variância normal de uma amostra de três por
  célula, não um padrão. Os dois cenários atendem a parte de
  **sucesso** do próprio critério (igual ou maior que A); nenhum
  atende a parte de **tokens**.
- **Zero uso das ferramentas do nas no cenário C, em quatro baterias
  seguidas** (ensaio, reduzida, a histórica do §9 e esta, com e sem
  `ToolSearch`): com as duas opções disponíveis — ferramentas nativas
  do Claude Code e `mcp__nas__*` via MCP —, o modelo nunca escolheu o
  nas-mcp nenhuma vez, em nenhuma das quinze rodadas de C de nenhuma
  bateria.

**Por que a bateria anterior (§9) saiu da decisão.** Entre as duas
baterias completas de 45 rodadas, a primeira (§9, histórica) rodou
com `ENABLE_TOOL_SEARCH=false` nos cenários B/C — e mediu B×A +48,2%,
C×A +45,3%. Uma checagem de validade pedida antes da decisão (§11)
mostrou que essa variável desligava a descoberta sob demanda
(`ToolSearch`) **pro Claude Code inteiro, não só pro nas**: ~89% do
imposto de tokens que ela parecia atribuir ao nas-mcp era, na
verdade, ferramentas próprias do Claude Code (`CronCreate`,
`Monitor`, `WebFetch`, ...) carregadas por tabela, sem nenhuma
relação com `mcp__nas__*` — o custo de verdade das doze ferramentas
do nas-mcp fica entre 1,8 e 1,9 mil tokens por turno, não os ~17,9
mil observados. A variável foi removida de `bench/rodar.sh`, e a
bateria do §9 ficou registrada como histórico, fora da decisão; a
do §12, sem essa variável, nos três cenários em configuração padrão
do Claude Code, é a que decide — e **mesmo com a diferença caindo
à metade em C (+45,3% → +21,9%)**, nenhum critério passa.

**Conclusão objetiva, lida com a hipótese do §7**: a hipótese era que
o ganho em controle/reversibilidade do nas (checkpoint automático de
sessão, diff e desfazer por autor) valeria a pena mesmo sem vencer em
eficiência de forma relevante — "relevante" foi definido antes de
rodar, pelos dois critérios acima. Nenhum dos dois passou. O próprio
§7 já previa o desfecho pra este caso: "o nas deixa de perseguir ser
um editor de propósito geral competitivo em eficiência de edição, e
passa a focar em histórico e supervisão sobre o que a IA já faz
direto, em vez de MCP de edição." Esta ADR é esse pivô.

## Decisão

### 1. O nas não é o caminho obrigatório de edição da IA

Nenhum agente é forçado a editar através do `nas-mcp` pra que o nas
tenha valor. O cenário C mostrou que, mesmo **tendo** a opção, um
agente competente não a escolhe por conta própria quando já tem
`Read`/`Edit`/`Write` nativas — e ainda assim paga um custo fixo só
por ela estar disponível (ADR 0006 §7-§8, 3f-prep documenta a mesma
causa: a lista de ferramentas do nas-mcp entra no esquema de toda
chamada, usada ou não). Insistir nesse caminho como obrigatório (o
antigo cenário B) é pior ainda: sem `Read`/`Edit`/`Write` pra
recorrer, o agente precisa descobrir o esquema do nas-mcp sob
demanda (18 chamadas de `ToolSearch` em 15 rodadas) e às vezes
contorna pelo shell quando acha mais incômodo (10 edições via shell
em B, contra 0-1 em A/C) — o oposto do controle que o nas deveria
oferecer.

### 2. A integração principal passa a ser por observação

Em vez de mediar toda edição da IA, o nas passa a **observar** o que
o agente já faz com as próprias ferramentas: ele registra autoria,
cria o checkpoint de sessão e alimenta a tela de revisão (ADR 0008,
já implementada) do mesmo jeito que faria se a edição tivesse vindo
do `nas-mcp` — só que sem exigir que o agente troque de ferramenta
pra isso. O valor que o benchmark não conseguiu medir a favor do nas
(controle, reversibilidade, revisão por trecho) continua disponível;
o custo que o benchmark mediu contra ele (esquema extra em toda
chamada, descoberta sob demanda, edição mais cara por chamada) some,
porque o agente nunca precisa tocar o `nas-mcp` pra ganhar isso.

### 3. `nas-mcp` continua existindo, como capacidade opcional

Não é removido — o cenário C (oferecer sem obrigar) continua
disponível pra quem quiser ligar, e as ferramentas de leitura
estruturada por símbolo (`list_symbols`/`read_symbol`, Tree-sitter,
3f-prep) continuam tendo valor próprio, independente de edição. O
que muda é a posição dele no produto: **desligado por padrão**, não
o caminho recomendado nem o que esta ADR investe em melhorar a
seguir — ver a reavaliação de 3b/3h na ADR 0006 §8 (atualizada por
esta ADR, abaixo).

### 4. Autoria como evidência, com nível de certeza

**O tipo `Author` (ADR 0005 §1) não muda** — `User`, `Ai { agent,
session }`, `Extension(String)`, `External` continuam significando o
que já significam. O que esta ADR acrescenta é uma segunda dimensão,
ortogonal, em toda entrada do journal: **o nível de certeza da
evidência** por trás daquele autor.

- **Confirmada**: o nas tem prova direta. `User` e `Extension` já são
  sempre confirmados hoje — é o próprio nas quem aplica a transação,
  não há o que inferir. Pra `Ai`, confirmada significa especificamente
  um hook com `session_id`, correlacionado a um par `PreToolUse`/
  `PostToolUse` cujo conteúdo de antes e depois bracketa exatamente a
  diferença registrada (§5, abaixo) — nunca só "um hook disparou", que
  por si só não prova que o conteúdo final é mesmo o que o hook
  relatou.
- **Inferida**: um indício sem prova — por exemplo, uma mudança
  detectada pelo disco durante a janela de uma sessão de IA ativa (um
  hook recente no mesmo projeto), mas sem um hook de ferramenta de
  arquivo cobrindo aquele caminho especificamente (ex.: editado pelo
  shell). Mostrada como suposição ("provavelmente sessão X") — **nunca
  grava `Author::Ai`** por conta disso; o autor registrado no journal
  continua `External`, só com uma anotação de suspeita ao lado,
  visualmente distinta de autoria confirmada.
- **Desconhecida**: sem evidência nenhuma — o `External` liso de hoje,
  sem nenhuma suspeita anotada.

**A revisão (ADR 0008) e `Ctrl+t a` mostram o nível**, ao lado do
autor — não só "quem", mas "com que certeza". **O nas nunca promove
uma inferência a fato**: o único jeito de um trecho aparecer como
`Author::Ai` no journal é ter evidência confirmada; tudo que não
atinge esse bar fica em `External`, confirmado ou não para
"desconhecida", com ou sem a anotação de suspeita para "inferida".

**Por que detectar uma mudança no disco não é prova de quem a fez.**
A detecção de mudança externa (ADR 0005 §1) — hoje por `stat`
periódico, nunca `inotify`/`notify` — e mesmo que um dia adote
monitoramento contínuo, o sistema de arquivos só informa *que* um
caminho mudou, nunca *qual processo* escreveu: `inotify` (ou
qualquer API equivalente) não carrega um PID nem qualquer identidade
de quem fez a escrita. Por isso a certeza "confirmada" nunca pode vir
só de observar o disco — precisa de um hook, no nível do processo,
correlacionado por conteúdo (§5). Isso também é o motivo de a
inferência por shell (acima) nunca poder subir pra confirmada: não
existe, hoje, nenhum sinal de nível de processo que ligue uma escrita
do shell a uma sessão específica — só coincidência de janela de
tempo, que é indício, não prova.

### 5. Observação via hooks, para o Claude Code primeiro

**Regra central: hooks dizem *quem* fez a mudança; o conteúdo do
disco continua sendo a verdade sobre *o que* mudou.** Isso é a mesma
régua que a detecção de mudança externa já usa (ADR 0005 §1) — esta
ADR não troca essa régua, só dá ao nas uma segunda fonte de autoria
além de "foi editado pelo `nas-mcp`" ou "é externo". **Sem hook
instalado, ou sem configuração, nada muda**: a mudança continua
caindo em `Author::External`, exatamente como hoje.

Os [hooks do Claude Code](https://docs.claude.com/en/docs/claude-code/hooks)
disparam um comando externo em pontos nomeados da sessão, passando
um JSON pelo stdin e configurados em `.claude/settings.json` (ou
`settings.local.json`/`~/.claude/settings.json`, fora do projeto) sob
uma chave `hooks` por nome de evento, cada entrada com um `matcher`
(ex. nome da ferramenta) e um `command`. Três eventos bastam pro
desenho abaixo — confirmados contra a documentação oficial antes de
escrever esta ADR:

- **`SessionStart`** — dispara no início (ou retomada) de uma
  sessão; o JSON no stdin inclui, entre os campos comuns a todo
  hook, `session_id` e `cwd`.
- **`PreToolUse`** — dispara **antes** de uma chamada de ferramenta
  executar; mesmo filtro por `matcher` de nome de ferramenta; o JSON
  inclui `session_id`, `tool_name`, `tool_input.file_path` e
  `tool_use_id` — o conteúdo ainda não foi tocado, então não há
  `tool_response` ainda, mas o caminho e o identificador da chamada
  já são conhecidos.
- **`PostToolUse`** — dispara depois de uma chamada de ferramenta
  bem-sucedida; pode ser filtrado por `matcher` pro nome da
  ferramenta (`Edit`, `Write`, `MultiEdit`, `NotebookEdit`); o JSON
  inclui `session_id`, `tool_name`, `tool_input.file_path` pra essas
  quatro ferramentas, e **o mesmo `tool_use_id`** da chamada de
  `PreToolUse` correspondente.

(O esquema completo de `tool_input`/`tool_response` não está
documentado em detalhe por ferramenta — `file_path` e `tool_use_id`
são os dois campos de que este desenho depende, e os dois estão
confirmados pros dois eventos de ferramenta: `tool_use_id` identifica
de forma única cada chamada de ferramenta dentro da sessão e é o
mesmo nos dois disparos que bracketam a mesma chamada — é a chave de
casamento primária do par pre/post, abaixo.)

**Um comando novo, sem daemon.** `nas hook <evento>` lê o JSON do
stdin e grava no histórico do projeto (`~/.local/state/nas/history/
<hash-do-projeto>/`, ADR 0005 §5), usando a mesma trava entre
processos que todo escritor do histórico já usa
(`nas_history::lock::HistoryLock`, flock em `.lock`) — o mesmo
mecanismo que já arbitra `nas-term` e `nas --mcp` escrevendo ao mesmo
tempo (revisão da etapa 3c). Não precisa de núcleo em segundo plano:
é um processo de vida curta, como `nas --mcp` hoje, que abre o
histórico, grava, e termina.

- **Início de sessão** (`nas hook session-start`): cria o checkpoint
  de sessão com `Author::Ai { agent: "claude-code", session }` (ADR
  0006 §6), onde `session` é o `session_id` do Claude Code.
  Diferente do `nas-mcp`, que cria esse checkpoint só na primeira
  chamada com efeito de verdade (criação lenta, pra não sobrar um
  checkpoint de uma sessão que nunca mudou nada) — aqui a criação é
  na hora, porque não existe um "primeiro comando" pra interceptar.
  Reaproveita a mesma idempotência que o `nas-mcp` já tem
  (`session_checkpoint_exists`, `nas-commands::registry`): se
  `SessionStart` disparar mais de uma vez pro mesmo `session_id`
  (retomada, por exemplo), não cria um segundo checkpoint. Um
  checkpoint automático de uma sessão que nunca edita nada é barato e
  cai na mesma poda que qualquer outro automático (ADR 0005 §5, os 20
  mais recentes por projeto) — não é um problema novo.
- **Antes de cada edição pelas ferramentas de arquivo** (`nas hook
  pre-tool-use`, matando em `Edit|Write|MultiEdit|NotebookEdit`): lê
  o conteúdo atual do arquivo em `tool_input.file_path` e guarda esse
  conteúdo em `objects/` (o mesmo armazenamento endereçado por
  conteúdo que os checkpoints já usam, ADR 0005 §5 — dedup
  automático, nenhuma estrutura nova), referenciado por um registro
  pendente **chaveado pelo `tool_use_id`** desta chamada — é a chave
  de casamento primária com o `post-tool-use` correspondente, porque
  os dois eventos compartilham o mesmo `tool_use_id` (confirmado
  contra a documentação oficial antes de escrever esta ADR). **Se**,
  por algum motivo, uma implementação de observação não tiver esse
  campo disponível (outro agente, bullet "Outros agentes" mais abaixo
  nesta mesma seção), a alternativa é casar por `(session, file)` —
  com uma ressalva: se um
  segundo `pre-tool-use` chegar pro mesmo `(session, file)` antes do
  `post-tool-use` do primeiro resolver (duas chamadas de ferramenta
  sobrepostas no mesmo arquivo — ex. um lote de chamadas em
  paralelo), o registro pendente anterior fica sem par possível (não
  há como saber, só pelo arquivo, qual `post` pertence a qual `pre`)
  — ele é descartado, e quando o `post-tool-use` correspondente
  chegar, não encontra par e cai para desconhecida, pelo mesmo caminho
  do parágrafo abaixo. `tool_use_id`, sendo único por chamada, não tem
  esse problema — é por isso que é a chave preferida sempre que o
  agente a fornecer.

  **Se esse conteúdo já difere do último estado conhecido** daquele
  arquivo (o checkpoint de sessão, na primeira vez; o conteúdo
  capturado pelo `post-tool-use` anterior, depois) — alguém ou algo
  mudou o arquivo sem passar por um hook desde a última vez que o nas
  soube do seu estado —, essa diferença é registrada no journal
  **primeiro**, antes de qualquer coisa: como `Author::User` se o
  próprio histórico já tiver uma entrada de `User` pendente pra esse
  exato conteúdo (o usuário digitou no `nas-term`, que já journalou
  por conta própria, e esta checagem só está vendo o reflexo disso no
  disco), ou como `Author::External` (desconhecida, §4) no caso
  geral. **Esse conteúdo nunca é atribuído ao agente** — é, por
  definição, o que já estava lá antes dele agir.
- **Depois de cada edição pelas ferramentas de arquivo** (`nas hook
  post-tool-use`, mesmo matcher): lê o conteúdo atual do arquivo e
  busca o registro pendente deixado pelo `pre-tool-use` do mesmo
  `tool_use_id` (ou `(session, file)`, no caminho alternativo acima).
  **Se o par existe** — o `pre` daquela chamada exata bracketa esta
  chamada —, a diferença entre o conteúdo de antes (do `pre`) e o de
  agora é do agente: grava no journal como `Author::Ai {agent:
  "claude-code", session}`, evidência **confirmada** (§4) — tem hook
  com `session_id` **e** o conteúdo bracketado confere com a edição
  informada, as duas condições que a §4 exige. Em seguida chama
  `nas_history::record_last_save` com o hash do conteúdo novo e esse
  autor — **o mecanismo da issue #28**, hoje chamado de dentro de
  `nas --mcp` (`Workspace::record_last_save`,
  `nas-commands::context`), aqui chamado do lado de fora, a partir do
  hook; o efeito é o mesmo: um `nas-term` eventualmente aberto no
  mesmo arquivo confere `get_last_save` antes de journalar como
  `External` — bate o hash, já foi registrada por este hook, não
  duplica a autoria.

  **Se o par não existe** — só o `post-tool-use` disparou pra este
  `tool_use_id` (ex.: `pre-tool-use` não estava instalado ainda,
  falhou, estourou o limite de tempo da trava, ou o processo caiu
  entre os dois — ver "falhar aberto e rápido", abaixo) —, não há
  conteúdo fresco de "antes" pra bracketar a edição com prova: a
  diferença contra o último estado conhecido (que pode já estar
  velho) **cai para desconhecida** — grava como `Author::External`,
  nunca como `Author::Ai` sem essa prova, mesmo sabendo que uma
  ferramenta do agente rodou. É por isso que `nas hooks install`
  (abaixo) sempre instala os dois juntos, nunca um sem o outro —
  instalar só o `post-tool-use` degrada toda edição pra "desconhecida"
  silenciosamente, o que anularia o ponto desta seção. De qualquer
  forma, `record_last_save` ainda é chamado nesse caminho (com o
  autor que foi de fato gravado, `External`) — a issue #28 continua
  prevenindo duplicação no `nas-term` independente do nível de
  certeza.
- **Falhar aberto e rápido.** `nas hook` **sempre termina com código
  de saída 0**, mesmo quando algo dá errado por dentro (trava não
  conseguida, JSON malformado, histórico corrompido, o que for) —
  nunca 2 (bloqueia a ferramenta no Claude Code, `PreToolUse`) nem
  qualquer outro código que uma configuração de `onFailure: "block"`
  pudesse travar: o nas nunca pode ser o motivo de o agente não
  conseguir editar um arquivo. Erros vão só pro log de arquivo que
  `nas-term`/`nas --mcp` já usam (`tracing`, nunca pra tela — CLAUDE.md
  — e nunca pro stdout do hook, que o Claude Code poderia interpretar
  como saída estruturada). A espera pela trava entre processos
  (`HistoryLock`) tem um **limite curto**: estourou, desiste, loga, e
  a mudança cai para desconhecida no próximo evento que a resolver
  (`post-tool-use` sem par, acima, ou a próxima detecção de mudança
  externa) — o mesmo caminho que esta ADR já descreve pra qualquer
  par incompleto, sem precisar de um caso novo. **Meta de tempo por
  chamada: dezenas de milissegundos** (ponto de partida razoável, não
  medição — ADR 0005 §5 já usa o mesmo tipo de constante provisória) —
  e vale registrar que, diferente de `checkpoint_create` ou qualquer
  comando do `nas-mcp` (chamados só quando o agente decide usar o
  nas), `nas hook pre-tool-use`/`post-tool-use` roda em **toda**
  edição de arquivo da sessão, usada ou não a ferramenta — por isso
  precisa ser rápido por padrão, não só no caso feliz.
- **Edições pelo shell continuam sem hook** (nenhum evento do Claude
  Code dispara quando ele roda `sed`, `cat >`, ou qualquer edição via
  `Bash`) — continuam detectadas pelo disco como `Author::External`.
  É exatamente o exemplo de **inferida** da §4: se um hook de
  `SessionStart`/`PreToolUse`/`PostToolUse` tocou o mesmo projeto
  pouco antes de uma mudança externa ser detectada sem nenhum hook de
  arquivo cobrindo aquele caminho, o `nas-term`/a revisão podem anotar
  "provavelmente sessão X" ao lado — nunca gravando isso como
  `Author::Ai` no journal (§4): o autor registrado continua
  `External`, só a certeza exibida muda de "desconhecida" pra
  "inferida".
- **Permissão**: `nas hook` nunca escreve no arquivo do projeto — só
  lê o que a ferramenta do Claude Code já escreveu, e escreve no
  histórico do nas. Pela classificação de risco da ADR 0006 §5, isso
  é `WriteHistory`: roda direto, sem pedir aprovação, do mesmo jeito
  que `checkpoint_create` já faz hoje.
- **Instalação**: `nas hooks install` calcula o bloco com os três
  eventos acima (sempre os três juntos — nunca só `post-tool-use`
  sozinho, pelo motivo descrito acima), mostra o diff, e só grava com
  confirmação explícita. **O comando gravado usa o caminho absoluto
  do binário `nas` resolvido do `PATH` no momento da instalação** (o
  equivalente a `which nas`), não `${CLAUDE_PROJECT_DIR}` — esse
  caminho é específico de onde o `nas` está instalado nesta máquina,
  não do projeto.

  **Padrão: `.claude/settings.local.json`** — pessoal, fora do Git:
  um caminho absoluto de binário é informação de máquina, não do
  projeto, e não deveria ir pro repositório por padrão.
  **`.claude/settings.json` do projeto (versionado) só por escolha
  explícita** — uma flag ou pergunta separada, nunca o padrão —, com
  um aviso antes de gravar: quem clonar o projeto sem o `nas`
  instalado (ou com ele num caminho diferente) vai ver o hook falhar
  — sem travar a edição, pelo "falhar aberto" acima, mas também sem
  nenhuma observação até reinstalar os hooks na própria máquina.
  Nenhum dos dois casos toca `~/.claude/settings.json` (fora do
  projeto) — fora de escopo decidir essa terceira opção agora.
- **Outros agentes** (Cursor, outra integração do Claude Code via
  ACP, etc.): sem adaptador próprio, continuam só com a detecção por
  disco (`External`), igual a hoje. Um adaptador por agente é
  trabalho futuro, caso a caso — o protótipo de ACP (ADR 0006 §4,
  adiado, não cancelado) fica registrado como a próxima investigação
  nessa linha, não parte desta ADR.

## Fora de escopo desta ADR

- **Implementação de `nas hook`/`nas hooks install`** — esta ADR
  decide o desenho; o código é um PR (ou mais de um) depois dela ser
  aceita, como de costume.
- **Adaptador de observação para qualquer agente que não o Claude
  Code** — a lista de eventos e o formato do JSON são específicos
  dele; outro agente precisaria do próprio levantamento, do mesmo
  jeito que este documento fez para o Claude Code.
- **Daemon/núcleo em segundo plano (3b) e `elicitation` (3h)** — a
  ADR 0006 §8 é atualizada por esta ADR pra refletir que os dois
  perdem a urgência que tinham (ver lá), mas nenhuma decisão de
  removê-los ou cancelá-los é tomada aqui — ficam adiados, revisáveis
  se o uso do `nas-mcp` opcional crescer.
- **Desfazer seletivo por autor, numa sessão com edições de hook e de
  `nas-term` misturadas** — a mesma limitação que a ADR 0006 §6 já
  registra (restaurar o checkpoint de sessão desfaz o projeto
  inteiro, não só o que a sessão tocou) continua valendo aqui, sem
  mudança.
- **Retroagir a observação sobre sessões que já aconteceram antes do
  hook estar instalado** — o que já foi editado sem hook já está
  journalado como `External`; esta ADR não propõe reclassificar
  journal existente.
- **Linhagem de um trecho** — uma tela ou comando mostrando a cadeia
  de mudanças de um intervalo de texto (quem criou, quem alterou
  depois, em ordem), ao estilo `git log -L`. Não é trabalho novo de
  captura: o journal já guarda cada mudança por autor e intervalo
  (ADR 0005 §1/§3), e a revisão (ADR 0008) já remapeia posição entre
  transações de autores diferentes pra atribuir um trecho do texto
  atual a quem o tocou (`attribute_hunk`/`map_pos`, ADR 0008 §3 e sua
  seção "Arquitetura") — essa mesma composição, percorrida por
  inteiro em vez de só contra o checkpoint de sessão, é o que uma
  "linhagem" pediria. Fica como ideia registrada, não como etapa
  desta ADR.

## Consequências

- **O nas registra evidências de autoria, preserva a história das
  mudanças e permite verificar a origem** — não "sabe quem fez tudo":
  §4 já deixa explícito que boa parte do que chega como `External`
  continua sem prova nenhuma (desconhecida) ou com só um indício
  (inferida), e é isso, não onisciência, que a revisão e `Ctrl+t a`
  mostram.
- `nas-mcp` deixa de ser a aposta principal da fase 3, mas não é
  trabalho perdido: as etapas 3a/3c/3d/3e e a revisão (ADR 0008) são
  reaproveitadas inteiras pela observação — é o mesmo histórico,
  mesma autoria, mesmo checkpoint de sessão, mesma tela de revisão,
  só alimentados por um gatilho diferente (hook, em vez de chamada
  MCP).
- `nas_history::record_last_save`/`get_last_save` (issue #28) passa a
  ter dois chamadores em vez de um (`nas --mcp` e `nas hook`) — nenhum
  dos dois precisa saber do outro; os dois já passam pelo mesmo
  `HistoryLock`.
- `docs/mcp.md` e a documentação de permissões continuam válidas como
  estão — descrevem uma capacidade que continua existindo, só que
  opcional; não precisam de correção por esta ADR.
- `CLAUDE.md` (a seção "O que é nas"/roteiro da fase 3) vai precisar
  de uma atualização refletindo que a fase 3 terminou no ponto de
  decisão e que a fase seguinte é "observação de agentes" — fica para
  o PR de implementação desta ADR, não para este PR de documentação
  (mesmo padrão que a própria ADR 0006 já usou para o `CLAUDE.md` da
  etapa 3a).

## Related decisions (added 2026-12-14)

- docs/decisions/0022-working-modes-with-ai.md — in manual and pair, `nas hook` also denies file edits and adds context (§2); when it can't read the mode it still allows, keeping §5's fail-open promise.
- docs/decisions/0023-authorship-beyond-the-commit.md — a `post-commit` hook writes this authorship, with its evidence level, into git notes.

## Amendment (2026-12-15, one checkpoint per change, not per session)

`SessionStart` (§5) created one automatic checkpoint per `session_id`.
The first full day of use showed two of them 4 seconds apart, with the
same 85 files. The hook had not fired twice: they were two sessions.
Claude Code was opened with one account and, 4 seconds later, with
another, and both read the project's `.claude/settings.local.json`, so
each ran the hook with its own id. Opening and closing the agent with a
single account does the same.

A session now gets no checkpoint of its own when nothing changed since
the last session's. The rule, shared with `nas-mcp` (ADR 0006 §6),
lives in `nas_history::create_session_start`:

- the session already has a checkpoint: nothing, as before;
- the latest session checkpoint is the same agent's, holds exactly the
  same tracked files, and no journal entry or review mark was recorded
  since: the session is added to that manifest (`also_before`) and
  shares it. Recording it matters: compacting or resuming fires
  `SessionStart` again, and without it the session would get a
  checkpoint in the middle of its own work;
- otherwise, a new checkpoint.

The check and the write happen under one lock, so the hook configured
in two settings files can't create two either.

## Amendment (2026-12-22, the editor's own saves)

`record_last_save` (§5) was called by the hook and by `ae --mcp`, never
by the editor. When an agent had edited a file, and you then edited and
saved it in ae, the agent's next `pre-tool-use` didn't know the content
it found and journaled the whole file as an external change: the review
named that instead of you, and instead of the agent's first edit.

Every save the editor makes is now recorded, as yours. So is a change
from outside that ae notices and journals, as external: it is what the
disk is known to have, and the hook doesn't journal it a second time.

The cost: the hook now knows the last content of files only ever saved
in ae, too. When one of them changes outside ae while ae isn't there to
notice (a `git pull`), the agent's next edit journals the whole file as
external first, as it already did for files an agent had saved, and a
hunk where the agent changes part of a line reads as mixed with an
external change (docs/decisions/0008-modo-de-revisao.md, known limit).

## Amendment (2026-12-22, the last save's text)

This removes the cost the previous amendment accepted. The last save's
record kept only a hash, so the hook knew that a file had changed
outside ae but not where, and journaled all of it as external.

- **The text is kept**, in `objects/` under the hash the record already
  has, by everyone who records a save. Often it is already there, from
  a checkpoint. A file a checkpoint would leave out (too large, not
  UTF-8) keeps only the hash.
- **The hook journals each place that changed on its own**, as
  external. One range from the first change to the last would take in
  what is between them, and a `git pull` often changes a file in
  several places. Without the text (an older record, or a file left
  out) it is the whole file, as before.
- **Finding the places has 100 ms** of the hook's 500: past that the
  places come out bigger, never wrong. Comparing a 2 MiB file with
  every line changed took over a minute without a limit.
- **Pruning keeps the text of each file's latest save**, and only that
  one: an older save's goes, unless a checkpoint has it.

An outside change on the very line the agent then edits still reads as
mixed: both did touch it.

## Amendment (2026-12-23, how a turn ends)

ae notifies when the agent finishes, stops or waits for you
(docs/decisions/0026-placement-notifications-scratchpad.md §3). The
three hooks of §5 only tell of edits, so `ae hooks install` now installs
five more:

| Hook | `ae hook` | Tells |
| --- | --- | --- |
| `Stop` | `stop` | the turn ended |
| `StopFailure` | `stop-failure` | it ended on an API error, of this kind |
| `Interrupt` | `interrupt` | it was stopped, and by whom |
| `Notification` | `notification` | the agent waits for an answer (only the types that do) |
| `SessionEnd` | `session-end` | the session ended |

- **Every event is a line in `agent_events.jsonl`**, in the project's
  history folder, the three older ones included: a session that edits
  again is no longer stopped or waiting. A line is the time, the agent,
  the session, the event, the kind of an error, and who interrupted. The hook's input
  also has the agent's last message and the error's details: they are
  not read, and a kind that isn't a single word is kept as `unknown`.
- **Who interrupted decides what ae says.** `Interrupt`'s `source` is
  `user`, `session` (Claude in another session) or `system` (a hook, a
  plugin, a permission check or a service). You know when it was you, so
  ae is silent, as when the source is missing; otherwise it notifies,
  "claude-code was stopped by another session" or "by a hook".
- **`SessionEnd` is for pruning**, not for the screen: a session that
  started and hasn't ended keeps its checkpoint
  (docs/decisions/0005-historico-com-autoria.md, amendment of the same
  date). It only withdraws what the session was waiting for.
- **The file isn't history.** `session-start` drops what is older than a
  day, and ae tells only what came after it opened.
- **§5's rules hold**: 500 ms at most, exit code 0, nothing on stdout,
  whatever happens.
- **Hooks installed before** keep working. ae then takes 30 seconds
  without an edit for the end of a turn, and says once per project that
  `ae hooks install` adds the rest.

## Amendment (2026-12-23, a session start prunes)

If the day's pruning of the project's history is due, `session-start`
starts `ae history prune`, once the session has its checkpoint
(docs/decisions/0005-historico-com-autoria.md, amendment of the same
date). It is a process of its own, in its own process group and with
none of the hook's pipes, and the hook doesn't wait for it: §5 holds as
it is.

## Amendment (2026-12-23, ae waits for the hook after an edit)

Between an agent's write and its `PostToolUse` hook, ae could read the
file and journal the edit as unknown, and the hook then journaled it
again as the agent's. Now **ae waits**: when it sees a file change that
nobody known made, while an edit of that file is pending (the
`PreToolUse` record), it doesn't journal, reload or notify until the hook
comes.

- **For 10 seconds at most, counted from when ae saw the change.** Not
  from the pending record: a permission prompt holds that for minutes
  with the file as it was. Then the change is journaled as external, as
  before. ae looks at the disk every 3 seconds, so it can take that much
  longer.
- **Another change meanwhile doesn't start the count again**, unless a
  hook came in between: what is on disk then is another edit.
- **A change from before the pending edit doesn't wait.** The record has
  the file's content at that time; if that is what is on disk, the
  change isn't the edit's.
- **Saving doesn't wait.** ae asks before writing over the change, as
  for any other. If you go on, it is journaled as external first, so
  that its text can be found, and the hook that comes after leaves your
  save as yours.
- **The hook takes the pending record last**, after the journal and the
  last save, so there is no moment with neither.

## Amendment (2026-12-25, turns and requests)

The hooks told of a turn's end and never of its beginning, and saw only
the tools that edit: an agent that read for a minute looked idle, and one
allowed to run a command went on "asking" until its next edit.
`ae hooks install` now installs two more, and widens a third:

| Hook | `ae hook` | Tells |
| --- | --- | --- |
| `UserPromptSubmit` | `user-prompt-submit` | the agent got a prompt: it is at work |
| `PostToolUse`, of any tool | `post-tool-use` | it goes on |
| `PostToolUseFailure` | `post-tool-use-failure` | the same, when the tool failed |

- **What you ask is kept**, in `prompts.jsonl`: this changes what the
  amendment of 2026-12-23 said of the hooks' input, for your words and not
  for the agent's. It is a file apart from `agent_events.jsonl`, which
  still holds nothing that was said and is dropped after a day.
- **It never leaves the machine**: no git note (ADR 0023 §4) and no export
  may read that file. `record_prompts = false` keeps the text out of it,
  in your configuration only. With a `config.toml` that doesn't read, no
  text is kept: a prompt lost is better than one kept against your word.
- **An edit's link is in the journal**: `tool_use`, the call's id and its
  turn, Claude Code's `prompt_id`. `requests_behind` goes from an entry to
  what you asked. By the turn and not by the time: two sessions, or a
  prompt sent during a turn, would mix.
- **A turn the agent starts by itself** (something it left running ended)
  comes through the same hook. Only how its prompt starts tells it from
  yours; it is kept without the text, and leads to your last request.
- **Known limit:** nothing says that you answered a permission. The event
  after it is the tool's end.

What each hook sends, and when, is in `docs/observacao.md`.

## Amendment (2026-12-26, which tool a permission is for)

The notification that an agent asks for permission could say for which
tool, but Claude Code's `Notification` hook doesn't tell. `ae hooks
install` now installs one more:

| Hook | `ae hook` | Tells |
| --- | --- | --- |
| `PermissionRequest` | `permission-request` | which tool the next permission is for |

- **It never answers.** Claude Code takes this hook's output, or its exit
  code, for a decision. ae prints nothing and exits 0, even on an error,
  so you are asked as without it.
- **Only the tool's name is kept**, never what it was asked to do.
- **It changes nothing by itself**: neither the agent's state nor an
  alarm. A permission you answer within seconds still shows nothing.
- **With several open for different tools, none is named.** Nothing says
  which one the agent is showing, and a wrong name is worse than none.

## Amendment (2026-12-26, from a notification to the agent's terminal)

A notification said "answer in its own terminal" and left finding it to
you. `@ a` (`go-to-agent`) now goes there.

- **The hook keeps where the agent runs**: `TMUX`, `TMUX_PANE`,
  `KITTY_LISTEN_ON`, `KITTY_WINDOW_ID` and `WINDOWID`, beside the session
  in `agent_events.jsonl`. Nothing else of the environment, which has keys
  and tokens in it, and none of the five when it doesn't look as it should:
  they become arguments of programs.
- **It still doesn't hold the agent**: it prints nothing and exits 0.
  Answering a permission from inside ae stays out.
- **From the inside out**: tmux, Kitty, i3. The first that works isn't
  always the last to run: a pane chosen in a tmux that is in another
  window still needs that window, and i3 may not leave its workspace for a
  window that Kitty focuses.
- **The effect is `shell`.** The programs run in one place
  (`agent_terminal.rs`), on a thread, half a second each at most.

How it finds the terminal is in `docs/observacao.md`.

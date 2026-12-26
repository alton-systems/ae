# 0010 — destaque de sintaxe

## Status

Aceita e implementada.

## Contexto

O `nas-syntax` já embute o `tree-sitter-rust` desde a etapa 3f-prep
(ADR 0006 §8), mas só para extrair símbolos (`list_symbols`/
`read_symbol`) — o editor em si não colore nada ainda. Esta ADR
cobre o primeiro item do bloco de uso diário: destaque de sintaxe de
verdade na tela, pros três formatos que o próprio repositório usa
(Rust, TOML, Markdown), sem comprometer os dois princípios que já
guiavam o `nas-syntax`: Tree-sitter isolado atrás deste crate
(decisão 0001) e binário único, sem download de gramática nem etapa
de instalação separada (ADR 0006 §8).

## Decisão

### 1. Linguagens embutidas, dois jeitos diferentes

**Rust e TOML, via Tree-sitter** — `tree-sitter-rust` (já embutido) e
`tree-sitter-toml-ng`, a mesma técnica da etapa 3f-prep: a gramática
é código C comum, compilado pelo Cargo (`cc`), nunca uma biblioteca
dinâmica buscada em tempo de execução. Cada uma tem seu próprio
`highlights.scm` em `crates/nas-syntax/queries/<linguagem>/`, também
embutido (`include_str!`) — **curado à mão, não o arquivo que a
própria gramática empacota**: o tema padrão (§5) só distingue seis
escopos (comentário, palavra-chave, string, número, constante, tipo);
as centenas de padrões de função/variável/construtor que o
`highlights.scm` oficial do `tree-sitter-rust` declara não têm pra
onde apontar aqui, e mantê-los seria destaque morto. Adicionar um
escopo novo é: (a) uma linha no `highlights.scm` da linguagem, (b)
uma variante em `nas_syntax::Scope` com a chave em `Scope::key`, (c)
uma entrada na tabela de tema (`nas-config`, §5). Os dois arquivos
foram conferidos contra o `highlights.scm` oficial de cada gramática
(`tree-sitter-rust`/`tree-sitter-toml-ng`, ambos MIT) só pra achar os
nomes certos de nó/token — nunca copiados; o cabeçalho de cada
`highlights.scm` deste crate credita a fonte.

**Markdown, por escaneamento de texto** — mesma razão que
`crate::markdown` já usa pra títulos (`list_symbols`, etapa 3f-prep):
"não precisa de uma gramática pra algo tão simples". Os três escopos
do item 3 do roadmap (título, código, link) são reconhecíveis linha a
linha — cerca de código (` ``` `/`~~~`), cabeçalho ATX (`#`) e os dois
padrões inline (`` `código` ``, `[texto](url)`) — sem precisar da
gramática completa de Markdown (bloco **mais** inline, ligadas por
injeção) que o `tree-sitter-md`/`tree-sitter-markdown` exigem pra
qualquer coisa alem de parágrafo/bloco. Puxar as duas gramáticas e a
injeção entre elas só por três escopos seria a complexidade errada
pro que esta etapa pede — decisão explícita, não uma omissão: se um
dia Markdown precisar de mais (tabelas, listas aninhadas, emphasis),
aí sim vale reconsiderar.

Qualquer outra extensão — e `syntax = false` (§6), mesmo numa
linguagem suportada — não destaca nada: `nas_syntax::Highlighter`
sempre existe, mas fica no estado "sem destaque", nunca um erro.

### 2. Desempenho: tela, não arquivo

Dois cuidados, só pras linguagens via Tree-sitter (Markdown já é
barato o bastante sem eles — ver "Fora de escopo"):

- **Consulta restrita à tela.** `Highlighter::highlights` recebe o
  intervalo de bytes visível e o passa pro `QueryCursor`
  (`InactiveQueryCursor::new(byte_range, ..)`, `tree-house-bindings`)
  — a busca por padrões nunca percorre o arquivo inteiro, só a
  janela que `nas-term` vai desenhar. `nas-term` monta esse
  intervalo uma vez por frame (início da primeira linha visível até
  o fim da última), não uma consulta por linha.
- **Parse incremental.** Cada edição confirmada vira um
  `nas_syntax::Edit` (posição + texto removido + texto inserido —
  igual a `nas_editor::TextChange`) que `Highlighter::apply_edit`
  traduz num `InputEdit` do Tree-sitter antes de reanalisar: a
  árvore anterior é reaproveitada onde nada mudou, só a região da
  edição é reconstruída. Calcular o fim da edição em bytes/linha a
  partir só do texto removido/inserido (nunca do rope de antes)
  evita que `nas_editor::Document` precise guardar uma cópia do
  estado anterior só pra isto — ver §3.
- Um teste em `nas-syntax` (`benchmark_simples_edicao_em_arquivo_de_5_mil_linhas_e_rapida`)
  mede os dois juntos (uma edição + uma consulta de tela) num
  arquivo sintético de 5 mil linhas e falha se passar de 50ms — não
  é `criterion` (o projeto não usa), só uma rede de segurança contra
  o destaque voltar a reanalisar o arquivo inteiro a cada tecla.

### 3. `nas_editor::Document` ganha uma fila de câmbios pendentes

Pra alimentar o parse incremental sem duplicar lógica de edição em
`nas-term`: `Document::apply` (o único caminho que toda edição de
verdade passa — inserir, apagar, `replace_all`/`replace_region`) e
`Document::undo` agora empilham o `TextChange` que acabaram de
produzir em `pending_changes` (`Vec`, em ordem) e incrementam
`revision` (contador, nunca reiniciado); `Document::take_pending_changes`
devolve a fila inteira e a esvazia. Um acessor extra,
`Document::revision`, deixa quem consome confirmar que não perdeu
nenhuma edição no caminho.

**Fila, não um valor só** — revisão do PR #47: a primeira versão
guardava só a última edição (`Option<TextChange>`, sobrescrita a cada
`apply`/`undo`) e só sincronizava o buffer ativo
(`App::sync_highlighter`). Um buffer que não está na tela também pode
receber mais de uma edição antes do próximo frame — rejeitar dois
trechos de uma revisão chama `replace_all` duas vezes no buffer do
arquivo afetado, por exemplo — e as duas versões antigas perdiam a
primeira (ou todas, se o buffer nunca fosse sincronizado): a árvore
do destaque ficava descrevendo um texto que já não existia mais,
cores erradas até a próxima edição tocar aquela região.

`App::sync_highlighters` (plural) agora sincroniza **todo** buffer a
cada frame, não só o ativo, e `Buffer::sync_highlighter` consome a
fila inteira de uma vez, emendando cada `TextChange` (por posição e
texto, igual a `nas_syntax::Edit`) sobre uma cópia do texto que o
`Highlighter` conhece (`Buffer::highlighted_source`, avançada uma
emenda por vez). Duas redes de segurança, puramente defensivas —
nunca deveriam disparar dado o design acima, mas o custo de checá-las
é baixo: uma fila maior que `MAX_INCREMENTAL_BATCH` (64) ou uma
`Document::revision` que não bate com `highlighter_revision + fila.len()`
fazem `Buffer::sync_highlighter` desistir da sequência incremental e
reanalisar o arquivo inteiro a partir do texto atual — sempre
correto, só mais caro, e só deveria acontecer numa rajada grande de
edições de fundo, nunca no caminho comum (digitar no buffer ativo).

### 4. Camadas: destaque é a base

Seleção, cursor, busca (e, no futuro, a margem de autoria) continuam
desenhadas por cima do destaque, nunca o apagando — `nas-term`
(`ui::styled_line`) encontra, pra cada sub-trecho de uma linha, o
escopo de sintaxe que o cobre e combina com `Modifier::REVERSED`
quando esse trecho também está selecionado, em vez de escolher um ou
outro.

### 5. Tema: duas camadas, só usuário, contido

Um mapa escopo → estilo (cor, negrito, itálico, sublinhado) é dado
de configuração (`nas-config`, mesmo princípio de `docs/keys.md`/ADR
0007), carregado em `theme.toml`:

- **Duas camadas, sem a de projeto.** Tema embutido ("console",
  abaixo) com um `$XDG_CONFIG_HOME/nas/theme.toml` do usuário
  aplicado por cima, **campo a campo** (`[comment]\nfg = "#112233"`
  troca só a cor, mantém o itálico que o padrão já declarava pra
  aquele escopo) — igual a `keymap.toml` (ADR 0007 §1), nunca por
  escopo inteiro. **Não existe `theme.toml` de projeto**: aparência é
  de quem edita, não do código (mesma razão de não existir
  `keymap.toml` de projeto, ADR 0007 §4) — a ADR 0007 tinha deixado
  tema fora de escopo por esse exato motivo ainda não ter sido
  decidido; esta ADR decide.
- **Validação fatal, como `config.toml`/`keymap.toml` do usuário**
  (ADR 0007 §3): escopo desconhecido, campo de estilo desconhecido
  (fora de `fg`/`bold`/`italic`/`underline`) ou cor fora do formato
  `"#RRGGBB"` recusam o arquivo inteiro — `nas --check-config` e a
  abertura normal mostram o erro, mantendo o tema anterior.
- **Tema padrão "console", contido** — só os escopos que o item 3 do
  roadmap pediu, nada além:

  | Escopo | Estilo |
  |---|---|
  | `text` (texto normal — função, variável, o resto) | `#C9CDD2` |
  | `comment` | `#7A828E`, itálico |
  | `keyword` | `#E6E8EB`, negrito |
  | `string` | `#C9BFAE` |
  | `number` | `#B7C0CA` |
  | `constant` | `#B7C0CA` |
  | `type` | `#D6D9DD` |
  | `heading` (Markdown) | negrito, cor normal do texto |
  | `code` (Markdown) | `#C9BFAE` |
  | `link` (Markdown) | sublinhado, cor normal do texto |

- **Cores de estado são reservadas.** Azul `#6EA8FF` (IA), amarelo
  `#F2B705` (falta revisar) e vermelho `#FF6B5E` (alarme/negação) —
  os três comentados em `nas-term::ui` como "provisórios até existir
  um sistema de temas" (`HINT_KEY_COLOR`/`HINT_DESTRUCTIVE_COLOR`,
  ainda não migrados por esta etapa: destaque de sintaxe, não a
  revisão geral desses pontos) — nunca aparecem no tema padrão (teste
  `tema_padrao_nunca_usa_cor_reservada`, `nas-config`). Um
  `theme.toml` de usuário *pode* usá-las — não é proibido, cores são
  dele — mas `nas --check-config` e a abertura normal avisam (aviso,
  nunca erro: `load_theme` devolve isto em `warnings`, não em `Err`).

### 6. `syntax = true|false`, em `config.toml`

Opção de usuário (como `line_numbers` — não vale em
`.nas/config.toml`, ADR 0007 §4: é sobre quem está editando, não
sobre o código), padrão `true`. Desligada, nenhuma extensão
destaca nada — equivalente a abrir qualquer arquivo com uma extensão
desconhecida.

### 7. Como adicionar uma linguagem nova

1. Dependência Cargo da gramática (`tree-sitter-<linguagem>`),
   compatível com o runtime embutido — confirmar com um teste rápido
   (`Grammar::try_from(LANGUAGE)`) antes de mais nada, como esta etapa
   fez pra `tree-sitter-toml-ng`.
2. `queries/<linguagem>/highlights.scm` próprio, curado pelos escopos
   que o tema já tem (`nas_syntax::Scope::key`) — nunca o arquivo que
   a gramática empacota, pelas razões do §1.
3. Uma variante em `Lang` (`crate::highlight`) e a extensão
   correspondente em `Lang::for_path`.
4. Se o escopo for novo, mais uma linha na tabela de tema (§5) e em
   `Scope`/`Scope::key`/`Scope::from_key`.

## Fora de escopo

- **Markdown com a gramática completa** (bloco + inline + injeção) —
  §1; reconsiderar só se um escopo novo de Markdown não for
  reconhecível linha a linha.
- **Tema programável (Steel)** — só depois da unificação de comandos
  que a ADR 0007 §6 já condiciona; um tema hoje é dado puro, como
  tudo mais em `nas-config`.
- **Migrar `HINT_KEY_COLOR`/`HINT_DESTRUCTIVE_COLOR` e o resto da UI
  pras cores de estado reservadas** (§5) — ficam como estavam; esta
  etapa só reserva as três cores pro destaque de sintaxe nunca
  colidir com elas no futuro.
- **Camada de sessão pro tema** (mudar cor em tempo de execução sem
  salvar `theme.toml`) — a ADR 0007 §2 já registrou essa camada como
  "lugar reservado, ainda sem tecla/comando"; tema entra na mesma
  fila, não ganha a sua própria.
- **Destaque de outras linguagens** — só Rust, TOML e Markdown por
  ora; o roteiro do §7 é o que falta pra próxima.

## Consequências

- Nova dependência `tree-sitter-toml-ng` em `nas-syntax`; `nas-term`
  passa a depender de `nas-syntax` direto (antes só `nas-commands`
  dependia, pra símbolos).
- `nas_editor::Document` ganha `pending_changes`/`take_pending_changes`
  (fila, não um valor só — §3), `revision` e quatro acessores
  geométricos novos — API maior, mas nenhum método existente mudou
  de assinatura.
- `nas-config` ganha `theme.rs` (`Theme`, `Style`,
  `RESERVED_STATE_COLORS`) e a opção `syntax`; `Loaded` ganha `theme`
  e `user_theme_path`, e `warnings` passa a carregar tanto erros de
  `.nas/config.toml` isolado (como já era) quanto avisos de cor
  reservada (novo, mesmo campo).
- `docs/config.md` ganha a seção de `theme.toml` e a opção `syntax`.

## Related decisions (added 2026-12-14)

- docs/decisions/0021-nmd-notebook-format.md — a new grammar to add, `nmd`.
- docs/decisions/0023-authorship-beyond-the-commit.md — the layers drawn over the highlighting (§4 above) share one presentation.

## Amendment (2026-12-17): scopes that show a state

The lists' box (crates/zigen/SPEC.md §5.15) draws the AI's lines and
removed lines in the reserved colours, so those come from the theme
too. The scopes that stand for a state, `ui.state.ai`,
`ui.state.alarm`, `ui.diff.ai` and `ui.diff.removed`
(`ae_config::STATE_SCOPES`), have them by default and never warn. The
rule above still holds everywhere else: syntax and every other `ui.*`
scope stay off the reserved colours, and a theme that puts one there
still warns.

## Amendment (2026-12-23): fossa's colours

[ADR 0027](0027-fossa.md) replaces the three reserved colours with five
role colours (`agent`, `other`, `live`, `error`, `attention`) and the
"console" theme with "fossa"; the rule about them stays.
`ui.state.alarm` is now `ui.state.error`. Syntax gets a `punctuation`
scope. The values are in [docs/fossa.md](../fossa.md).

## Amendment (2026-12-26): the code theme

Code is no longer only blue-greys, and there are three more scopes,
`definition`, `operator` and `builtin` (ADR 0027, "the code theme"). In
`highlights.scm`, when two patterns capture the same node, the first one in
the file wins, and the spans never overlap.

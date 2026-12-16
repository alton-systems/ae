# 0011 — quebra de linha visual (soft wrap)

## Status

Aceita e implementada.

## Contexto

Item 2 do bloco de uso diário: ler livros convertidos pra Markdown
(`pandoc livro.epub -t gfm -o livro.md` — um parágrafo inteiro numa
linha lógica só, às vezes com milhares de caracteres) e textos longos
em geral sem rolar pro lado. O nas hoje só rola horizontalmente
(`Buffer::scroll_left`, por coluna visual) — o objetivo desta etapa é
quebrar visualmente uma linha lógica longa em várias linhas da tela,
sem mudar o documento (nenhum `\n` é inserido).

## Decisão

### 1. `wrap = "auto" | "on" | "off"`, mais `M-w` por buffer

`config.toml` ganha `wrap` (`nas_config::WrapOption`), igual a
`syntax`/`line_numbers` (opção de quem edita, não vale em
`.nas/config.toml`, ADR 0007 §4): `"auto"` (padrão) liga em `.md`/
`.txt`, desliga no resto; `"on"`/`"off"` forçam um lado, em qualquer
extensão.

**`M-w`** (`toggle-wrap`, `[insert]`/`[visual]` em `default.toml`) liga/
desliga a quebra só no buffer atual, só pra esta sessão — nunca
escreve em `config.toml`. Letra escolhida pela classe (docs/keys.md
§4): Alt é a classe **alternar** ("trocar entre duas coisas" —
`Alt+Espaço` já alterna Insert/Visual; `M-w` alterna quebra
ligada/desligada), e "w" de "wrap" é mnemônico e livre (nenhum outro
atalho usa Alt+letra hoje, fora `M-SPC`). `Buffer::wrap_override:
Option<bool>` guarda a escolha; `App::effective_wrap` resolve
`wrap_override` por cima do que `config.toml` decidiria — um buffer
somente leitura (revisão, ADR 0008 §2) nunca quebra, não importa o
quê: um diff não se beneficia disso.

### 2. O algoritmo de quebra (`nas-term::wrap`, puro)

`wrap_line(texto_da_linha, largura, markdown) -> Vec<VisualSegment>` —
função pura, só texto e largura, sem saber de `Document`:

- **Limite de palavra** (o espaço `' '`, ASCII): quebra no espaço mais
  próximo do limite; uma palavra maior que a largura inteira quebra no
  caractere (greedy, grapheme por grapheme — nunca no meio de um
  grapheme largo).
- **Indentação preservada** (`leading_indent_cols`): a indentação da
  própria linha lógica define `indent_cols`, reservado à esquerda em
  toda continuação — a largura *disponível* pras continuações é
  `largura_da_tela - indent_cols`, nunca a indentação é redesenhada
  como texto de verdade (ela já é texto normal no primeiro segmento).
  Dois casos, resolvidos por `markdown` (`wrap::is_markdown`, a
  extensão `.md`/`.markdown` do próprio documento — nunca `.txt`, que
  também liga a quebra mas não ganha isto):
  - **Fora de Markdown**: só a largura dos espaços/tabs do início da
    linha (como antes desta revisão).
  - **Em Markdown** (`markdown_hanging_prefix_cols`): a indentação já
    existente, mais a largura de um marcador de lista (`- `/`* `/
    `+ `/`1. `/`1) `) e/ou de citação (`> `, aninhada — `> > ` — e
    podendo ter uma lista dentro, `> - `) reconhecido logo depois
    dela — a continuação alinha com o **texto** depois do marcador,
    que nunca é repetido numa continuação (só a largura dele conta
    como recuo). Uma linha sem nenhum dos dois cai no mesmo caso de
    fora do Markdown.
  Os dois casos travam `indent_cols` bem abaixo da largura
  (`width.saturating_sub(1)`), pra sempre sobrar pelo menos 1 coluna
  de conteúdo, mesmo com um marcador maior que a própria tela.
- **Largura = largura da janela menos a margem**: `nas-term` já
  calcula isso pra régua (`gutter_width`) e passa o resto pra
  `wrap_line` — recalculado a cada frame (`ui::draw`), então
  redimensionar o terminal já quebra diferente no próximo desenho, sem
  nenhum código extra.
- Cada `VisualSegment` é `start_char..end_char` (caracteres, relativos
  ao início da linha lógica). Os segmentos de uma linha são
  **contíguos** (`segments[i].end_char == segments[i+1].start_char`)
  **exceto** quando um espaço é descartado por não caber (§2.1,
  abaixo) — a única lacuna que `wrap_line` produz de propósito.

#### 2.1. O espaço descartado na quebra

Quando o espaço que quebraria a linha não cabe mais na tela (a palavra
anterior já encheu a largura exatamente), ele é **descartado**: não
sobra como último caractere do primeiro segmento (ficaria visualmente
fora da tela) nem vira o primeiro caractere da continuação (uma
continuação nunca deveria começar com espaço). O segmento anterior
termina antes dele; o seguinte começa depois — o próprio caractere do
espaço fica numa lacuna entre os dois, a única posição de uma linha
lógica que não pertence a nenhum segmento visual.

**Decisão**: um cursor sentado exatamente nessa posição aparece no
**início da próxima linha visual** (a outra opção — fim da anterior —
ficaria numa coluna só visível se a tela fosse uma coluna mais larga,
contradizendo o próprio motivo de ter quebrado ali). Mecanismo, sem
nenhum caso especial dedicado: `wrap::segment_index_for_char` já
resolve essa posição pro segmento seguinte (`local_char < s.end_char`
já vale pra ele, mesmo com `local_char` menor que `s.start_char`
também); `Document::visual_width_between(from, to)`, chamada com
`from` (início do segmento seguinte) maior que `to` (a posição real,
mais atrás), devolve `0` em vez de um resultado sem sentido — é o que
posiciona o cursor bem no início dele. Os dois comportamentos são
documentados nessas funções como contrato, não um acidente.

Medida de largura (`grapheme_width`, dentro de `nas-term::wrap`) é
**cópia deliberada** de `helix_core::graphemes::grapheme_width`
(ASCII = 1 coluna; o resto, `unicode-width`, nunca menos que 1) —
nunca `helix_core` direto (decisão 0001: só `nas-editor` importa essa
crate). `Cargo.toml` trava `unicode-width` na mesma versão exata que
`helix-core` usa (`=0.1.12`, mesmo motivo do comentário dela: "unicode
-width is changing width definitions") — as duas contas **têm** que
concordar, senão o cursor (posicionado por `nas_editor::Document`,
sobre o rope de verdade) poderia cair numa coluna que `wrap_line` já
decidiu que pertence à próxima linha visual.

### 3. Margem: número só na primeira linha visual

`ui::draw_gutter` mostra o número lógico (`row.logical_line + 1`) só
quando `segment.is_first`; qualquer outra linha visual (continuação)
mostra `↪` em `#5D6672` — cor provisória, mesma ressalva de
`HINT_KEY_COLOR`/`HINT_DESTRUCTIVE_COLOR` (`ui.rs`: ainda não existe
um sistema de temas pra margem, só pro destaque de sintaxe, ADR 0010).
Uma futura margem de autoria/revisão (issue #10) se alinha à mesma
regra: só a primeira linha visual leva marca, as continuações ficam
"dentro" do bloco da linha lógica.

### 4. Movimento por linha visual

Com a quebra ligada, `Action::MoveUp`/`MoveDown` (sem verbo — `k`/`l`
no keymap padrão) andam por linha **visual**, não lógica, como `gj`/
`gk` do Vim: o natural pra ler um parágrafo quebrado em várias linhas
da tela. Implementado em `nas-term::App::move_vertical_visual` (nunca
em `nas_editor::Document`, que não sabe de largura de tela nenhuma):
acha o segmento atual (`wrap::segment_index_for_char`), preserva a
**coluna de tela** (`wrap::screen_column`/`local_column` — soma/
subtrai a indentação ao cruzar entre o primeiro segmento e uma
continuação, pra não saltar coluna só por causa do recuo) e move pro
segmento vizinho (ou pra linha lógica adjacente, se já estiver no
primeiro/último segmento desta). **Sem quebra ligada, o comportamento
é exatamente o de antes desta etapa** (`Document::move_up`/
`move_down`, por linha lógica).

`Action::MoveLineStart`/`MoveLineEnd` (`J`/`:`) continuam por linha
**lógica**, sem mudança — início/fim do parágrafo, nunca do segmento
visual. A barra de status (`ui::draw_status`) já mostrava
`Document::cursor_position()` (linha/coluna lógicas) antes desta
etapa e continua assim, sem precisar de nenhuma mudança.

**`Page Down`/`Page Up`** (novo — não existia nenhum tratamento pra
essas teclas antes) rolam/movem o cursor por uma tela inteira
(`App::page_vertical`, mesma preservação de coluna de tela). Tratadas
em `App::handle_key`, **nunca** em `nas-keys`: o tamanho de "uma
página" é o tamanho do terminal, que `Machine` não tem como conhecer
(ela é terminal-agnóstica de propósito) — mesma categoria de Ctrl
(classe sistema) e `Shift+Espaço`, que já são resolvidos antes da
máquina modal por motivos parecidos.

### 5. Rolagem por linha visual

`Buffer::scroll_top: usize` (linha lógica) virou `Buffer::scroll:
wrap::ScrollAnchor { line, sub }` — `sub` é quantos segmentos visuais
de `line` já "rolaram" pra fora da tela (sempre `0` sem quebra).
`App::ensure_cursor_visible` (chamado a cada frame, como antes) decide
pra frente (`wrap::forward_rows`, no máximo `height` linhas lógicas
tocadas) se o cursor já está visível, e pra trás
(`wrap::backward_anchor`, no máximo `height` linhas lógicas também) a
nova âncora quando não está — nunca um `while` incremental que
andaria proporcional à distância do salto (`gg`/`G`/busca saltam
qualquer distância; o cursor continua sempre visível com o mesmo
custo limitado). Com a quebra ligada, a rolagem horizontal
(`scroll_left`) é sempre `0` — não existe linha larga demais pra
rolar, ela já quebrou.

### 6. Integração com o que já existia

- **Destaque de sintaxe** (ADR 0010): `ui::render_visual_row` passa só
  o **trecho** (`VisualSegment`) pra `styled_line` (inalterada — já
  era genérica sobre "um texto com sua posição global", nunca sabia
  se era uma linha inteira), com os mesmos deslocamentos globais de
  char/byte ajustados pro início do segmento. Um span de destaque que
  atravessa dois segmentos (um comentário/string bem longo) é
  simplesmente intersectado duas vezes, uma por linha visual — mesma
  lógica que já existia pra uma linha inteira.
- **Seleção**: por caracteres globais, como sempre — `styled_line` já
  intersecta a seleção contra o texto que recebe; passando o trecho
  certo, a seleção atravessa a quebra sem nenhum código novo.
- **Busca**: o nas não tem destaque de resultado de busca hoje (só
  move o cursor pro match) — nada a preservar aqui além do cursor
  continuar visível, já coberto pelo §5.
- **CJK/emoji e tabs**: a mesma fórmula de `grapheme_width` do §2 —
  tab conta 1 coluna, igual ao resto do nas hoje (nenhuma parte do
  editor expande tabs; ver o comentário em `nas-editor::document`),
  então a quebra não introduz uma inconsistência nova.

### 7. Desempenho: só a região visível

`wrap::forward_rows`/`backward_anchor` nunca quebram mais linhas
lógicas que o necessário pra cobrir a altura da tela (mais, no máximo,
uma linha de sobra em cada ponta) — nunca o arquivo inteiro, mesmo
pra um Markdown de 1 MB com parágrafos de milhares de caracteres.
`App::visible_visual_rows` (usada por régua, conteúdo e cursor — uma
lista só, nunca quebrada duas vezes com resultado diferente no mesmo
frame) é a mesma função nos dois casos (quebra ligada ou não),
unificando o código de desenho.

## Fora de escopo

- **Destaque de resultado de busca** — o nas não tem essa
  funcionalidade hoje (só pula o cursor pro match); fora do que esta
  etapa pede (fazer o que já existe funcionar com quebra, não inventar
  recurso novo).
- **`theme.toml` pra cor da margem** — `#5D6672` fica hardcoded em
  `ui.rs`, mesma categoria provisória de `HINT_KEY_COLOR`; ADR 0010 só
  cobre destaque de sintaxe.
- **Quebra no buffer de revisão** — nunca liga, de propósito (§1); um
  diff não ganha nada com isso, e simplifica não ter que combinar as
  duas coisas.
- **Alt+direção pra janelas** — continua reservado (docs/keys.md §5.8,
  §7); nada aqui muda isso.

## Consequências

- `nas-config` ganha `WrapOption` e a opção `wrap`.
- `nas-keys` ganha `Action::ToggleWrap` (`toggle-wrap`, `M-w` em
  `[insert]`/`[visual]`).
- Novo módulo `nas-term::wrap` (`VisualSegment`, `wrap_line`,
  `is_markdown`, `ScrollAnchor`, `VisualRow`, `forward_rows`,
  `backward_anchor`, `anchor_start_offset`, `segment_index_for_char`,
  `screen_column`/`local_column`) — novas dependências
  `unicode-segmentation` e `unicode-width` (esta travada em
  `=0.1.12`) em `nas-term`.
- `nas_editor::Document` ganha dois acessores genéricos de
  layout —`visual_width_between`/`char_offset_for_visual_column`
  (generalizam o que `move_up`/`move_down` já faziam só pra uma linha
  inteira, agora sobre qualquer intervalo) — `move_to_visual_column_on_line`
  passa a reusar o segundo em vez de duplicar a conta.
- `Buffer::scroll_top: usize` vira `Buffer::scroll: wrap::ScrollAnchor`;
  `ui::draw_content`/`draw_gutter`/`place_cursor` passam a trabalhar
  sobre `Vec<wrap::VisualRow>`, não mais um intervalo de linhas
  lógicas — `visible_line_range`/`line_with_selection` (ui.rs) somem,
  substituídas por `App::visible_visual_rows`/`render_visual_row`.
- `docs/config.md` ganha a opção `wrap`; `docs/keys.md` ganha `M-w`,
  "andam por linha visual" (§5.1/§5.4) e `Page Down`/`Page Up`.

## Amendment (2026-12-16, pages are keys like the others)

`Page Down`/`Page Up` are no longer handled in `App::handle_key` before
the key machine: they are bound in the keymap (`[universal]`), to the
same `page-down`/`page-up` that `P k`/`P l` run, next to `p k`/`p l` for
half a screen (crates/zigen/SPEC.md §5.1). What §5 says about the size
still holds: the machine names the action, and `ae` counts the rows.
The view now scrolls by that amount too, instead of only following the
cursor. `Shift+Space`, the other key handled apart, is gone: Kitty
sends it as a plain space. The palette is `* Space`.

# 0012 — Licença GPL-3.0-or-later

## Status

Aceita e implementada. Substitui a ADR 0002 (MPL-2.0) — não uma
emenda, uma troca completa: todo o código do nas até aqui é do autor
do projeto, então a troca é direta, sem precisar de permissão de
terceiros nem relicenciar nada por partes.

## Contexto

A ADR 0002 escolheu MPL-2.0 pensando em uso comercial/privado
combinado com código proprietário no mesmo binário, numa época em que
o nas ainda não tinha decidido o que realmente é: um editor que o
usuário roda, modifica e redistribui — não uma biblioteca que vira
parte de um produto fechado de outra pessoa. Essa segunda preocupação
nunca se materializou, e a primeira (uso comercial livre) a GPL
também permite.

O nas quer ser software livre do jeito que o Emacs é: todo mundo que
recebe o binário recebe o código, pode estudá-lo, mudá-lo e
redistribuir essa mudança — e toda versão distribuída, de quem for,
continua sempre aberta, nunca só a "primeira" versão do autor
original (o que uma licença permissiva, ou mesmo a MPL por arquivo,
não garante: dá pra incorporar um arquivo MPL num binário maior que
nunca mais abre o resto). Copyleft de projeto inteiro, não por
arquivo, é o que garante isso.

Copyleft de projeto inteiro também abre a porta pra usar código GPL de
projetos que o nas pode querer incorporar ou se inspirar de perto no
futuro — Ardour (áudio) e Surge XT (sintetizador), os dois GPL —
sem o atrito de "esse código não pode entrar aqui" que MPL-por-arquivo
ou uma licença permissiva teriam contra uma dependência GPL.

## Decisão

### 1. GPL-3.0-or-later, não GPLv2

GPLv2 não é compatível com Apache-2.0 — a cláusula de patentes da
Apache-2.0 (seção 3) tem termos que a FSF considera incompatíveis com
os termos da v2. A GPLv3 foi escrita, entre outras coisas, exatamente
pra resolver isso (seção 11, "Patents", da GPLv3): a FSF lista
Apache-2.0 como compatível com GPLv3, não com GPLv2. Boa parte do
ecossistema Rust usa Apache-2.0 (sozinha ou como opção dupla com MIT)
— fechar essa porta com GPLv2 custaria dependências reais; a v3
resolve sem custo nenhum, então não há razão pra não pegar a mais
nova.

"-or-later" (não só "GPL-3.0") deixa quem usa o nas escolher seguir
uma versão futura da GPL, se a FSF publicar uma — a mesma lógica da
seção 14 da própria licença; nada aqui se compromete a adotar essa
versão futura automaticamente no próprio nas, só não impede quem
redistribui de escolher.

### 2. O que isso implica

- **Dependências permissivas continuam de boa.** MIT, Apache-2.0 (com
  GPLv3, ponto 1), BSD (2 e 3 cláusulas), Unicode-3.0 e afins: todas
  compatíveis, sem condição — é a imensa maioria do que o nas já usa
  (`ratatui`, `tokio`, `serde`, `unicode-*`, etc. — ver `Cargo.lock`).
- **Código GPL (qualquer versão compatível) pode entrar.** Isso é o
  ponto central desta ADR: abre a porta pra código como o de Ardour
  ou Surge XT, se um dia fizer sentido incorporar algo de lá — sem
  precisar negociar licença, só verificar a versão (GPLv2-only pura,
  sem "or later", precisaria de uma análise própria antes de entrar
  num projeto GPLv3; a maioria dos projetos GPL grandes já usa
  "or later" ou dual-licencia, então isso tende a não ser um
  problema na prática).
- **AGPL só com análise caso a caso.** AGPL (ex.: MuPDF) adiciona a
  obrigação da seção 13 da própria AGPLv3 (disponibilizar o código pra
  quem interage pela rede, não só pra quem recebe o binário) — a GPLv3
  do nas permite combinar com AGPL (seção 13 da GPLv3, "Use with the
  GNU Affero General Public License"), mas o resultado da combinação
  herda essa obrigação de rede. O nas não é um serviço de rede hoje,
  então isso provavelmente nunca importa na prática — mas "nunca
  importa" não é a mesma coisa que "nunca entra sem pensar": uma
  dependência AGPL pede uma decisão própria, registrada, não uma
  inclusão automática só porque "GPL aceita GPL".
- **Pacotes que rodam *dentro* do processo do nas** (uma crate Rust
  linkada no binário, um plugin embutido, um script Steel que rode
  *no* interpretador do nas quando ele chegar — ADR 0007 §6) **têm
  que ser GPL-compatíveis** — mesma lista de acima. É "dentro do
  processo" que importa, não "parte do mesmo repositório": uma crate
  vendorizada ou linkada estaticamente conta; um binário externo
  chamado como processo separado, não.
- **Programas externos, falados por protocolo, podem ter qualquer
  licença.** Um cliente LSP (`g f`, ainda não implementado — ADR
  0006/docs/keys.md §7) falando com um `rust-analyzer` de licença
  qualquer, ou um comando `Shell`/`Network` do registro de comandos
  (ADR 0006 §1) chamando um programa externo: nenhum dos dois faz
  esse programa "parte" do nas no sentido que a GPL se importa —
  são processos separados, falando por um protocolo (stdio, uma
  API), não código linkado. A GPL nunca exige que o *outro lado* de
  um pipe ou uma conexão de rede seja GPL.

### 3. Contribuições: DCO, não CLA

Um CLA (Contributor License Agreement) tipicamente dá ao mantenedor
do projeto o direito de relicenciar as contribuições — inclusive sob
uma licença fechada, numa versão comercial separada. Isso só faz
sentido pra quem pode um dia lançar uma versão não-livre; o nas
nunca vai ter uma (o próprio ponto desta ADR é não ter), então pedir
esse direito seria pedir uma permissão que nunca vai ser exercida.

Em vez disso, o nas usa o **DCO** (Developer Certificate of Origin,
versão 1.1, o mesmo do kernel Linux): cada commit de um PR externo
precisa do rodapé `Signed-off-by` (`git commit -s`), certificando que
quem contribuiu tem o direito de enviar aquele código sob a licença
do projeto — sem transferir nem licenciar nada a mais. Documentado em
`CONTRIBUTING.md`.

## Consequências

- `LICENSE` contém o texto integral da GPL-3.0 (de
  <https://www.gnu.org/licenses/gpl-3.0.txt>, verbatim).
- `Cargo.toml` (workspace) declara `license = "GPL-3.0-or-later"`;
  toda crate já herda via `license.workspace = true` (ADR 0001/
  estrutura do workspace) — nenhuma mudança por crate.
- `README.md`, seção Licença, resume a decisão e aponta pra esta ADR
  e pro `CONTRIBUTING.md`.
- Novo `CONTRIBUTING.md`: DCO, `Signed-off-by`, sem CLA, e a lista de
  licenças permitidas pra dependência nova.
- CI ganha `cargo deny check licenses` (`deny.toml`) — permissivas
  mais GPL/LGPL/MPL-2.0, as mesmas famílias do §2; falha se uma
  dependência fora dessa lista entrar no `Cargo.lock`. Roda limpo
  com as dependências de hoje (verificado antes do merge desta ADR).
- `docs/decisions/0002-licenca-mpl.md` marcada como substituída —
  fica como registro histórico, não como a licença em vigor.
- Os `highlights.scm` de `nas-syntax` (ADR 0010) mantêm a atribuição
  MIT que já tinham — licença de arquivo de terceiro, não do nas;
  continuam compatíveis (MIT é permissiva) sem nenhuma mudança.

## Related decisions (added 2026-12-14)

- docs/decisions/0020-reader.md — MuPDF (AGPL-3.0) for drawing PDF pages, kept only in a separate helper process so AGPL §13 never reaches the nas binary (or hayro instead); `deny.toml` unchanged until it's checked.

## Amendment (2026-12-21, the in-process language is Ashilla)

§2's example of in-process code, "um script Steel", now reads: a
script in **Ashilla**, the light tier's language
([ADR 0025](0025-ashilla-for-the-light-tier.md)). The rule is
unchanged: a package running inside ae's process must be
GPL-compatible. Ashilla itself is part of ae, under GPL-3.0-or-later,
with no dependency beyond Rust's `std`, so `deny.toml` needs no
change.

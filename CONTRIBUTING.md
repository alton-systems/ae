# Como contribuir

O ae é GPL-3.0-or-later (ver `LICENSE` e
`docs/decisions/0012-licenca-gpl.md`). Não existe, e não vai existir,
uma versão fechada do código — por isso o projeto usa **DCO**
(Developer Certificate of Origin), não um CLA (Contributor License
Agreement): um CLA transfere ou licencia seus direitos pra um jeito
que só faz sentido se alguém pudesse um dia relançar o código sob
outra licença (inclusive uma fechada). Como isso nunca vai acontecer
aqui, basta certificar que você tem o direito de contribuir o que
está contribuindo — é o que o DCO faz.

## DCO — assine cada commit

Todo commit enviado por pull request precisa do rodapé
`Signed-off-by`, adicionado automaticamente com `-s`/`--signoff`:

```sh
git commit -s -m "sua mensagem"
```

Isso adiciona ao final da mensagem do commit:

```
Signed-off-by: Seu Nome <seu-email@exemplo.com>
```

— exatamente o nome e e-mail da sua configuração do Git
(`git config user.name`/`user.email`), nunca um pseudônimo nem um
e-mail que não seja seu. Um commit sem essa linha não é aceito.

CI checks it on every pull request (`.github/scripts/check-signoff.py`).
To sign commits already made: `git rebase --signoff origin/main`.

Ao assinar, você certifica o **Developer Certificate of Origin,
versão 1.1**:

```
Developer Certificate of Origin
Version 1.1

Copyright (C) 2004, 2006 The Linux Foundation and its contributors.

Everyone is permitted to copy and distribute verbatim copies of this
license document, but changing it is not allowed.


Developer's Certificate of Origin 1.1

By making a contribution to this project, I certify that:

(a) The contribution was created in whole or in part by me and I
    have the right to submit it under the open source license
    indicated in the file; or

(b) The contribution is based upon previous work that, to the best
    of my knowledge, is covered under an appropriate open source
    license and I have the right under that license to submit that
    work with modifications, whether created in whole or in part
    by me, under the same open source license (unless I am
    permitted to submit under a different license), as indicated
    in the file; or

(c) The contribution was provided directly to me by some other
    person who certified (a), (b) or (c) and I have not modified
    it.

(d) I understand and agree that this project and the contribution
    are public and that a record of the contribution (including all
    personal information I submit with it, including my sign-off) is
    maintained indefinitely and may be redistributed consistent with
    this project or the open source license(s) involved.
```

(texto oficial, inalterado — <https://developercertificate.org>)

## Licença das suas contribuições

Toda contribuição é licenciada sob GPL-3.0-or-later, a mesma do resto
do projeto — não precisa (e não deveria) declarar isso em lugar
nenhum além do `Signed-off-by`: é a licença que já está em
`LICENSE`/`Cargo.toml`, e vale pra qualquer código que entre no
repositório.

## Dependências novas

Antes de adicionar uma dependência Rust nova, confira que a licença
dela está na lista permitida (`deny.toml`, verificada pelo CI com
`cargo deny check licenses`) — permissivas (MIT, Apache-2.0, BSD-2/
3-Clause, Unicode-3.0 e afins) e a família GPL/LGPL/MPL-2.0. Uma
dependência fora dessa lista não passa o CI; discuta antes de abrir o
PR se precisar de uma licença que não está lá (ex.: AGPL — ver
`docs/decisions/0012-licenca-gpl.md`, "o que não é automático").

## New state goes into the fuzzer

The fuzzer (`docs/fuzzing.md`) does random things to the whole App and
checks what must always be true. It only finds bugs in what it knows
about, so whatever gives ae something new to be in or to react to goes
into its actions and invariants in the same pull request: a kind of
input, a place for windows, a mode, an agent event, a list, a kind of
notification, or any other new state. A bug it finds is committed with
its regression file.

## Changing Ashilla

The language of ae's packages lives in
[alton-systems/ashilla](https://github.com/alton-systems/ashilla), and
`crates/ae/Cargo.toml` pins a commit of its `main`. So a change to the
language, its VM or its host API takes two pull requests, in this order:

1. **In ashilla**, with its tests, its docs and its fuzzer. Its CI is
   green and it is merged.
2. **In ae**, one that moves the pin: put the merged commit's full hash
   in `rev`, run `cargo check`, which updates `Cargo.lock`, and adapt
   `crates/ae/src/ashilla_host.rs` and `docs/ashilla.md` if the change
   reaches them. ae's whole suite and its fuzzer run against it.

Never pin a commit that isn't on ashilla's `main`: a branch can go away.

To work on both at once, point ae at your own checkout (here
`~/work/alton/ashilla`, beside ae's) in `.cargo/config.toml`, which git
ignores:

```toml
[patch."https://github.com/alton-systems/ashilla"]
ashilla = { path = "../ashilla" }
```

**The patch is never committed**, nor what it does to `Cargo.lock`: the
`ashilla` entry there loses its `source` line. Before committing, delete
the patch and run `git restore Cargo.lock`, or `cargo check` if you moved
the pin.

## O resto do fluxo

Ver `CLAUDE.md` pelas regras de trabalho deste repositório — uma
etapa por vez, branch própria, PR com CI verde, nunca commit direto
na `main`. Elas valem pra qualquer contribuição, não só pra agentes.

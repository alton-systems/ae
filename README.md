# nas

Um editor de texto para o terminal em que a IA é um usuário de primeira classe: ela entende, usa e reescreve o próprio editor, e cada mudança dela é tipada, permitida e reversível. Nos outros editores a IA edita arquivos; no nas ela edita o editor, com contrato, permissão e desfazer. As teclas seguem um sistema próprio de radicais e compostos, inspirado no [nas-keys](https://github.com/2gab/nas-keys) — ver [`docs/keys.md`](docs/keys.md).

## Os quatro pilares

1. **Todo comando é um contrato.** Nome, argumentos tipados, docstring e efeitos (`pure`, `read-file`, `write-buffer`, `write-file`, `shell`, `network`) — de onde saem validação, ajuda, atalho e o JSON Schema que a IA recebe.
2. **Permissão pelo efeito.** Comandos `pure` rodam direto; os demais pedem aprovação. O interpretador só entrega a um comando as primitivas dos efeitos que ele declarou.
3. **Mudanças da IA são transações.** Tudo que a IA avalia vira um changeset: ver o diff, desfazer, ou promover com commit no Git.
4. **Uma linguagem de edição que humano e IA falam igual.** A IA propõe uma "frase" de comandos, exibida como no estado Sequential do nas-keys, e o usuário lê antes de executar.

## Roadmap

- **Marco 1 (pronto):** editor básico utilizável + modal do nas-keys.
- **Fase 2 (pronta):** histórico com autoria, journal e checkpoints nomeados — [`docs/decisions/0005-historico-com-autoria.md`](docs/decisions/0005-historico-com-autoria.md).
- **Fase 3 (em andamento):** "a IA trabalha pelo nas" — [`docs/decisions/0006-ia-trabalha-pelo-nas.md`](docs/decisions/0006-ia-trabalha-pelo-nas.md). Essa ADR inverteu os marcos 2-4 originais abaixo: um registro de comandos tipados nativo em Rust e um servidor MCP chegam primeiro, sem esperar um interpretador embutido — ver a ADR pelo porquê.
- ~~Marco 2: Steel (Scheme) embutido~~ — adiado pela ADR 0006, não cancelado; pode voltar como camada de *scripting* do usuário numa fase futura.
- ~~Marco 3: `defcommand` com esquema, docstring e efeitos~~ — feito de outro jeito, sem Lisp, pela fase 3 (`nas-commands`).
- ~~Marco 4: a IA propõe uma sequência de comandos~~ — é o que a fase 3 persegue, por MCP em vez de Lisp.

## Estrutura

```
crates/
  nas-term/      # binário: interface ratatui/crossterm, loop de eventos
  nas-editor/    # estado do editor: documentos, cursores, transações (usa helix-core)
  nas-keys/      # máquina de estados modal e tradução de layout
  nas-history/   # histórico com autoria, journal, checkpoints
  nas-commands/  # registro de comandos tipados — nome, args, efeito
docs/decisions/  # ADRs
```

Decisões de arquitetura ficam registradas em `docs/decisions/`. Regras de trabalho para agentes/IA no repositório estão em `CLAUDE.md`.

## Instalação

```sh
cargo install --path crates/nas-term --locked
```

Isso instala o binário como `nas`.

## Uso

```sh
nas caminho/do/arquivo.txt
```

Durante o desenvolvimento, sem instalar:

```sh
cargo run -p nas-term -- caminho/do/arquivo.txt
```

As teclas seguem um sistema de radicais e compostos — cada tecla tem
um significado fixo, e combiná-las forma comandos (ex.: `d` apagar +
`;` direita = apagar um caractere). A especificação completa está em
[`docs/keys.md`](docs/keys.md); por classe, resumindo:

| Classe | Como se aciona | Exemplos |
|---|---|---|
| Texto | tecla sem modificador | `j`/`k`/`l`/`;` movem; `d`/`c`/`x` apagam/copiam/recortam um objeto; `w` é a unidade palavra (`w ;` próxima palavra) |
| Intensidade | Shift | leva ao extremo: `J`/`K`/`L`/`:` vão ao início/fim da linha ou do arquivo; `W` é a unidade parágrafo, a palavra intensificada (`W k` próximo parágrafo) |
| Ir para | prefixo `g` | `g g` início do arquivo, `g l` ir para uma linha |
| Líder | prefixo `Espaço` | `Espaço f` buscar, `Espaço Espaço` modo sequencial |
| Sistema | Ctrl | `Ctrl+s` salvar, `Ctrl+o` abrir, `Ctrl+k` fechar, `Ctrl+q` sair |

As teclas são declaradas por posição física num teclado US qwerty; se
o seu teclado for outro layout, defina `NAS_KEYBOARD_LAYOUT` antes de
rodar o nas para que as teclas continuem na posição certa:

```sh
export NAS_KEYBOARD_LAYOUT=qwerty-abnt  # ABNT2 — onde o qwerty tem ';', o ABNT2 tem 'ç'
```

Sem a variável (ou com um valor desconhecido), o nas usa `qwerty`, o
padrão do próprio nas-keys. Layouts disponíveis: `qwerty`, `qwerty-abnt`.

## Licença

GPL-3.0-or-later (veja `LICENSE`) — dependências permissivas (MIT,
Apache-2.0, BSD, MPL-2.0) são compatíveis; qualquer pacote que rode
dentro do processo do nas precisa ser GPL-compatível (ver
[`docs/decisions/0012-licenca-gpl.md`](docs/decisions/0012-licenca-gpl.md)
e [`CONTRIBUTING.md`](CONTRIBUTING.md) para contribuir).

# 0002 — Licença MPL-2.0 para o projeto inteiro

## Status

**Substituída pela ADR 0012** (`docs/decisions/0012-licenca-gpl.md`):
o projeto inteiro passou de MPL-2.0 para GPL-3.0-or-later. Esta ADR
fica como registro histórico da decisão original, não como a licença
em vigor.

## Contexto

O nas é um projeto open source da organização alton-systems, que depende de
`helix-core` (também MPL-2.0) e, no futuro, de Steel (MPL-2.0). Precisamos de
uma licença que permita uso comercial e privado, mas que proteja mudanças no
próprio código do nas de serem incorporadas de volta sem publicação do
código-fonte das mudanças.

## Decisão

Licenciar todo o repositório sob MPL-2.0 (Mozilla Public License 2.0).

A MPL-2.0 é copyleft por arquivo: qualquer modificação de um arquivo
licenciado sob MPL-2.0 precisa ser publicada sob a mesma licença, mas o
arquivo pode ser combinado com código sob outras licenças (incluindo
proprietárias) num mesmo binário, sem "contaminar" o projeto maior. Isso
alinha com o fato de dependermos de `helix-core` (MPL-2.0) e futuramente de
Steel (MPL-2.0) — mesma família de licença, sem atrito de compatibilidade.

## Consequências

- `LICENSE` na raiz contém o texto integral da MPL-2.0.
- Novos arquivos-fonte devem ser entendidos como licenciados sob MPL-2.0 por
  padrão (não é necessário cabeçalho de licença por arquivo, mas pode ser
  adicionado depois se a organização decidir).
- Dependências de terceiros mantêm sua própria licença; isso não exige
  revisão aqui além de verificar compatibilidade ao adicionar uma dependência
  nova (a maioria do ecossistema Rust usa MIT/Apache-2.0, compatíveis com
  MPL-2.0 em modo de combinação de arquivos, não de projeto).

## Amendment (2026-12-21, Steel was not adopted)

This ADR says ae would one day depend on Steel under MPL-2.0. Steel
was never adopted: its licence is MIT OR Apache-2.0, not MPL-2.0, and
[ADR 0025](0025-ashilla-for-the-light-tier.md) rejected it. The
embedded Lisp is **Ashilla**, ae's own language, written in this
repository under ae's licence (now GPL-3.0-or-later, ADR 0012). As a
superseded ADR, nothing else here changes.
